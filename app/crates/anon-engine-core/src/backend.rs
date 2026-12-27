//! The engine-facing side of the contract.
//!
//! `Backend` is implemented by the libtorrent adapter (and by a fake in
//! tests). It still uses only domain types: parsing a magnet or a `.torrent`
//! happens behind this trait, but the result is a [`TorrentKey`], never an
//! engine handle.

use std::net::IpAddr;

use tokio::sync::mpsc::UnboundedSender;

use crate::activity::{ActivityCategory, ActivityLevel};
use crate::store::TorrentSource;
use crate::{
    AddInput, AdvancedOptions, EngineError, EngineFuture, EngineState, FileEntry, FilePriority,
    Peer, SessionLimits, TaskId, TorrentKey, TorrentLimits, Tracker, TrackerStatusUpdate,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendAddRequest {
    pub source: TorrentSource,
    pub save_path: String,
    /// Files the task should download as soon as metadata exists. A magnet has
    /// no file list when it is added, so the adapter defers this until the
    /// metadata alert instead of failing the restore.
    pub selected: Vec<u32>,
    /// Select every file once metadata exists (added without metadata).
    pub select_all: bool,
    /// Non-default priorities for selected files, applied with the selection.
    pub priorities: Vec<FilePriority>,
    /// Start the torrent paused. A preview must pass `false`: pausing also
    /// stops the metadata exchange it exists for.
    pub paused: bool,
    /// Per-torrent network and seeding switches, applied at add time.
    pub advanced: AdvancedOptions,
    /// Per-torrent caps, applied at add time and on restore. Zero means no
    /// additional cap.
    pub limits: TorrentLimits,
    /// Full tracker list; `None` keeps the source list, `Some([])` removes it.
    pub trackers: Option<Vec<Tracker>>,
    /// A preview handle exists only to fetch metadata: it must not read
    /// resume data, or pieces from an earlier task reappear as progress
    /// before the user adds anything.
    pub preview: bool,
}

/// A point-in-time report from the engine about one torrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendStatus {
    /// Torrent name from metadata; `None` until metadata exists. Lets
    /// snapshots name every task without fetching its file list.
    pub name: Option<String>,
    pub state: EngineState,
    /// Pause state as the engine sees it; the user's intent is kept separately.
    pub paused: bool,
    pub error: Option<String>,
    pub downloaded_bytes: u64,
    pub uploaded_bytes: u64,
    /// Payload rates of the running session, bytes per second.
    pub download_rate: u32,
    pub upload_rate: u32,
    /// Peers connected to this torrent right now.
    pub peers: u32,
    /// Seeds the swarm reports for this torrent.
    pub seeds: u32,
    /// Leechers the swarm still reports as unfinished.
    pub leechers: u32,
    /// Size of the whole torrent, not of the wanted subset.
    pub total_bytes: u64,
    /// Size of the files the user wants; zero before a selection.
    pub wanted_bytes: u64,
    /// Bytes of the wanted subset already written.
    pub wanted_done_bytes: u64,
    /// Piece count from metadata; zero until metadata exists.
    pub piece_count: u32,
    /// Piece size in bytes; zero until metadata exists.
    pub piece_length: u64,
}

/// Asynchronous notifications raised by the engine itself.
///
/// The adapter translates alerts into these before they leave the session
/// thread, so the service never touches a libtorrent type.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum BackendEvent {
    /// Metadata arrived; `files` is the list the engine now knows.
    MetadataReceived {
        task_id: TaskId,
        files: Vec<FileEntry>,
    },
    /// The engine reported an error for a torrent.
    TorrentError { task_id: TaskId, message: String },
    /// A tracker answered, warned, failed or was scraped.
    TrackerStatus {
        task_id: TaskId,
        update: TrackerStatusUpdate,
    },
    /// Storage was moved; `save_path` is the new destination directory as
    /// the engine reports it. The durable record is updated only now, never
    /// when the move is merely requested.
    StorageMoved { task_id: TaskId, save_path: String },
    /// Moving storage failed; the data and the old `save_path` stay as they
    /// were (libtorrent moves with fail-if-exist, so nothing is overwritten).
    StorageMovedFailed { task_id: TaskId, message: String },
    /// A detailed activity event (peer, piece, hash, file, session).
    /// `task_id` is `None` for session-wide events.
    Activity {
        task_id: Option<TaskId>,
        category: ActivityCategory,
        level: ActivityLevel,
        message: String,
    },
}

pub trait Backend: Send + Sync + 'static {
    /// Installs the sink for [`BackendEvent`]s. The service calls this once,
    /// before issuing commands.
    fn set_event_sink(&self, sink: UnboundedSender<BackendEvent>);

    /// Parses the input just enough to learn the torrent identity. Nothing is
    /// added yet, so a rejected input leaves no trace.
    fn identify(&self, input: &AddInput) -> Result<TorrentKey, EngineError>;

    /// Trackers found in the source before it is added. The add dialog edits
    /// this list so it can replace, not merely append to, the source trackers.
    fn trackers(&self, input: &AddInput) -> Result<Vec<Tracker>, EngineError>;

    /// Starts the torrent. Resolves once the engine accepted it; metadata and
    /// payload progress arrive later.
    fn add(&self, task_id: TaskId, request: BackendAddRequest) -> EngineFuture<'_, ()>;

    /// Undoes an add: drops the torrent from the engine without touching data.
    ///
    /// libtorrent accepts a torrent before its metadata arrives, so the engine
    /// has no separate "cancel" for one it already holds; this removes the
    /// torrent and reports `NotFound` when it never held it.
    fn cancel_add<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    fn pause<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    fn resume<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    /// Forces a full recheck of the local data. The service decides whether
    /// the task is in a state where a recheck makes sense.
    fn recheck<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    /// Forces an immediate announce to every tracker.
    fn reannounce<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    /// Starts moving the task's data to `new_dir`. Resolves once the engine
    /// accepted the move; the outcome arrives later as
    /// [`BackendEvent::StorageMoved`] or
    /// [`BackendEvent::StorageMovedFailed`]. Existing files at the
    /// destination must never be overwritten.
    /// `relocate` points the task at data already in `new_dir` without
    /// moving files; the engine then rechecks what it finds there.
    fn move_storage<'a>(
        &'a self,
        task_id: &'a TaskId,
        new_dir: String,
        relocate: bool,
    ) -> EngineFuture<'a, ()>;

    /// Raw bencoded info dictionary, for exporting a `.torrent` file.
    /// Errors while metadata has not arrived yet.
    fn info_section<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, Vec<u8>>;

    /// Sets download priorities (0/1/4/7) for the named files.
    fn set_file_priorities<'a>(
        &'a self,
        task_id: &'a TaskId,
        priorities: Vec<FilePriority>,
    ) -> EngineFuture<'a, ()>;

    fn remove<'a>(&'a self, task_id: &'a TaskId, delete_data: bool) -> EngineFuture<'a, ()>;

    /// Files known from the metadata; empty while the metadata is missing.
    fn files<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, Vec<FileEntry>>;

    /// Peers connected to the task right now; empty while paused or when
    /// the task is not attached to the engine.
    fn peers<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, Vec<Peer>>;

    fn set_selection<'a>(&'a self, task_id: &'a TaskId, selected: Vec<u32>)
    -> EngineFuture<'a, ()>;

    /// Applies the per-torrent switches to an already attached torrent. Used
    /// when a preview is committed: the dialog chooses them after the transient
    /// handle already exists.
    fn set_advanced<'a>(
        &'a self,
        task_id: &'a TaskId,
        advanced: AdvancedOptions,
    ) -> EngineFuture<'a, ()>;

    /// Applies per-torrent caps to an attached torrent. Zero removes the extra
    /// cap but never disables the session limit.
    fn set_torrent_limits<'a>(
        &'a self,
        task_id: &'a TaskId,
        limits: TorrentLimits,
    ) -> EngineFuture<'a, ()>;

    /// Replaces the attached torrent's tracker list. An empty list removes
    /// every tracker; it does not fall back to the source list.
    fn set_trackers<'a>(
        &'a self,
        task_id: &'a TaskId,
        trackers: Vec<Tracker>,
    ) -> EngineFuture<'a, ()>;

    /// Last known status, or `None` when the task is not attached to the
    /// engine (for example a task restored from disk before a resume).
    fn status<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, Option<BackendStatus>>;

    fn set_session_limits(&self, limits: SessionLimits) -> EngineFuture<'_, ()>;

    /// Replaces the session IP filter with exactly these blocked
    /// ranges (single-address ranges for bans, wider ones from an
    /// ipfilter file); an empty list lets everyone in again. Applied
    /// at startup and after every change, so the filter always matches
    /// the files the user edits.
    fn set_ip_filter(&self, ranges: Vec<(IpAddr, IpAddr)>) -> EngineFuture<'_, ()>;

    fn shutdown(&self) -> EngineFuture<'_, ()>;
}
