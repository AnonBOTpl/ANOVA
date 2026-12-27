//! The public engine contract and its implementation over a [`Backend`].
//!
//! [`EngineService`] owns the durable task index and the event sequence; the
//! backend owns the session. Operations are ordered so that the durable record
//! exists before the engine is asked to do anything, and a failed backend call
//! never leaves a task behind.
//!
//! Methods outside v0.1 exist in the contract and always return
//! [`EngineError::NotImplemented`]. They never pretend to work.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::{mpsc, oneshot};

use crate::activity::{ActivityCategory, ActivityLevel, ActivityLog};
use crate::backend::{Backend, BackendAddRequest, BackendEvent};
use crate::bans::{BanStore, parse_ban_ip};
use crate::ipfilter::IpFilterFile;
use crate::dto::{
    AddInput, AddOptions, AddOutcome, AdvancedOptions, CommitOptions, EngineEventKind, FileEntry,
    FileSelection, Peer, PreviewSnapshot, PreviewStart, Snapshot, TorrentSnapshot, Tracker,
    TrackerStatus, validate_trackers,
};
use crate::events::{EventBus, EventStream};
use crate::store::{TaskRecord, TorrentSource};
use crate::{
    AddDecision, EngineError, EngineFuture, EngineState, SessionLimits, TaskId, TaskRegistry,
    TorrentKey, TorrentLimits, TorrentState,
};

pub trait TorrentEngine {
    fn add(&self, input: AddInput, options: AddOptions) -> EngineFuture<'_, AddOutcome>;

    /// Starts a transient handle that is never written to `tasks.json`.
    fn start_preview(&self, input: AddInput, save_path: PathBuf) -> EngineFuture<'_, PreviewStart>;

    fn preview_status<'a>(&'a self, preview_id: &'a TaskId) -> EngineFuture<'a, PreviewSnapshot>;

    fn cancel_preview<'a>(&'a self, preview_id: &'a TaskId) -> EngineFuture<'a, ()>;

    /// Applies trackers to a preview handle so they help fetch metadata.
    fn set_preview_trackers<'a>(
        &'a self,
        preview_id: &'a TaskId,
        trackers: Vec<Tracker>,
    ) -> EngineFuture<'a, ()>;

    /// Turns a preview into a durable task without adding the torrent again.
    fn commit_preview<'a>(
        &'a self,
        preview_id: &'a TaskId,
        options: CommitOptions,
    ) -> EngineFuture<'a, AddOutcome>;

    fn cancel_add<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    /// Toggles sequential (in-order) piece download for a task.
    fn set_sequential<'a>(
        &'a self,
        task_id: &'a TaskId,
        sequential: bool,
    ) -> EngineFuture<'a, ()>;

    fn set_category<'a>(
        &'a self,
        task_id: &'a TaskId,
        category: Option<String>,
    ) -> EngineFuture<'a, ()>;

    fn pause<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    fn resume<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    /// Forces a full recheck of the local data.
    fn recheck<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    /// Forces an immediate announce to every tracker.
    fn reannounce<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    /// Moves the task's data to `new_dir` and makes it the durable
    /// `save_path`. Always moves the data (there is no path-only mode), an
    /// active task is paused for the move and resumed afterwards, and the
    /// record is updated only after the engine confirms the move. Resolves
    /// when the move finishes; while it runs the snapshot carries
    /// `moving_to` and conflicting actions are refused.
    fn move_task<'a>(&'a self, task_id: &'a TaskId, new_dir: PathBuf) -> EngineFuture<'a, ()>;

    /// Points the task at data already present in `new_dir` without
    /// moving any files, then rechecks what is there. The directory must
    /// exist; the record follows only after the engine confirms.
    fn relocate_task<'a>(&'a self, task_id: &'a TaskId, new_dir: PathBuf) -> EngineFuture<'a, ()>;

    /// Removes the task. Downloaded data is deleted only when `delete_data` is
    /// explicitly set.
    fn remove<'a>(&'a self, task_id: &'a TaskId, delete_data: bool) -> EngineFuture<'a, ()>;

    /// Magnet URI for the task: info-hashes, name and current trackers.
    fn magnet_link<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, String>;

    /// Writes a `.torrent` file for the task to `destination`, replacing
    /// an existing file only where the save dialog already confirmed it.
    fn export_torrent<'a>(
        &'a self,
        task_id: &'a TaskId,
        destination: PathBuf,
    ) -> EngineFuture<'a, ()>;

    fn files<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, Vec<FileEntry>>;

    /// Peers connected to the task right now; empty while paused.
    fn peers<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, Vec<Peer>>;

    /// Bans one IP address for the whole session and every later start.
    /// Returns the full ban list after the change; banning an already
    /// banned address is a no-op that returns the same list.
    fn ban_peer<'a>(&'a self, ip: &'a str) -> EngineFuture<'a, Vec<String>>;

    /// Lifts one ban. Returns the full list; unbanning an address that
    /// was not banned is a no-op.
    fn unban_peer<'a>(&'a self, ip: &'a str) -> EngineFuture<'a, Vec<String>>;

    /// The durable ban list, canonical IP text in ban order. The file
    /// is re-read first when it changed on disk.
    fn list_bans(&self) -> EngineFuture<'_, Vec<String>>;

    /// Path of `bans.txt`, created with a header comment when missing,
    /// so the shell can open it in the default editor.
    fn bans_file(&self) -> EngineFuture<'_, PathBuf>;

    /// Points the session IP filter at an eMule-style `ipfilter.dat`
    /// (or clears it with `None`), on top of `bans.txt`. Returns the
    /// number of blocking ranges loaded.
    fn set_ipfilter_file(&self, path: Option<PathBuf>) -> EngineFuture<'_, usize>;

    /// Blocking ranges currently loaded from the ipfilter file.
    fn ipfilter_count(&self) -> EngineFuture<'_, usize>;

    fn set_selection<'a>(
        &'a self,
        task_id: &'a TaskId,
        selection: FileSelection,
    ) -> EngineFuture<'a, ()>;

    fn set_session_limits(&self, limits: SessionLimits) -> EngineFuture<'_, ()>;

    fn snapshot(&self) -> EngineFuture<'_, Snapshot>;

    fn subscribe(&self) -> EventStream;

    fn shutdown(&self) -> EngineFuture<'_, ()>;

    // Outside v0.1. Present in the contract, never implemented here.
    fn queue_move<'a>(&'a self, task_id: &'a TaskId, position: u32) -> EngineFuture<'a, ()>;

    fn set_torrent_limits<'a>(
        &'a self,
        task_id: &'a TaskId,
        limits: TorrentLimits,
    ) -> EngineFuture<'a, ()>;

    fn set_trackers<'a>(
        &'a self,
        task_id: &'a TaskId,
        trackers: Vec<Tracker>,
    ) -> EngineFuture<'a, ()>;

    fn set_file_priorities<'a>(
        &'a self,
        task_id: &'a TaskId,
        priorities: Vec<(u32, u8)>,
    ) -> EngineFuture<'a, ()>;
}

/// Last tracker status per task per announce URL, merged from alerts.
/// Session-only: a restart starts from "not answered yet" again.
type TrackerStatuses = Arc<Mutex<HashMap<TaskId, HashMap<String, TrackerStatus>>>>;

/// Merged activity entries, shared with the event pump.
type Activity = Arc<Mutex<ActivityLog>>;

/// One in-flight move of a task's data. The entry exists from validation
/// until the record and the pause intent are settled, which is exactly the
/// window in which conflicting actions must be refused. The pump takes the
/// waiter when the storage alert arrives; the entry itself is removed by
/// the move, after the outcome is applied.
struct MoveState {
    target: String,
    waiter: Option<oneshot::Sender<Result<String, String>>>,
}

/// In-flight moves, shared with the event pump.
type Moves = Arc<Mutex<HashMap<TaskId, MoveState>>>;

/// Activity text for skipped `bans.txt` lines: the first few verbatim,
/// so the user can find them in the file, then a count of the rest.
fn invalid_bans_message(invalid: &[String]) -> String {
    const SHOWN: usize = 5;
    let mut message = format!(
        "Pominięto błędne linie w bans.txt: {}",
        invalid[..invalid.len().min(SHOWN)].join(", ")
    );
    if invalid.len() > SHOWN {
        message.push_str(&format!(" (+{})", invalid.len() - SHOWN));
    }
    message
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct EngineService<B: Backend> {
    backend: B,
    registry: TaskRegistry,
    /// Where the durable records live; `.torrent` copies go below it.
    state_dir: PathBuf,
    /// Shared with the task that forwards backend notifications, so those
    /// reach subscribers even when nobody is calling the service.
    bus: Arc<EventBus>,
    pump: Mutex<Option<tokio::task::JoinHandle<()>>>,
    limits: Mutex<SessionLimits>,
    /// Durable IP bans. A tokio mutex because a ban holds it across the
    /// backend call that applies the new filter, so two changes cannot
    /// apply out of order.
    bans: tokio::sync::Mutex<BanStore>,
    /// The chosen `ipfilter.dat` and its ranges. Always locked after
    /// `bans`, never before, so the combined filter cannot deadlock.
    ipfilter: tokio::sync::Mutex<IpFilterFile>,
    /// Preview handles: known to the session, never to the task store. Shared
    /// with the event pump so preview alerts never look like task alerts.
    previews: Arc<Mutex<HashMap<TaskId, PreviewEntry>>>,
    /// Shared with the event pump, which merges tracker alerts into it.
    tracker_statuses: TrackerStatuses,
    /// Task display names cached from metadata events.
    names: Arc<Mutex<HashMap<TaskId, String>>>,
    activity: Activity,
    moves: Moves,
    closed: AtomicBool,
}

/// One transient handle created by the add dialog before anything is durable.
#[derive(Debug, Clone)]
struct PreviewEntry {
    key: TorrentKey,
    source: TorrentSource,
    save_path: String,
    trackers: Vec<Tracker>,
}

impl<B: Backend> EngineService<B> {
    /// Opens the durable state, applies the session limits and starts serving.
    pub async fn open(
        backend: B,
        state_dir: impl AsRef<Path>,
        limits: SessionLimits,
    ) -> Result<EngineService<B>, EngineError> {
        let state_dir = state_dir.as_ref().to_path_buf();
        let registry = TaskRegistry::open(&state_dir)?;
        let (bans, invalid_bans) = BanStore::open(&state_dir)?;
        backend.set_session_limits(limits).await?;
        // The filter goes in before `restore` attaches any task, so a
        // banned peer cannot slip in during startup.
        backend.set_ip_filter(bans.ranges()).await?;
        let bus = Arc::new(EventBus::new());
        let previews = Arc::new(Mutex::new(HashMap::new()));
        let tracker_statuses: TrackerStatuses = Arc::new(Mutex::new(HashMap::new()));
        let names: Arc<Mutex<HashMap<TaskId, String>>> = Arc::new(Mutex::new(HashMap::new()));
        let activity: Activity = Arc::new(Mutex::new(ActivityLog::new()));
        let moves: Moves = Arc::new(Mutex::new(HashMap::new()));
        let (sink, receiver) = mpsc::unbounded_channel();
        backend.set_event_sink(sink);
        let pump = tokio::spawn(forward_backend_events(
            Arc::clone(&bus),
            Arc::clone(&previews),
            Arc::clone(&tracker_statuses),
            Arc::clone(&names),
            Arc::clone(&activity),
            Arc::clone(&moves),
            receiver,
        ));
        let service = EngineService {
            backend,
            registry,
            state_dir,
            bus,
            pump: Mutex::new(Some(pump)),
            limits: Mutex::new(limits),
            bans: tokio::sync::Mutex::new(bans),
            ipfilter: tokio::sync::Mutex::new(IpFilterFile::new()),
            previews,
            tracker_statuses,
            names,
            activity,
            moves,
            closed: AtomicBool::new(false),
        };
        if !invalid_bans.is_empty() {
            service.record_activity(
                None,
                ActivityCategory::Peer,
                ActivityLevel::Warning,
                invalid_bans_message(&invalid_bans),
            );
        }
        Ok(service)
    }

    #[cfg(test)]
    pub(crate) fn backend(&self) -> &B {
        &self.backend
    }

    fn ensure_running(&self) -> Result<(), EngineError> {
        if self.closed.load(Ordering::SeqCst) {
            Err(EngineError::Shutdown)
        } else {
            Ok(())
        }
    }

    fn publish(&self, kind: EngineEventKind) {
        self.bus.publish(kind.clone());
        // Important task lifecycle events also land in the activity log,
        // after the event itself so subscribers see the change first.
        match &kind {
            EngineEventKind::TaskAdded { task_id, duplicate } => self.record_activity(
                Some(task_id),
                ActivityCategory::Task,
                ActivityLevel::Info,
                if *duplicate {
                    "Zadanie już było na liście"
                } else {
                    "Dodano zadanie"
                },
            ),
            EngineEventKind::PauseChanged { task_id, paused } => self.record_activity(
                Some(task_id),
                ActivityCategory::Task,
                ActivityLevel::Info,
                if *paused {
                    "Wstrzymano zadanie"
                } else {
                    "Wznowiono zadanie"
                },
            ),
            EngineEventKind::TaskRemoved { task_id } => {
                self.record_activity(
                    Some(task_id),
                    ActivityCategory::Task,
                    ActivityLevel::Info,
                    "Usunięto zadanie",
                );
                // The task is gone; its detailed entries go with it, the
                // removal note above stays as the last word. Re-record it
                // after the purge so the user sees what happened.
                self.activity
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove_task(task_id);
                self.record_activity(
                    None,
                    ActivityCategory::Task,
                    ActivityLevel::Info,
                    "Usunięto zadanie",
                );
            }
            EngineEventKind::TaskMoveStarted { task_id, to, .. } => self.record_activity(
                Some(task_id),
                ActivityCategory::Task,
                ActivityLevel::Info,
                format!("Przenoszenie danych do {to}"),
            ),
            EngineEventKind::TaskMoved { task_id, save_path } => self.record_activity(
                Some(task_id),
                ActivityCategory::Task,
                ActivityLevel::Info,
                format!("Przeniesiono dane do {save_path}"),
            ),
            EngineEventKind::TaskMoveFailed { task_id, message } => self.record_activity(
                Some(task_id),
                ActivityCategory::Error,
                ActivityLevel::Error,
                format!("Nie udało się przenieść danych: {message}"),
            ),
            _ => {}
        }
    }

    fn record_activity(
        &self,
        task_id: Option<&TaskId>,
        category: ActivityCategory,
        level: ActivityLevel,
        message: impl Into<String>,
    ) {
        let event = self
            .activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(task_id, category, level, message, now_secs());
        self.publish(EngineEventKind::ActivityChanged { event });
    }

    /// Refuses an action that would fight an in-flight move of the task's
    /// data (remove, pause/resume, recheck, selection, another move).
    fn ensure_not_moving(
        &self,
        task_id: &TaskId,
        operation: &'static str,
    ) -> Result<(), EngineError> {
        if self
            .moves
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(task_id)
        {
            return Err(EngineError::InvalidState {
                task_id: task_id.clone(),
                operation,
                state: None,
            });
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn registry_is_adding(&self, task_id: &TaskId) -> bool {
        self.registry.is_adding(task_id)
    }

    fn tracker_statuses_for(&self, task_id: &TaskId) -> Vec<TrackerStatus> {
        let statuses = self
            .tracker_statuses
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut list: Vec<TrackerStatus> = statuses
            .get(task_id)
            .map(|per_url| per_url.values().cloned().collect())
            .unwrap_or_default();
        list.sort_by(|a, b| a.url.cmp(&b.url));
        list
    }

    fn current_limits(&self) -> SessionLimits {
        *self.limits.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn add_impl(
        &self,
        input: AddInput,
        options: AddOptions,
    ) -> Result<AddOutcome, EngineError> {
        self.ensure_running()?;
        if let AddInput::Magnet(uri) = &input
            && uri.trim().is_empty()
        {
            return Err(EngineError::invalid_input("magnet", "must not be empty"));
        }
        let key = self.backend.identify(&input)?;
        let source = into_source(input)?;
        let save_path = options
            .save_path
            .to_str()
            .ok_or_else(|| EngineError::invalid_input("save_path", "the path is not valid UTF-8"))?
            .to_owned();

        let decision = self.registry.begin_add_with(
            key,
            source.clone(),
            save_path.clone(),
            options.paused,
            options.selected.clone(),
            options.advanced,
        )?;
        let task_id = match decision {
            AddDecision::Duplicate(task_id) => {
                self.publish(EngineEventKind::TaskAdded {
                    task_id: task_id.clone(),
                    duplicate: true,
                });
                return Ok(AddOutcome {
                    task_id,
                    is_duplicate: true,
                });
            }
            AddDecision::New(task_id) => task_id,
        };

        // Keep our own copy of a `.torrent` before the engine sees it: the user
        // may delete or move the original, but the task must still restore.
        let source = match self.keep_torrent_copy(&task_id, &source) {
            Ok(source) => source,
            Err(error) => {
                return match self.registry.abort_add(&task_id) {
                    Ok(()) | Err(EngineError::NotFound { .. }) => Err(error),
                    Err(cleanup) => Err(cleanup),
                };
            }
        };

        let request = BackendAddRequest {
            source,
            save_path,
            selected: options.selected,
            select_all: false,
            priorities: Vec::new(),
            paused: options.paused,
            advanced: options.advanced,
            limits: TorrentLimits::default(),
            trackers: None,
            preview: false,
        };
        match self.backend.add(task_id.clone(), request).await {
            Ok(()) => match self.registry.commit_add(&task_id) {
                Ok(()) => {
                    self.publish(EngineEventKind::TaskAdded {
                        task_id: task_id.clone(),
                        duplicate: false,
                    });
                    Ok(AddOutcome {
                        task_id,
                        is_duplicate: false,
                    })
                }
                // The task was cancelled while the engine was accepting it.
                Err(EngineError::NotFound { .. }) => Err(EngineError::InvalidState {
                    task_id,
                    operation: "add",
                    state: None,
                }),
                Err(error) => Err(error),
            },
            Err(error) => {
                // Leave no record of an add that the engine rejected. A record
                // that is already gone means the add was cancelled while it
                // was in flight, which is not a cleanup failure.
                match self.registry.abort_add(&task_id) {
                    Ok(()) | Err(EngineError::NotFound { .. }) => Err(error),
                    // Any other cleanup failure means inconsistent state, and
                    // the caller must learn about it rather than the add error.
                    Err(cleanup) => Err(cleanup),
                }
            }
        }
    }

    /// Copies a `.torrent` into the state directory and points the record at
    /// the copy, so a restart never depends on the file the user picked.
    fn keep_torrent_copy(
        &self,
        task_id: &TaskId,
        source: &TorrentSource,
    ) -> Result<TorrentSource, EngineError> {
        let stored = self.copy_torrent_into_state(task_id, source)?;
        if stored != *source {
            self.registry.set_source(task_id, stored.clone())?;
        }
        Ok(stored)
    }

    /// The copy itself, without touching the registry: committing a preview
    /// copies first and only then creates the record, so the record never
    /// points at the staged temp file the shell deletes after the add.
    fn copy_torrent_into_state(
        &self,
        task_id: &TaskId,
        source: &TorrentSource,
    ) -> Result<TorrentSource, EngineError> {
        let TorrentSource::TorrentFile(original) = source else {
            return Ok(source.clone());
        };
        let dir = self.state_dir.join("torrents");
        std::fs::create_dir_all(&dir).map_err(|error| EngineError::Storage {
            message: format!("could not create {}: {error}", dir.display()),
        })?;
        let target = dir.join(format!("{task_id}.torrent"));
        if Path::new(original) == target {
            // Already our state copy (a preview copied at start, committed
            // under the same id); copying a file onto itself would fail.
            return Ok(source.clone());
        }
        std::fs::copy(original, &target).map_err(|error| EngineError::Storage {
            message: format!("could not copy {original} to {}: {error}", target.display()),
        })?;
        let stored = target
            .to_str()
            .ok_or_else(|| {
                EngineError::invalid_input("torrent", "the state path is not valid UTF-8")
            })?
            .to_owned();
        Ok(TorrentSource::TorrentFile(stored))
    }

    /// Removes a state copy made for a commit that is being rolled back.
    fn discard_source_copy(&self, source: &TorrentSource) {
        let TorrentSource::TorrentFile(path) = source else {
            return;
        };
        if Path::new(path).starts_with(self.state_dir.join("torrents")) {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Best-effort removal of the empty state folder a preview handle
    /// lived in; called after commit, cancel and rollback so previews
    /// do not accumulate under the state directory.
    fn discard_preview_dir(&self, preview_id: &TaskId) {
        let dir = self.state_dir.join("previews").join(preview_id.as_str());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Re-attaches every task stored on disk to this session.
    ///
    /// The `TaskId`, the saved selection and the pause intent are applied, so a
    /// restart looks like the session was never closed. One unusable record
    /// must not hide the rest: its error is published as a task event and the
    /// task stays `NotRunning`.
    pub async fn restore(&self) -> Vec<(TaskId, EngineError)> {
        let mut failures = Vec::new();
        if self.ensure_running().is_err() {
            return failures;
        }
        for record in self.registry.records() {
            // Already attached (a second call, or a task added after open).
            if let Ok(Some(_)) = self.backend.status(&record.task_id).await {
                continue;
            }
            // Self-heal records written before the preview commit kept its
            // own `.torrent` copy: they point at a staged temp file that no
            // longer exists. The info-hash still identifies the torrent, and
            // the resume data carries the metadata, so re-attach by magnet
            // and persist that source instead of leaving the task dead.
            let source = match &record.source {
                TorrentSource::TorrentFile(path) if !Path::new(path).exists() => {
                    let key = record.torrent_key().ok();
                    let magnet = key.as_ref().and_then(|key| {
                        key.v1_hex()
                            .map(|hash| format!("magnet:?xt=urn:btih:{hash}"))
                            .or_else(|| {
                                key.v2_hex()
                                    .map(|hash| format!("magnet:?xt=urn:btmh:1220{hash}"))
                            })
                    });
                    match magnet {
                        Some(uri) => {
                            let healed = TorrentSource::Magnet(uri);
                            let _ = self.registry.set_source(&record.task_id, healed.clone());
                            healed
                        }
                        None => record.source.clone(),
                    }
                }
                _ => record.source.clone(),
            };
            let request = BackendAddRequest {
                source,
                save_path: record.save_path.clone(),
                // The adapter applies this once metadata exists; for a magnet
                // that is later than the add itself.
                selected: record.selected_files.clone(),
                select_all: record.select_all_when_metadata,
                priorities: record.file_priorities.clone(),
                paused: record.paused,
                advanced: record.advanced,
                limits: record.limits,
                trackers: record.trackers.clone(),
                preview: false,
            };
            if let Err(error) = self.backend.add(record.task_id.clone(), request).await {
                failures.push((record.task_id.clone(), error.clone()));
                self.publish(EngineEventKind::TaskError {
                    task_id: record.task_id.clone(),
                    message: error.to_string(),
                });
                continue;
            }
            if record.paused
                && let Err(error) = self.backend.pause(&record.task_id).await
            {
                failures.push((record.task_id.clone(), error.clone()));
                self.publish(EngineEventKind::TaskError {
                    task_id: record.task_id.clone(),
                    message: error.to_string(),
                });
            }
        }
        failures
    }

    async fn start_preview_impl(
        &self,
        input: AddInput,
        save_path: PathBuf,
    ) -> Result<PreviewStart, EngineError> {
        self.ensure_running()?;
        if let AddInput::Magnet(uri) = &input
            && uri.trim().is_empty()
        {
            return Err(EngineError::invalid_input("magnet", "must not be empty"));
        }
        let key = self.backend.identify(&input)?;
        let trackers = self.backend.trackers(&input)?;
        if let Some(existing) = self.registry.find_by_key(&key)? {
            return Ok(PreviewStart::AlreadyAdded(existing));
        }
        {
            let previews = self.previews.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((preview_id, _)) =
                previews.iter().find(|(_, entry)| entry.key.overlaps(&key))
            {
                return Ok(PreviewStart::Reuse(preview_id.clone()));
            }
        }
        let source = into_source(input)?;
        let save_path = save_path
            .to_str()
            .ok_or_else(|| EngineError::invalid_input("save_path", "the path is not valid UTF-8"))?
            .to_owned();
        let preview_id = TaskId::generate()?;
        // Copy a picked `.torrent` now, not at commit: the shell stages it in
        // a temp file and deletes that file as soon as the preview starts, so
        // by commit time the original is gone.
        let source = self.copy_torrent_into_state(&preview_id, &source)?;
        // The preview handle lives in an empty state folder, never in the
        // download directory: libtorrent hash-checks whatever it finds at
        // the save path, so a film already sitting there reappeared as
        // 74% progress before the user added anything. The commit repoints
        // the handle at the chosen folder, which checks that folder then.
        let preview_dir = self.state_dir.join("previews").join(preview_id.as_str());
        let _ = std::fs::create_dir_all(&preview_dir);
        let request = BackendAddRequest {
            source: source.clone(),
            save_path: preview_dir.to_string_lossy().into_owned(),
            // No selection and not paused: metadata must arrive, payload must
            // not. Pausing here would also stop the metadata exchange.
            selected: Vec::new(),
            select_all: false,
            priorities: Vec::new(),
            paused: false,
            advanced: AdvancedOptions::default(),
            limits: TorrentLimits::default(),
            trackers: None,
            preview: true,
        };
        if let Err(error) = self.backend.add(preview_id.clone(), request).await {
            self.discard_source_copy(&source);
            let previews = self.previews.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((existing, _)) = previews.iter().find(|(_, entry)| entry.key.overlaps(&key))
            {
                return Ok(PreviewStart::Reuse(existing.clone()));
            }
            return Err(error);
        }
        self.previews
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                preview_id.clone(),
                PreviewEntry {
                    key,
                    source,
                    save_path,
                    trackers,
                },
            );
        Ok(PreviewStart::Started(preview_id))
    }

    async fn preview_status_impl(
        &self,
        preview_id: &TaskId,
    ) -> Result<PreviewSnapshot, EngineError> {
        self.ensure_running()?;
        let entry = {
            let previews = self.previews.lock().unwrap_or_else(PoisonError::into_inner);
            previews
                .get(preview_id)
                .cloned()
                .ok_or_else(|| EngineError::NotFound {
                    task_id: preview_id.clone(),
                })?
        };
        let status =
            self.backend
                .status(preview_id)
                .await?
                .ok_or_else(|| EngineError::InvalidState {
                    task_id: preview_id.clone(),
                    operation: "preview_status",
                    state: None,
                })?;
        let files = self.backend.files(preview_id).await?;
        Ok(PreviewSnapshot {
            preview_id: preview_id.clone(),
            state: TorrentState::from_engine(status.state, status.paused, status.error.as_deref()),
            save_path: entry.save_path,
            files,
            trackers: entry.trackers,
            downloaded_bytes: status.downloaded_bytes,
            total_bytes: status.total_bytes,
        })
    }

    async fn set_preview_trackers_impl(
        &self,
        preview_id: &TaskId,
        trackers: Vec<Tracker>,
    ) -> Result<(), EngineError> {
        self.ensure_running()?;
        validate_trackers(&trackers)?;
        self.backend.set_trackers(preview_id, trackers).await
    }

    async fn cancel_preview_impl(&self, preview_id: &TaskId) -> Result<(), EngineError> {
        self.ensure_running()?;
        let entry = self
            .previews
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(preview_id)
            .cloned();
        let Some(entry) = entry else {
            return Err(EngineError::NotFound {
                task_id: preview_id.clone(),
            });
        };
        match self.backend.cancel_add(preview_id).await {
            Ok(()) | Err(EngineError::NotFound { .. }) => {}
            Err(error) => return Err(error),
        }
        self.previews
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(preview_id);
        self.discard_source_copy(&entry.source);
        self.discard_preview_dir(preview_id);
        Ok(())
    }

    async fn commit_preview_impl(
        &self,
        preview_id: &TaskId,
        options: CommitOptions,
    ) -> Result<AddOutcome, EngineError> {
        self.ensure_running()?;
        let entry = {
            let previews = self.previews.lock().unwrap_or_else(PoisonError::into_inner);
            previews
                .get(preview_id)
                .cloned()
                .ok_or_else(|| EngineError::NotFound {
                    task_id: preview_id.clone(),
                })?
        };
        let key = entry.key;
        // A tracker list the user edited is validated strictly; one that
        // arrived inside the .torrent or magnet only loses its bad
        // entries, with a note in the activity log.
        let trackers = match options.trackers.clone() {
            Some(trackers) => {
                validate_trackers(&trackers)?;
                trackers
            }
            None => {
                let (kept, dropped) = crate::dto::filter_trackers(entry.trackers.clone());
                for url in dropped {
                    self.record_activity(
                        Some(preview_id),
                        ActivityCategory::Tracker,
                        ActivityLevel::Warning,
                        format!("Pominięto tracker o niedozwolonym schemacie: {url}"),
                    );
                }
                kept
            }
        };
        let files = self.backend.files(preview_id).await?;
        let selection = FileSelection {
            selected: options.selected.clone(),
        };
        selection.validate(files.len())?;
        if let Some(existing) = self.registry.find_by_key(&key)? {
            return Err(EngineError::InvalidState {
                task_id: existing,
                operation: "commit_preview",
                state: None,
            });
        }
        let save_path = options
            .save_path
            .unwrap_or_else(|| PathBuf::from(&entry.save_path));
        let save_path = save_path
            .to_str()
            .ok_or_else(|| EngineError::invalid_input("save_path", "the path is not valid UTF-8"))?
            .to_owned();
        // A picked `.torrent` arrives as a staged temp file that the shell
        // deletes once the add finishes; the record must point at our own
        // copy or the task cannot restore after a restart.
        let source = self.copy_torrent_into_state(preview_id, &entry.source)?;
        let mut record = TaskRecord::new(
            preview_id.clone(),
            key,
            source.clone(),
            save_path.clone(),
            options.paused,
        );
        record.selected_files = options.selected.clone();
        record.select_all_when_metadata = files.is_empty() && options.selected.is_empty();
        record.advanced = options.advanced;
        record.trackers = Some(trackers.clone());
        record.limits = options.limits;
        if let Err(error) = self.registry.insert_existing(&key, record) {
            self.discard_source_copy(&source);
            return Err(error);
        }

        // The record exists before the engine is changed: a crash from here on
        // restores the choice. A refusal rolls both sides back.
        let applied = async {
            self.backend
                .set_trackers(preview_id, trackers.clone())
                .await?;
            // The preview handle sits in an empty state folder; repoint it
            // at the chosen destination. Relocate only resets the save
            // path, so libtorrent checks whatever already lives there:
            // existing data is adopted deliberately, an empty folder
            // starts at zero.
            self.backend
                .move_storage(preview_id, save_path.clone(), true)
                .await?;
            self.backend
                .set_advanced(preview_id, options.advanced)
                .await?;
            // Caps go on before the selection: selecting files is what lets
            // the first payload move, and it must already be capped.
            self.backend
                .set_torrent_limits(preview_id, options.limits)
                .await?;
            if !options.selected.is_empty() {
                self.backend
                    .set_selection(preview_id, options.selected.clone())
                    .await?;
            }
            if options.paused {
                self.backend.pause(preview_id).await?;
            }
            Ok::<(), EngineError>(())
        }
        .await;
        if let Err(error) = applied {
            let _ = self.registry.remove(preview_id);
            self.discard_source_copy(&source);
            let _ = self.backend.cancel_add(preview_id).await;
            let _ = self
                .previews
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(preview_id);
            self.discard_preview_dir(preview_id);
            return Err(error);
        }

        self.previews
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(preview_id);
        self.discard_preview_dir(preview_id);
        self.publish(EngineEventKind::TaskAdded {
            task_id: preview_id.clone(),
            duplicate: false,
        });
        if !options.selected.is_empty() {
            self.publish(EngineEventKind::SelectionChanged {
                task_id: preview_id.clone(),
                selected: options.selected,
            });
        }
        if options.limits != TorrentLimits::default() {
            self.publish(EngineEventKind::TorrentLimitsChanged {
                task_id: preview_id.clone(),
                limits: options.limits,
            });
        }
        if options.paused {
            self.publish(EngineEventKind::PauseChanged {
                task_id: preview_id.clone(),
                paused: true,
            });
        }
        Ok(AddOutcome {
            task_id: preview_id.clone(),
            is_duplicate: false,
        })
    }

    async fn set_sequential_impl(
        &self,
        task_id: &TaskId,
        sequential: bool,
    ) -> Result<(), EngineError> {
        self.ensure_running()?;
        let record = self.registry.record(task_id).ok_or_else(|| EngineError::NotFound {
            task_id: task_id.clone(),
        })?;
        let mut advanced = record.advanced;
        advanced.sequential = sequential;
        self.backend.set_advanced(task_id, advanced).await?;
        self.registry.set_advanced(task_id, advanced)
    }

    async fn set_category_impl(
        &self,
        task_id: &TaskId,
        category: Option<String>,
    ) -> Result<(), EngineError> {
        self.ensure_running()?;
        self.registry.set_category(task_id, category)
    }

    async fn cancel_add_impl(&self, task_id: &TaskId) -> Result<(), EngineError> {
        self.ensure_running()?;
        self.ensure_not_moving(task_id, "cancel_add")?;
        let record = self.record(task_id)?;
        if self.registry.is_adding(task_id) {
            // The identifier is durable but the engine may not have the torrent
            // yet; either way the record must not survive the cancellation.
            match self.backend.cancel_add(task_id).await {
                Ok(()) | Err(EngineError::NotFound { .. }) => {}
                Err(error) => return Err(error),
            }
            match self.registry.abort_add(task_id) {
                Ok(()) | Err(EngineError::NotFound { .. }) => {
                    self.discard_torrent_copy(&record);
                    return Ok(());
                }
                // The add committed between the checks above. Dropping the
                // record now would leave a torrent running that nothing
                // tracks, so cancel it as an accepted task instead.
                Err(EngineError::InvalidState { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        // Accepted by the engine: cancelling means dropping the torrent before
        // any payload arrived. Data already transferred is not deleted here;
        // that is what `remove(delete_data)` is for.
        if let Some(status) = self.backend.status(task_id).await?
            && status.downloaded_bytes > 0
        {
            return Err(EngineError::InvalidState {
                task_id: task_id.clone(),
                operation: "cancel_add",
                state: Some(TorrentState::Downloading),
            });
        }
        match self.backend.cancel_add(task_id).await {
            // Nothing attached to the engine: there is nothing left to cancel.
            Ok(()) | Err(EngineError::NotFound { .. }) => {}
            Err(error) => return Err(error),
        }
        let removed = self.registry.remove(task_id)?;
        self.discard_torrent_copy(&removed);
        self.publish(EngineEventKind::TaskRemoved {
            task_id: task_id.clone(),
        });
        Ok(())
    }

    /// Removes the `.torrent` copy this task owns. The original file the user
    /// picked and the downloaded data are never touched.
    fn discard_torrent_copy(&self, record: &TaskRecord) {
        let TorrentSource::TorrentFile(path) = &record.source else {
            return;
        };
        let path = PathBuf::from(path);
        let expected_dir = self.state_dir.join("torrents");
        let expected_name = format!("{}.torrent", record.task_id);
        if path.parent() != Some(expected_dir.as_path())
            || path.file_name().and_then(|name| name.to_str()) != Some(expected_name.as_str())
        {
            return;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => eprintln!("ANOVA: could not remove {}: {error}", path.display()),
        }
    }

    async fn pause_impl(&self, task_id: &TaskId) -> Result<(), EngineError> {
        self.ensure_running()?;
        // Even the idempotent path is refused: the transient pause of a
        // move must not turn into the user's durable intent.
        self.ensure_not_moving(task_id, "pause")?;
        let record = self.record(task_id)?;
        if record.paused {
            return Ok(());
        }
        self.backend.pause(task_id).await?;
        self.registry.set_paused(task_id, true)?;
        self.publish(EngineEventKind::PauseChanged {
            task_id: task_id.clone(),
            paused: true,
        });
        Ok(())
    }

    async fn resume_impl(&self, task_id: &TaskId) -> Result<(), EngineError> {
        self.ensure_running()?;
        self.ensure_not_moving(task_id, "resume")?;
        let record = self.record(task_id)?;
        if !record.paused {
            return Ok(());
        }
        self.backend.resume(task_id).await?;
        self.registry.set_paused(task_id, false)?;
        self.publish(EngineEventKind::PauseChanged {
            task_id: task_id.clone(),
            paused: false,
        });
        Ok(())
    }

    async fn recheck_impl(&self, task_id: &TaskId) -> Result<(), EngineError> {
        self.ensure_running()?;
        self.ensure_not_moving(task_id, "recheck")?;
        self.record(task_id)?;
        // libtorrent can only recheck a torrent whose metadata it knows. The
        // window hides this action in that state, but IPC must not trust it.
        if self.backend.files(task_id).await?.is_empty() {
            return Err(EngineError::InvalidState {
                task_id: task_id.clone(),
                operation: "recheck",
                state: Some(TorrentState::FetchingMetadata),
            });
        }
        self.backend.recheck(task_id).await
    }

    async fn reannounce_impl(&self, task_id: &TaskId) -> Result<(), EngineError> {
        self.ensure_running()?;
        self.record(task_id)?;
        self.backend.reannounce(task_id).await
    }

    async fn set_file_priorities_impl(
        &self,
        task_id: &TaskId,
        priorities: Vec<(u32, u8)>,
    ) -> Result<(), EngineError> {
        self.ensure_running()?;
        self.ensure_not_moving(task_id, "set_file_priorities")?;
        let record = self.record(task_id)?;
        let files = self.backend.files(task_id).await?;
        for (index, priority) in &priorities {
            if !matches!(priority, 0 | 1 | 4 | 7) {
                return Err(EngineError::invalid_input(
                    "priority",
                    format!("priority {priority} is not 0, 1, 4 or 7"),
                ));
            }
            if !files.iter().any(|file| file.index == *index) {
                return Err(EngineError::invalid_input(
                    "priority",
                    format!("file index {index} does not exist"),
                ));
            }
        }
        let changes: Vec<crate::FilePriority> = priorities
            .iter()
            .map(|(index, priority)| crate::FilePriority {
                index: *index,
                priority: *priority,
            })
            .collect();
        self.backend
            .set_file_priorities(task_id, changes.clone())
            .await?;
        // Selection is priority 0 by another name: keep both in step.
        let mut selected: std::collections::HashSet<u32> =
            record.selected_files.iter().copied().collect();
        let mut stored: std::collections::HashMap<u32, u8> = record
            .file_priorities
            .iter()
            .map(|entry| (entry.index, entry.priority))
            .collect();
        for change in &changes {
            if change.priority == 0 {
                selected.remove(&change.index);
            } else {
                selected.insert(change.index);
                if change.priority == 4 {
                    stored.remove(&change.index);
                } else {
                    stored.insert(change.index, change.priority);
                }
            }
        }
        let mut selected: Vec<u32> = selected.into_iter().collect();
        selected.sort_unstable();
        let mut stored: Vec<crate::FilePriority> = stored
            .into_iter()
            .map(|(index, priority)| crate::FilePriority { index, priority })
            .collect();
        stored.sort_by_key(|entry| entry.index);
        self.registry
            .set_selection_and_priorities(task_id, selected.clone(), stored)?;
        self.publish(EngineEventKind::SelectionChanged {
            task_id: task_id.clone(),
            selected,
        });
        Ok(())
    }

    async fn magnet_link_impl(&self, task_id: &TaskId) -> Result<String, EngineError> {
        let record = self.record(task_id)?;
        let mut magnet = String::from("magnet:?");
        let mut first = true;
        if let Some(hash) = &record.info_hash_v1 {
            magnet.push_str(&format!("xt=urn:btih:{hash}"));
            first = false;
        }
        if let Some(hash) = &record.info_hash_v2 {
            if !first {
                magnet.push('&');
            }
            magnet.push_str(&format!("xt=urn:btmh:1220{hash}"));
            first = false;
        }
        if first {
            return Err(EngineError::InvalidState {
                task_id: task_id.clone(),
                operation: "magnet_link",
                state: Some(TorrentState::FetchingMetadata),
            });
        }
        if let Ok(files) = self.backend.files(task_id).await
            && let Some(root) = files.first().and_then(|file| file.path.split('/').next())
            && !root.is_empty()
        {
            magnet.push_str(&format!("&dn={}", percent_encode(root)));
        }
        for tracker in record.trackers.as_deref().unwrap_or_default() {
            magnet.push_str(&format!("&tr={}", percent_encode(&tracker.url)));
        }
        Ok(magnet)
    }

    async fn export_torrent_impl(
        &self,
        task_id: &TaskId,
        destination: PathBuf,
    ) -> Result<(), EngineError> {
        let record = self.record(task_id)?;
        let info = self.backend.info_section(task_id).await?;
        let bytes = torrent_file_bytes(&info, record.trackers.as_deref().unwrap_or_default());
        if let Some(parent) = destination.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|error| EngineError::Storage {
                message: format!("could not create {}: {error}", parent.display()),
            })?;
        }
        std::fs::write(&destination, bytes).map_err(|error| EngineError::Storage {
            message: format!("could not write {}: {error}", destination.display()),
        })
    }

    async fn remove_impl(&self, task_id: &TaskId, delete_data: bool) -> Result<(), EngineError> {
        self.ensure_running()?;
        self.ensure_not_moving(task_id, "remove")?;
        self.record(task_id)?;
        if self.registry.is_adding(task_id) {
            return Err(EngineError::InvalidState {
                task_id: task_id.clone(),
                operation: "remove",
                state: None,
            });
        }
        // Capture the file list first: a detached task cannot tell the
        // engine to delete its payload, so the roots are removed here.
        let files = if delete_data {
            self.backend.files(task_id).await.unwrap_or_default()
        } else {
            Vec::new()
        };
        match self.backend.remove(task_id, delete_data).await {
            Ok(()) => {}
            // Restored from disk but never attached: there is nothing to detach
            // and the record must still go, or the task can never be removed.
            // The payload the user asked to delete is removed from the
            // captured roots instead of being silently left behind.
            Err(EngineError::NotFound { .. }) => {
                if delete_data {
                    let record = self.record(task_id)?;
                    delete_payload_roots(&record.save_path, &files)?;
                }
            }
            Err(error) => return Err(error),
        }
        let record = self.registry.remove(task_id)?;
        self.tracker_statuses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(task_id);
        self.discard_torrent_copy(&record);
        self.publish(EngineEventKind::TaskRemoved {
            task_id: task_id.clone(),
        });
        Ok(())
    }

    async fn move_task_impl(
        &self,
        task_id: &TaskId,
        new_dir: PathBuf,
        relocate: bool,
    ) -> Result<(), EngineError> {
        self.ensure_running()?;
        let record = self.record(task_id)?;
        if self.registry.is_adding(task_id) {
            return Err(EngineError::InvalidState {
                task_id: task_id.clone(),
                operation: "move_task",
                state: None,
            });
        }
        // Without metadata the file list (and with it the name the data has
        // on disk) is unknown, so neither the conflict check nor the move
        // itself can be trusted. A magnet still fetching metadata is refused
        // here, not by the window.
        let files = self.backend.files(task_id).await?;
        if files.is_empty() {
            return Err(EngineError::InvalidState {
                task_id: task_id.clone(),
                operation: "move_task",
                state: Some(TorrentState::FetchingMetadata),
            });
        }
        let roots = torrent_roots(&files);
        let target_text = new_dir
            .to_str()
            .ok_or_else(|| EngineError::invalid_input("save_path", "the path is not valid UTF-8"))?
            .trim()
            .to_owned();
        if target_text.is_empty() {
            return Err(EngineError::invalid_input(
                "save_path",
                "the destination directory must not be empty",
            ));
        }

        // Register before validating and pausing: from here on the snapshot
        // shows `moving_to` and conflicting actions are refused, including
        // a second move of the same task.
        let (waiter_tx, waiter_rx) = oneshot::channel();
        {
            let mut moves = self.moves.lock().unwrap_or_else(PoisonError::into_inner);
            if moves.contains_key(task_id) {
                return Err(EngineError::InvalidState {
                    task_id: task_id.clone(),
                    operation: "move_task",
                    state: None,
                });
            }
            moves.insert(
                task_id.clone(),
                MoveState {
                    target: target_text.clone(),
                    waiter: Some(waiter_tx),
                },
            );
        }
        let validated = if relocate {
            validate_relocate_target(&record.save_path, &roots, &new_dir)
        } else {
            validate_move_target(&record.save_path, &roots, &new_dir)
        };
        let target = match validated {
            Ok(target) => target,
            Err(error) => {
                self.finish_move(task_id);
                return Err(error);
            }
        };
        // The record may have changed while the destination was checked;
        // moving data the record no longer describes would strand it.
        match self.record(task_id) {
            Ok(current) if current.save_path == record.save_path => {}
            Ok(_) => {
                self.finish_move(task_id);
                return Err(EngineError::InvalidState {
                    task_id: task_id.clone(),
                    operation: "move_task",
                    state: None,
                });
            }
            Err(error) => {
                self.finish_move(task_id);
                return Err(error);
            }
        }

        self.publish(EngineEventKind::TaskMoveStarted {
            task_id: task_id.clone(),
            from: record.save_path.clone(),
            to: target.clone(),
        });
        // Transient pause: the durable intent in the record is untouched,
        // so a restart during the move restores the user's choice, and an
        // already paused task stays paused afterwards.
        let resume_after = !record.paused;
        if resume_after && let Err(error) = self.backend.pause(task_id).await {
            self.finish_move(task_id);
            self.publish(EngineEventKind::TaskMoveFailed {
                task_id: task_id.clone(),
                message: error.to_string(),
            });
            return Err(error);
        }
        if let Err(error) = self
            .backend
            .move_storage(task_id, target.clone(), relocate)
            .await
        {
            self.finish_move(task_id);
            self.resume_after_move(task_id, resume_after).await;
            self.publish(EngineEventKind::TaskMoveFailed {
                task_id: task_id.clone(),
                message: error.to_string(),
            });
            return Err(error);
        }

        // The move is only done when the engine says so. Until then the
        // record still names the old directory, which is also where the
        // data stays when the move fails.
        // A timeout does not mean the move failed: libtorrent may still
        // be moving files. The move lock stays on, the task stays paused
        // and the record keeps the old path until the storage alert
        // arrives and the pump clears the entry.
        let outcome = match tokio::time::timeout(
            std::time::Duration::from_secs(180),
            waiter_rx,
        )
        .await
        {
            Ok(result) => result
                .unwrap_or_else(|_| Err("the engine stopped before confirming the move".to_owned())),
            Err(_) => {
                let message =
                    "the engine has not confirmed the move yet; it may still be moving files"
                        .to_owned();
                self.publish(EngineEventKind::TaskMoveFailed {
                    task_id: task_id.clone(),
                    message: message.clone(),
                });
                return Err(EngineError::Engine { message });
            }
        };
        match outcome {
            Ok(reported) => {
                let save_path = if reported.trim().is_empty() {
                    target.clone()
                } else {
                    trim_trailing_separators(reported.trim())
                };
                if let Err(error) = self.registry.set_save_path(task_id, save_path.clone()) {
                    // The data moved but the record could not follow. Say
                    // exactly that instead of pretending the move failed:
                    // the old path in the record no longer holds the data.
                    self.finish_move(task_id);
                    self.resume_after_move(task_id, resume_after).await;
                    let message = format!(
                        "data moved to {save_path}, but the new directory could not be saved: {error}"
                    );
                    self.publish(EngineEventKind::TaskMoveFailed {
                        task_id: task_id.clone(),
                        message: message.clone(),
                    });
                    return Err(EngineError::Storage { message });
                }
                self.finish_move(task_id);
                self.publish(EngineEventKind::TaskMoved {
                    task_id: task_id.clone(),
                    save_path,
                });
                if relocate {
                    // Verify the data found at the new path piece by piece;
                    // whatever is missing simply downloads again.
                    if let Err(error) = self.backend.recheck(task_id).await {
                        self.publish(EngineEventKind::TaskError {
                            task_id: task_id.clone(),
                            message: format!("could not recheck relocated data: {error}"),
                        });
                    }
                }
                self.resume_after_move(task_id, resume_after).await;
                Ok(())
            }
            Err(message) => {
                self.finish_move(task_id);
                self.resume_after_move(task_id, resume_after).await;
                self.publish(EngineEventKind::TaskMoveFailed {
                    task_id: task_id.clone(),
                    message: message.clone(),
                });
                Err(EngineError::Engine { message })
            }
        }
    }

    fn finish_move(&self, task_id: &TaskId) {
        self.moves
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(task_id);
    }

    /// Undoes the transient pause of a move. A failure here does not undo
    /// the move, so it is reported as a task error instead of replacing the
    /// move's own outcome.
    async fn resume_after_move(&self, task_id: &TaskId, resume_after: bool) {
        if !resume_after {
            return;
        }
        if let Err(error) = self.backend.resume(task_id).await {
            self.publish(EngineEventKind::TaskError {
                task_id: task_id.clone(),
                message: format!("could not resume the task after moving its data: {error}"),
            });
            self.record_activity(
                Some(task_id),
                ActivityCategory::Error,
                ActivityLevel::Error,
                "Nie udało się wznowić zadania po przeniesieniu danych",
            );
        }
    }

    async fn files_impl(&self, task_id: &TaskId) -> Result<Vec<FileEntry>, EngineError> {
        self.ensure_running()?;
        self.record(task_id)?;
        self.backend.files(task_id).await
    }

    async fn peers_impl(&self, task_id: &TaskId) -> Result<Vec<Peer>, EngineError> {
        self.ensure_running()?;
        self.record(task_id)?;
        self.backend.peers(task_id).await
    }

    /// Every blocked range: bans.txt singles plus ipfilter.dat ranges,
    /// as the one session IP filter.
    fn combined_ranges(
        bans: &BanStore,
        ipfilter: &IpFilterFile,
    ) -> Vec<(std::net::IpAddr, std::net::IpAddr)> {
        let mut ranges = bans.ranges();
        ranges.extend_from_slice(ipfilter.ranges());
        ranges
    }

    async fn ban_peer_impl(&self, ip: &str) -> Result<Vec<String>, EngineError> {
        self.ensure_running()?;
        let ip = parse_ban_ip(ip)?;
        let mut bans = self.bans.lock().await;
        if !bans.add(ip)? {
            return Ok(bans.list());
        }
        // Persisted first, then applied; if the session refuses the new
        // filter, the durable list rolls back so the file never promises
        // a ban the running session does not enforce.
        let ipfilter = self.ipfilter.lock().await;
        if let Err(error) = self
            .backend
            .set_ip_filter(Self::combined_ranges(&bans, &ipfilter))
            .await
        {
            let _ = bans.remove(ip);
            return Err(error);
        }
        let list = bans.list();
        drop(bans);
        self.record_activity(
            None,
            ActivityCategory::Peer,
            ActivityLevel::Info,
            format!("Zbanowano IP {ip}"),
        );
        Ok(list)
    }

    async fn unban_peer_impl(&self, ip: &str) -> Result<Vec<String>, EngineError> {
        self.ensure_running()?;
        let ip = parse_ban_ip(ip)?;
        let mut bans = self.bans.lock().await;
        if !bans.remove(ip)? {
            return Ok(bans.list());
        }
        let ipfilter = self.ipfilter.lock().await;
        if let Err(error) = self
            .backend
            .set_ip_filter(Self::combined_ranges(&bans, &ipfilter))
            .await
        {
            let _ = bans.add(ip);
            return Err(error);
        }
        let list = bans.list();
        drop(bans);
        self.record_activity(
            None,
            ActivityCategory::Peer,
            ActivityLevel::Info,
            format!("Odbanowano IP {ip}"),
        );
        Ok(list)
    }

    async fn list_bans_impl(&self) -> Result<Vec<String>, EngineError> {
        self.ensure_running()?;
        self.refresh_ip_filter().await;
        Ok(self.bans.lock().await.list())
    }

    async fn bans_file_impl(&self) -> Result<PathBuf, EngineError> {
        self.ensure_running()?;
        self.bans.lock().await.ensure_file()
    }

    async fn set_ipfilter_file_impl(
        &self,
        path: Option<PathBuf>,
    ) -> Result<usize, EngineError> {
        self.ensure_running()?;
        let bans = self.bans.lock().await;
        let mut ipfilter = self.ipfilter.lock().await;
        let previous = ipfilter.path().map(|path| path.to_path_buf());
        let invalid = ipfilter.set_path(path)?;
        if let Err(error) = self
            .backend
            .set_ip_filter(Self::combined_ranges(&bans, &ipfilter))
            .await
        {
            // Roll the choice back so the state matches the filter the
            // session is actually enforcing.
            let _ = ipfilter.set_path(previous);
            return Err(error);
        }
        let count = ipfilter.count();
        drop(ipfilter);
        drop(bans);
        if invalid > 0 {
            self.record_activity(
                None,
                ActivityCategory::Peer,
                ActivityLevel::Warning,
                format!("Pominięto błędne linie w ipfilter.dat: {invalid}"),
            );
        }
        Ok(count)
    }

    async fn ipfilter_count_impl(&self) -> Result<usize, EngineError> {
        self.ensure_running()?;
        self.refresh_ip_filter().await;
        Ok(self.ipfilter.lock().await.count())
    }

    /// Picks up a hand edit of `bans.txt` or the ipfilter file. Called
    /// from the snapshot poll (about once a second while the window is
    /// open), which is the simplest reliable watcher: a stamp check,
    /// no extra thread. Failures land in the activity log and never
    /// fail the snapshot.
    async fn refresh_ip_filter(&self) {
        let mut bans = self.bans.lock().await;
        let mut ipfilter = self.ipfilter.lock().await;
        let bans_change = bans.reload_if_changed();
        let ipfilter_change = ipfilter.reload_if_changed();
        let bans_invalid = match &bans_change {
            Ok(None) => None,
            Ok(Some(invalid)) => Some(invalid.clone()),
            Err(error) => {
                self.record_activity(
                    None,
                    ActivityCategory::Error,
                    ActivityLevel::Warning,
                    format!("Nie udało się wczytać bans.txt: {error}"),
                );
                None
            }
        };
        let ipfilter_invalid = match &ipfilter_change {
            Ok(None) => None,
            Ok(Some(invalid)) => Some(*invalid),
            Err(error) => {
                self.record_activity(
                    None,
                    ActivityCategory::Error,
                    ActivityLevel::Warning,
                    format!("Nie udało się wczytać ipfilter.dat: {error}"),
                );
                None
            }
        };
        if bans_invalid.is_none() && ipfilter_invalid.is_none() {
            return;
        }
        let ranges = Self::combined_ranges(&bans, &ipfilter);
        let bans_count = bans.list().len();
        let ipfilter_count = ipfilter.count();
        drop(ipfilter);
        drop(bans);
        if let Err(error) = self.backend.set_ip_filter(ranges).await {
            self.record_activity(
                None,
                ActivityCategory::Error,
                ActivityLevel::Warning,
                format!("Nie udało się zastosować listy banów: {error}"),
            );
            return;
        }
        if let Some(invalid) = bans_invalid {
            self.record_activity(
                None,
                ActivityCategory::Peer,
                ActivityLevel::Info,
                format!(
                    "Przeładowano listę banów z bans.txt, zbanowanych adresów: {bans_count}"
                ),
            );
            if !invalid.is_empty() {
                self.record_activity(
                    None,
                    ActivityCategory::Peer,
                    ActivityLevel::Warning,
                    invalid_bans_message(&invalid),
                );
            }
        }
        if let Some(invalid) = ipfilter_invalid {
            self.record_activity(
                None,
                ActivityCategory::Peer,
                ActivityLevel::Info,
                format!("Przeładowano ipfilter.dat, reguł: {ipfilter_count}"),
            );
            if invalid > 0 {
                self.record_activity(
                    None,
                    ActivityCategory::Peer,
                    ActivityLevel::Warning,
                    format!("Pominięto błędne linie w ipfilter.dat: {invalid}"),
                );
            }
        }
    }

    async fn set_selection_impl(
        &self,
        task_id: &TaskId,
        selection: FileSelection,
    ) -> Result<(), EngineError> {
        self.ensure_running()?;
        self.ensure_not_moving(task_id, "set_selection")?;
        self.record(task_id)?;
        let files = self.backend.files(task_id).await?;
        selection.validate(files.len())?;
        self.backend
            .set_selection(task_id, selection.selected.clone())
            .await?;
        // Persisted after the engine accepted it, so a restart restores the
        // selection the user actually got.
        self.registry
            .set_selection(task_id, selection.selected.clone())?;
        self.publish(EngineEventKind::SelectionChanged {
            task_id: task_id.clone(),
            selected: selection.selected,
        });
        Ok(())
    }

    async fn set_torrent_limits_impl(
        &self,
        task_id: &TaskId,
        limits: TorrentLimits,
    ) -> Result<(), EngineError> {
        self.ensure_running()?;
        self.record(task_id)?;
        self.backend.set_torrent_limits(task_id, limits).await?;
        // Persisted after the engine accepted the caps, so a restart restores
        // exactly what the running torrent is using.
        self.registry.set_limits(task_id, limits)?;
        self.publish(EngineEventKind::TorrentLimitsChanged {
            task_id: task_id.clone(),
            limits,
        });
        Ok(())
    }

    async fn set_trackers_impl(
        &self,
        task_id: &TaskId,
        trackers: Vec<Tracker>,
    ) -> Result<(), EngineError> {
        self.ensure_running()?;
        self.record(task_id)?;
        validate_trackers(&trackers)?;
        self.backend.set_trackers(task_id, trackers.clone()).await?;
        self.registry
            .set_trackers(task_id, Some(trackers.clone()))?;
        // Statuses of trackers the user just removed must not linger.
        if let Some(per_url) = self
            .tracker_statuses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(task_id)
        {
            per_url.retain(|url, _| trackers.iter().any(|tracker| &tracker.url == url));
        }
        self.publish(EngineEventKind::TrackersChanged {
            task_id: task_id.clone(),
            trackers,
        });
        Ok(())
    }

    async fn set_session_limits_impl(&self, limits: SessionLimits) -> Result<(), EngineError> {
        self.ensure_running()?;
        self.backend.set_session_limits(limits).await?;
        *self.limits.lock().unwrap_or_else(PoisonError::into_inner) = limits;
        self.publish(EngineEventKind::LimitsChanged { limits });
        Ok(())
    }

    /// Snapshot with the file list of at most one task. Polling every
    /// task's files each second made thousand-file torrents stutter:
    /// the actor rebuilt every file entry, IPC serialized them and the
    /// UI rebuilt the tree, all for tasks nobody was looking at.
    pub async fn snapshot_for(
        &self,
        files_for: Option<&TaskId>,
    ) -> Result<Snapshot, EngineError> {
        self.snapshot_impl(files_for).await
    }

    async fn snapshot_impl(
        &self,
        files_for: Option<&TaskId>,
    ) -> Result<Snapshot, EngineError> {
        self.ensure_running()?;
        // A hand edit of bans.txt or ipfilter.dat applies on the next
        // snapshot poll.
        self.refresh_ip_filter().await;
        // Read the sequence first: an event published while the tasks are being
        // collected must be ahead of this snapshot, so the subscriber refetches
        // instead of silently missing the change.
        let sequence = self.bus.sequence();
        let mut tasks = Vec::new();
        for record in self.registry.records() {
            let moving_to = self
                .moves
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&record.task_id)
                .map(|state| state.target.clone());
            let status = self.backend.status(&record.task_id).await?;
            let want_files = files_for == Some(&record.task_id);
            let files = if want_files && status.is_some() {
                let files = self.backend.files(&record.task_id).await?;
                if let Some(first) = files.first() {
                    self.names
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(record.task_id.clone(), display_name(&first.path));
                }
                files
            } else {
                Vec::new()
            };
            // Name from the engine status (metadata), the in-memory cache,
            // or the persisted record: after a restart an unselected task
            // must not fall back to showing its hash.
            let name = status
                .as_ref()
                .and_then(|status| status.name.clone())
                .or_else(|| {
                    self.names
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .get(&record.task_id)
                        .cloned()
                })
                .or_else(|| record.name.clone());
            if let Some(name) = &name {
                if record.name.as_deref() != Some(name.as_str()) {
                    let _ = self.registry.set_name(&record.task_id, name.clone());
                }
            }
            let task = match status {
                Some(status) => TorrentSnapshot {
                    task_id: record.task_id.clone(),
                    state: TorrentState::from_engine(
                        status.state,
                        record.paused,
                        status.error.as_deref(),
                    ),
                    save_path: record.save_path.clone(),
                    moving_to: moving_to.clone(),
                    sequential: record.advanced.sequential,
                    category: record.category.clone(),
                    paused: record.paused,
                    name: name.clone(),
                    files,
                    downloaded_bytes: status.downloaded_bytes,
                    uploaded_bytes: status.uploaded_bytes,
                    // libtorrent's rate is a trailing average: after pause it
                    // decays for seconds and reads as still transferring.
                    // A paused task reports zero immediately, and so does a
                    // complete one: nothing is left to download, yet the
                    // average kept showing the last download speed while
                    // seeding. Upload is untouched.
                    download_rate: if record.paused
                        || matches!(status.state, EngineState::Finished | EngineState::Seeding)
                    {
                        0
                    } else {
                        status.download_rate
                    },
                    upload_rate: if record.paused { 0 } else { status.upload_rate },
                    limits: record.limits,
                    trackers: record.trackers.clone().unwrap_or_default(),
                    tracker_statuses: self.tracker_statuses_for(&record.task_id),
                    peers: status.peers,
                    seeds: status.seeds,
                    leechers: status.leechers,
                    total_bytes: status.total_bytes,
                    wanted_bytes: status.wanted_bytes,
                    wanted_done_bytes: status.wanted_done_bytes,
                    added_at_ms: record.created_at_ms,
                    info_hash: record.info_hash_v1.clone().or_else(|| record.info_hash_v2.clone()),
                    piece_count: status.piece_count,
                    piece_length: status.piece_length,
                },
                // Restored from disk but not attached: the adapter says so
                // instead of pretending the torrent runs.
                None => TorrentSnapshot {
                    task_id: record.task_id.clone(),
                    state: TorrentState::NotRunning,
                    save_path: record.save_path.clone(),
                    moving_to,
                    sequential: record.advanced.sequential,
                    category: record.category.clone(),
                    paused: record.paused,
                    name,
                    files: Vec::new(),
                    downloaded_bytes: 0,
                    uploaded_bytes: 0,
                    download_rate: 0,
                    upload_rate: 0,
                    limits: record.limits,
                    trackers: record.trackers.clone().unwrap_or_default(),
                    tracker_statuses: self.tracker_statuses_for(&record.task_id),
                    peers: 0,
                    seeds: 0,
                    leechers: 0,
                    total_bytes: 0,
                    wanted_bytes: 0,
                    wanted_done_bytes: 0,
                    added_at_ms: record.created_at_ms,
                    info_hash: record.info_hash_v1.clone().or_else(|| record.info_hash_v2.clone()),
                    piece_count: 0,
                    piece_length: 0,
                },
            };
            tasks.push(task);
        }
        Ok(Snapshot {
            tasks,
            limits: self.current_limits(),
            sequence,
            activity: self
                .activity
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entries(),
        })
    }

    async fn shutdown_impl(&self) -> Result<(), EngineError> {
        if self.closed.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        // Cancel previews before shutdown: the adapter saves resume data for
        // every attached torrent, and a preview has no record to restore.
        let preview_ids: Vec<TaskId> = self
            .previews
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .cloned()
            .collect();
        for preview_id in preview_ids {
            let _ = self.backend.cancel_add(&preview_id).await;
        }
        self.previews
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.backend.shutdown().await?;
        self.publish(EngineEventKind::Shutdown);
        // Closing the bus lets subscribers drain the last event and then see
        // `Closed`; stopping the pump releases the backend sink.
        self.bus.close();
        let pump = self
            .pump
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(pump) = pump {
            pump.abort();
        }
        Ok(())
    }

    fn record(&self, task_id: &TaskId) -> Result<crate::TaskRecord, EngineError> {
        self.registry
            .record(task_id)
            .ok_or_else(|| EngineError::NotFound {
                task_id: task_id.clone(),
            })
    }
}

/// Publishes backend notifications on the bus until the sink closes.
///
/// The sink is unbounded on the adapter side so the session thread never
/// blocks on a slow subscriber; the bus itself is bounded and reports
/// `Lagged` instead of stalling.
/// Torrent display name from its first file path: the top folder, or the
/// file itself for single-file torrents.
fn display_name(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    match normalized.split_once('/') {
        Some((root, _)) if !root.is_empty() => root.to_owned(),
        _ => normalized,
    }
}

async fn forward_backend_events(
    bus: Arc<EventBus>,
    previews: Arc<Mutex<HashMap<TaskId, PreviewEntry>>>,
    tracker_statuses: TrackerStatuses,
    names: Arc<Mutex<HashMap<TaskId, String>>>,
    activity: Activity,
    moves: Moves,
    mut receiver: mpsc::UnboundedReceiver<BackendEvent>,
) {
    while let Some(event) = receiver.recv().await {
        let preview_task = match &event {
            BackendEvent::MetadataReceived { task_id, .. }
            | BackendEvent::TorrentError { task_id, .. }
            | BackendEvent::StorageMoved { task_id, .. }
            | BackendEvent::StorageMovedFailed { task_id, .. }
            | BackendEvent::TrackerStatus { task_id, .. } => Some(task_id.clone()),
            BackendEvent::Activity { task_id, .. } => task_id.clone(),
        };
        if let Some(preview_task) = &preview_task
            && previews
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains_key(preview_task)
        {
            // Preview alerts are read through `preview_status`; publishing
            // them would name a task that is not in the snapshot.
            continue;
        }
        // Activity entries publish after the event they describe, so a
        // subscriber reading one event sees the change itself first.
        let mut pending_activity: Vec<crate::activity::ActivityEvent> = Vec::new();
        let mut record = |task_id: Option<&TaskId>,
                          category: ActivityCategory,
                          level: ActivityLevel,
                          message: String| {
            let entry = activity
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(task_id, category, level, message, now_secs());
            pending_activity.push(entry);
        };
        let kind = match event {
            BackendEvent::MetadataReceived { task_id, files } => {
                if let Some(first) = files.first() {
                    names
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(task_id.clone(), display_name(&first.path));
                }
                record(
                    Some(&task_id),
                    ActivityCategory::Task,
                    ActivityLevel::Info,
                    "Pobrano metadane".to_owned(),
                );
                EngineEventKind::MetadataReceived { task_id, files }
            }
            BackendEvent::TorrentError { task_id, message } => {
                record(
                    Some(&task_id),
                    ActivityCategory::Error,
                    ActivityLevel::Error,
                    message.clone(),
                );
                EngineEventKind::TaskError { task_id, message }
            }
            BackendEvent::StorageMoved { task_id, save_path } => {
                // The move itself updates the record, resumes the task and
                // publishes the outcome; the pump only hands the alert over.
                // A success nobody waits for (a stray alert) still belongs
                // in the log, but must not claim the record followed.
                let waiter = moves
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get_mut(&task_id)
                    .and_then(|state| state.waiter.take());
                match waiter {
                    Some(waiter) => {
                        // A dropped receiver means the move call already
                        // timed out; the lock it kept on ends here.
                        if waiter.send(Ok(save_path.clone())).is_err() {
                            moves
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .remove(&task_id);
                            record(
                                Some(&task_id),
                                ActivityCategory::Task,
                                ActivityLevel::Warning,
                                format!(
                                    "Przeniesienie danych potwierdzone po czasie: {save_path}"
                                ),
                            );
                        }
                    }
                    None => record(
                        Some(&task_id),
                        ActivityCategory::Task,
                        ActivityLevel::Info,
                        format!("Przeniesiono dane do {save_path}"),
                    ),
                }
                for entry in pending_activity {
                    bus.publish(EngineEventKind::ActivityChanged { event: entry });
                }
                continue;
            }
            BackendEvent::StorageMovedFailed { task_id, message } => {
                let waiter = moves
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get_mut(&task_id)
                    .and_then(|state| state.waiter.take());
                match waiter {
                    Some(waiter) => {
                        if waiter.send(Err(message)).is_err() {
                            moves
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .remove(&task_id);
                        }
                    }
                    None => record(
                        Some(&task_id),
                        ActivityCategory::Error,
                        ActivityLevel::Error,
                        format!("Nie udało się przenieść danych: {message}"),
                    ),
                }
                for entry in pending_activity {
                    bus.publish(EngineEventKind::ActivityChanged { event: entry });
                }
                continue;
            }
            BackendEvent::Activity {
                task_id,
                category,
                level,
                message,
            } => {
                record(task_id.as_ref(), category, level, message);
                for entry in pending_activity {
                    bus.publish(EngineEventKind::ActivityChanged { event: entry });
                }
                continue;
            }
            BackendEvent::TrackerStatus { task_id, update } => {
                // Only refusals and warnings reach the activity log; replies
                // and scrapes live in the Trackers tab status.
                match &update.kind {
                    crate::dto::TrackerUpdateKind::Error {
                        message,
                        answered: true,
                        ..
                    } => record(
                        Some(&task_id),
                        ActivityCategory::Tracker,
                        ActivityLevel::Error,
                        format!("Tracker {}: {message}", update.url),
                    ),
                    crate::dto::TrackerUpdateKind::Warning { message } => record(
                        Some(&task_id),
                        ActivityCategory::Tracker,
                        ActivityLevel::Warning,
                        format!("Tracker {}: {message}", update.url),
                    ),
                    _ => {}
                }
                let status = {
                    let mut statuses = tracker_statuses
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    let per_url = statuses.entry(task_id.clone()).or_default();
                    let status = per_url
                        .entry(update.url.clone())
                        .or_insert_with(|| TrackerStatus::new(update.url.clone()));
                    status.apply(&update);
                    status.clone()
                };
                EngineEventKind::TrackerStatusChanged { task_id, status }
            }
        };
        bus.publish(kind);
        for entry in pending_activity {
            bus.publish(EngineEventKind::ActivityChanged { event: entry });
        }
    }
}

/// Top-level names the torrent's data has inside `save_path`: the folder of
/// a multi-file torrent, or the file itself. These are what would collide
/// at the destination.
/// Deletes a detached task's payload: each torrent root below the save
/// directory, nothing else. Roots come from torrent metadata, so a root
/// that is not a single plain name is refused rather than followed.
fn delete_payload_roots(save_path: &str, files: &[FileEntry]) -> Result<(), EngineError> {
    for root in torrent_roots(files) {
        if root == "." || root == ".." || root.contains(['/', '\\']) {
            return Err(EngineError::Storage {
                message: format!("refusing to delete suspicious torrent root {root}"),
            });
        }
        let target = Path::new(save_path).join(&root);
        let result = if target.is_dir() {
            std::fs::remove_dir_all(&target)
        } else if target.exists() {
            std::fs::remove_file(&target)
        } else {
            Ok(())
        };
        result.map_err(|error| EngineError::Storage {
            message: format!("could not delete {}: {error}", target.display()),
        })?;
    }
    Ok(())
}

fn torrent_roots(files: &[FileEntry]) -> Vec<String> {
    let mut roots: Vec<String> = Vec::new();
    for file in files {
        if let Some(root) = file
            .path
            .split(['/', '\\'])
            .find(|part| !part.is_empty() && *part != ".")
            && !roots.iter().any(|known| known == root)
        {
            roots.push(root.to_owned());
        }
    }
    roots
}

/// A path reduced for comparison: absolute, `.`/`..` resolved, separators
/// unified and case folded (Windows paths are case-insensitive). Existing
/// paths go through `canonicalize`, so a symlink or a `\\?\` prefix cannot
/// disguise the same directory as a different one.
fn comparable_path(path: &Path) -> String {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        let text = canonical.to_string_lossy().replace('\\', "/");
        let text = text.strip_prefix("//?/").unwrap_or(&text);
        let text = text.strip_prefix("UNC/").unwrap_or(text);
        return text.trim_end_matches('/').to_lowercase();
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut parts: Vec<String> = Vec::new();
    for component in absolute.components() {
        match component {
            std::path::Component::Prefix(prefix) => {
                parts.push(
                    prefix
                        .as_os_str()
                        .to_string_lossy()
                        .trim_end_matches(['\\', '/'])
                        .to_owned(),
                );
            }
            std::path::Component::RootDir | std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                parts.pop();
            }
            std::path::Component::Normal(part) => {
                parts.push(part.to_string_lossy().into_owned());
            }
        }
    }
    parts.join("/").to_lowercase()
}

fn path_within(child: &str, parent: &str) -> bool {
    child == parent || child.starts_with(&format!("{parent}/"))
}

fn trim_trailing_separators(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() || trimmed.ends_with(':') {
        // A drive root keeps its separator: "C:\" is not "C:".
        format!("{trimmed}\\")
    } else {
        trimmed.to_owned()
    }
}

/// Checks a move destination and creates it when missing. Returns the
/// directory as it should be stored. Nothing is moved here; this only
/// refuses destinations that would overwrite data, swallow the task into
/// itself, or turn out to be the directory the task already lives in. The
/// engine's fail-if-exist move remains the backstop for races after this
/// check.
/// Relocate target: an existing directory the task does not already live
/// in and that is not inside its own data. Files already there are the
/// point, so unlike a move there is no collision check.
fn validate_relocate_target(
    current_save_path: &str,
    roots: &[String],
    new_dir: &Path,
) -> Result<String, EngineError> {
    let invalid = |reason: String| EngineError::invalid_input("save_path", reason);
    if !new_dir.is_dir() {
        return Err(invalid(format!(
            "{} is not an existing directory",
            new_dir.display()
        )));
    }
    let current = comparable_path(Path::new(current_save_path));
    let destination = comparable_path(new_dir);
    if destination == current {
        return Err(invalid(
            "the task already lives in this directory".to_owned(),
        ));
    }
    let old_roots: Vec<String> = roots
        .iter()
        .map(|root| comparable_path(&Path::new(current_save_path).join(root)))
        .collect();
    if old_roots.iter().any(|root| path_within(&destination, root)) {
        return Err(invalid(
            "the destination is inside the data of this task".to_owned(),
        ));
    }
    let text = new_dir
        .to_str()
        .ok_or_else(|| invalid("the path is not valid UTF-8".to_owned()))?;
    Ok(trim_trailing_separators(text.trim()))
}

/// Percent-encodes everything outside the magnet-safe set.
fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Wraps a raw info dictionary into a `.torrent` file with the task's
/// current trackers. Keys are written in bencode dictionary order.
fn torrent_file_bytes(info: &[u8], trackers: &[crate::Tracker]) -> Vec<u8> {
    fn string(out: &mut Vec<u8>, bytes: &[u8]) {
        out.extend_from_slice(bytes.len().to_string().as_bytes());
        out.push(b':');
        out.extend_from_slice(bytes);
    }
    let mut out = vec![b'd'];
    if let Some(first) = trackers.first() {
        string(&mut out, b"announce");
        string(&mut out, first.url.as_bytes());
        string(&mut out, b"announce-list");
        out.push(b'l');
        let mut tiers: Vec<u8> = trackers.iter().map(|t| t.tier).collect();
        tiers.sort_unstable();
        tiers.dedup();
        for tier in tiers {
            out.push(b'l');
            for tracker in trackers.iter().filter(|t| t.tier == tier) {
                string(&mut out, tracker.url.as_bytes());
            }
            out.push(b'e');
        }
        out.push(b'e');
    }
    string(&mut out, b"created by");
    string(&mut out, b"ANOVA");
    string(&mut out, b"info");
    out.extend_from_slice(info);
    out.push(b'e');
    out
}

fn validate_move_target(
    current_save_path: &str,
    roots: &[String],
    new_dir: &Path,
) -> Result<String, EngineError> {
    let invalid = |reason: String| EngineError::invalid_input("save_path", reason);
    let current = comparable_path(Path::new(current_save_path));
    let destination = comparable_path(new_dir);
    if destination == current {
        return Err(invalid(
            "the task already lives in this directory".to_owned(),
        ));
    }
    let old_roots: Vec<String> = roots
        .iter()
        .map(|root| comparable_path(&Path::new(current_save_path).join(root)))
        .collect();
    if old_roots.iter().any(|root| path_within(&destination, root)) {
        return Err(invalid(
            "the destination is inside the task's own data".to_owned(),
        ));
    }
    // Checked before creating anything, including through the nearest
    // existing ancestor, so a rejected destination inside the task's own
    // data does not leave a new folder behind in it.
    let mut probe = new_dir;
    loop {
        if probe.exists() {
            let probe_text = comparable_path(probe);
            if old_roots.iter().any(|root| path_within(&probe_text, root)) {
                return Err(invalid(
                    "the destination is inside the task's own data".to_owned(),
                ));
            }
            break;
        }
        match probe.parent() {
            Some(parent) => probe = parent,
            None => break,
        }
    }
    if new_dir.exists() && !new_dir.is_dir() {
        return Err(invalid(format!(
            "{} exists and is not a directory",
            new_dir.display()
        )));
    }
    std::fs::create_dir_all(new_dir)
        .map_err(|error| invalid(format!("could not create {}: {error}", new_dir.display())))?;
    // Now that it exists, canonical comparison catches symlinks the lexical
    // check could not see.
    let destination = comparable_path(new_dir);
    if destination == current {
        return Err(invalid(
            "the task already lives in this directory".to_owned(),
        ));
    }
    if old_roots.iter().any(|root| path_within(&destination, root)) {
        return Err(invalid(
            "the destination is inside the task's own data".to_owned(),
        ));
    }
    for root in roots {
        let target = new_dir.join(root);
        if target.symlink_metadata().is_ok() {
            return Err(invalid(format!(
                "{} already exists; moving there would overwrite it",
                target.display()
            )));
        }
        // libtorrent's part file for unfinished pieces lives next to the
        // data; a leftover with this task's name is a collision too.
        let part_file = new_dir.join(format!(".{root}.parts"));
        if part_file.symlink_metadata().is_ok() {
            return Err(invalid(format!(
                "{} already exists; moving there would overwrite it",
                part_file.display()
            )));
        }
    }
    let text = new_dir
        .to_str()
        .ok_or_else(|| invalid("the path is not valid UTF-8".to_owned()))?;
    Ok(trim_trailing_separators(text.trim()))
}

fn into_source(input: AddInput) -> Result<TorrentSource, EngineError> {
    match input {
        AddInput::Magnet(uri) => Ok(TorrentSource::Magnet(uri)),
        AddInput::TorrentFile(path) => {
            let text = path.to_str().ok_or_else(|| {
                EngineError::invalid_input("torrent_file", "the path is not valid UTF-8")
            })?;
            Ok(TorrentSource::TorrentFile(text.to_owned()))
        }
    }
}

impl<B: Backend> TorrentEngine for EngineService<B> {
    fn add(&self, input: AddInput, options: AddOptions) -> EngineFuture<'_, AddOutcome> {
        Box::pin(self.add_impl(input, options))
    }

    fn start_preview(&self, input: AddInput, save_path: PathBuf) -> EngineFuture<'_, PreviewStart> {
        Box::pin(self.start_preview_impl(input, save_path))
    }

    fn preview_status<'a>(&'a self, preview_id: &'a TaskId) -> EngineFuture<'a, PreviewSnapshot> {
        Box::pin(self.preview_status_impl(preview_id))
    }

    fn cancel_preview<'a>(&'a self, preview_id: &'a TaskId) -> EngineFuture<'a, ()> {
        Box::pin(self.cancel_preview_impl(preview_id))
    }

    fn set_preview_trackers<'a>(
        &'a self,
        preview_id: &'a TaskId,
        trackers: Vec<Tracker>,
    ) -> EngineFuture<'a, ()> {
        Box::pin(self.set_preview_trackers_impl(preview_id, trackers))
    }

    fn commit_preview<'a>(
        &'a self,
        preview_id: &'a TaskId,
        options: CommitOptions,
    ) -> EngineFuture<'a, AddOutcome> {
        Box::pin(self.commit_preview_impl(preview_id, options))
    }

    fn cancel_add<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()> {
        Box::pin(self.cancel_add_impl(task_id))
    }

    fn set_sequential<'a>(
        &'a self,
        task_id: &'a TaskId,
        sequential: bool,
    ) -> EngineFuture<'a, ()> {
        Box::pin(self.set_sequential_impl(task_id, sequential))
    }

    fn set_category<'a>(
        &'a self,
        task_id: &'a TaskId,
        category: Option<String>,
    ) -> EngineFuture<'a, ()> {
        Box::pin(self.set_category_impl(task_id, category))
    }

    fn pause<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()> {
        Box::pin(self.pause_impl(task_id))
    }

    fn resume<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()> {
        Box::pin(self.resume_impl(task_id))
    }

    fn recheck<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()> {
        Box::pin(self.recheck_impl(task_id))
    }

    fn reannounce<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()> {
        Box::pin(self.reannounce_impl(task_id))
    }

    fn move_task<'a>(&'a self, task_id: &'a TaskId, new_dir: PathBuf) -> EngineFuture<'a, ()> {
        Box::pin(self.move_task_impl(task_id, new_dir, false))
    }

    fn relocate_task<'a>(&'a self, task_id: &'a TaskId, new_dir: PathBuf) -> EngineFuture<'a, ()> {
        Box::pin(self.move_task_impl(task_id, new_dir, true))
    }

    fn remove<'a>(&'a self, task_id: &'a TaskId, delete_data: bool) -> EngineFuture<'a, ()> {
        Box::pin(self.remove_impl(task_id, delete_data))
    }

    fn magnet_link<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, String> {
        Box::pin(self.magnet_link_impl(task_id))
    }

    fn export_torrent<'a>(
        &'a self,
        task_id: &'a TaskId,
        destination: PathBuf,
    ) -> EngineFuture<'a, ()> {
        Box::pin(self.export_torrent_impl(task_id, destination))
    }

    fn files<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, Vec<FileEntry>> {
        Box::pin(self.files_impl(task_id))
    }

    fn peers<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, Vec<Peer>> {
        Box::pin(self.peers_impl(task_id))
    }

    fn ban_peer<'a>(&'a self, ip: &'a str) -> EngineFuture<'a, Vec<String>> {
        Box::pin(self.ban_peer_impl(ip))
    }

    fn unban_peer<'a>(&'a self, ip: &'a str) -> EngineFuture<'a, Vec<String>> {
        Box::pin(self.unban_peer_impl(ip))
    }

    fn list_bans(&self) -> EngineFuture<'_, Vec<String>> {
        Box::pin(self.list_bans_impl())
    }

    fn bans_file(&self) -> EngineFuture<'_, PathBuf> {
        Box::pin(self.bans_file_impl())
    }

    fn set_ipfilter_file(&self, path: Option<PathBuf>) -> EngineFuture<'_, usize> {
        Box::pin(self.set_ipfilter_file_impl(path))
    }

    fn ipfilter_count(&self) -> EngineFuture<'_, usize> {
        Box::pin(self.ipfilter_count_impl())
    }

    fn set_selection<'a>(
        &'a self,
        task_id: &'a TaskId,
        selection: FileSelection,
    ) -> EngineFuture<'a, ()> {
        Box::pin(self.set_selection_impl(task_id, selection))
    }

    fn set_session_limits(&self, limits: SessionLimits) -> EngineFuture<'_, ()> {
        Box::pin(self.set_session_limits_impl(limits))
    }

    fn snapshot(&self) -> EngineFuture<'_, Snapshot> {
        Box::pin(self.snapshot_impl(None))
    }

    fn subscribe(&self) -> EventStream {
        self.bus.subscribe()
    }

    fn shutdown(&self) -> EngineFuture<'_, ()> {
        Box::pin(self.shutdown_impl())
    }

    fn queue_move<'a>(&'a self, _task_id: &'a TaskId, _position: u32) -> EngineFuture<'a, ()> {
        Box::pin(async { Err(EngineError::not_implemented("queue_move")) })
    }

    fn set_torrent_limits<'a>(
        &'a self,
        task_id: &'a TaskId,
        limits: TorrentLimits,
    ) -> EngineFuture<'a, ()> {
        Box::pin(self.set_torrent_limits_impl(task_id, limits))
    }

    fn set_trackers<'a>(
        &'a self,
        task_id: &'a TaskId,
        trackers: Vec<Tracker>,
    ) -> EngineFuture<'a, ()> {
        Box::pin(self.set_trackers_impl(task_id, trackers))
    }

    fn set_file_priorities<'a>(
        &'a self,
        task_id: &'a TaskId,
        priorities: Vec<(u32, u8)>,
    ) -> EngineFuture<'a, ()> {
        Box::pin(self.set_file_priorities_impl(task_id, priorities))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::BackendStatus;
    use crate::fake::{AddBehaviour, FakeBackend, MoveBehaviour};
    use crate::test_support::temp_dir;
    use crate::{EngineState, FileEntry, TorrentKey};
    use std::sync::Arc;
    use tokio::sync::Notify;

    /// Next non-activity event: activity entries share the stream but
    /// these tests assert the lifecycle events themselves.
    async fn next_event(events: &mut crate::EventStream) -> crate::EngineEvent {
        loop {
            let event = events.recv().await.expect("event");
            if !matches!(event.kind, EngineEventKind::ActivityChanged { .. }) {
                return event;
            }
        }
    }

    fn key(byte: u8) -> TorrentKey {
        TorrentKey::from_v1([byte; 20])
    }

    fn magnet() -> AddInput {
        AddInput::Magnet("magnet:?xt=urn:btih:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned())
    }

    fn options(dir: &std::path::Path) -> AddOptions {
        AddOptions::at(dir.join("downloads"))
    }

    async fn service(dir: &std::path::Path, backend: FakeBackend) -> EngineService<FakeBackend> {
        EngineService::open(backend, dir, SessionLimits::unlimited())
            .await
            .expect("open")
    }

    fn file(index: u32, name: &str, size: u64) -> FileEntry {
        FileEntry {
            index,
            path: name.to_owned(),
            size,
            selected: true,
            priority: 4,
            downloaded: 0,
            pieces: Vec::new(),
        }
    }

    #[tokio::test]
    async fn ip_bans_are_applied_persisted_and_reapplied_at_startup() {
        let dir = temp_dir("engine-ip-bans");
        let engine = service(&dir, FakeBackend::new(key(40))).await;
        assert!(engine.list_bans().await.expect("empty list").is_empty());

        let list = engine.ban_peer("203.0.113.7").await.expect("ban v4");
        assert_eq!(list, vec!["203.0.113.7"]);
        // The mapped spelling is the same ban, not a second one.
        let list = engine
            .ban_peer("::ffff:203.0.113.7")
            .await
            .expect("duplicate ban");
        assert_eq!(list, vec!["203.0.113.7"]);
        let list = engine.ban_peer("2001:db8::1").await.expect("ban v6");
        assert_eq!(list, vec!["203.0.113.7", "2001:db8::1"]);
        assert_eq!(
            engine.backend().ip_filter().len(),
            2,
            "the session filter carries both bans"
        );
        assert!(engine.ban_peer("not-an-ip").await.is_err());
        assert!(engine.ban_peer("0.0.0.0").await.is_err());

        let snapshot = engine.snapshot().await.expect("snapshot");
        assert!(
            snapshot
                .activity
                .iter()
                .any(|entry| entry.message == "Zbanowano IP 203.0.113.7"),
            "a manual ban lands in the activity log: {:?}",
            snapshot.activity
        );
        engine.shutdown().await.expect("shutdown");
        drop(engine);

        // A fresh service on the same state dir reapplies the filter
        // before any task is restored.
        let engine = service(&dir, FakeBackend::new(key(40))).await;
        assert_eq!(
            engine.list_bans().await.expect("restored list"),
            vec!["203.0.113.7", "2001:db8::1"]
        );
        assert_eq!(engine.backend().ip_filter().len(), 2);

        let list = engine.unban_peer("203.0.113.7").await.expect("unban");
        assert_eq!(list, vec!["2001:db8::1"]);
        assert_eq!(engine.backend().ip_filter().len(), 1);
        let list = engine
            .unban_peer("203.0.113.7")
            .await
            .expect("unban again is a no-op");
        assert_eq!(list, vec!["2001:db8::1"]);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_hand_edit_of_bans_txt_applies_on_the_next_snapshot() {
        let dir = temp_dir("engine-bans-hand-edit");
        let engine = service(&dir, FakeBackend::new(key(41))).await;
        engine.ban_peer("203.0.113.7").await.expect("ban");

        // The user replaces the file by hand: old ban gone, new one in,
        // one broken line that must be skipped and reported.
        std::fs::write(
            dir.join("bans.txt"),
            "# moje\n198.51.100.23\nto-nie-ip\n",
        )
        .expect("hand edit");
        let snapshot = engine.snapshot().await.expect("snapshot reloads");
        assert_eq!(
            engine.list_bans().await.expect("list"),
            vec!["198.51.100.23"]
        );
        assert_eq!(engine.backend().ip_filter().len(), 1);
        assert!(
            snapshot
                .activity
                .iter()
                .any(|entry| entry.message.contains("bans.txt")
                    && entry.message.contains("to-nie-ip")),
            "the broken line is reported: {:?}",
            snapshot.activity
        );
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn ipfilter_ranges_join_bans_in_one_filter_and_reload() {
        let dir = temp_dir("engine-ipfilter");
        let engine = service(&dir, FakeBackend::new(key(42))).await;
        engine.ban_peer("203.0.113.7").await.expect("ban");

        let path = dir.join("ipfilter.dat");
        std::fs::write(
            &path,
            "010.000.000.000 - 010.255.255.255 , 000 , LAN-ish\n\
             192.168.000.000 - 192.168.255.255 , 127 , trusted\n",
        )
        .expect("write ipfilter");
        let count = engine
            .set_ipfilter_file(Some(path.clone()))
            .await
            .expect("set ipfilter");
        assert_eq!(count, 1, "only the level below 127 blocks");
        assert_eq!(
            engine.backend().ip_filter().len(),
            2,
            "one ban plus one range in a single filter"
        );

        // Editing the file applies on the next snapshot poll.
        std::fs::write(
            &path,
            "010.000.000.000 - 010.255.255.255 , 000 , a\n\
             172.016.000.000 - 172.031.255.255 , 000 , b\n",
        )
        .expect("hand edit");
        engine.snapshot().await.expect("snapshot reloads");
        assert_eq!(engine.ipfilter_count().await.expect("count"), 2);
        assert_eq!(engine.backend().ip_filter().len(), 3);

        let count = engine.set_ipfilter_file(None).await.expect("clear");
        assert_eq!(count, 0);
        assert_eq!(engine.backend().ip_filter().len(), 1, "the ban stays");
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detached_payload_roots_are_deleted_and_escapes_refused() {
        let dir = temp_dir("engine-detached-delete");
        let save = dir.join("downloads");
        let root = save.join("Film");
        std::fs::create_dir_all(&root).expect("root dir");
        std::fs::write(root.join("film.mkv"), b"x").expect("payload");
        std::fs::write(save.join("keep.txt"), b"x").expect("neighbour");

        delete_payload_roots(
            &save.to_string_lossy(),
            &[file(0, "Film/film.mkv", 1)],
        )
        .expect("delete roots");
        assert!(!root.exists(), "payload root deleted");
        assert!(save.join("keep.txt").exists(), "neighbour untouched");

        let escape = delete_payload_roots(
            &save.to_string_lossy(),
            &[file(0, "../outside.mkv", 1)],
        );
        assert!(escape.is_err(), "dot-dot root refused");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn awaiting_selection(total: u64) -> BackendStatus {
        BackendStatus {
            name: None,
            state: EngineState::AwaitingSelection,
            paused: false,
            error: None,
            downloaded_bytes: 0,
            uploaded_bytes: 0,
            download_rate: 0,
            upload_rate: 0,
            peers: 0,
            seeds: 0,
            leechers: 0,
            total_bytes: total,
            wanted_bytes: 0,
            wanted_done_bytes: 0,
            piece_count: 0,
            piece_length: 0,
        }
    }

    #[tokio::test]
    async fn a_preview_never_creates_a_task_and_is_reused() {
        let dir = temp_dir("engine-preview-start");
        let backend = FakeBackend::new(key(30));
        backend.set_files(vec![file(0, "a.bin", 10), file(1, "b.bin", 20)]);
        backend.set_status(Some(awaiting_selection(30)));
        let engine = service(&dir, backend).await;

        let PreviewStart::Started(preview_id) = engine
            .start_preview(magnet(), dir.join("downloads"))
            .await
            .expect("preview")
        else {
            panic!("expected a new preview");
        };
        assert!(
            engine.snapshot().await.expect("snapshot").tasks.is_empty(),
            "a preview must not be stored as a task"
        );
        let request = engine.backend().last_add_request().expect("add request");
        assert!(
            request.selected.is_empty(),
            "a preview must not select files"
        );
        assert!(!request.paused, "a paused preview would stop metadata");

        let PreviewStart::Reuse(same) = engine
            .start_preview(magnet(), dir.join("other"))
            .await
            .expect("second preview")
        else {
            panic!("expected the running preview to be reused");
        };
        assert_eq!(same, preview_id);
        assert_eq!(
            engine.backend().count_calls("add"),
            1,
            "the same torrent must not be added twice"
        );

        let status = engine.preview_status(&preview_id).await.expect("status");
        assert_eq!(status.files.len(), 2);
        assert_eq!(status.total_bytes, 30);
        assert_eq!(status.downloaded_bytes, 0);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn committing_a_preview_keeps_the_choice_without_a_second_add() {
        let dir = temp_dir("engine-preview-commit");
        let backend = FakeBackend::new(key(31));
        backend.set_files(vec![file(0, "a.bin", 10), file(1, "b.bin", 20)]);
        backend.set_status(Some(awaiting_selection(30)));
        let engine = service(&dir, backend).await;
        let PreviewStart::Started(preview_id) = engine
            .start_preview(magnet(), dir.join("downloads"))
            .await
            .expect("preview")
        else {
            panic!("expected a new preview");
        };
        let advanced = AdvancedOptions {
            super_seeding: true,
            sequential: false,
            disable_pex: true,
            disable_dht: true,
        };
        let limits = TorrentLimits::new(256 * 1024, 64 * 1024).expect("limits");

        let outcome = engine
            .commit_preview(
                &preview_id,
                CommitOptions {
                    save_path: Some(dir.join("elsewhere")),
                    selected: vec![1],
                    paused: true,
                    advanced,
                    trackers: None,
                    limits,
                },
            )
            .await
            .expect("commit");
        assert_eq!(outcome.task_id, preview_id);
        assert_eq!(
            engine.backend().count_calls("add"),
            1,
            "commit must adopt the handle instead of adding it again"
        );
        assert_eq!(engine.backend().selection(), vec![1]);
        assert_eq!(engine.backend().advanced(), advanced);
        assert_eq!(
            engine.backend().torrent_limits(),
            limits,
            "dialog limits must reach the handle at commit"
        );
        assert_eq!(engine.backend().count_calls("pause"), 1);

        let records = engine.registry.records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].task_id, preview_id);
        assert_eq!(records[0].selected_files, vec![1]);
        assert_eq!(records[0].advanced, advanced);
        assert_eq!(records[0].limits, limits);
        assert!(records[0].paused);
        assert_eq!(
            records[0].save_path,
            dir.join("elsewhere").to_string_lossy().into_owned()
        );

        let snapshot = engine.snapshot().await.expect("snapshot");
        assert_eq!(snapshot.tasks.len(), 1);
        assert_eq!(snapshot.tasks[0].task_id, preview_id);
        assert!(snapshot.tasks[0].paused);
        assert_eq!(snapshot.tasks[0].limits, limits);
        assert!(
            engine.preview_status(&preview_id).await.is_err(),
            "a committed preview is no longer a preview"
        );
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn committing_a_torrent_file_preview_keeps_its_own_copy() {
        let dir = temp_dir("engine-preview-torrent-copy");
        // The shell stages a picked `.torrent` in a temp file and deletes it
        // after the add; the record must not point at that path.
        let staged = dir.join("staged.torrent");
        std::fs::write(&staged, b"fake torrent bytes").expect("staged torrent");
        let backend = FakeBackend::new(key(38));
        backend.set_files(vec![file(0, "a.bin", 10)]);
        backend.set_status(Some(awaiting_selection(10)));
        let engine = service(&dir, backend).await;
        let PreviewStart::Started(preview_id) = engine
            .start_preview(AddInput::TorrentFile(staged.clone()), dir.join("downloads"))
            .await
            .expect("preview")
        else {
            panic!("expected a new preview");
        };
        // The shell deletes the staged temp file once the preview starts.
        std::fs::remove_file(&staged).expect("delete staged torrent");

        engine
            .commit_preview(
                &preview_id,
                CommitOptions {
                    save_path: None,
                    selected: vec![0],
                    paused: false,
                    advanced: AdvancedOptions::default(),
                    trackers: None,
                    limits: TorrentLimits::default(),
                },
            )
            .await
            .expect("commit");

        let record = engine.registry.record(&preview_id).expect("record");
        let TorrentSource::TorrentFile(stored) = &record.source else {
            panic!("expected a torrent file source, got {:?}", record.source);
        };
        assert_ne!(
            stored,
            &staged.to_string_lossy().into_owned(),
            "the record must not point at the staged temp file"
        );
        assert!(
            std::path::Path::new(stored).exists(),
            "the state copy must exist for the next restart"
        );
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn restore_heals_a_record_whose_torrent_file_is_gone() {
        let dir = temp_dir("engine-restore-heal");
        let staged = dir.join("staged.torrent");
        std::fs::write(&staged, b"fake torrent bytes").expect("staged torrent");
        let task_id = {
            let backend = FakeBackend::new(key(39));
            let engine = service(&dir, backend).await;
            let outcome = engine
                .add(AddInput::TorrentFile(staged), options(&dir))
                .await
                .expect("add");
            engine.shutdown().await.expect("shutdown");
            outcome.task_id
        };
        // Simulate a record written before the preview commit kept its copy:
        // the stored source file disappears before the next start.
        let copy = dir.join("torrents").join(format!("{task_id}.torrent"));
        std::fs::remove_file(&copy).expect("remove state copy");

        let backend = FakeBackend::new(key(39));
        let engine = service(&dir, backend).await;
        assert!(engine.restore().await.is_empty(), "restore must heal");
        let request = engine
            .backend()
            .last_add_request()
            .expect("restore request");
        assert!(
            matches!(&request.source, TorrentSource::Magnet(uri) if uri.contains("btih:")),
            "a missing torrent file must re-attach by magnet, got {:?}",
            request.source
        );
        let record = engine.registry.record(&task_id).expect("record");
        assert!(
            matches!(record.source, TorrentSource::Magnet(_)),
            "the healed source must be persisted"
        );
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn cancelling_a_preview_leaves_no_record() {
        let dir = temp_dir("engine-preview-cancel");
        let backend = FakeBackend::new(key(32));
        backend.set_files(vec![file(0, "a.bin", 10)]);
        backend.set_status(Some(awaiting_selection(10)));
        let engine = service(&dir, backend).await;
        let PreviewStart::Started(preview_id) = engine
            .start_preview(magnet(), dir.join("downloads"))
            .await
            .expect("preview")
        else {
            panic!("expected a new preview");
        };

        engine
            .cancel_preview(&preview_id)
            .await
            .expect("cancel preview");
        assert_eq!(engine.backend().count_calls("cancel_add"), 1);
        assert!(engine.snapshot().await.expect("snapshot").tasks.is_empty());
        assert!(engine.registry.records().is_empty());
        assert!(matches!(
            engine.preview_status(&preview_id).await,
            Err(EngineError::NotFound { .. })
        ));
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn preview_alerts_do_not_reach_task_subscribers() {
        let dir = temp_dir("engine-preview-events");
        let backend = FakeBackend::new(key(33));
        backend.set_files(vec![file(0, "a.bin", 10)]);
        backend.set_status(Some(awaiting_selection(10)));
        let engine = service(&dir, backend).await;
        let PreviewStart::Started(preview_id) = engine
            .start_preview(magnet(), dir.join("downloads"))
            .await
            .expect("preview")
        else {
            panic!("expected a new preview");
        };
        let before = engine.snapshot().await.expect("snapshot").sequence;

        engine.backend().emit(BackendEvent::MetadataReceived {
            task_id: preview_id.clone(),
            files: vec![file(0, "a.bin", 10)],
        });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let after = engine.snapshot().await.expect("snapshot").sequence;
        assert_eq!(
            after, before,
            "a preview alert must not be published as a task event"
        );
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn shutdown_cancels_previews_before_the_backend() {
        let dir = temp_dir("engine-preview-shutdown");
        let backend = FakeBackend::new(key(34));
        backend.set_files(vec![file(0, "a.bin", 10)]);
        backend.set_status(Some(awaiting_selection(10)));
        let engine = service(&dir, backend).await;
        let PreviewStart::Started(_) = engine
            .start_preview(magnet(), dir.join("downloads"))
            .await
            .expect("preview")
        else {
            panic!("expected a new preview");
        };

        engine.shutdown().await.expect("shutdown");
        assert_eq!(engine.backend().count_calls("cancel_add"), 1);
        assert!(engine.backend().is_shutdown());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_add_persists_the_selection_and_pause_before_the_engine() {
        let dir = temp_dir("engine-add-plan");
        let backend = FakeBackend::new(key(35));
        let engine = service(&dir, backend).await;
        let advanced = AdvancedOptions {
            super_seeding: true,
            sequential: false,
            disable_pex: false,
            disable_dht: true,
        };
        let outcome = engine
            .add(
                magnet(),
                AddOptions {
                    save_path: dir.join("downloads"),
                    selected: vec![1],
                    paused: true,
                    advanced,
                },
            )
            .await
            .expect("add");

        let request = engine.backend().last_add_request().expect("add request");
        assert_eq!(request.selected, vec![1]);
        assert!(request.paused);
        assert_eq!(request.advanced, advanced);
        let record = engine.registry.record(&outcome.task_id).expect("record");
        assert_eq!(record.selected_files, vec![1]);
        assert!(record.paused);
        assert_eq!(record.advanced, advanced);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn restore_reapplies_saved_advanced_options() {
        let dir = temp_dir("engine-restore-advanced");
        let advanced = AdvancedOptions {
            super_seeding: true,
            sequential: false,
            disable_pex: true,
            disable_dht: false,
        };
        {
            let backend = FakeBackend::new(key(36));
            let engine = service(&dir, backend).await;
            engine
                .add(
                    magnet(),
                    AddOptions {
                        save_path: dir.join("downloads"),
                        selected: vec![1],
                        paused: false,
                        advanced,
                    },
                )
                .await
                .expect("add");
            engine.shutdown().await.expect("shutdown");
        }

        let backend = FakeBackend::new(key(36));
        let engine = service(&dir, backend).await;
        assert!(engine.restore().await.is_empty());
        let request = engine
            .backend()
            .last_add_request()
            .expect("restore request");
        assert_eq!(request.advanced, advanced);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn per_torrent_limits_are_forwarded_persisted_and_restored() {
        let dir = temp_dir("engine-torrent-limits");
        let limits = TorrentLimits::new(65_536, 0).expect("valid limits");
        let task_id = {
            let backend = FakeBackend::new(key(37));
            let engine = service(&dir, backend).await;
            let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
            engine
                .set_torrent_limits(&outcome.task_id, limits)
                .await
                .expect("set limits");
            assert_eq!(engine.backend().torrent_limits(), limits);
            assert_eq!(
                engine.snapshot().await.expect("snapshot").tasks[0].limits,
                limits
            );
            engine.shutdown().await.expect("shutdown");
            outcome.task_id
        };

        let backend = FakeBackend::new(key(37));
        let engine = service(&dir, backend).await;
        assert!(engine.restore().await.is_empty());
        let request = engine
            .backend()
            .last_add_request()
            .expect("restore request");
        assert_eq!(request.limits, limits);
        assert_eq!(
            engine
                .snapshot()
                .await
                .expect("snapshot")
                .tasks
                .iter()
                .find(|task| task.task_id == task_id)
                .expect("restored task")
                .limits,
            limits
        );
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn preview_trackers_can_be_edited_and_survive_restore() {
        let dir = temp_dir("engine-trackers");
        let source = vec![
            Tracker::new("udp://source.example:6969/announce", 0),
            Tracker::new("https://fallback.example/announce", 2),
        ];
        let edited = vec![Tracker::new("udp://edited.example:6969/announce", 0)];
        let task_id = {
            let backend = FakeBackend::new(key(38));
            backend.set_source_trackers(source.clone());
            backend.set_files(vec![file(0, "a.bin", 10)]);
            backend.set_status(Some(awaiting_selection(10)));
            let engine = service(&dir, backend).await;
            let PreviewStart::Started(preview_id) = engine
                .start_preview(magnet(), dir.join("downloads"))
                .await
                .expect("preview")
            else {
                panic!("expected a new preview");
            };
            assert_eq!(
                engine
                    .preview_status(&preview_id)
                    .await
                    .expect("preview status")
                    .trackers,
                source,
                "the dialog must see the source trackers before editing"
            );
            let outcome = engine
                .commit_preview(
                    &preview_id,
                    CommitOptions {
                        save_path: None,
                        selected: vec![0],
                        paused: false,
                        advanced: AdvancedOptions::default(),
                        trackers: Some(edited.clone()),
                        limits: TorrentLimits::default(),
                    },
                )
                .await
                .expect("commit");
            assert_eq!(engine.backend().trackers(), edited);
            assert_eq!(
                engine
                    .registry
                    .record(&outcome.task_id)
                    .expect("record")
                    .trackers,
                Some(edited.clone())
            );
            engine.shutdown().await.expect("shutdown");
            outcome.task_id
        };

        let backend = FakeBackend::new(key(38));
        let engine = service(&dir, backend).await;
        assert!(engine.restore().await.is_empty());
        let request = engine
            .backend()
            .last_add_request()
            .expect("restore request");
        assert_eq!(request.trackers, Some(edited.clone()));
        let task = engine
            .snapshot()
            .await
            .expect("snapshot")
            .tasks
            .into_iter()
            .find(|task| task.task_id == task_id)
            .expect("restored task");
        assert_eq!(task.trackers, edited);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn cancel_add_drops_a_task_the_engine_accepted_before_any_payload() {
        let dir = temp_dir("engine-cancel-accepted");
        let backend = FakeBackend::new(key(14));
        let engine = service(&dir, backend).await;
        let mut events = engine.subscribe();
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
        let _ = next_event(&mut events).await;

        engine
            .cancel_add(&outcome.task_id)
            .await
            .expect("cancel an accepted task");
        assert!(engine.snapshot().await.expect("snapshot").tasks.is_empty());
        assert_eq!(engine.backend().count_calls("cancel_add"), 1);

        let event = next_event(&mut events).await;
        assert_eq!(
            event.kind,
            EngineEventKind::TaskRemoved {
                task_id: outcome.task_id.clone()
            }
        );
        // The record is gone, so a second cancel is a plain not-found.
        assert!(matches!(
            engine.cancel_add(&outcome.task_id).await,
            Err(EngineError::NotFound { .. })
        ));
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn cancel_add_refuses_to_drop_a_task_that_already_downloaded_payload() {
        let dir = temp_dir("engine-cancel-payload");
        let backend = FakeBackend::new(key(15));
        backend.set_status(Some(BackendStatus {
            name: None,
            state: EngineState::Downloading,
            paused: false,
            error: None,
            downloaded_bytes: 4096,
            uploaded_bytes: 0,
            download_rate: 0,
            upload_rate: 0,
            peers: 0,
            seeds: 0,
            leechers: 0,
            total_bytes: 1_000_000,
            wanted_bytes: 1_000_000,
            wanted_done_bytes: 4096,
            piece_count: 0,
            piece_length: 0,
        }));
        let engine = service(&dir, backend).await;
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");

        match engine.cancel_add(&outcome.task_id).await {
            Err(EngineError::InvalidState { operation, .. }) => {
                assert_eq!(operation, "cancel_add")
            }
            other => panic!("expected an invalid-state error, got {other:?}"),
        }
        assert_eq!(engine.backend().count_calls("cancel_add"), 0);
        assert_eq!(engine.snapshot().await.expect("snapshot").tasks.len(), 1);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_snapshot_reports_the_sequence_from_before_it_collected_tasks() {
        let dir = temp_dir("engine-snapshot-sequence");
        let backend = FakeBackend::new(key(16));
        let engine = service(&dir, backend).await;
        let mut events = engine.subscribe();
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
        let _ = next_event(&mut events).await;

        // The notification is published while the snapshot is collecting.
        engine
            .backend()
            .emit_on_next_status(BackendEvent::MetadataReceived {
                task_id: outcome.task_id.clone(),
                files: vec![file(0, "a.bin", 10)],
            });
        let snapshot = engine.snapshot().await.expect("snapshot");
        // TaskAdded plus its activity entry precede the snapshot.
        assert_eq!(
            snapshot.sequence, 2,
            "an event published during collection must be after this snapshot"
        );

        let event = next_event(&mut events).await;
        assert_eq!(event.sequence, 3);
        assert!(snapshot.sequence < event.sequence);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_seeding_task_reports_zero_download_rate_but_keeps_upload() {
        let dir = temp_dir("engine-seeding-rate");
        let backend = FakeBackend::new(key(17));
        let mut status = awaiting_selection(1_000);
        status.state = EngineState::Seeding;
        // libtorrent's trailing average still shows the last download
        // speed after completion; the snapshot must not repeat it.
        status.download_rate = 5_000_000;
        status.upload_rate = 123_456;
        backend.set_status(Some(status));
        let engine = service(&dir, backend).await;
        engine.add(magnet(), options(&dir)).await.expect("add");

        let snapshot = engine.snapshot().await.expect("snapshot");
        assert_eq!(snapshot.tasks[0].download_rate, 0);
        assert_eq!(snapshot.tasks[0].upload_rate, 123_456);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_metadata_notification_from_the_engine_reaches_subscribers() {
        let dir = temp_dir("engine-metadata");
        let backend = FakeBackend::new(key(9));
        let engine = service(&dir, backend).await;
        let mut events = engine.subscribe();
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
        let _ = next_event(&mut events).await;

        let files = vec![file(0, "a.bin", 10), file(1, "b.bin", 20)];
        engine.backend().emit(BackendEvent::MetadataReceived {
            task_id: outcome.task_id.clone(),
            files: files.clone(),
        });

        let event =
            tokio::time::timeout(std::time::Duration::from_secs(5), next_event(&mut events))
                .await
                .expect("no metadata event");
        assert_eq!(
            event.kind,
            EngineEventKind::MetadataReceived {
                task_id: outcome.task_id.clone(),
                files,
            }
        );
        assert_eq!(event.sequence, 3);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_engine_error_becomes_a_task_error_event() {
        let dir = temp_dir("engine-error-event");
        let backend = FakeBackend::new(key(11));
        let engine = service(&dir, backend).await;
        let mut events = engine.subscribe();
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
        let _ = next_event(&mut events).await;

        engine.backend().emit(BackendEvent::TorrentError {
            task_id: outcome.task_id.clone(),
            message: "tracker rejected the request".to_owned(),
        });

        let event =
            tokio::time::timeout(std::time::Duration::from_secs(5), next_event(&mut events))
                .await
                .expect("no error event");
        assert_eq!(
            event.kind,
            EngineEventKind::TaskError {
                task_id: outcome.task_id.clone(),
                message: "tracker rejected the request".to_owned(),
            }
        );
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn tracker_alerts_merge_into_the_snapshot_and_prune_on_edit() {
        use crate::dto::{TrackerState, TrackerStatusUpdate, TrackerUpdateKind};

        let dir = temp_dir("engine-tracker-status");
        let backend = FakeBackend::new(key(41));
        let engine = service(&dir, backend).await;
        let mut events = engine.subscribe();
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
        let _ = next_event(&mut events).await;
        let url = "udp://tracker.example:1337/announce".to_owned();

        engine.backend().emit(BackendEvent::TrackerStatus {
            task_id: outcome.task_id.clone(),
            update: TrackerStatusUpdate {
                url: url.clone(),
                kind: TrackerUpdateKind::Reply { peers: 42 },
                updated_at: 100,
            },
        });
        let event =
            tokio::time::timeout(std::time::Duration::from_secs(5), next_event(&mut events))
                .await
                .expect("no tracker event");
        assert!(matches!(
            event.kind,
            EngineEventKind::TrackerStatusChanged { .. }
        ));

        engine.backend().emit(BackendEvent::TrackerStatus {
            task_id: outcome.task_id.clone(),
            update: TrackerStatusUpdate {
                url: url.clone(),
                kind: TrackerUpdateKind::Scrape {
                    seeds: 12,
                    leechers: 50,
                },
                updated_at: 110,
            },
        });
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), next_event(&mut events))
            .await
            .expect("no scrape event");

        let snapshot = engine.snapshot().await.expect("snapshot");
        let statuses = &snapshot.tasks[0].tracker_statuses;
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].state, TrackerState::Working);
        assert_eq!(statuses[0].peers, Some(42));
        assert_eq!(statuses[0].seeds, Some(12));
        assert_eq!(statuses[0].leechers, Some(50));

        // Removing the tracker from the list drops its status too.
        engine
            .set_trackers(
                &outcome.task_id,
                vec![Tracker::new("udp://other.example:6969/announce", 0)],
            )
            .await
            .expect("set trackers");
        let snapshot = engine.snapshot().await.expect("snapshot");
        assert!(snapshot.tasks[0].tracker_statuses.is_empty());
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_file_selection_is_persisted_for_the_next_start() {
        let dir = temp_dir("engine-selection");
        let backend = FakeBackend::new(key(12));
        backend.set_files(vec![file(0, "a.bin", 10), file(1, "b.bin", 20)]);
        let engine = service(&dir, backend).await;
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");

        engine
            .set_selection(&outcome.task_id, FileSelection { selected: vec![1] })
            .await
            .expect("set selection");
        assert_eq!(engine.backend().selection(), vec![1]);
        engine.shutdown().await.expect("shutdown");

        let registry = TaskRegistry::open(&dir).expect("reopen");
        let record = registry
            .records()
            .into_iter()
            .find(|record| record.task_id == outcome.task_id)
            .expect("stored record");
        assert_eq!(record.selected_files, vec![1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn add_creates_a_task_and_emits_a_sequenced_event() {
        let dir = temp_dir("engine-add");
        let backend = FakeBackend::new(key(1));
        let engine = service(&dir, backend).await;
        let mut events = engine.subscribe();

        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
        assert!(!outcome.is_duplicate);

        let event = next_event(&mut events).await;
        assert_eq!(event.sequence, 1);
        assert_eq!(
            event.kind,
            EngineEventKind::TaskAdded {
                task_id: outcome.task_id.clone(),
                duplicate: false
            }
        );

        let snapshot = engine.snapshot().await.expect("snapshot");
        assert_eq!(snapshot.activity.len(), 1);
        assert_eq!(snapshot.activity[0].message, "Dodano zadanie");
        assert_eq!(snapshot.tasks.len(), 1);
        assert_eq!(snapshot.tasks[0].task_id, outcome.task_id);
        // TaskAdded plus its activity entry.
        assert_eq!(snapshot.sequence, 2);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_duplicate_add_returns_the_existing_task_and_skips_the_backend() {
        let dir = temp_dir("engine-duplicate");
        let backend = FakeBackend::new(key(2));
        let engine = service(&dir, backend).await;
        engine.backend().clear_calls();
        let mut events = engine.subscribe();

        let first = engine.add(magnet(), options(&dir)).await.expect("first");
        let second = engine.add(magnet(), options(&dir)).await.expect("second");

        assert_eq!(first.task_id, second.task_id);
        assert!(!first.is_duplicate);
        assert!(second.is_duplicate);
        assert_eq!(engine.backend().count_calls("add"), 1);
        assert_eq!(engine.snapshot().await.expect("snapshot").tasks.len(), 1);

        let duplicate_event = next_event(&mut events).await;
        assert_eq!(
            duplicate_event.kind,
            EngineEventKind::TaskAdded {
                task_id: first.task_id.clone(),
                duplicate: false
            }
        );
        let second_event = next_event(&mut events).await;
        assert_eq!(
            second_event.kind,
            EngineEventKind::TaskAdded {
                task_id: first.task_id.clone(),
                duplicate: true
            }
        );
        // Each TaskAdded is followed by its activity entry.
        assert_eq!(second_event.sequence, duplicate_event.sequence + 2);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_failed_add_leaves_no_task_and_the_next_add_succeeds() {
        let dir = temp_dir("engine-add-failure");
        let backend = FakeBackend::new(key(3));
        backend.set_add_behaviour(AddBehaviour::Fail("no space left".to_owned()));
        let engine = service(&dir, backend).await;
        let mut events = engine.subscribe();

        match engine.add(magnet(), options(&dir)).await {
            Err(EngineError::Engine { message }) => assert!(message.contains("no space")),
            other => panic!("expected an engine error, got {other:?}"),
        }
        assert!(engine.snapshot().await.expect("snapshot").tasks.is_empty());

        engine.backend().set_add_behaviour(AddBehaviour::Ok);
        let outcome = engine.add(magnet(), options(&dir)).await.expect("retry");
        assert!(!outcome.is_duplicate);
        assert_eq!(engine.snapshot().await.expect("snapshot").tasks.len(), 1);

        // Only the successful add produced an event.
        let event = next_event(&mut events).await;
        assert_eq!(
            event.kind,
            EngineEventKind::TaskAdded {
                task_id: outcome.task_id,
                duplicate: false
            }
        );
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_rejected_input_never_reaches_the_registry() {
        let dir = temp_dir("engine-bad-input");
        let backend = FakeBackend::new(key(4));
        let engine = service(&dir, backend).await;
        let empty = AddInput::Magnet("   ".to_owned());

        match engine.add(empty, options(&dir)).await {
            Err(EngineError::InvalidInput { field, .. }) => assert_eq!(field, "magnet"),
            other => panic!("expected invalid input, got {other:?}"),
        }
        assert!(engine.snapshot().await.expect("snapshot").tasks.is_empty());
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn cancel_add_removes_a_pending_task() {
        let dir = temp_dir("engine-cancel");
        let started = Arc::new(Notify::new());
        let gate = Arc::new(Notify::new());
        let backend = FakeBackend::new(key(5));
        backend.set_add_behaviour(AddBehaviour::Blocked {
            started: Arc::clone(&started),
            gate: Arc::clone(&gate),
        });
        let engine = Arc::new(service(&dir, backend).await);

        let add_engine = Arc::clone(&engine);
        let add_dir = dir.clone();
        let pending = tokio::spawn(async move {
            add_engine
                .add(
                    AddInput::Magnet("magnet:?xt=urn:btih:bbbb".to_owned()),
                    AddOptions::at(add_dir.clone()),
                )
                .await
        });

        started.notified().await;
        let task_id = engine
            .snapshot()
            .await
            .expect("snapshot")
            .tasks
            .first()
            .expect("the add is recorded while pending")
            .task_id
            .clone();
        assert!(engine.registry_is_adding(&task_id));

        engine.cancel_add(&task_id).await.expect("cancel");
        assert_eq!(engine.backend().count_calls("cancel_add"), 1);
        assert!(engine.snapshot().await.expect("snapshot").tasks.is_empty());

        // The engine still completes the add it was given; the service must
        // report that the task no longer exists instead of resurrecting it.
        gate.notify_one();
        match pending.await.expect("join") {
            Err(EngineError::InvalidState { operation, .. }) => assert_eq!(operation, "add"),
            other => panic!("expected an invalid-state error, got {other:?}"),
        }
        assert!(engine.snapshot().await.expect("snapshot").tasks.is_empty());
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn cancelling_an_unknown_task_is_not_found() {
        let dir = temp_dir("engine-cancel-late");
        let backend = FakeBackend::new(key(6));
        let engine = service(&dir, backend).await;

        match engine
            .cancel_add(&TaskId::generate().expect("random"))
            .await
        {
            Err(EngineError::NotFound { .. }) => {}
            other => panic!("expected not-found, got {other:?}"),
        }
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn pause_and_resume_are_idempotent_and_survive_a_restart() {
        let dir = temp_dir("engine-pause");
        let backend = FakeBackend::new(key(7));
        backend.set_status(Some(BackendStatus {
            name: None,
            state: EngineState::Downloading,
            paused: false,
            error: None,
            downloaded_bytes: 0,
            uploaded_bytes: 0,
            download_rate: 0,
            upload_rate: 0,
            peers: 0,
            seeds: 0,
            leechers: 0,
            total_bytes: 0,
            wanted_bytes: 0,
            wanted_done_bytes: 0,
            piece_count: 0,
            piece_length: 0,
        }));
        let engine = service(&dir, backend).await;
        engine.backend().clear_calls();
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");

        engine.pause(&outcome.task_id).await.expect("pause");
        engine.pause(&outcome.task_id).await.expect("pause again");
        assert_eq!(engine.backend().count_calls("pause"), 1);
        let snapshot = engine.snapshot().await.expect("snapshot");
        assert_eq!(snapshot.tasks[0].state, TorrentState::Paused);
        assert!(snapshot.tasks[0].paused);
        engine.shutdown().await.expect("shutdown");

        // A new process would see the task restored, along with the intent.
        let restored =
            EngineService::open(FakeBackend::new(key(7)), &dir, SessionLimits::unlimited())
                .await
                .expect("reopen");
        let snapshot = restored.snapshot().await.expect("snapshot");
        assert_eq!(snapshot.tasks.len(), 1);
        assert_eq!(snapshot.tasks[0].state, TorrentState::NotRunning);
        assert!(snapshot.tasks[0].paused, "pause intent must survive");
        assert!(snapshot.tasks[0].files.is_empty());
        restored.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn recheck_and_reannounce_are_forwarded_for_a_known_task() {
        let dir = temp_dir("engine-maintenance");
        let backend = FakeBackend::new(key(39));
        backend.set_files(vec![file(0, "a.bin", 10)]);
        let engine = service(&dir, backend).await;
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
        engine.backend().clear_calls();

        engine.recheck(&outcome.task_id).await.expect("recheck");
        engine
            .reannounce(&outcome.task_id)
            .await
            .expect("reannounce");

        assert_eq!(engine.backend().count_calls("recheck"), 1);
        assert_eq!(engine.backend().count_calls("reannounce"), 1);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn recheck_requires_metadata_before_touching_the_backend() {
        let dir = temp_dir("engine-recheck-metadata");
        let backend = FakeBackend::new(key(40));
        let engine = service(&dir, backend).await;
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
        engine.backend().clear_calls();

        match engine.recheck(&outcome.task_id).await {
            Err(EngineError::InvalidState { operation, .. }) => assert_eq!(operation, "recheck"),
            other => panic!("expected invalid state, got {other:?}"),
        }
        assert_eq!(engine.backend().count_calls("recheck"), 0);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn remove_forwards_the_delete_flag_and_drops_the_record() {
        let dir = temp_dir("engine-remove");
        let backend = FakeBackend::new(key(8));
        let engine = service(&dir, backend).await;
        let mut events = engine.subscribe();
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
        let _ = next_event(&mut events).await;

        engine.remove(&outcome.task_id, true).await.expect("remove");
        assert_eq!(engine.backend().remove_flags(), vec![true]);
        assert!(engine.snapshot().await.expect("snapshot").tasks.is_empty());
        let event = next_event(&mut events).await;
        assert_eq!(
            event.kind,
            EngineEventKind::TaskRemoved {
                task_id: outcome.task_id.clone()
            }
        );

        match engine.remove(&outcome.task_id, false).await {
            Err(EngineError::NotFound { .. }) => {}
            other => panic!("expected not-found, got {other:?}"),
        }
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn files_come_from_the_backend_and_unknown_tasks_fail() {
        let dir = temp_dir("engine-files");
        let backend = FakeBackend::new(key(9));
        backend.set_files(vec![
            file(0, "bundle/file-a.bin", 4_194_304),
            file(1, "bundle/file-b.bin", 2_097_152),
        ]);
        backend.set_status(Some(BackendStatus {
            name: None,
            state: EngineState::DownloadingMetadata,
            paused: false,
            error: None,
            downloaded_bytes: 0,
            uploaded_bytes: 0,
            download_rate: 0,
            upload_rate: 0,
            peers: 0,
            seeds: 0,
            leechers: 0,
            total_bytes: 6_291_456,
            wanted_bytes: 0,
            wanted_done_bytes: 0,
            piece_count: 0,
            piece_length: 0,
        }));
        let engine = service(&dir, backend).await;
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");

        let files = engine.files(&outcome.task_id).await.expect("files");
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].size, 4_194_304);
        // Plain snapshots carry no file lists; the selected task's
        // list arrives through snapshot_for, with the cached name.
        assert!(engine.snapshot().await.expect("snapshot").tasks[0].files.is_empty());
        let selected = engine
            .snapshot_for(Some(&outcome.task_id))
            .await
            .expect("snapshot_for");
        assert_eq!(selected.tasks[0].files.len(), 2);
        assert_eq!(selected.tasks[0].name.as_deref(), Some("bundle"));

        match engine.files(&TaskId::generate().expect("random")).await {
            Err(EngineError::NotFound { .. }) => {}
            other => panic!("expected not-found, got {other:?}"),
        }
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn set_selection_validates_indices_before_touching_the_backend() {
        let dir = temp_dir("engine-selection");
        let backend = FakeBackend::new(key(10));
        backend.set_files(vec![file(0, "a.bin", 1), file(1, "b.bin", 2)]);
        let engine = service(&dir, backend).await;
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");

        engine
            .set_selection(&outcome.task_id, FileSelection { selected: vec![1] })
            .await
            .expect("selection");
        assert_eq!(engine.backend().selection(), vec![1]);

        match engine
            .set_selection(&outcome.task_id, FileSelection { selected: vec![2] })
            .await
        {
            Err(EngineError::InvalidInput { field, .. }) => assert_eq!(field, "selection"),
            other => panic!("expected invalid input, got {other:?}"),
        }
        match engine
            .set_selection(
                &outcome.task_id,
                FileSelection {
                    selected: vec![0, 0],
                },
            )
            .await
        {
            Err(EngineError::InvalidInput { .. }) => {}
            other => panic!("expected invalid input, got {other:?}"),
        }
        // An empty selection is allowed: it means "download nothing".
        engine
            .set_selection(&outcome.task_id, FileSelection { selected: vec![] })
            .await
            .expect("empty selection");
        assert!(engine.backend().selection().is_empty());
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn session_limits_are_forwarded_and_visible_in_the_snapshot() {
        let dir = temp_dir("engine-limits");
        let backend = FakeBackend::new(key(11));
        let engine = service(&dir, backend).await;
        let mut events = engine.subscribe();
        let limits = SessionLimits::new(256 * 1024, 0).expect("valid limits");

        engine.set_session_limits(limits).await.expect("limits");
        assert_eq!(engine.snapshot().await.expect("snapshot").limits, limits);
        assert_eq!(engine.backend().limits(), limits);

        let event = next_event(&mut events).await;
        assert_eq!(event.kind, EngineEventKind::LimitsChanged { limits });
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_lagging_subscriber_learns_how_much_it_missed() {
        let dir = temp_dir("engine-lag");
        let backend = FakeBackend::new(key(12));
        let engine = service(&dir, backend).await;
        let mut events = engine.subscribe();

        for _ in 0..(crate::events::EVENT_CAPACITY + 44) {
            engine
                .set_session_limits(SessionLimits::unlimited())
                .await
                .expect("limits");
        }
        match events.recv().await {
            Err(crate::EventStreamError::Lagged(missed)) => {
                assert!(missed > 0, "lag must report a positive count")
            }
            other => panic!("expected a lag error, got {other:?}"),
        }
        // After a lag, the snapshot is still a complete and consistent view.
        let snapshot = engine.snapshot().await.expect("snapshot");
        assert!(snapshot.sequence >= (crate::events::EVENT_CAPACITY + 44) as u64);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn shutdown_is_idempotent_and_blocks_later_calls() {
        let dir = temp_dir("engine-shutdown");
        let backend = FakeBackend::new(key(13));
        let engine = service(&dir, backend).await;
        let mut events = engine.subscribe();

        engine.shutdown().await.expect("shutdown");
        engine.shutdown().await.expect("shutdown again");
        assert!(engine.backend().is_shutdown());

        let event = next_event(&mut events).await;
        assert_eq!(event.kind, EngineEventKind::Shutdown);
        match events.recv().await {
            Err(crate::EventStreamError::Closed) => {}
            other => panic!("expected a closed stream, got {other:?}"),
        }

        match engine.add(magnet(), options(&dir)).await {
            Err(EngineError::Shutdown) => {}
            other => panic!("expected a shutdown error, got {other:?}"),
        }
        assert!(matches!(
            engine.snapshot().await,
            Err(EngineError::Shutdown)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn relocating_points_at_existing_data_and_rechecks_it() {
        let dir = temp_dir("engine-relocate");
        let backend = FakeBackend::new(key(59));
        backend.set_files(vec![file(0, "bundle/file-a.bin", 10)]);
        let engine = service(&dir, backend).await;
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
        engine.backend().clear_calls();

        // A missing directory is refused before the backend is touched.
        assert!(
            engine
                .relocate_task(&outcome.task_id, dir.join("missing"))
                .await
                .is_err()
        );
        assert_eq!(engine.backend().count_calls("relocate_storage"), 0);

        // Data already at the destination is the point, not a collision.
        let archive = dir.join("archive");
        std::fs::create_dir_all(archive.join("bundle")).expect("archive");
        std::fs::write(archive.join("bundle/file-a.bin"), b"0123456789").expect("data");
        engine
            .relocate_task(&outcome.task_id, archive.clone())
            .await
            .expect("relocate");

        assert_eq!(engine.backend().count_calls("relocate_storage"), 1);
        assert_eq!(
            engine.backend().count_calls("recheck"),
            1,
            "verify found data"
        );
        let snapshot = engine.snapshot().await.expect("snapshot");
        assert_eq!(snapshot.tasks[0].save_path, archive.to_string_lossy());
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn magnet_link_and_torrent_export_carry_hash_and_trackers() {
        let dir = temp_dir("engine-export");
        let backend = FakeBackend::new(key(61));
        backend.set_files(vec![file(0, "bundle/file-a.bin", 10)]);
        let engine = service(&dir, backend).await;
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");

        let link = engine.magnet_link(&outcome.task_id).await.expect("magnet");
        assert!(link.starts_with("magnet:?xt=urn:btih:"), "{link}");
        assert!(link.contains("&dn=bundle"), "{link}");

        let destination = dir.join("export/bundle.torrent");
        engine
            .export_torrent(&outcome.task_id, destination.clone())
            .await
            .expect("export");
        let bytes = std::fs::read(&destination).expect("exported file");
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("4:info"), "{text}");
        assert!(text.contains("4:name4:fake"), "{text}");
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn file_priorities_persist_and_zero_unselects() {
        let dir = temp_dir("engine-priorities");
        let backend = FakeBackend::new(key(63));
        backend.set_files(vec![
            file(0, "bundle/a.bin", 10),
            file(1, "bundle/b.bin", 10),
        ]);
        let engine = service(&dir, backend).await;
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
        engine
            .set_selection(
                &outcome.task_id,
                FileSelection {
                    selected: vec![0, 1],
                },
            )
            .await
            .expect("selection");

        engine
            .set_file_priorities(&outcome.task_id, vec![(0, 7), (1, 0)])
            .await
            .expect("priorities");
        let record = engine.registry.record(&outcome.task_id).expect("record");
        assert_eq!(record.selected_files, vec![0], "zero unselects");
        assert_eq!(record.file_priorities.len(), 1);
        assert_eq!(record.file_priorities[0].priority, 7);

        assert!(
            engine
                .set_file_priorities(&outcome.task_id, vec![(0, 3)])
                .await
                .is_err(),
            "only 0/1/4/7"
        );
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn moving_a_task_updates_the_record_only_after_success_and_resumes_it() {
        let dir = temp_dir("engine-move");
        let backend = FakeBackend::new(key(51));
        backend.set_files(vec![file(0, "bundle/file-a.bin", 10)]);
        let engine = service(&dir, backend).await;
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
        engine.backend().clear_calls();

        let archive = dir.join("archive");
        engine
            .move_task(&outcome.task_id, archive.clone())
            .await
            .expect("move");

        assert_eq!(
            engine.backend().last_move().as_deref(),
            Some(archive.to_string_lossy().as_ref())
        );
        assert_eq!(engine.backend().count_calls("pause"), 1, "transient pause");
        assert_eq!(engine.backend().count_calls("move_storage"), 1);
        assert_eq!(engine.backend().count_calls("resume"), 1, "resumed after");
        let snapshot = engine.snapshot().await.expect("snapshot");
        assert_eq!(snapshot.tasks[0].save_path, archive.to_string_lossy());
        assert_eq!(snapshot.tasks[0].moving_to, None);
        assert!(!snapshot.tasks[0].paused, "pause intent unchanged");
        assert!(
            snapshot
                .activity
                .iter()
                .any(|event| event.message.starts_with("Przeniesiono dane do")),
            "the finished move is in the activity log: {:?}",
            snapshot.activity
        );
        engine.shutdown().await.expect("shutdown");

        // The new directory is durable: a restart restores from there.
        let restored =
            EngineService::open(FakeBackend::new(key(51)), &dir, SessionLimits::unlimited())
                .await
                .expect("reopen");
        let snapshot = restored.snapshot().await.expect("snapshot");
        assert_eq!(snapshot.tasks[0].save_path, archive.to_string_lossy());
        restored.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_failed_move_keeps_the_old_record_and_resumes_the_task() {
        let dir = temp_dir("engine-move-failed");
        let backend = FakeBackend::new(key(52));
        backend.set_files(vec![file(0, "bundle/file-a.bin", 10)]);
        backend.set_move_behaviour(MoveBehaviour::Fail("disk full".to_owned()));
        let engine = service(&dir, backend).await;
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
        engine.backend().clear_calls();

        match engine
            .move_task(&outcome.task_id, dir.join("archive"))
            .await
        {
            Err(EngineError::Engine { message }) => assert_eq!(message, "disk full"),
            other => panic!("expected the engine failure, got {other:?}"),
        }
        assert_eq!(engine.backend().count_calls("pause"), 1);
        assert_eq!(
            engine.backend().count_calls("resume"),
            1,
            "resumed after failure"
        );
        let snapshot = engine.snapshot().await.expect("snapshot");
        assert_eq!(
            snapshot.tasks[0].save_path,
            dir.join("downloads").to_string_lossy(),
            "the record still names the old directory"
        );
        assert_eq!(snapshot.tasks[0].moving_to, None);
        assert!(
            snapshot.activity.iter().any(|event| {
                event.level == crate::ActivityLevel::Error && event.message.contains("disk full")
            }),
            "the failure is in the activity log: {:?}",
            snapshot.activity
        );
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_rejected_move_never_waits_for_an_alert() {
        let dir = temp_dir("engine-move-rejected");
        let backend = FakeBackend::new(key(53));
        backend.set_files(vec![file(0, "bundle/file-a.bin", 10)]);
        backend.set_move_behaviour(MoveBehaviour::Reject("no such torrent".to_owned()));
        let engine = service(&dir, backend).await;
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
        engine.backend().clear_calls();

        assert!(
            engine
                .move_task(&outcome.task_id, dir.join("archive"))
                .await
                .is_err()
        );
        assert_eq!(engine.backend().count_calls("resume"), 1);
        let snapshot = engine.snapshot().await.expect("snapshot");
        assert_eq!(snapshot.tasks[0].moving_to, None);
        assert_eq!(
            snapshot.tasks[0].save_path,
            dir.join("downloads").to_string_lossy()
        );
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_paused_task_stays_paused_after_a_move() {
        let dir = temp_dir("engine-move-paused");
        let backend = FakeBackend::new(key(54));
        backend.set_files(vec![file(0, "bundle/file-a.bin", 10)]);
        let engine = service(&dir, backend).await;
        let mut add_options = options(&dir);
        add_options.paused = true;
        let outcome = engine.add(magnet(), add_options).await.expect("add");
        engine.backend().clear_calls();

        engine
            .move_task(&outcome.task_id, dir.join("archive"))
            .await
            .expect("move");
        assert_eq!(engine.backend().count_calls("pause"), 0);
        assert_eq!(
            engine.backend().count_calls("resume"),
            0,
            "no surprise resume"
        );
        let snapshot = engine.snapshot().await.expect("snapshot");
        assert!(snapshot.tasks[0].paused);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn conflicting_actions_are_refused_while_a_move_runs() {
        let dir = temp_dir("engine-move-blocks");
        let backend = FakeBackend::new(key(55));
        backend.set_files(vec![file(0, "bundle/file-a.bin", 10)]);
        backend.set_move_behaviour(MoveBehaviour::Manual);
        let engine = Arc::new(service(&dir, backend).await);
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
        engine.backend().clear_calls();

        let archive = dir.join("archive");
        let moving = {
            let engine = Arc::clone(&engine);
            let task_id = outcome.task_id.clone();
            let archive = archive.clone();
            tokio::spawn(async move { engine.move_task(&task_id, archive).await })
        };
        // Wait until the move is visibly in flight.
        let snapshot = loop {
            let snapshot = engine.snapshot().await.expect("snapshot");
            if snapshot.tasks[0].moving_to.is_some() {
                break snapshot;
            }
            tokio::task::yield_now().await;
        };
        assert_eq!(
            snapshot.tasks[0].moving_to.as_deref(),
            Some(archive.to_string_lossy().as_ref())
        );
        assert_eq!(
            snapshot.tasks[0].save_path,
            dir.join("downloads").to_string_lossy(),
            "the old path stays until the alert"
        );
        assert_eq!(engine.backend().count_calls("pause"), 1, "transient pause");

        for operation in ["pause", "resume", "remove", "recheck", "move_task"] {
            let result = match operation {
                "pause" => engine.pause(&outcome.task_id).await,
                "resume" => engine.resume(&outcome.task_id).await,
                "remove" => engine.remove(&outcome.task_id, false).await,
                "recheck" => engine.recheck(&outcome.task_id).await,
                _ => {
                    engine
                        .move_task(&outcome.task_id, dir.join("elsewhere"))
                        .await
                }
            };
            match result {
                Err(EngineError::InvalidState { operation: got, .. }) => {
                    assert_eq!(got, operation)
                }
                other => panic!("{operation} during a move: expected invalid state, got {other:?}"),
            }
        }
        assert_eq!(engine.backend().count_calls("remove"), 0);
        assert_eq!(engine.backend().count_calls("move_storage"), 1);

        engine.backend().emit(BackendEvent::StorageMoved {
            task_id: outcome.task_id.clone(),
            save_path: archive.to_string_lossy().into_owned(),
        });
        moving.await.expect("move task").expect("move");
        assert_eq!(engine.backend().count_calls("resume"), 1);
        let snapshot = engine.snapshot().await.expect("snapshot");
        assert_eq!(snapshot.tasks[0].save_path, archive.to_string_lossy());
        assert_eq!(snapshot.tasks[0].moving_to, None);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn move_validation_refuses_collisions_and_itself() {
        let dir = temp_dir("engine-move-validation");
        let backend = FakeBackend::new(key(56));
        backend.set_files(vec![
            file(0, "bundle/file-a.bin", 10),
            file(1, "bundle/file-b.bin", 20),
        ]);
        let engine = service(&dir, backend).await;
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
        engine.backend().clear_calls();

        // The directory it already lives in, spelled with a trailing slash.
        let same = dir.join("downloads").join("");
        assert!(matches!(
            engine.move_task(&outcome.task_id, same).await,
            Err(EngineError::InvalidInput {
                field: "save_path",
                ..
            })
        ));
        // Inside its own data; the rejected folder must not be created.
        let inside = dir.join("downloads/bundle/sub");
        assert!(matches!(
            engine.move_task(&outcome.task_id, inside.clone()).await,
            Err(EngineError::InvalidInput {
                field: "save_path",
                ..
            })
        ));
        assert!(!inside.exists(), "nothing created inside the data");
        // A destination that already holds a folder with the torrent's name.
        let archive = dir.join("archive");
        std::fs::create_dir_all(archive.join("bundle")).expect("archive bundle");
        std::fs::write(archive.join("bundle/keep.txt"), b"keep").expect("sentinel");
        assert!(matches!(
            engine.move_task(&outcome.task_id, archive.clone()).await,
            Err(EngineError::InvalidInput {
                field: "save_path",
                ..
            })
        ));
        assert_eq!(
            std::fs::read(archive.join("bundle/keep.txt")).expect("sentinel stays"),
            b"keep"
        );
        // A destination that is a file, not a directory.
        let not_a_dir = dir.join("file.txt");
        std::fs::write(&not_a_dir, b"x").expect("file");
        assert!(matches!(
            engine.move_task(&outcome.task_id, not_a_dir).await,
            Err(EngineError::InvalidInput {
                field: "save_path",
                ..
            })
        ));

        assert_eq!(
            engine.backend().count_calls("move_storage"),
            0,
            "validation happens before the engine is asked"
        );
        assert_eq!(engine.backend().count_calls("pause"), 0);
        let snapshot = engine.snapshot().await.expect("snapshot");
        assert_eq!(snapshot.tasks[0].moving_to, None);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_task_without_metadata_cannot_move() {
        let dir = temp_dir("engine-move-metadata");
        let backend = FakeBackend::new(key(57));
        // No files: a magnet whose metadata has not arrived.
        let engine = service(&dir, backend).await;
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");
        engine.backend().clear_calls();

        match engine
            .move_task(&outcome.task_id, dir.join("archive"))
            .await
        {
            Err(EngineError::InvalidState {
                operation, state, ..
            }) => {
                assert_eq!(operation, "move_task");
                assert_eq!(state, Some(TorrentState::FetchingMetadata));
            }
            other => panic!("expected invalid state, got {other:?}"),
        }
        assert_eq!(engine.backend().count_calls("move_storage"), 0);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn torrent_roots_are_the_top_level_names() {
        let files = vec![
            file(0, "bundle/file-a.bin", 10),
            file(1, "bundle/sub/file-b.bin", 20),
            file(2, "readme.txt", 1),
        ];
        assert_eq!(torrent_roots(&files), vec!["bundle", "readme.txt"]);
    }

    #[test]
    fn comparable_paths_fold_case_and_separators() {
        assert_eq!(
            comparable_path(Path::new("C:\\Downloads\\")),
            comparable_path(Path::new("c:/downloads"))
        );
        assert!(path_within(
            "c:/downloads/bundle/sub",
            "c:/downloads/bundle"
        ));
        assert!(!path_within("c:/downloads/bundle2", "c:/downloads/bundle"));
    }

    #[tokio::test]
    async fn operations_outside_the_release_say_they_are_not_implemented() {
        let dir = temp_dir("engine-not-implemented");
        let backend = FakeBackend::new(key(14));
        let engine = service(&dir, backend).await;
        let task_id = TaskId::generate().expect("random");

        match engine.queue_move(&task_id, 1).await {
            Err(EngineError::NotImplemented { operation }) => {
                assert_eq!(operation, "queue_move")
            }
            other => panic!("expected not-implemented for queue_move, got {other:?}"),
        }
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_running_task_reports_its_engine_state() {
        let dir = temp_dir("engine-state");
        let backend = FakeBackend::new(key(15));
        backend.set_status(Some(BackendStatus {
            name: None,
            state: EngineState::Downloading,
            paused: false,
            error: None,
            downloaded_bytes: 512,
            uploaded_bytes: 64,
            download_rate: 0,
            upload_rate: 0,
            peers: 0,
            seeds: 0,
            leechers: 0,
            total_bytes: 4096,
            wanted_bytes: 4096,
            wanted_done_bytes: 512,
            piece_count: 0,
            piece_length: 0,
        }));
        let engine = service(&dir, backend).await;
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");

        let snapshot = engine.snapshot().await.expect("snapshot");
        let task = &snapshot.tasks[0];
        assert_eq!(task.task_id, outcome.task_id);
        assert_eq!(task.state, TorrentState::Downloading);
        assert_eq!(task.downloaded_bytes, 512);
        assert_eq!(task.uploaded_bytes, 64);
        assert_eq!(task.total_bytes, 4096);
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }
}