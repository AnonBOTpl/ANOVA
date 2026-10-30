//! libtorrent-backed implementation of the ANON Torrent engine contract.
//!
//! This is the only crate that depends on `rbtorrent` (libtorrent). It
//! implements [`Backend`](anon_engine_core::Backend), so no libtorrent type can
//! appear in the public contract: states are mapped, errors are copied into
//! strings, and handles never leave the session thread.
//!
//! Planned for a later step of stage 2: forwarding libtorrent alerts
//! (metadata, errors) as domain events, and native resume data.

mod actor;
mod backend;
mod config;
mod mapping;

pub use backend::LibtorrentBackend;
pub use config::SessionConfig;
