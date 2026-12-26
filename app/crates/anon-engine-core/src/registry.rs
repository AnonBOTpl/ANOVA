//! The task index: durable records plus the phase of each task.
//!
//! Duplicate detection is one decision taken under one lock, so two concurrent
//! `add` calls for the same torrent cannot both create a task. The record is
//! written to disk before `begin_add` returns, which is what makes a `TaskId`
//! durable.
//!
//! A task that is removed is gone for good: adding the same torrent again mints
//! a new `TaskId`. The identifier names a task instance, not a torrent.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::store::{TaskRecord, TaskStore, TorrentSource, find_overlapping};
use crate::{AdvancedOptions, EngineError, TaskId, TorrentKey, TorrentLimits, Tracker};

/// Outcome of asking the registry to add a torrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddDecision {
    /// A new task, already stored on disk.
    New(TaskId),
    /// The torrent is already known; nothing was added.
    Duplicate(TaskId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskPhase {
    /// The identifier exists and is durable, the engine has not accepted the
    /// torrent yet.
    Adding,
    /// The engine accepted the torrent.
    Running,
}

struct State {
    store: TaskStore,
    phases: HashMap<TaskId, TaskPhase>,
}

pub struct TaskRegistry {
    state: Mutex<State>,
}

impl TaskRegistry {
    /// Opens the registry over `state_dir`; records from an earlier run are
    /// loaded but no engine session is attached to them.
    pub fn open(state_dir: impl AsRef<Path>) -> Result<TaskRegistry, EngineError> {
        let store = TaskStore::open(state_dir.as_ref())?;
        Ok(TaskRegistry {
            state: Mutex::new(State {
                store,
                phases: HashMap::new(),
            }),
        })
    }

    /// Reserves a `TaskId` for `key`, or reports the task that already covers
    /// the same torrent.
    pub fn begin_add(
        &self,
        key: TorrentKey,
        source: TorrentSource,
        save_path: impl Into<String>,
    ) -> Result<AddDecision, EngineError> {
        self.begin_add_with(
            key,
            source,
            save_path,
            false,
            Vec::new(),
            AdvancedOptions::default(),
        )
    }

    /// Reserves a task with the user's start/pause intent and file choice
    /// already in the durable record. The engine is asked only afterwards, so
    /// a crash can never lose a decision the dialog already showed.
    pub fn begin_add_with(
        &self,
        key: TorrentKey,
        source: TorrentSource,
        save_path: impl Into<String>,
        paused: bool,
        selected: Vec<u32>,
        advanced: AdvancedOptions,
    ) -> Result<AddDecision, EngineError> {
        let mut state = self.lock();
        if let Some(existing) = find_overlapping(state.store.records(), &key)? {
            return Ok(AddDecision::Duplicate(existing.task_id.clone()));
        }
        let task_id = TaskId::generate()?;
        let mut record = TaskRecord::new(task_id.clone(), key, source, save_path.into(), paused);
        record.selected_files = selected;
        record.advanced = advanced;
        state.store.insert(record)?;
        state.phases.insert(task_id.clone(), TaskPhase::Adding);
        Ok(AddDecision::New(task_id))
    }

    /// Stores a task whose torrent already exists in the engine (a committed
    /// preview). It starts in `Running`: there is no add to wait for.
    pub fn insert_existing(&self, key: &TorrentKey, record: TaskRecord) -> Result<(), EngineError> {
        let mut state = self.lock();
        if let Some(existing) = find_overlapping(state.store.records(), key)? {
            return Err(EngineError::InvalidState {
                task_id: existing.task_id.clone(),
                operation: "commit_preview",
                state: None,
            });
        }
        if state
            .store
            .records()
            .iter()
            .any(|stored| stored.task_id == record.task_id)
        {
            return Err(EngineError::InvalidState {
                task_id: record.task_id.clone(),
                operation: "commit_preview",
                state: None,
            });
        }
        state.store.insert(record.clone())?;
        state.phases.insert(record.task_id, TaskPhase::Running);
        Ok(())
    }

    /// Marks the task as accepted by the engine. Idempotent.
    pub fn commit_add(&self, task_id: &TaskId) -> Result<(), EngineError> {
        let mut state = self.lock();
        match state.phases.get(task_id) {
            Some(TaskPhase::Adding) | Some(TaskPhase::Running) => {
                state.phases.insert(task_id.clone(), TaskPhase::Running);
                Ok(())
            }
            None => Err(EngineError::NotFound {
                task_id: task_id.clone(),
            }),
        }
    }

    /// Drops a task whose add did not succeed, leaving no trace on disk.
    pub fn abort_add(&self, task_id: &TaskId) -> Result<(), EngineError> {
        let mut state = self.lock();
        match state.phases.get(task_id).copied() {
            Some(TaskPhase::Adding) => {}
            Some(TaskPhase::Running) => {
                return Err(EngineError::InvalidState {
                    task_id: task_id.clone(),
                    operation: "cancel_add",
                    state: None,
                });
            }
            None => {
                return Err(EngineError::NotFound {
                    task_id: task_id.clone(),
                });
            }
        }
        state.store.remove(task_id)?;
        state.phases.remove(task_id);
        Ok(())
    }

    /// Removes a running task and its record. The data on disk is untouched;
    /// that decision belongs to the caller.
    pub fn remove(&self, task_id: &TaskId) -> Result<TaskRecord, EngineError> {
        let mut state = self.lock();
        match state.phases.get(task_id).copied() {
            Some(TaskPhase::Adding) => {
                return Err(EngineError::InvalidState {
                    task_id: task_id.clone(),
                    operation: "remove",
                    state: None,
                });
            }
            Some(TaskPhase::Running) | None => {}
        }
        let record = state
            .store
            .remove(task_id)?
            .ok_or_else(|| EngineError::NotFound {
                task_id: task_id.clone(),
            })?;
        state.phases.remove(task_id);
        Ok(record)
    }

    /// Records the user's pause intent durably. Idempotent.
    pub fn set_paused(&self, task_id: &TaskId, paused: bool) -> Result<(), EngineError> {
        let mut state = self.lock();
        let mut record = state
            .store
            .records()
            .iter()
            .find(|record| &record.task_id == task_id)
            .cloned()
            .ok_or_else(|| EngineError::NotFound {
                task_id: task_id.clone(),
            })?;
        if record.paused == paused {
            return Ok(());
        }
        record.paused = paused;
        state.store.update(record)
    }

    /// Persists the files the user picked. Idempotent, so repeating a
    /// selection costs no write.
    pub fn set_selection(&self, task_id: &TaskId, selected: Vec<u32>) -> Result<(), EngineError> {
        let mut state = self.lock();
        let mut record = state
            .store
            .records()
            .iter()
            .find(|record| &record.task_id == task_id)
            .cloned()
            .ok_or_else(|| EngineError::NotFound {
                task_id: task_id.clone(),
            })?;
        if record.selected_files == selected {
            return Ok(());
        }
        record.selected_files = selected;
        state.store.update(record)
    }

    /// Persists selection and non-default priorities together: priority 0
    /// is selection, so the two must never drift apart on disk.
    pub fn set_selection_and_priorities(
        &self,
        task_id: &TaskId,
        selected: Vec<u32>,
        priorities: Vec<crate::FilePriority>,
    ) -> Result<(), EngineError> {
        let mut state = self.lock();
        let mut record = state
            .store
            .records()
            .iter()
            .find(|record| &record.task_id == task_id)
            .cloned()
            .ok_or_else(|| EngineError::NotFound {
                task_id: task_id.clone(),
            })?;
        if record.selected_files == selected && record.file_priorities == priorities {
            return Ok(());
        }
        record.selected_files = selected;
        record.file_priorities = priorities;
        state.store.update(record)
    }

    /// Persists the full tracker list. `None` means the source list was never
    /// captured; `Some([])` means the user removed every tracker.
    pub fn set_trackers(
        &self,
        task_id: &TaskId,
        trackers: Option<Vec<Tracker>>,
    ) -> Result<(), EngineError> {
        let mut state = self.lock();
        let mut record = state
            .store
            .records()
            .iter()
            .find(|record| &record.task_id == task_id)
            .cloned()
            .ok_or_else(|| EngineError::NotFound {
                task_id: task_id.clone(),
            })?;
        if record.trackers == trackers {
            return Ok(());
        }
        record.trackers = trackers;
        state.store.update(record)
    }

    /// Persists per-torrent caps. Idempotent, so applying the same values does
    /// not rewrite the file.
    pub fn set_advanced(
        &self,
        task_id: &TaskId,
        advanced: crate::AdvancedOptions,
    ) -> Result<(), EngineError> {
        let mut state = self.lock();
        let mut record = state
            .store
            .records()
            .iter()
            .find(|record| &record.task_id == task_id)
            .cloned()
            .ok_or_else(|| EngineError::NotFound {
                task_id: task_id.clone(),
            })?;
        if record.advanced == advanced {
            return Ok(());
        }
        record.advanced = advanced;
        state.store.update(record)
    }

    pub fn set_category(
        &self,
        task_id: &TaskId,
        category: Option<String>,
    ) -> Result<(), EngineError> {
        let mut state = self.lock();
        let mut record = state
            .store
            .records()
            .iter()
            .find(|record| &record.task_id == task_id)
            .cloned()
            .ok_or_else(|| EngineError::NotFound {
                task_id: task_id.clone(),
            })?;
        if record.category == category {
            return Ok(());
        }
        record.category = category;
        state.store.update(record)
    }

    pub fn set_name(&self, task_id: &TaskId, name: String) -> Result<(), EngineError> {
        let mut state = self.lock();
        let mut record = state
            .store
            .records()
            .iter()
            .find(|record| &record.task_id == task_id)
            .cloned()
            .ok_or_else(|| EngineError::NotFound {
                task_id: task_id.clone(),
            })?;
        if record.name.as_deref() == Some(name.as_str()) {
            return Ok(());
        }
        record.name = Some(name);
        state.store.update(record)
    }

    pub fn set_limits(&self, task_id: &TaskId, limits: TorrentLimits) -> Result<(), EngineError> {
        let mut state = self.lock();
        let mut record = state
            .store
            .records()
            .iter()
            .find(|record| &record.task_id == task_id)
            .cloned()
            .ok_or_else(|| EngineError::NotFound {
                task_id: task_id.clone(),
            })?;
        if record.limits == limits {
            return Ok(());
        }
        record.limits = limits;
        state.store.update(record)
    }

    /// Re-points a stored record at another source, used when a `.torrent` is
    /// copied into the state directory. The torrent identity is unchanged, so
    /// the hashes are kept.
    pub fn set_source(&self, task_id: &TaskId, source: TorrentSource) -> Result<(), EngineError> {
        let mut state = self.lock();
        let mut record = state
            .store
            .records()
            .iter()
            .find(|record| &record.task_id == task_id)
            .cloned()
            .ok_or_else(|| EngineError::NotFound {
                task_id: task_id.clone(),
            })?;
        if record.source == source {
            return Ok(());
        }
        record.source = source;
        state.store.update(record)
    }

    /// Re-points a stored record at another destination directory. Called
    /// only after the engine confirmed the data actually moved there, so a
    /// failed move leaves the old path durable. Idempotent.
    pub fn set_save_path(&self, task_id: &TaskId, save_path: String) -> Result<(), EngineError> {
        let mut state = self.lock();
        let mut record = state
            .store
            .records()
            .iter()
            .find(|record| &record.task_id == task_id)
            .cloned()
            .ok_or_else(|| EngineError::NotFound {
                task_id: task_id.clone(),
            })?;
        if record.save_path == save_path {
            return Ok(());
        }
        record.save_path = save_path;
        state.store.update(record)
    }

    pub fn record(&self, task_id: &TaskId) -> Option<TaskRecord> {
        self.lock()
            .store
            .records()
            .iter()
            .find(|record| &record.task_id == task_id)
            .cloned()
    }

    pub fn records(&self) -> Vec<TaskRecord> {
        self.lock().store.records().to_vec()
    }

    /// The task that already covers this torrent, if any.
    pub fn find_by_key(&self, key: &TorrentKey) -> Result<Option<TaskId>, EngineError> {
        let state = self.lock();
        Ok(find_overlapping(state.store.records(), key)?.map(|record| record.task_id.clone()))
    }

    pub fn is_adding(&self, task_id: &TaskId) -> bool {
        matches!(self.lock().phases.get(task_id), Some(TaskPhase::Adding))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic in another caller must not turn every later call into a
        // second panic; the state is still structurally sound.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_dir;
    use std::fs;
    use std::sync::Arc;

    fn key(byte: u8) -> TorrentKey {
        TorrentKey::from_v1([byte; 20])
    }

    fn hybrid(chunk: u8, version: u8) -> TorrentKey {
        TorrentKey::new(Some([chunk; 20]), Some([version; 32])).expect("hybrid key")
    }

    fn magnet() -> TorrentSource {
        TorrentSource::Magnet("magnet:?xt=urn:btih:0123456789abcdef".to_owned())
    }

    #[test]
    fn a_new_task_is_durable_before_it_is_returned() {
        let dir = temp_dir("registry-new");
        let registry = TaskRegistry::open(&dir).expect("open");
        let task_id = match registry
            .begin_add(key(1), magnet(), "C:\\downloads")
            .expect("begin add")
        {
            AddDecision::New(task_id) => task_id,
            other => panic!("expected a new task, got {other:?}"),
        };
        assert!(registry.is_adding(&task_id));

        let reopened = TaskRegistry::open(&dir).expect("reopen");
        let record = reopened.record(&task_id).expect("record survived restart");
        assert_eq!(record.source, magnet());
        assert_eq!(record.save_path, "C:\\downloads");
        assert!(!record.paused);
        assert_eq!(
            reopened.find_by_key(&key(1)).expect("lookup"),
            Some(task_id)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn committing_an_add_stops_it_being_cancellable() {
        let dir = temp_dir("registry-commit");
        let registry = TaskRegistry::open(&dir).expect("open");
        let AddDecision::New(task_id) = registry
            .begin_add(key(2), magnet(), dir.to_string_lossy().into_owned())
            .expect("begin add")
        else {
            panic!("expected a new task");
        };
        registry.commit_add(&task_id).expect("commit");
        registry.commit_add(&task_id).expect("commit is idempotent");
        assert!(!registry.is_adding(&task_id));
        match registry.abort_add(&task_id) {
            Err(EngineError::InvalidState {
                operation, state, ..
            }) => {
                assert_eq!(operation, "cancel_add");
                assert_eq!(state, None);
            }
            other => panic!("expected an invalid-state error, got {other:?}"),
        }
        assert!(registry.record(&task_id).is_some(), "record must remain");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn aborting_an_add_leaves_no_record() {
        let dir = temp_dir("registry-abort");
        let registry = TaskRegistry::open(&dir).expect("open");
        let AddDecision::New(task_id) = registry
            .begin_add(key(4), magnet(), "C:\\downloads")
            .expect("begin add")
        else {
            panic!("expected a new task");
        };
        registry.abort_add(&task_id).expect("abort");
        assert!(registry.record(&task_id).is_none());
        assert!(registry.records().is_empty());

        let reopened = TaskRegistry::open(&dir).expect("reopen");
        assert!(reopened.records().is_empty(), "abort must reach the disk");
        match registry.abort_add(&task_id) {
            Err(EngineError::NotFound { .. }) => {}
            other => panic!("expected not-found, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_second_add_of_the_same_torrent_is_a_duplicate() {
        let dir = temp_dir("registry-duplicate");
        let registry = TaskRegistry::open(&dir).expect("open");
        let AddDecision::New(first) = registry
            .begin_add(key(5), magnet(), "C:\\downloads")
            .expect("begin add")
        else {
            panic!("expected a new task");
        };
        let second = registry
            .begin_add(key(5), magnet(), "C:\\elsewhere")
            .expect("second add");
        assert_eq!(second, AddDecision::Duplicate(first.clone()));
        assert_eq!(registry.records().len(), 1);
        assert_eq!(
            registry.record(&first).expect("record").save_path,
            "C:\\downloads"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicates_are_detected_through_a_shared_hash_of_a_hybrid() {
        let dir = temp_dir("registry-hybrid");
        let registry = TaskRegistry::open(&dir).expect("open");
        let by_v1 = TorrentKey::from_v1([9; 20]);
        let by_v2 = TorrentKey::from_v2([7; 32]);
        let full = hybrid(9, 7);

        let AddDecision::New(task_id) = registry
            .begin_add(full, magnet(), "C:\\downloads")
            .expect("begin add")
        else {
            panic!("expected a new task");
        };
        assert_eq!(
            registry
                .begin_add(by_v1, magnet(), "C:\\other")
                .expect("by v1"),
            AddDecision::Duplicate(task_id.clone())
        );
        assert_eq!(
            registry
                .begin_add(by_v2, magnet(), "C:\\other")
                .expect("by v2"),
            AddDecision::Duplicate(task_id.clone())
        );
        assert_eq!(registry.records().len(), 1);

        // The reverse order must also work: the stored key is v1-only and the
        // incoming key is the full hybrid.
        let dir_v1 = temp_dir("registry-hybrid-v1");
        let registry = TaskRegistry::open(&dir_v1).expect("open");
        let AddDecision::New(stored) = registry
            .begin_add(by_v1, magnet(), "C:\\downloads")
            .expect("begin add")
        else {
            panic!("expected a new task");
        };
        assert_eq!(
            registry
                .begin_add(full, magnet(), "C:\\other")
                .expect("hybrid"),
            AddDecision::Duplicate(stored)
        );
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&dir_v1);
    }

    #[test]
    fn different_torrents_are_not_duplicates() {
        let dir = temp_dir("registry-distinct");
        let registry = TaskRegistry::open(&dir).expect("open");
        let AddDecision::New(first) = registry
            .begin_add(key(1), magnet(), "C:\\downloads")
            .expect("first")
        else {
            panic!("expected a new task");
        };
        let AddDecision::New(second) = registry
            .begin_add(key(2), magnet(), "C:\\downloads")
            .expect("second")
        else {
            panic!("expected a new task");
        };
        assert_ne!(first, second);
        assert_eq!(registry.records().len(), 2);
        assert!(registry.find_by_key(&key(3)).expect("lookup").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicates_are_recognised_after_a_restart() {
        let dir = temp_dir("registry-restart");
        let AddDecision::New(first) = TaskRegistry::open(&dir)
            .expect("open")
            .begin_add(key(6), magnet(), "C:\\downloads")
            .expect("begin add")
        else {
            panic!("expected a new task");
        };
        let reopened = TaskRegistry::open(&dir).expect("reopen");
        assert_eq!(
            reopened
                .begin_add(key(6), magnet(), "C:\\other")
                .expect("add"),
            AddDecision::Duplicate(first)
        );
        assert_eq!(reopened.records().len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn removing_a_task_and_adding_the_torrent_again_mints_a_new_id() {
        let dir = temp_dir("registry-remove");
        let registry = TaskRegistry::open(&dir).expect("open");
        let AddDecision::New(first) = registry
            .begin_add(key(8), magnet(), "C:\\downloads")
            .expect("begin add")
        else {
            panic!("expected a new task");
        };
        registry.commit_add(&first).expect("commit");
        let removed = registry.remove(&first).expect("remove");
        assert_eq!(removed.task_id, first);
        assert!(registry.record(&first).is_none());
        assert!(registry.find_by_key(&key(8)).expect("lookup").is_none());

        let AddDecision::New(second) = registry
            .begin_add(key(8), magnet(), "C:\\downloads")
            .expect("re-add")
        else {
            panic!("expected a new task");
        };
        assert_ne!(first, second, "a task id names an instance, not a torrent");
        match registry.remove(&first) {
            Err(EngineError::NotFound { .. }) => {}
            other => panic!("expected not-found, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_task_that_is_still_adding_cannot_be_removed() {
        let dir = temp_dir("registry-remove-adding");
        let registry = TaskRegistry::open(&dir).expect("open");
        let AddDecision::New(task_id) = registry
            .begin_add(key(3), magnet(), "C:\\downloads")
            .expect("begin add")
        else {
            panic!("expected a new task");
        };
        match registry.remove(&task_id) {
            Err(EngineError::InvalidState { operation, .. }) => {
                assert_eq!(operation, "remove")
            }
            other => panic!("expected an invalid-state error, got {other:?}"),
        }
        assert!(registry.record(&task_id).is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pause_intent_is_persisted_and_idempotent() {
        let dir = temp_dir("registry-pause");
        let registry = TaskRegistry::open(&dir).expect("open");
        let AddDecision::New(task_id) = registry
            .begin_add(key(9), magnet(), "C:\\downloads")
            .expect("begin add")
        else {
            panic!("expected a new task");
        };
        registry.commit_add(&task_id).expect("commit");
        registry.set_paused(&task_id, true).expect("pause");
        registry.set_paused(&task_id, true).expect("pause again");
        assert!(registry.record(&task_id).expect("record").paused);

        let reopened = TaskRegistry::open(&dir).expect("reopen");
        assert!(
            reopened.record(&task_id).expect("record").paused,
            "pause intent must survive a restart"
        );
        reopened.set_paused(&task_id, false).expect("resume");
        assert!(!reopened.record(&task_id).expect("record").paused);

        let unknown = TaskId::generate().expect("random");
        assert!(matches!(
            reopened.set_paused(&unknown, true),
            Err(EngineError::NotFound { .. })
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_adds_of_one_torrent_create_exactly_one_task() {
        let dir = temp_dir("registry-concurrent");
        let registry = Arc::new(TaskRegistry::open(&dir).expect("open"));
        let mut handles = Vec::new();
        for _ in 0..8 {
            let registry = Arc::clone(&registry);
            handles.push(std::thread::spawn(move || {
                registry.begin_add(key(11), magnet(), "C:\\downloads")
            }));
        }
        let decisions: Vec<AddDecision> = handles
            .into_iter()
            .map(|handle| handle.join().expect("thread").expect("begin add"))
            .collect();
        assert_eq!(
            decisions
                .iter()
                .filter(|decision| matches!(decision, AddDecision::New(_)))
                .count(),
            1
        );
        assert_eq!(decisions.len(), 8);
        assert_eq!(registry.records().len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_invalid_store_prevents_opening_the_registry() {
        let dir = temp_dir("registry-corrupt");
        fs::write(dir.join("tasks.json"), b"{not json").expect("write");
        assert!(matches!(
            TaskRegistry::open(&dir),
            Err(EngineError::Storage { .. })
        ));
        let _ = fs::remove_dir_all(&dir);
    }
}
