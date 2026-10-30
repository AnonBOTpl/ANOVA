//! libtorrent-backed implementation of the ANON Torrent engine contract.
//!
//! This is the only crate allowed to depend on `rbtorrent` (libtorrent). It
//! translates engine values into the types from `anon-engine-core`; no
//! libtorrent type may appear in the public contract.
//!
//! The session actor, its worker thread and the headless integration test are
//! added in the following steps of stage 2. Until then this crate is an empty
//! skeleton on purpose: it must not advertise behavior it does not have.
