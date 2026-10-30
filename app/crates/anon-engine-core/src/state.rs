//! Torrent states as the application sees them.
//!
//! The adapter reports an [`EngineState`]; the application consumes a
//! [`TorrentState`]. The mapping is explicit and total, including a branch for
//! states this version does not recognize, so an engine upgrade cannot produce
//! a panicking conversion.

use serde::{Deserialize, Serialize};

/// State reported by the torrent engine, reduced to what the adapter uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EngineState {
    CheckingFiles,
    DownloadingMetadata,
    Downloading,
    Finished,
    Seeding,
    CheckingResumeData,
    /// A state code this version does not know.
    Unknown,
}

/// State exposed to the application and the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum TorrentState {
    /// Waiting for metadata; no files are known and no payload may arrive.
    FetchingMetadata,
    CheckingFiles,
    CheckingResumeData,
    Downloading,
    Finished,
    Seeding,
    /// Paused by the user. Kept separately from the engine state because the
    /// engine reports a paused torrent as simply idling.
    Paused,
    /// Known from persisted state but not attached to a running session. The
    /// adapter never reports this for a task it has just added.
    NotRunning,
    /// The engine reported an error; the message is a copy.
    Error {
        message: String,
    },
    /// A state this version does not know.
    Unknown,
}

impl TorrentState {
    /// Maps an engine state to the domain state.
    ///
    /// Precedence: a non-empty engine error wins over everything, then the
    /// user's pause intent, then the engine state.
    pub fn from_engine(state: EngineState, paused: bool, error: Option<&str>) -> TorrentState {
        if let Some(message) = error.filter(|message| !message.is_empty()) {
            return TorrentState::Error {
                message: message.to_owned(),
            };
        }
        if paused {
            return TorrentState::Paused;
        }
        match state {
            EngineState::CheckingFiles => TorrentState::CheckingFiles,
            EngineState::DownloadingMetadata => TorrentState::FetchingMetadata,
            EngineState::Downloading => TorrentState::Downloading,
            EngineState::Finished => TorrentState::Finished,
            EngineState::Seeding => TorrentState::Seeding,
            EngineState::CheckingResumeData => TorrentState::CheckingResumeData,
            EngineState::Unknown => TorrentState::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_engine_state_has_a_domain_counterpart() {
        let cases = [
            (EngineState::CheckingFiles, TorrentState::CheckingFiles),
            (
                EngineState::DownloadingMetadata,
                TorrentState::FetchingMetadata,
            ),
            (EngineState::Downloading, TorrentState::Downloading),
            (EngineState::Finished, TorrentState::Finished),
            (EngineState::Seeding, TorrentState::Seeding),
            (
                EngineState::CheckingResumeData,
                TorrentState::CheckingResumeData,
            ),
            (EngineState::Unknown, TorrentState::Unknown),
        ];
        for (engine, expected) in cases {
            assert_eq!(
                TorrentState::from_engine(engine, false, None),
                expected,
                "{engine:?}"
            );
        }
    }

    #[test]
    fn metadata_state_is_fetching_metadata() {
        assert_eq!(
            TorrentState::from_engine(EngineState::DownloadingMetadata, false, None),
            TorrentState::FetchingMetadata
        );
    }

    #[test]
    fn pause_intent_wins_over_the_engine_state() {
        for engine in [
            EngineState::DownloadingMetadata,
            EngineState::Downloading,
            EngineState::Seeding,
        ] {
            assert_eq!(
                TorrentState::from_engine(engine, true, None),
                TorrentState::Paused,
                "{engine:?}"
            );
        }
    }

    #[test]
    fn engine_error_wins_over_pause_and_state() {
        assert_eq!(
            TorrentState::from_engine(EngineState::Downloading, true, Some("no space left")),
            TorrentState::Error {
                message: "no space left".to_owned()
            }
        );
        // An empty message is not an error.
        assert_eq!(
            TorrentState::from_engine(EngineState::Downloading, true, Some("")),
            TorrentState::Paused
        );
    }

    #[test]
    fn unknown_engine_state_stays_visible() {
        assert_eq!(
            TorrentState::from_engine(EngineState::Unknown, false, None),
            TorrentState::Unknown
        );
    }

    #[test]
    fn states_round_trip_through_json() {
        for state in [
            TorrentState::FetchingMetadata,
            TorrentState::Paused,
            TorrentState::NotRunning,
            TorrentState::Error {
                message: "bad torrent".to_owned(),
            },
        ] {
            let json = serde_json::to_string(&state).expect("serialize");
            assert_eq!(
                serde_json::from_str::<TorrentState>(&json).expect("deserialize"),
                state
            );
        }
    }
}
