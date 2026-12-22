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

use tokio::sync::mpsc;

use crate::activity::{ActivityCategory, ActivityLevel, ActivityLog};
use crate::backend::{Backend, BackendAddRequest, BackendEvent};
use crate::dto::{
    AddInput, AddOptions, AddOutcome, AdvancedOptions, CommitOptions, EngineEventKind, FileEntry,
    FileSelection, PreviewSnapshot, PreviewStart, Snapshot, TorrentSnapshot, Tracker,
    TrackerStatus, validate_trackers,
};
use crate::events::{EventBus, EventStream};
use crate::store::{TaskRecord, TorrentSource};
use crate::{
    AddDecision, EngineError, EngineFuture, SessionLimits, TaskId, TaskRegistry, TorrentKey,
    TorrentLimits, TorrentState,
};

pub trait TorrentEngine {
    fn add(&self, input: AddInput, options: AddOptions) -> EngineFuture<'_, AddOutcome>;

    /// Starts a transient handle that is never written to `tasks.json`.
    fn start_preview(&self, input: AddInput, save_path: PathBuf) -> EngineFuture<'_, PreviewStart>;

    fn preview_status<'a>(&'a self, preview_id: &'a TaskId) -> EngineFuture<'a, PreviewSnapshot>;

    fn cancel_preview<'a>(&'a self, preview_id: &'a TaskId) -> EngineFuture<'a, ()>;

    /// Turns a preview into a durable task without adding the torrent again.
    fn commit_preview<'a>(
        &'a self,
        preview_id: &'a TaskId,
        options: CommitOptions,
    ) -> EngineFuture<'a, AddOutcome>;

    fn cancel_add<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    fn pause<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    fn resume<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    /// Forces a full recheck of the local data.
    fn recheck<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    /// Forces an immediate announce to every tracker.
    fn reannounce<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    /// Removes the task. Downloaded data is deleted only when `delete_data` is
    /// explicitly set.
    fn remove<'a>(&'a self, task_id: &'a TaskId, delete_data: bool) -> EngineFuture<'a, ()>;

    fn files<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, Vec<FileEntry>>;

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
    /// Preview handles: known to the session, never to the task store. Shared
    /// with the event pump so preview alerts never look like task alerts.
    previews: Arc<Mutex<HashMap<TaskId, PreviewEntry>>>,
    /// Shared with the event pump, which merges tracker alerts into it.
    tracker_statuses: TrackerStatuses,
    activity: Activity,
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
        backend.set_session_limits(limits).await?;
        let bus = Arc::new(EventBus::new());
        let previews = Arc::new(Mutex::new(HashMap::new()));
        let tracker_statuses: TrackerStatuses = Arc::new(Mutex::new(HashMap::new()));
        let activity: Activity = Arc::new(Mutex::new(ActivityLog::new()));
        let (sink, receiver) = mpsc::unbounded_channel();
        backend.set_event_sink(sink);
        let pump = tokio::spawn(forward_backend_events(
            Arc::clone(&bus),
            Arc::clone(&previews),
            Arc::clone(&tracker_statuses),
            Arc::clone(&activity),
            receiver,
        ));
        Ok(EngineService {
            backend,
            registry,
            state_dir,
            bus,
            pump: Mutex::new(Some(pump)),
            limits: Mutex::new(limits),
            previews,
            tracker_statuses,
            activity,
            closed: AtomicBool::new(false),
        })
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
            paused: options.paused,
            advanced: options.advanced,
            limits: TorrentLimits::default(),
            trackers: None,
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
                paused: record.paused,
                advanced: record.advanced,
                limits: record.limits,
                trackers: record.trackers.clone(),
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
        let request = BackendAddRequest {
            source: source.clone(),
            save_path: save_path.clone(),
            // No selection and not paused: metadata must arrive, payload must
            // not. Pausing here would also stop the metadata exchange.
            selected: Vec::new(),
            paused: false,
            advanced: AdvancedOptions::default(),
            limits: TorrentLimits::default(),
            trackers: None,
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
        let trackers = options
            .trackers
            .clone()
            .unwrap_or_else(|| entry.trackers.clone());
        validate_trackers(&trackers)?;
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
            save_path,
            options.paused,
        );
        record.selected_files = options.selected.clone();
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
            return Err(error);
        }

        self.previews
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(preview_id);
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

    async fn cancel_add_impl(&self, task_id: &TaskId) -> Result<(), EngineError> {
        self.ensure_running()?;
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

    async fn remove_impl(&self, task_id: &TaskId, delete_data: bool) -> Result<(), EngineError> {
        self.ensure_running()?;
        self.record(task_id)?;
        if self.registry.is_adding(task_id) {
            return Err(EngineError::InvalidState {
                task_id: task_id.clone(),
                operation: "remove",
                state: None,
            });
        }
        match self.backend.remove(task_id, delete_data).await {
            Ok(()) => {}
            // Restored from disk but never attached: there is nothing to detach
            // and the record must still go, or the task can never be removed.
            Err(EngineError::NotFound { .. }) => {}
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

    async fn files_impl(&self, task_id: &TaskId) -> Result<Vec<FileEntry>, EngineError> {
        self.ensure_running()?;
        self.record(task_id)?;
        self.backend.files(task_id).await
    }

    async fn set_selection_impl(
        &self,
        task_id: &TaskId,
        selection: FileSelection,
    ) -> Result<(), EngineError> {
        self.ensure_running()?;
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

    async fn snapshot_impl(&self) -> Result<Snapshot, EngineError> {
        self.ensure_running()?;
        // Read the sequence first: an event published while the tasks are being
        // collected must be ahead of this snapshot, so the subscriber refetches
        // instead of silently missing the change.
        let sequence = self.bus.sequence();
        let mut tasks = Vec::new();
        for record in self.registry.records() {
            let status = self.backend.status(&record.task_id).await?;
            let task = match status {
                Some(status) => TorrentSnapshot {
                    task_id: record.task_id.clone(),
                    state: TorrentState::from_engine(
                        status.state,
                        record.paused,
                        status.error.as_deref(),
                    ),
                    save_path: record.save_path.clone(),
                    paused: record.paused,
                    files: self.backend.files(&record.task_id).await?,
                    downloaded_bytes: status.downloaded_bytes,
                    uploaded_bytes: status.uploaded_bytes,
                    download_rate: status.download_rate,
                    upload_rate: status.upload_rate,
                    limits: record.limits,
                    trackers: record.trackers.clone().unwrap_or_default(),
                    tracker_statuses: self.tracker_statuses_for(&record.task_id),
                    peers: status.peers,
                    seeds: status.seeds,
                    leechers: status.leechers,
                    total_bytes: status.total_bytes,
                    wanted_bytes: status.wanted_bytes,
                    wanted_done_bytes: status.wanted_done_bytes,
                },
                // Restored from disk but not attached: the adapter says so
                // instead of pretending the torrent runs.
                None => TorrentSnapshot {
                    task_id: record.task_id.clone(),
                    state: TorrentState::NotRunning,
                    save_path: record.save_path.clone(),
                    paused: record.paused,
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
async fn forward_backend_events(
    bus: Arc<EventBus>,
    previews: Arc<Mutex<HashMap<TaskId, PreviewEntry>>>,
    tracker_statuses: TrackerStatuses,
    activity: Activity,
    mut receiver: mpsc::UnboundedReceiver<BackendEvent>,
) {
    while let Some(event) = receiver.recv().await {
        let preview_task = match &event {
            BackendEvent::MetadataReceived { task_id, .. }
            | BackendEvent::TorrentError { task_id, .. }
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

    fn remove<'a>(&'a self, task_id: &'a TaskId, delete_data: bool) -> EngineFuture<'a, ()> {
        Box::pin(self.remove_impl(task_id, delete_data))
    }

    fn files<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, Vec<FileEntry>> {
        Box::pin(self.files_impl(task_id))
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
        Box::pin(self.snapshot_impl())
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
        _task_id: &'a TaskId,
        _priorities: Vec<(u32, u8)>,
    ) -> EngineFuture<'a, ()> {
        Box::pin(async { Err(EngineError::not_implemented("set_file_priorities")) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::BackendStatus;
    use crate::fake::{AddBehaviour, FakeBackend};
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
            selected: false,
        }
    }

    fn awaiting_selection(total: u64) -> BackendStatus {
        BackendStatus {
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
        }));
        let engine = service(&dir, backend).await;
        let outcome = engine.add(magnet(), options(&dir)).await.expect("add");

        let files = engine.files(&outcome.task_id).await.expect("files");
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].size, 4_194_304);
        assert_eq!(
            engine.snapshot().await.expect("snapshot").tasks[0]
                .files
                .len(),
            2
        );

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
    async fn operations_outside_the_release_say_they_are_not_implemented() {
        let dir = temp_dir("engine-not-implemented");
        let backend = FakeBackend::new(key(14));
        let engine = service(&dir, backend).await;
        let task_id = TaskId::generate().expect("random");

        for (operation, result) in [
            ("queue_move", engine.queue_move(&task_id, 1).await),
            (
                "set_file_priorities",
                engine.set_file_priorities(&task_id, vec![(0, 4)]).await,
            ),
        ] {
            match result {
                Err(EngineError::NotImplemented {
                    operation: reported,
                }) => {
                    assert_eq!(reported, operation)
                }
                other => panic!("expected not-implemented for {operation}, got {other:?}"),
            }
        }
        engine.shutdown().await.expect("shutdown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_running_task_reports_its_engine_state() {
        let dir = temp_dir("engine-state");
        let backend = FakeBackend::new(key(15));
        backend.set_status(Some(BackendStatus {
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
