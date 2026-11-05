//! libtorrent-backed implementation of the ANON Torrent engine contract.
//!
//! This is the only crate that depends on `rbtorrent` (libtorrent). It
//! implements [`Backend`](anon_engine_core::Backend), so no libtorrent type can
//! appear in the public contract: states are mapped, errors are copied into
//! strings, and handles never leave the session thread.
//!
//! libtorrent alerts (metadata, errors) are forwarded as domain events, and
//! native resume data is written at shutdown and read on add, so a restart
//! keeps the pieces and priorities it already had.

mod actor;
mod backend;
mod config;
mod mapping;
mod rate;

pub use backend::LibtorrentBackend;
pub use config::SessionConfig;
