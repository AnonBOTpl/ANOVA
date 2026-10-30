//! Translation from libtorrent values to the domain types.
//!
//! This is the only place where a libtorrent state or error becomes something
//! the rest of the application can see. Text is copied, never borrowed.

use anon_engine_core::{EngineError, EngineState, TorrentKey};
use rbtorrent::AddTorrentParams;

pub(crate) fn map_engine_error(error: rbtorrent::Error) -> EngineError {
    EngineError::Engine {
        message: error.to_string(),
    }
}

/// Settings validation failures are not `rbtorrent::Error`; they are reported
/// by the settings layer and carry their own message.
pub(crate) fn map_settings_error(error: rbtorrent::SettingsError) -> EngineError {
    EngineError::Engine {
        message: error.to_string(),
    }
}

pub(crate) fn map_state(state: rbtorrent::TorrentState) -> EngineState {
    // `State` is non-exhaustive: an engine upgrade must not panic here.
    match state {
        rbtorrent::TorrentState::CheckingFiles => EngineState::CheckingFiles,
        rbtorrent::TorrentState::DownloadingMetadata => EngineState::DownloadingMetadata,
        rbtorrent::TorrentState::Downloading => EngineState::Downloading,
        rbtorrent::TorrentState::Finished => EngineState::Finished,
        rbtorrent::TorrentState::Seeding => EngineState::Seeding,
        rbtorrent::TorrentState::CheckingResumeData => EngineState::CheckingResumeData,
        _ => EngineState::Unknown,
    }
}

pub(crate) fn key_from_params(params: &AddTorrentParams) -> Result<TorrentKey, EngineError> {
    let hashes = params.info_hashes();
    TorrentKey::new(
        hashes.v1().map(|hash| hash.0),
        hashes.v2().map(|hash| hash.0),
    )
}
