//! JSON shapes for the IPC boundary.
//!
//! Everything the window receives is defined here: command results use
//! camelCase fields, failures carry a stable code the UI can switch on, and
//! engine events travel inside a versioned envelope so a later shape change is
//! recognisable instead of guessed.

use anon_engine_core::{
    ActivityEvent, AddOutcome, AdvancedOptions, EngineError, EngineEvent, EngineEventKind,
    FileEntry, Peer, PreviewSnapshot, PreviewStart, SessionLimits, Snapshot, TorrentLimits,
    TorrentSnapshot, TorrentState, Tracker, TrackerStatus,
};
use serde::{Deserialize, Serialize};

/// Version of the event envelope; bumped only when its shape breaks.
pub const EVENT_VERSION: u8 = 1;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IpcError {
    /// Stable, machine-readable identifier. The UI switches on this, never on
    /// the message.
    pub code: &'static str,
    pub message: String,
    /// Present when the failure names a task.
    pub task_id: Option<String>,
}

impl IpcError {
    pub fn new(code: &'static str, message: impl Into<String>) -> IpcError {
        IpcError {
            code,
            message: message.into(),
            task_id: None,
        }
    }
}

impl From<EngineError> for IpcError {
    fn from(error: EngineError) -> IpcError {
        let (code, task_id) = match &error {
            EngineError::InvalidInput { .. } => ("invalid_input", None),
            EngineError::InvalidLimit { .. } => ("invalid_limit", None),
            EngineError::NotFound { task_id } => ("not_found", Some(task_id.to_string())),
            EngineError::InvalidState { task_id, .. } => {
                ("invalid_state", Some(task_id.to_string()))
            }
            EngineError::NotImplemented { .. } => ("not_implemented", None),
            EngineError::Shutdown => ("shutdown", None),
            EngineError::Storage { .. } => ("storage", None),
            EngineError::Engine { .. } => ("engine", None),
            EngineError::Internal { .. } => ("internal", None),
            // The enum is non-exhaustive: a new adapter error must not become a
            // panic in the shell.
            _ => ("internal", None),
        };
        IpcError {
            code,
            message: error.to_string(),
            task_id,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDto {
    pub index: u32,
    pub path: String,
    pub size: u64,
    pub selected: bool,
    pub priority: u8,
    pub downloaded: u64,
    pub pieces: Vec<(u16, u16)>,
}

/// One connected peer, as the Peers tab lists it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerDto {
    pub ip: String,
    pub port: u16,
    pub connection: String,
    pub flags: String,
    pub client: String,
    pub progress_permille: u32,
    pub download_rate: u32,
    pub upload_rate: u32,
    pub downloaded_bytes: u64,
    pub uploaded_bytes: u64,
}

impl From<Peer> for PeerDto {
    fn from(peer: Peer) -> PeerDto {
        PeerDto {
            ip: peer.ip,
            port: peer.port,
            connection: peer.connection,
            flags: peer.flags,
            client: peer.client,
            progress_permille: peer.progress_permille,
            download_rate: peer.download_rate,
            upload_rate: peer.upload_rate,
            downloaded_bytes: peer.downloaded_bytes,
            uploaded_bytes: peer.uploaded_bytes,
        }
    }
}

impl From<FileEntry> for FileDto {
    fn from(file: FileEntry) -> FileDto {
        FileDto {
            index: file.index,
            path: file.path,
            size: file.size,
            selected: file.selected,
            priority: file.priority,
            downloaded: file.downloaded,
            pieces: file.pieces,
        }
    }
}

/// Domain state in a shape the UI can switch on.
#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum StateDto {
    FetchingMetadata,
    CheckingFiles,
    CheckingResumeData,
    AwaitingSelection,
    Downloading,
    Finished,
    Seeding,
    Paused,
    NotRunning,
    Error { message: String },
    Unknown,
}

impl From<TorrentState> for StateDto {
    fn from(state: TorrentState) -> StateDto {
        match state {
            TorrentState::FetchingMetadata => StateDto::FetchingMetadata,
            TorrentState::CheckingFiles => StateDto::CheckingFiles,
            TorrentState::CheckingResumeData => StateDto::CheckingResumeData,
            TorrentState::AwaitingSelection => StateDto::AwaitingSelection,
            TorrentState::Downloading => StateDto::Downloading,
            TorrentState::Finished => StateDto::Finished,
            TorrentState::Seeding => StateDto::Seeding,
            TorrentState::Paused => StateDto::Paused,
            TorrentState::NotRunning => StateDto::NotRunning,
            TorrentState::Error { message } => StateDto::Error { message },
            // A state added to the engine later must not break the window.
            _ => StateDto::Unknown,
        }
    }
}

/// Caps in both directions. Serialized into snapshots and events, and
/// deserialized from the add dialog, which sends the same shape back.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitsDto {
    pub download_bps: u32,
    pub upload_bps: u32,
}

impl From<SessionLimits> for LimitsDto {
    fn from(limits: SessionLimits) -> LimitsDto {
        LimitsDto {
            download_bps: limits.download_bytes_per_sec(),
            upload_bps: limits.upload_bytes_per_sec(),
        }
    }
}

impl From<TorrentLimits> for LimitsDto {
    fn from(limits: TorrentLimits) -> LimitsDto {
        LimitsDto {
            download_bps: limits.download_bytes_per_sec(),
            upload_bps: limits.upload_bytes_per_sec(),
        }
    }
}

impl TryFrom<LimitsDto> for TorrentLimits {
    type Error = EngineError;

    /// The dialog sends raw numbers; the engine maximum is enforced here so
    /// an out-of-range cap is rejected before the preview is committed.
    fn try_from(dto: LimitsDto) -> Result<TorrentLimits, EngineError> {
        TorrentLimits::new(i64::from(dto.download_bps), i64::from(dto.upload_bps))
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackerDto {
    pub url: String,
    pub tier: u8,
}

impl From<Tracker> for TrackerDto {
    fn from(tracker: Tracker) -> TrackerDto {
        TrackerDto {
            url: tracker.url,
            tier: tracker.tier,
        }
    }
}

/// Everything the add dialog decided, sent as one object so the command
/// signature stays readable as the dialog grows options.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitPreviewDto {
    pub preview_id: String,
    pub selected: Vec<u32>,
    pub save_path: Option<String>,
    pub paused: bool,
    pub advanced: Option<AdvancedOptions>,
    pub trackers: Option<Vec<Tracker>>,
    pub limits: Option<LimitsDto>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskDto {
    pub task_id: String,
    pub state: StateDto,
    pub save_path: String,
    /// Destination while the task's data is being moved; `null` otherwise.
    /// `savePath` still names the old directory until the move succeeds.
    pub moving_to: Option<String>,
    pub sequential: bool,
    pub category: Option<String>,
    pub paused: bool,
    pub name: Option<String>,
    pub files: Vec<FileDto>,
    pub downloaded_bytes: u64,
    pub uploaded_bytes: u64,
    pub download_rate: u32,
    pub upload_rate: u32,
    /// Per-torrent caps; zero means no cap beyond the session limit.
    pub limits: LimitsDto,
    /// Complete tracker list for this task.
    pub trackers: Vec<TrackerDto>,
    /// Last known status per tracker URL; joined with `trackers` by URL.
    pub tracker_statuses: Vec<TrackerStatus>,
    pub peers: u32,
    pub seeds: u32,
    pub leechers: u32,
    /// Size of the whole torrent.
    pub total_bytes: u64,
    /// Size of the files the user wants.
    pub wanted_bytes: u64,
    pub wanted_done_bytes: u64,
    /// `null` while nothing is wanted, so the UI never divides by zero.
    pub progress: Option<f64>,
    pub added_at_ms: u64,
    pub info_hash: Option<String>,
    pub piece_count: u32,
    pub piece_length: u64,
}

impl From<TorrentSnapshot> for TaskDto {
    fn from(task: TorrentSnapshot) -> TaskDto {
        // Computed before the files are moved out of the snapshot.
        let progress = task.progress();
        TaskDto {
            task_id: task.task_id.to_string(),
            state: StateDto::from(task.state),
            save_path: task.save_path,
            moving_to: task.moving_to,
            sequential: task.sequential,
            category: task.category.clone(),
            paused: task.paused,
            name: task.name,
            files: task.files.into_iter().map(FileDto::from).collect(),
            downloaded_bytes: task.downloaded_bytes,
            uploaded_bytes: task.uploaded_bytes,
            download_rate: task.download_rate,
            upload_rate: task.upload_rate,
            limits: LimitsDto::from(task.limits),
            trackers: task.trackers.into_iter().map(TrackerDto::from).collect(),
            tracker_statuses: task.tracker_statuses,
            peers: task.peers,
            seeds: task.seeds,
            leechers: task.leechers,
            total_bytes: task.total_bytes,
            wanted_bytes: task.wanted_bytes,
            wanted_done_bytes: task.wanted_done_bytes,
            progress,
            added_at_ms: task.added_at_ms,
            info_hash: task.info_hash,
            piece_count: task.piece_count,
            piece_length: task.piece_length,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotDto {
    pub sequence: u64,
    pub limits: LimitsDto,
    pub tasks: Vec<TaskDto>,
    /// Merged activity entries, oldest first.
    pub activity: Vec<ActivityEvent>,
}

impl From<Snapshot> for SnapshotDto {
    fn from(snapshot: Snapshot) -> SnapshotDto {
        SnapshotDto {
            sequence: snapshot.sequence,
            limits: LimitsDto::from(snapshot.limits),
            tasks: snapshot.tasks.into_iter().map(TaskDto::from).collect(),
            activity: snapshot.activity,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddOutcomeDto {
    pub task_id: String,
    pub is_duplicate: bool,
}

impl From<AddOutcome> for AddOutcomeDto {
    fn from(outcome: AddOutcome) -> AddOutcomeDto {
        AddOutcomeDto {
            task_id: outcome.task_id.to_string(),
            is_duplicate: outcome.is_duplicate,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PreviewStartDto {
    /// A new transient handle; metadata and files arrive without payload.
    Started { preview_id: String },
    /// The same torrent is already being previewed.
    Reuse { preview_id: String },
    /// The torrent is already a durable task; the dialog should select it.
    AlreadyAdded { task_id: String },
}

impl From<PreviewStart> for PreviewStartDto {
    fn from(start: PreviewStart) -> PreviewStartDto {
        match start {
            PreviewStart::Started(preview_id) => PreviewStartDto::Started {
                preview_id: preview_id.to_string(),
            },
            PreviewStart::Reuse(preview_id) => PreviewStartDto::Reuse {
                preview_id: preview_id.to_string(),
            },
            PreviewStart::AlreadyAdded(task_id) => PreviewStartDto::AlreadyAdded {
                task_id: task_id.to_string(),
            },
        }
    }
}

/// A preview in the shape the dialog reads. It never claims to be a task.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewDto {
    pub preview_id: String,
    pub state: StateDto,
    pub save_path: String,
    pub files: Vec<FileDto>,
    pub trackers: Vec<TrackerDto>,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
}

impl From<PreviewSnapshot> for PreviewDto {
    fn from(preview: PreviewSnapshot) -> PreviewDto {
        PreviewDto {
            preview_id: preview.preview_id.to_string(),
            state: StateDto::from(preview.state),
            save_path: preview.save_path,
            files: preview.files.into_iter().map(FileDto::from).collect(),
            trackers: preview.trackers.into_iter().map(TrackerDto::from).collect(),
            downloaded_bytes: preview.downloaded_bytes,
            total_bytes: preview.total_bytes,
        }
    }
}

/// The versioned wrapper every engine event arrives in.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventEnvelope {
    pub v: u8,
    pub sequence: u64,
    pub kind: EventKindDto,
}

impl From<EngineEvent> for EventEnvelope {
    fn from(event: EngineEvent) -> EventEnvelope {
        EventEnvelope {
            v: EVENT_VERSION,
            sequence: event.sequence,
            kind: EventKindDto::from(event.kind),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EventKindDto {
    TaskAdded {
        task_id: String,
        duplicate: bool,
    },
    MetadataReceived {
        task_id: String,
        files: Vec<FileDto>,
    },
    PauseChanged {
        task_id: String,
        paused: bool,
    },
    SelectionChanged {
        task_id: String,
        selected: Vec<u32>,
    },
    TaskError {
        task_id: String,
        message: String,
    },
    LimitsChanged {
        limits: LimitsDto,
    },
    TorrentLimitsChanged {
        task_id: String,
        limits: LimitsDto,
    },
    TrackersChanged {
        task_id: String,
        trackers: Vec<TrackerDto>,
    },
    TrackerStatusChanged {
        task_id: String,
        status: TrackerStatus,
    },
    TaskRemoved {
        task_id: String,
    },
    TaskMoveStarted {
        task_id: String,
        from: String,
        to: String,
    },
    TaskMoved {
        task_id: String,
        save_path: String,
    },
    TaskMoveFailed {
        task_id: String,
        message: String,
    },
    ActivityChanged {
        event: ActivityEvent,
    },
    Shutdown,
    /// An event added to the engine later, forwarded without interpretation.
    Unknown,
}

impl From<EngineEventKind> for EventKindDto {
    fn from(kind: EngineEventKind) -> EventKindDto {
        match kind {
            EngineEventKind::TaskAdded { task_id, duplicate } => EventKindDto::TaskAdded {
                task_id: task_id.to_string(),
                duplicate,
            },
            EngineEventKind::MetadataReceived { task_id, files } => {
                EventKindDto::MetadataReceived {
                    task_id: task_id.to_string(),
                    files: files.into_iter().map(FileDto::from).collect(),
                }
            }
            EngineEventKind::PauseChanged { task_id, paused } => EventKindDto::PauseChanged {
                task_id: task_id.to_string(),
                paused,
            },
            EngineEventKind::SelectionChanged { task_id, selected } => {
                EventKindDto::SelectionChanged {
                    task_id: task_id.to_string(),
                    selected,
                }
            }
            EngineEventKind::TaskError { task_id, message } => EventKindDto::TaskError {
                task_id: task_id.to_string(),
                message,
            },
            EngineEventKind::LimitsChanged { limits } => EventKindDto::LimitsChanged {
                limits: LimitsDto::from(limits),
            },
            EngineEventKind::TorrentLimitsChanged { task_id, limits } => {
                EventKindDto::TorrentLimitsChanged {
                    task_id: task_id.to_string(),
                    limits: LimitsDto::from(limits),
                }
            }
            EngineEventKind::TrackersChanged { task_id, trackers } => {
                EventKindDto::TrackersChanged {
                    task_id: task_id.to_string(),
                    trackers: trackers.into_iter().map(TrackerDto::from).collect(),
                }
            }
            EngineEventKind::TrackerStatusChanged { task_id, status } => {
                EventKindDto::TrackerStatusChanged {
                    task_id: task_id.to_string(),
                    status,
                }
            }
            EngineEventKind::TaskRemoved { task_id } => EventKindDto::TaskRemoved {
                task_id: task_id.to_string(),
            },
            EngineEventKind::TaskMoveStarted { task_id, from, to } => {
                EventKindDto::TaskMoveStarted {
                    task_id: task_id.to_string(),
                    from,
                    to,
                }
            }
            EngineEventKind::TaskMoved { task_id, save_path } => EventKindDto::TaskMoved {
                task_id: task_id.to_string(),
                save_path,
            },
            EngineEventKind::TaskMoveFailed { task_id, message } => EventKindDto::TaskMoveFailed {
                task_id: task_id.to_string(),
                message,
            },
            EngineEventKind::ActivityChanged { event } => EventKindDto::ActivityChanged { event },
            EngineEventKind::Shutdown => EventKindDto::Shutdown,
            _ => EventKindDto::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anon_engine_core::{AdvancedOptions, TaskId, Tracker};

    #[test]
    fn advanced_options_use_the_camel_case_dialog_shape() {
        let options: AdvancedOptions = serde_json::from_value(serde_json::json!({
            "superSeeding": true,
            "disablePex": true,
            "disableDht": false
        }))
        .expect("advanced options");
        assert!(options.super_seeding);
        assert!(options.disable_pex);
        assert!(!options.disable_dht);

        let partial: AdvancedOptions = serde_json::from_value(serde_json::json!({
            "superSeeding": true
        }))
        .expect("partial advanced options");
        assert!(partial.super_seeding);
        assert!(!partial.disable_pex, "missing switches default to off");
        assert!(!partial.disable_dht, "missing switches default to off");
    }

    #[test]
    fn commit_request_carries_the_dialog_limits() {
        let request: CommitPreviewDto = serde_json::from_value(serde_json::json!({
            "previewId": "preview-1",
            "selected": [0, 2],
            "paused": true,
            "advanced": { "superSeeding": false, "disablePex": true, "disableDht": false },
            "trackers": [{ "url": "udp://tracker.example:80/announce", "tier": 0 }],
            "limits": { "downloadBps": 262144, "uploadBps": 65536 }
        }))
        .expect("commit request");
        assert_eq!(request.selected, vec![0, 2]);
        assert!(request.paused);
        let limits = TorrentLimits::try_from(request.limits.expect("limits")).expect("valid");
        assert_eq!(limits.download_bytes_per_sec(), 262144);
        assert_eq!(limits.upload_bytes_per_sec(), 65536);
    }

    #[test]
    fn event_fields_are_camel_case_and_the_envelope_is_versioned() {
        let task_id = TaskId::generate().expect("task id");
        let envelope = EventEnvelope::from(EngineEvent {
            sequence: 7,
            kind: EngineEventKind::TaskAdded {
                task_id: task_id.clone(),
                duplicate: false,
            },
        });
        let json = serde_json::to_value(&envelope).expect("event json");
        assert_eq!(json["v"], 1);
        assert_eq!(json["sequence"], 7);
        assert_eq!(json["kind"]["type"], "taskAdded");
        assert_eq!(json["kind"]["taskId"], task_id.to_string());
        assert!(
            json["kind"].get("task_id").is_none(),
            "fields must be camelCase: {json}"
        );
    }

    #[test]
    fn error_states_and_events_keep_their_message() {
        let state = serde_json::to_value(StateDto::from(TorrentState::Error {
            message: "no space left".to_owned(),
        }))
        .expect("state json");
        assert_eq!(state["type"], "error");
        assert_eq!(state["message"], "no space left");

        let task_id = TaskId::generate().expect("task id");
        let event = EventEnvelope::from(EngineEvent {
            sequence: 3,
            kind: EngineEventKind::TaskError {
                task_id,
                message: "boom".to_owned(),
            },
        });
        let json = serde_json::to_value(&event).expect("event json");
        assert_eq!(json["kind"]["type"], "taskError");
        assert_eq!(json["kind"]["message"], "boom");
    }

    #[test]
    fn preview_shapes_keep_their_status_and_camel_case() {
        let task_id = TaskId::generate().expect("task id");
        let started = serde_json::to_value(PreviewStartDto::from(PreviewStart::Started(
            task_id.clone(),
        )))
        .expect("started json");
        assert_eq!(started["status"], "started");
        assert_eq!(started["previewId"], task_id.to_string());
        assert!(
            started.get("preview_id").is_none(),
            "fields must be camelCase: {started}"
        );

        let reuse =
            serde_json::to_value(PreviewStartDto::from(PreviewStart::Reuse(task_id.clone())))
                .expect("reuse json");
        assert_eq!(reuse["status"], "reuse");

        let known = serde_json::to_value(PreviewStartDto::from(PreviewStart::AlreadyAdded(
            task_id.clone(),
        )))
        .expect("already-added json");
        assert_eq!(known["status"], "alreadyAdded");
        assert_eq!(known["taskId"], task_id.to_string());

        let preview = PreviewDto::from(PreviewSnapshot {
            preview_id: task_id.clone(),
            state: TorrentState::AwaitingSelection,
            save_path: "C:\\downloads".to_owned(),
            files: vec![FileEntry {
                index: 0,
                path: "a.bin".to_owned(),
                size: 10,
                selected: false,
                priority: 0,
                downloaded: 0,
                pieces: Vec::new(),
            }],
            trackers: vec![Tracker::new("udp://tracker.example:80/announce", 0)],
            downloaded_bytes: 0,
            total_bytes: 10,
        });
        let json = serde_json::to_value(preview).expect("preview json");
        assert_eq!(json["previewId"], task_id.to_string());
        assert_eq!(json["state"]["type"], "awaitingSelection");
        assert_eq!(json["files"][0]["path"], "a.bin");
        assert_eq!(json["downloadedBytes"], 0);
        assert_eq!(json["totalBytes"], 10);
    }

    #[test]
    fn a_task_carries_the_seed_count() {
        let task = TaskDto::from(TorrentSnapshot {
            task_id: TaskId::generate().expect("task id"),
            state: TorrentState::Downloading,
            save_path: "C:\\downloads".to_owned(),
            moving_to: Some("D:\\archive".to_owned()),
            sequential: false,
            category: None,
            paused: false,
            name: None,
            files: Vec::new(),
            downloaded_bytes: 0,
            uploaded_bytes: 0,
            download_rate: 0,
            upload_rate: 0,
            limits: Default::default(),
            trackers: Vec::new(),
            tracker_statuses: Vec::new(),
            peers: 3,
            seeds: 7,
            leechers: 4,
            total_bytes: 100,
            wanted_bytes: 100,
            wanted_done_bytes: 0,
            added_at_ms: 0,
            info_hash: None,
            piece_count: 0,
            piece_length: 0,
        });
        let json = serde_json::to_value(task).expect("task json");
        assert_eq!(json["movingTo"], "D:\\archive");
        assert_eq!(json["seeds"], 7);
        assert_eq!(json["peers"], 3);
        assert_eq!(json["limits"]["downloadBps"], 0);
        assert_eq!(json["limits"]["uploadBps"], 0);
    }
}
