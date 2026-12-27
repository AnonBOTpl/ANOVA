//! Durable task records.
//!
//! The store is why a `TaskId` survives a restart: a record is flushed to disk
//! before `add` reports an identifier, so the application never holds an
//! identifier that exists only in memory.
//!
//! Writes are atomic at the file level: the new contents go to `<file>.tmp`,
//! are flushed with `sync_all`, and then replace the previous file with
//! `rename`. On Windows that rename replaces an existing file; it does not
//! provide a directory fsync, so a crash between the flush and the rename can
//! fall back to the previous complete file, never to a torn one.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::{AdvancedOptions, EngineError, FilePriority, TaskId, TorrentKey, TorrentLimits};

const SCHEMA_VERSION: u32 = 1;
const FILE_NAME: &str = "tasks.json";

/// What the user added: a magnet URI or a path to a `.torrent` file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum TorrentSource {
    Magnet(String),
    TorrentFile(String),
}

/// One persisted task. Hashes are stored as lowercase hex so the file stays
/// readable and the parser can reject anything that is not a real identifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRecord {
    /// `None` means the source tracker list was never captured (old record or
    /// a direct add); `Some([])` means the user explicitly removed them all.
    #[serde(default)]
    pub trackers: Option<Vec<crate::Tracker>>,
    pub task_id: TaskId,
    pub info_hash_v1: Option<String>,
    pub info_hash_v2: Option<String>,
    pub source: TorrentSource,
    pub save_path: String,
    /// The user's pause intent, kept so a restart does not silently resume a
    /// torrent the user stopped.
    pub paused: bool,
    /// File indices the user picked, so a restart can restore the choice.
    /// Older files have no such field and read as "nothing selected".
    #[serde(default)]
    pub selected_files: Vec<u32>,
    /// Added from a magnet before metadata arrived: select every file
    /// once the file list exists.
    #[serde(default)]
    pub select_all_when_metadata: bool,
    #[serde(default)]
    pub category: Option<String>,
    /// Display name from metadata, persisted so a restart names every
    /// task immediately, selected or not. Older files read as unknown.
    #[serde(default)]
    pub name: Option<String>,
    /// Non-default download priorities (1 low, 7 high); selection stays
    /// the source of truth for 0. Older files read as all-normal.
    #[serde(default)]
    pub file_priorities: Vec<FilePriority>,
    /// Per-torrent switches, so a restart does not silently re-enable DHT or
    /// PEX. Older files have no such field and read as all-default.
    #[serde(default)]
    pub advanced: AdvancedOptions,
    /// Per-torrent caps. Zero means no extra cap; the session limit still
    /// applies. Older files have no such field and read as no extra cap.
    #[serde(default)]
    pub limits: TorrentLimits,
    pub created_at_ms: u64,
}

impl TaskRecord {
    pub fn new(
        task_id: TaskId,
        key: TorrentKey,
        source: TorrentSource,
        save_path: String,
        paused: bool,
    ) -> TaskRecord {
        TaskRecord {
            task_id,
            info_hash_v1: key.v1_hex(),
            info_hash_v2: key.v2_hex(),
            source,
            save_path,
            paused,
            selected_files: Vec::new(),
            select_all_when_metadata: false,
            category: None,
            name: None,
            file_priorities: Vec::new(),
            advanced: AdvancedOptions::default(),
            limits: TorrentLimits::default(),
            trackers: None,
            created_at_ms: now_millis(),
        }
    }

    pub fn torrent_key(&self) -> Result<TorrentKey, EngineError> {
        TorrentKey::parse_hex(self.info_hash_v1.as_deref(), self.info_hash_v2.as_deref())
    }
}

#[derive(Serialize, Deserialize)]
struct StoreFile {
    schema_version: u32,
    tasks: Vec<TaskRecord>,
}

#[derive(Debug)]
pub struct TaskStore {
    path: PathBuf,
    records: Vec<TaskRecord>,
}

impl TaskStore {
    /// Opens (or creates) the store in `dir`. A missing file is an empty
    /// store; an unreadable or invalid file is an error, never a silent reset.
    pub fn open(dir: impl AsRef<Path>) -> Result<TaskStore, EngineError> {
        let dir = dir.as_ref();
        fs::create_dir_all(dir).map_err(|error| {
            storage(&format!(
                "could not create the state directory {}: {error}",
                dir.display()
            ))
        })?;
        let path = dir.join(FILE_NAME);
        let records = match fs::read(&path) {
            Ok(contents) => parse(&contents, &path)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => {
                return Err(storage(&format!(
                    "could not read {}: {error}",
                    path.display()
                )));
            }
        };
        Ok(TaskStore { path, records })
    }

    pub fn records(&self) -> &[TaskRecord] {
        &self.records
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Adds a record. Returns only after the file on disk contains it.
    pub fn insert(&mut self, record: TaskRecord) -> Result<(), EngineError> {
        if self
            .records
            .iter()
            .any(|existing| existing.task_id == record.task_id)
        {
            return Err(EngineError::Internal {
                message: format!("task {} is already stored", record.task_id),
            });
        }
        let key = record.torrent_key()?;
        if let Some(existing) = find_overlapping(&self.records, &key)? {
            return Err(EngineError::Internal {
                message: format!(
                    "task {} duplicates the torrent of task {}",
                    record.task_id, existing.task_id
                ),
            });
        }
        let mut next = self.records.clone();
        next.push(record);
        self.persist(next)
    }

    /// Replaces an existing record, for example to persist pause intent.
    pub fn update(&mut self, record: TaskRecord) -> Result<(), EngineError> {
        let index = self
            .records
            .iter()
            .position(|existing| existing.task_id == record.task_id)
            .ok_or_else(|| EngineError::NotFound {
                task_id: record.task_id.clone(),
            })?;
        let mut next = self.records.clone();
        next[index] = record;
        self.persist(next)
    }

    /// Removes a record; `Ok(None)` means it was not stored.
    pub fn remove(&mut self, task_id: &TaskId) -> Result<Option<TaskRecord>, EngineError> {
        let Some(index) = self
            .records
            .iter()
            .position(|existing| &existing.task_id == task_id)
        else {
            return Ok(None);
        };
        let mut next = self.records.clone();
        let record = next.remove(index);
        self.persist(next)?;
        Ok(Some(record))
    }

    fn persist(&mut self, records: Vec<TaskRecord>) -> Result<(), EngineError> {
        let file = StoreFile {
            schema_version: SCHEMA_VERSION,
            tasks: records.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(|error| {
            storage(&format!(
                "could not encode {}: {error}",
                self.path.display()
            ))
        })?;
        write_atomic(&self.path, &bytes)?;
        self.records = records;
        Ok(())
    }
}

/// Finds a stored task whose torrent identity overlaps `key`.
pub(crate) fn find_overlapping<'a>(
    records: &'a [TaskRecord],
    key: &TorrentKey,
) -> Result<Option<&'a TaskRecord>, EngineError> {
    for record in records {
        if record.torrent_key()?.overlaps(key) {
            return Ok(Some(record));
        }
    }
    Ok(None)
}

fn parse(contents: &[u8], path: &Path) -> Result<Vec<TaskRecord>, EngineError> {
    let file: StoreFile = serde_json::from_slice(contents).map_err(|error| {
        storage(&format!(
            "could not read {}: {error}; the file is left untouched",
            path.display()
        ))
    })?;
    if file.schema_version != SCHEMA_VERSION {
        return Err(storage(&format!(
            "{} has schema version {}, this build reads only {}",
            path.display(),
            file.schema_version,
            SCHEMA_VERSION
        )));
    }
    let mut keys = Vec::with_capacity(file.tasks.len());
    for task in &file.tasks {
        keys.push(task.torrent_key().map_err(|error| {
            storage(&format!(
                "{} has an invalid record for task {}: {error}",
                path.display(),
                task.task_id
            ))
        })?);
    }
    for (index, task) in file.tasks.iter().enumerate() {
        for other_index in (index + 1)..file.tasks.len() {
            let other = &file.tasks[other_index];
            if task.task_id == other.task_id {
                return Err(storage(&format!(
                    "{} lists task {} twice",
                    path.display(),
                    task.task_id
                )));
            }
            if keys[index].overlaps(&keys[other_index]) {
                return Err(storage(&format!(
                    "{} lists two tasks for the same torrent ({} and {})",
                    path.display(),
                    task.task_id,
                    other.task_id
                )));
            }
        }
    }
    Ok(file.tasks)
}

/// Atomic replace shared with the ban list: write `<file>.tmp`, flush,
/// rename over the previous file.
pub(crate) fn write_atomic(path: &Path, contents: &[u8]) -> Result<(), EngineError> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        let mut file = fs::File::create(&tmp).map_err(|error| {
            storage(&format!(
                "could not open {} for writing: {error}",
                tmp.display()
            ))
        })?;
        file.write_all(contents)
            .map_err(|error| storage(&format!("could not write {}: {error}", tmp.display())))?;
        file.sync_all()
            .map_err(|error| storage(&format!("could not flush {}: {error}", tmp.display())))?;
    }
    fs::rename(&tmp, path).map_err(|error| {
        storage(&format!(
            "could not replace {} with {}: {error}",
            path.display(),
            tmp.display()
        ))
    })
}

fn storage(message: &str) -> EngineError {
    EngineError::Storage {
        message: message.to_owned(),
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_dir;

    fn key(byte: u8) -> TorrentKey {
        TorrentKey::from_v1([byte; 20])
    }

    fn source() -> TorrentSource {
        TorrentSource::Magnet("magnet:?xt=urn:btih:0123456789abcdef".to_owned())
    }

    fn record(id: &TaskId) -> TaskRecord {
        TaskRecord::new(
            id.clone(),
            key(3),
            source(),
            "C:\\downloads".to_owned(),
            false,
        )
    }

    #[test]
    fn a_missing_file_is_an_empty_store_and_opening_does_not_write() {
        let dir = temp_dir("store-empty");
        let store = TaskStore::open(&dir).expect("open");
        assert!(store.records().is_empty());
        assert!(!store.path().exists(), "opening must not create the file");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_inserted_record_survives_reopening() {
        let dir = temp_dir("store-round-trip");
        let id = TaskId::generate().expect("random");
        let mut store = TaskStore::open(&dir).expect("open");
        store.insert(record(&id)).expect("insert");
        assert!(store.path().exists());
        drop(store);

        let reopened = TaskStore::open(&dir).expect("reopen");
        assert_eq!(reopened.records().len(), 1);
        let stored = &reopened.records()[0];
        assert_eq!(stored.task_id, id);
        assert_eq!(stored.source, source());
        assert_eq!(stored.save_path, "C:\\downloads");
        assert!(!stored.paused);
        assert_eq!(stored.torrent_key().expect("valid key"), key(3));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn advanced_flags_survive_and_legacy_records_default_to_off() {
        let dir = temp_dir("store-advanced");
        let id = TaskId::generate().expect("random");
        let mut record = record(&id);
        record.advanced = AdvancedOptions {
            super_seeding: true,
            sequential: false,
            disable_pex: true,
            disable_dht: true,
        };
        let mut store = TaskStore::open(&dir).expect("open");
        store.insert(record.clone()).expect("insert");

        let reopened = TaskStore::open(&dir).expect("reopen");
        assert_eq!(reopened.records()[0].advanced, record.advanced);

        // A record written before the field existed must still load as "all
        // off"; the schema version deliberately stays 1.
        let mut legacy = serde_json::to_value(&record).expect("encode record");
        legacy
            .as_object_mut()
            .expect("record object")
            .remove("advanced");
        let file = serde_json::json!({"schema_version": SCHEMA_VERSION, "tasks": [legacy]});
        fs::write(
            dir.join(FILE_NAME),
            serde_json::to_vec(&file).expect("encode file"),
        )
        .expect("write legacy file");
        let reopened = TaskStore::open(&dir).expect("reopen legacy");
        assert_eq!(reopened.records()[0].advanced, AdvancedOptions::default());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn updates_and_removals_are_persisted() {
        let dir = temp_dir("store-update");
        let id = TaskId::generate().expect("random");
        let mut store = TaskStore::open(&dir).expect("open");
        store.insert(record(&id)).expect("insert");

        let mut paused = store.records()[0].clone();
        paused.paused = true;
        store.update(paused).expect("update");

        let reopened = TaskStore::open(&dir).expect("reopen");
        assert!(reopened.records()[0].paused);

        let mut store = TaskStore::open(&dir).expect("reopen");
        let removed = store.remove(&id).expect("remove");
        assert_eq!(removed.expect("stored record").task_id, id);
        assert!(store.remove(&id).expect("remove twice").is_none());

        let reopened = TaskStore::open(&dir).expect("reopen");
        assert!(reopened.records().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_successful_write_leaves_no_temporary_file() {
        let dir = temp_dir("store-tmp");
        let id = TaskId::generate().expect("random");
        let mut store = TaskStore::open(&dir).expect("open");
        store.insert(record(&id)).expect("insert");

        let mut tmp = store.path().as_os_str().to_owned();
        tmp.push(".tmp");
        assert!(
            !PathBuf::from(tmp).exists(),
            "temporary file was left behind"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_file_is_an_error_not_a_reset() {
        let dir = temp_dir("store-corrupt");
        fs::write(dir.join(FILE_NAME), b"{not json").expect("write");
        match TaskStore::open(&dir) {
            Err(EngineError::Storage { message }) => {
                assert!(message.contains("could not read"), "{message}")
            }
            other => panic!("expected a storage error, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unknown_schema_version_is_rejected() {
        let dir = temp_dir("store-schema");
        fs::write(dir.join(FILE_NAME), br#"{"schema_version":99,"tasks":[]}"#).expect("write");
        match TaskStore::open(&dir) {
            Err(EngineError::Storage { message }) => {
                assert!(message.contains("schema version"), "{message}")
            }
            other => panic!("expected a storage error, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_and_overlapping_records_in_the_file_are_rejected() {
        let dir = temp_dir("store-duplicates");
        let id = TaskId::generate().expect("random");
        let task = record(&id);
        let same_id = serde_json::json!([task.clone(), task.clone()]);
        let file = serde_json::json!({"schema_version": SCHEMA_VERSION, "tasks": same_id});
        fs::write(
            dir.join(FILE_NAME),
            serde_json::to_vec(&file).expect("encode"),
        )
        .expect("write");
        match TaskStore::open(&dir) {
            Err(EngineError::Storage { message }) => {
                assert!(message.contains("twice"), "{message}")
            }
            other => panic!("expected a storage error, got {other:?}"),
        }

        let other_id = TaskId::generate().expect("random");
        let mut twin = record(&other_id);
        twin.info_hash_v1 = task.info_hash_v1.clone();
        let tasks = serde_json::json!([task.clone(), twin]);
        let file = serde_json::json!({"schema_version": SCHEMA_VERSION, "tasks": tasks});
        fs::write(
            dir.join(FILE_NAME),
            serde_json::to_vec(&file).expect("encode"),
        )
        .expect("write");
        match TaskStore::open(&dir) {
            Err(EngineError::Storage { message }) => {
                assert!(message.contains("same torrent"), "{message}")
            }
            other => panic!("expected a storage error, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_invalid_hash_in_the_file_is_reported_with_the_task() {
        let dir = temp_dir("store-bad-hash");
        let task = serde_json::json!({
            "task_id": TaskId::generate().expect("random"),
            "info_hash_v1": "not-a-hash",
            "info_hash_v2": null,
            "source": {"kind": "magnet", "value": "magnet:?xt=urn:btih:x"},
            "save_path": "C:\\downloads",
            "paused": false,
            "created_at_ms": 1
        });
        let file = serde_json::json!({"schema_version": SCHEMA_VERSION, "tasks": [task]});
        fs::write(
            dir.join(FILE_NAME),
            serde_json::to_vec(&file).expect("encode"),
        )
        .expect("write");
        match TaskStore::open(&dir) {
            Err(EngineError::Storage { message }) => {
                assert!(message.contains("invalid record"), "{message}")
            }
            other => panic!("expected a storage error, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
