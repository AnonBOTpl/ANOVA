//! Data that crosses the engine boundary.
//!
//! These types are the contract: they never carry a libtorrent type, and the
//! UI will consume the same shapes later.

use std::collections::HashSet;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{EngineError, SessionLimits, TaskId, TorrentLimits, TorrentState};

/// What the user adds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddInput {
    Magnet(String),
    TorrentFile(PathBuf),
}

/// Per-torrent switches that do not fit the global session settings.
///
/// They are kept together so the dialog, the durable record and the engine
/// boundary all carry the same set. Defaults are the libtorrent defaults:
/// normal seeding, PEX enabled and DHT enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AdvancedOptions {
    /// Advertise whole pieces instead of downloading while seeding.
    pub super_seeding: bool,
    /// Disable Peer Exchange for this torrent.
    pub disable_pex: bool,
    /// Disable DHT for this torrent.
    pub disable_dht: bool,
}

/// One announce URL and its libtorrent tier. The tier is preserved because a
/// `.torrent` may deliberately put fallback trackers in a later tier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tracker {
    pub url: String,
    pub tier: u8,
}

impl Tracker {
    pub fn new(url: impl Into<String>, tier: u8) -> Tracker {
        Tracker {
            url: url.into(),
            tier,
        }
    }
}

/// Rejects an empty URL and duplicate announce URLs. The engine accepts a
/// tracker list as a set; keeping duplicates would make removal ambiguous.
pub fn validate_trackers(trackers: &[Tracker]) -> Result<(), EngineError> {
    let mut seen = HashSet::new();
    for tracker in trackers {
        if tracker.url.trim().is_empty() {
            return Err(EngineError::invalid_input(
                "trackers",
                "a tracker URL must not be empty",
            ));
        }
        if !seen.insert(tracker.url.trim()) {
            return Err(EngineError::invalid_input(
                "trackers",
                format!("tracker {} is listed twice", tracker.url.trim()),
            ));
        }
    }
    Ok(())
}

/// Per-add settings: the destination, the files the dialog chose, whether
/// the torrent should start paused and the per-torrent advanced switches.
/// All of them are durable before the engine sees the torrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddOptions {
    pub save_path: PathBuf,
    /// File indices to download. Empty means "metadata only", which is the
    /// preview default and must never start a payload transfer.
    pub selected: Vec<u32>,
    /// The user's start/pause intent.
    pub paused: bool,
    /// Network/seeding switches selected for this torrent.
    pub advanced: AdvancedOptions,
}

impl AddOptions {
    /// The behaviour of every call that predates pre-add selection.
    pub fn at(save_path: impl Into<PathBuf>) -> AddOptions {
        AddOptions {
            save_path: save_path.into(),
            selected: Vec::new(),
            paused: false,
            advanced: AdvancedOptions::default(),
        }
    }
}

/// What `start_preview` did. A preview never writes a task record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewStart {
    /// A new transient handle; metadata and files arrive without payload.
    Started(TaskId),
    /// The same torrent is already being previewed; reuse that handle.
    Reuse(TaskId),
    /// The torrent is already a durable task; the dialog should select it.
    AlreadyAdded(TaskId),
}

/// Read-only view of a preview. It mirrors what the dialog needs instead of
/// pretending a task already exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewSnapshot {
    pub preview_id: TaskId,
    pub state: TorrentState,
    pub save_path: String,
    pub files: Vec<FileEntry>,
    /// Trackers found in the source; the add dialog edits this list before
    /// committing it to the durable task.
    pub trackers: Vec<Tracker>,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
}

/// The decision the dialog sends once the user accepts the preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitOptions {
    /// Overrides the destination chosen when the preview started.
    pub save_path: Option<PathBuf>,
    pub selected: Vec<u32>,
    pub paused: bool,
    /// Applied to the preview handle before it becomes a task.
    pub advanced: AdvancedOptions,
    /// Full tracker list, including removals. `None` keeps the preview's
    /// source list; `Some([])` explicitly removes every tracker.
    pub trackers: Option<Vec<Tracker>>,
    /// Per-torrent caps chosen in the dialog. Zero in a direction means no
    /// extra cap beyond the session limit; applied before the selection so
    /// the first payload already runs under the chosen caps.
    pub limits: TorrentLimits,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddOutcome {
    pub task_id: TaskId,
    /// True when the torrent was already known and nothing new was created.
    pub is_duplicate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub index: u32,
    pub path: String,
    pub size: u64,
    pub selected: bool,
}

/// The files the user wants. An empty list means "download nothing", which is
/// a valid choice and must not start any payload transfer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileSelection {
    pub selected: Vec<u32>,
}

impl FileSelection {
    /// Rejects indices the torrent does not have and repeated indices.
    pub fn validate(&self, file_count: usize) -> Result<(), EngineError> {
        let mut seen = HashSet::new();
        for index in &self.selected {
            if *index as usize >= file_count {
                return Err(EngineError::invalid_input(
                    "selection",
                    format!("file index {index} is out of range for {file_count} files"),
                ));
            }
            if !seen.insert(*index) {
                return Err(EngineError::invalid_input(
                    "selection",
                    format!("file index {index} is listed twice"),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentSnapshot {
    pub task_id: TaskId,
    pub state: TorrentState,
    pub save_path: String,
    pub paused: bool,
    pub files: Vec<FileEntry>,
    pub downloaded_bytes: u64,
    pub uploaded_bytes: u64,
    /// Payload rates of the running session, bytes per second.
    pub download_rate: u32,
    pub upload_rate: u32,
    /// Per-torrent caps; zero means the global session limit is the only cap.
    pub limits: TorrentLimits,
    /// Trackers attached to this task; empty when the source had none and
    /// the user did not add any.
    pub trackers: Vec<Tracker>,
    /// Peers connected to this torrent right now.
    pub peers: u32,
    /// Seeds the swarm reports for this torrent.
    pub seeds: u32,
    /// Leechers the swarm still reports as unfinished.
    pub leechers: u32,
    /// Size of the whole torrent; zero while the metadata is unknown.
    pub total_bytes: u64,
    /// Size of the files the user wants; zero before a selection.
    pub wanted_bytes: u64,
    /// Bytes of the wanted subset already written to disk.
    pub wanted_done_bytes: u64,
}

impl TorrentSnapshot {
    /// Progress of the wanted subset, or `None` when nothing is wanted yet.
    ///
    /// Returning a percentage here would require dividing by zero before the
    /// user selects a file, so callers get an explicit "unknown" instead.
    pub fn progress(&self) -> Option<f64> {
        (self.wanted_bytes > 0).then(|| {
            // The wanted size may shrink after the fact (a selection change),
            // so a ratio above one is clamped instead of shown as 102 %.
            (self.wanted_done_bytes as f64 / self.wanted_bytes as f64).min(1.0)
        })
    }
}

/// Full state plus the sequence number it corresponds to, so a subscriber
/// that lost events can refresh without guessing what it missed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub tasks: Vec<TorrentSnapshot>,
    pub limits: SessionLimits,
    pub sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineEvent {
    pub sequence: u64,
    pub kind: EngineEventKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EngineEventKind {
    TaskAdded {
        task_id: TaskId,
        duplicate: bool,
    },
    MetadataReceived {
        task_id: TaskId,
        files: Vec<FileEntry>,
    },
    PauseChanged {
        task_id: TaskId,
        paused: bool,
    },
    SelectionChanged {
        task_id: TaskId,
        selected: Vec<u32>,
    },
    /// An error the engine reported for a torrent, already summarised.
    TaskError {
        task_id: TaskId,
        message: String,
    },
    LimitsChanged {
        limits: SessionLimits,
    },
    TorrentLimitsChanged {
        task_id: TaskId,
        limits: TorrentLimits,
    },
    TrackersChanged {
        task_id: TaskId,
        trackers: Vec<Tracker>,
    },
    TaskRemoved {
        task_id: TaskId,
    },
    Shutdown,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TorrentState;

    fn snapshot(wanted_bytes: u64, wanted_done_bytes: u64) -> TorrentSnapshot {
        TorrentSnapshot {
            task_id: TaskId::generate().expect("random task id"),
            state: TorrentState::Downloading,
            save_path: "C:\\downloads".to_owned(),
            paused: false,
            files: Vec::new(),
            downloaded_bytes: wanted_done_bytes,
            uploaded_bytes: 0,
            download_rate: 0,
            upload_rate: 0,
            limits: TorrentLimits::default(),
            trackers: Vec::new(),
            peers: 0,
            seeds: 0,
            leechers: 0,
            total_bytes: 6_291_456,
            wanted_bytes,
            wanted_done_bytes,
        }
    }

    #[test]
    fn progress_of_an_empty_selection_is_unknown() {
        assert_eq!(snapshot(0, 0).progress(), None);
        assert_eq!(
            snapshot(0, 0).progress(),
            None,
            "a zero wanted size must never divide"
        );
    }

    #[test]
    fn progress_is_wanted_done_over_wanted_size() {
        assert_eq!(snapshot(4_194_304, 0).progress(), Some(0.0));
        assert_eq!(snapshot(4_194_304, 2_097_152).progress(), Some(0.5));
        assert_eq!(snapshot(4_194_304, 4_194_304).progress(), Some(1.0));
    }

    #[test]
    fn progress_never_exceeds_one() {
        // A selection change can leave more bytes done than wanted.
        assert_eq!(snapshot(1_000, 4_000).progress(), Some(1.0));
    }
}
