//! The engine-facing side of the contract.
//!
//! `Backend` is implemented by the libtorrent adapter (and by a fake in
//! tests). It still uses only domain types: parsing a magnet or a `.torrent`
//! happens behind this trait, but the result is a [`TorrentKey`], never an
//! engine handle.

use crate::store::TorrentSource;
use crate::{
    AddInput, EngineError, EngineFuture, EngineState, FileEntry, SessionLimits, TaskId, TorrentKey,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendAddRequest {
    pub source: TorrentSource,
    pub save_path: String,
}

/// A point-in-time report from the engine about one torrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendStatus {
    pub state: EngineState,
    /// Pause state as the engine sees it; the user's intent is kept separately.
    pub paused: bool,
    pub error: Option<String>,
    pub downloaded_bytes: u64,
    pub uploaded_bytes: u64,
    pub total_bytes: u64,
}

pub trait Backend: Send + Sync + 'static {
    /// Parses the input just enough to learn the torrent identity. Nothing is
    /// added yet, so a rejected input leaves no trace.
    fn identify(&self, input: &AddInput) -> Result<TorrentKey, EngineError>;

    /// Starts the torrent. Resolves once the engine accepted it; metadata and
    /// payload progress arrive later.
    fn add(&self, task_id: TaskId, request: BackendAddRequest) -> EngineFuture<'_, ()>;

    /// Aborts an add that has not completed yet.
    fn cancel_add<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    fn pause<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    fn resume<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()>;

    fn remove<'a>(&'a self, task_id: &'a TaskId, delete_data: bool) -> EngineFuture<'a, ()>;

    /// Files known from the metadata; empty while the metadata is missing.
    fn files<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, Vec<FileEntry>>;

    fn set_selection<'a>(&'a self, task_id: &'a TaskId, selected: Vec<u32>)
    -> EngineFuture<'a, ()>;

    /// Last known status, or `None` when the task is not attached to the
    /// engine (for example a task restored from disk before a resume).
    fn status<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, Option<BackendStatus>>;

    fn set_session_limits(&self, limits: SessionLimits) -> EngineFuture<'_, ()>;

    fn shutdown(&self) -> EngineFuture<'_, ()>;
}
