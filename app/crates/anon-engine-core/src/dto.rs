//! Data that crosses the engine boundary.
//!
//! These types are the contract: they never carry a libtorrent type, and the
//! UI will consume the same shapes later.

use std::collections::HashSet;
use std::path::PathBuf;

use crate::{EngineError, SessionLimits, TaskId, TorrentState};

/// What the user adds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddInput {
    Magnet(String),
    TorrentFile(PathBuf),
}

/// Per-add settings. v0.1 has a single download directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddOptions {
    pub save_path: PathBuf,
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
    /// Zero while the metadata is unknown.
    pub total_bytes: u64,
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
    TaskRemoved {
        task_id: TaskId,
    },
    Shutdown,
}
