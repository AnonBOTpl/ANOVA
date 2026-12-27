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
mod bans;
mod dto;
mod engine;
mod error;
mod events;
#[cfg(test)]
mod fake;
mod ipfilter;
mod limits;
mod registry;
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
pub use bans::{BanStore, ParsedBans, parse_ban_ip, parse_bans_text};
pub use dto::{
    AddInput, AddOptions, AddOutcome, AdvancedOptions, CommitOptions, EngineEvent, EngineEventKind,
    FileEntry, FilePriority, FileSelection, Peer, PeerFlagState, PreviewSnapshot, PreviewStart,
    Snapshot, TorrentSnapshot, Tracker, TrackerState, TrackerStatus, TrackerStatusUpdate,
    TrackerUpdateKind, peer_flag_letters, peer_is_connected, validate_trackers,
};
pub use engine::{EngineService, TorrentEngine};
pub use error::EngineError;
pub use events::{EventStream, EventStreamError};
pub use ipfilter::{IpFilterFile, ParsedIpFilter, parse_ipfilter_text};
pub use limits::{MAX_LIMIT_BPS, SessionLimits, TorrentLimits, validate_limit_bps};
pub use registry::{AddDecision, TaskRegistry};
pub use state::{EngineState, TorrentState};
pub use store::{TaskRecord, TaskStore, TorrentSource};
pub use task_id::TaskId;
pub use torrent_key::TorrentKey;

/// A boxed, `Send` future used by both sides of the engine contract.
pub type EngineFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, EngineError>> + Send + 'a>>;
