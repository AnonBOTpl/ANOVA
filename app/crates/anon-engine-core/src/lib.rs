//! Engine-neutral types for the ANON Torrent engine adapter.
//!
//! Nothing in this crate depends on libtorrent or on its Rust binding. The
//! public API of the engine uses only the types defined here; the
//! libtorrent-backed adapter lives in `anon-engine-libtorrent` and implements
//! [`Backend`] by translating into these types.

use std::future::Future;
use std::pin::Pin;

mod activity;
mod backend;
mod dto;
mod engine;
mod error;
mod events;
#[cfg(test)]
mod fake;
mod limits;
mod registry;
mod search;
mod state;
mod store;
mod task_id;
#[cfg(test)]
mod test_support;
mod torrent_key;

pub use activity::{
    ACTIVITY_CAP_GLOBAL, ACTIVITY_CAP_PER_TASK, ACTIVITY_MERGE_WINDOW_SECS, ActivityCategory,
    ActivityEvent, ActivityLevel, ActivityLog,
};
pub use backend::{Backend, BackendAddRequest, BackendEvent, BackendStatus};
pub use dto::{
    AddInput, AddOptions, AddOutcome, AdvancedOptions, CommitOptions, EngineEvent, EngineEventKind,
    FileEntry, FilePriority, FileSelection, PreviewSnapshot, PreviewStart, Snapshot,
    TorrentSnapshot, Tracker, TrackerState, TrackerStatus, TrackerStatusUpdate, TrackerUpdateKind,
    validate_trackers,
};
pub use engine::{EngineService, TorrentEngine};
pub use error::EngineError;
pub use events::{EventStream, EventStreamError};
pub use limits::{MAX_LIMIT_BPS, SessionLimits, TorrentLimits, validate_limit_bps};
pub use registry::{AddDecision, TaskRegistry};
pub use search::{
    SearchError, SearchFuture, SearchQuery, SearchResult, SearchSource, merge_results,
};
pub use state::{EngineState, TorrentState};
pub use store::{TaskRecord, TaskStore, TorrentSource};
pub use task_id::TaskId;
pub use torrent_key::TorrentKey;

/// A boxed, `Send` future used by both sides of the engine contract.
pub type EngineFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, EngineError>> + Send + 'a>>;
