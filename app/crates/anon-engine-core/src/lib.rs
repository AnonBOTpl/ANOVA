//! Engine-neutral types for the ANON Torrent engine adapter.
//!
//! Nothing in this crate depends on libtorrent or on its Rust binding. The
//! public API of the engine uses only the types defined here; the
//! libtorrent-backed adapter lives in `anon-engine-libtorrent` and translates
//! into these types at its boundary.

mod error;
mod limits;
mod registry;
mod state;
mod store;
mod task_id;
#[cfg(test)]
mod test_support;
mod torrent_key;

pub use error::EngineError;
pub use limits::{MAX_LIMIT_BPS, SessionLimits, validate_limit_bps};
pub use registry::{AddDecision, TaskRegistry};
pub use state::{EngineState, TorrentState};
pub use store::{TaskRecord, TaskStore, TorrentSource};
pub use task_id::TaskId;
pub use torrent_key::TorrentKey;
