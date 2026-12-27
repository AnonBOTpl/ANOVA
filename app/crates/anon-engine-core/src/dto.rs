//! Data that crosses the engine boundary.
//!
//! These types are the contract: they never carry a libtorrent type, and the
//! UI will consume the same shapes later.

use std::collections::HashSet;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::activity::ActivityEvent;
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
    /// Download pieces in order (preview the start of a film).
    #[serde(default)]
    pub sequential: bool,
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

/// How the last contact with one tracker went, as the UI words it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrackerState {
    /// No announce has answered yet this session.
    #[default]
    Unknown,
    /// The last announce succeeded.
    Working,
    /// The tracker answered but sent a warning.
    Warning,
    /// The last announce failed.
    Error,
}

/// The last known status of one tracker of one task.
///
/// Built by merging [`TrackerStatusUpdate`]s: an announce reply, an error, a
/// warning and a scrape each fill different fields, so no single alert
/// carries the whole picture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackerStatus {
    pub url: String,
    pub state: TrackerState,
    /// Peers the last successful announce returned.
    pub peers: Option<u32>,
    /// Seeds the last scrape reported (`complete`).
    pub seeds: Option<u32>,
    /// Leechers the last scrape reported (`incomplete`).
    pub leechers: Option<u32>,
    /// The tracker's own words: a failure reason or a warning.
    pub message: Option<String>,
    /// Unix seconds of the last update merged into this status.
    pub updated_at: u64,
}

impl TrackerStatus {
    pub fn new(url: impl Into<String>) -> TrackerStatus {
        TrackerStatus {
            url: url.into(),
            state: TrackerState::Unknown,
            peers: None,
            seeds: None,
            leechers: None,
            message: None,
            updated_at: 0,
        }
    }

    /// Folds one alert's worth of news into the status.
    ///
    /// A scrape only fills the seed/leech counts: it must not downgrade a
    /// working tracker, and a failed scrape is not an announce failure, so
    /// it only leaves a message while nothing better is known.
    ///
    /// Errors have hysteresis so the status does not flap: a failure the
    /// tracker itself answered ("unregistered torrent") is an error at
    /// once, but a local failure — timeout, or libtorrent skipping the
    /// announce as unreachable — only downgrades a working tracker from
    /// the second failure in a row. The first one keeps the state and
    /// counts, and leaves its message as a hint.
    pub fn apply(&mut self, update: &TrackerStatusUpdate) {
        self.updated_at = update.updated_at;
        match &update.kind {
            TrackerUpdateKind::Reply { peers } => {
                self.state = TrackerState::Working;
                self.peers = Some(*peers);
                self.message = None;
            }
            TrackerUpdateKind::Warning { message } => {
                // Warnings often ride along with a successful reply; they
                // must not downgrade a working tracker either.
                if self.state != TrackerState::Working {
                    self.state = TrackerState::Warning;
                }
                self.message = Some(message.clone());
            }
            TrackerUpdateKind::Error {
                message,
                times_in_row,
                answered,
            } => {
                let proven = matches!(self.state, TrackerState::Working | TrackerState::Warning);
                if *answered || !proven || *times_in_row >= 2 {
                    self.state = TrackerState::Error;
                }
                self.message = Some(message.clone());
            }
            TrackerUpdateKind::Scrape { seeds, leechers } => {
                self.seeds = Some(*seeds);
                self.leechers = Some(*leechers);
            }
            TrackerUpdateKind::ScrapeFailed { message } => {
                if self.state == TrackerState::Unknown {
                    self.message = Some(message.clone());
                }
            }
        }
    }
}

/// One tracker alert, translated by the adapter before it leaves the
/// session thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackerStatusUpdate {
    pub url: String,
    pub kind: TrackerUpdateKind,
    /// Unix seconds when the alert arrived.
    pub updated_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackerUpdateKind {
    Reply {
        peers: u32,
    },
    Warning {
        message: String,
    },
    Error {
        message: String,
        /// Consecutive announce failures, as libtorrent counts them.
        times_in_row: u32,
        /// True when the tracker itself answered with a failure reason,
        /// as opposed to a local failure (timeout, unreachable socket).
        answered: bool,
    },
    Scrape {
        seeds: u32,
        leechers: u32,
    },
    ScrapeFailed {
        message: String,
    },
}

/// Rejects an empty URL and duplicate announce URLs. The engine accepts a
/// tracker list as a set; keeping duplicates would make removal ambiguous.
/// Schemes libtorrent can announce to. Anything else in a tracker list
/// (file:, gopher:, a bare host) is refused or skipped, never dialed.
pub fn tracker_scheme_allowed(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    ["http://", "https://", "udp://", "wss://", "ws://"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
}

/// Drops trackers ANOVA must not announce to, returning what was dropped
/// so the caller can log it. Used for lists that arrive inside a
/// `.torrent` or magnet: one bad entry must not reject the whole task.
pub fn filter_trackers(trackers: Vec<Tracker>) -> (Vec<Tracker>, Vec<String>) {
    let mut kept = Vec::new();
    let mut dropped = Vec::new();
    for tracker in trackers {
        if tracker_scheme_allowed(&tracker.url) {
            kept.push(tracker);
        } else {
            dropped.push(tracker.url);
        }
    }
    (kept, dropped)
}

/// One connected peer of one task, as the Peers tab shows it.
///
/// Built by the adapter from a libtorrent peer-info alert; the core never
/// sees the engine's own flag bits, only the letters they map to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Peer {
    /// Remote IP address as text; empty for peers without an endpoint (I2P).
    pub ip: String,
    pub port: u16,
    /// Transport label: "BT", "µTP" or "Web seed".
    pub connection: String,
    /// qBittorrent-style flag letters, e.g. "D H P"; see
    /// [`peer_flag_letters`].
    pub flags: String,
    /// Client identification string; empty until the handshake names it.
    pub client: String,
    /// How much of the torrent the peer has, in permille (0..=1000).
    pub progress_permille: u32,
    /// Payload rates to and from this peer, bytes per second.
    pub download_rate: u32,
    pub upload_rate: u32,
    /// Payload bytes exchanged with this peer this session.
    pub downloaded_bytes: u64,
    pub uploaded_bytes: u64,
}

/// The peer state the flag letters are derived from, in domain terms.
///
/// The adapter fills this from libtorrent's peer flags and source flags;
/// keeping the mapping here makes it testable without the engine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PeerFlagState {
    /// We want pieces this peer has.
    pub interesting: bool,
    /// The peer chokes us.
    pub choked: bool,
    /// The peer wants pieces we have.
    pub remote_interested: bool,
    /// We choke the peer.
    pub remote_choked: bool,
    pub optimistic_unchoke: bool,
    pub snubbed: bool,
    /// We dialed the peer; false means it connected to us.
    pub outgoing: bool,
    pub handshake: bool,
    pub connecting: bool,
    pub utp: bool,
    pub encrypted: bool,
    pub from_dht: bool,
    pub from_pex: bool,
}

/// qBittorrent-style flag letters for one peer, space-separated.
///
/// D/d: downloading from the peer / interested but choked by it.
/// U/u: uploading to the peer / it is interested but choked by us.
/// O optimistic unchoke, S snubbed, I incoming connection,
/// ? handshake or connecting, X found via PEX, H found via DHT,
/// E encrypted, P µTP transport.
pub fn peer_flag_letters(state: &PeerFlagState) -> String {
    let mut letters: Vec<&str> = Vec::new();
    if state.interesting {
        letters.push(if state.choked { "d" } else { "D" });
    }
    if state.remote_interested {
        letters.push(if state.remote_choked { "u" } else { "U" });
    }
    if state.optimistic_unchoke {
        letters.push("O");
    }
    if state.snubbed {
        letters.push("S");
    }
    if !state.outgoing {
        letters.push("I");
    }
    if state.handshake || state.connecting {
        letters.push("?");
    }
    if state.from_pex {
        letters.push("X");
    }
    if state.from_dht {
        letters.push("H");
    }
    if state.encrypted {
        letters.push("E");
    }
    if state.utp {
        letters.push("P");
    }
    letters.join(" ")
}

/// Whether the peer connection is established.
///
/// libtorrent's peer-info list also carries peers still dialing or
/// handshaking (flag "?", no client, 0% progress); the Peers tab shows
/// only connected peers, like qBittorrent.
pub fn peer_is_connected(state: &PeerFlagState) -> bool {
    !state.handshake && !state.connecting
}

pub fn validate_trackers(trackers: &[Tracker]) -> Result<(), EngineError> {
    let mut seen = HashSet::new();
    for tracker in trackers {
        if !tracker_scheme_allowed(&tracker.url) {
            return Err(EngineError::invalid_input(
                "trackers",
                format!(
                    "tracker {} uses a scheme ANOVA does not announce to",
                    tracker.url.trim()
                ),
            ));
        }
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
    /// libtorrent download priority: 0 = do not download, 1 = low,
    /// 4 = normal (the default), 7 = high.
    pub priority: u8,
    /// Bytes of this file already downloaded (piece granularity).
    pub downloaded: u64,
    /// Owned piece ranges as permyriad (0-10000) of the file, for the bar.
    pub pieces: Vec<(u16, u16)>,
}

/// One file's non-default download priority, as persisted in the record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePriority {
    pub index: u32,
    pub priority: u8,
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
    /// Destination directory while the task's data is being moved there;
    /// `None` when no move is in flight. `save_path` still names the old
    /// directory until the move succeeds.
    pub moving_to: Option<String>,
    /// Sequential (in-order) piece download for this task.
    pub sequential: bool,
    pub category: Option<String>,
    pub paused: bool,
    /// Display name cached from metadata; lets snapshots skip the file
    /// list of every task except the selected one.
    pub name: Option<String>,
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
    /// Last known status per tracker URL, merged from tracker alerts.
    /// A tracker with no entry has not answered yet this session.
    pub tracker_statuses: Vec<TrackerStatus>,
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
    /// When the task was added, unix millis from the durable record.
    pub added_at_ms: u64,
    /// Info-hash hex (v1 preferred, else v2) from the record.
    pub info_hash: Option<String>,
    pub piece_count: u32,
    pub piece_length: u64,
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
    /// Merged activity entries, oldest first (session-only).
    pub activity: Vec<ActivityEvent>,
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
    /// A tracker alert merged into a new status for one tracker.
    TrackerStatusChanged {
        task_id: TaskId,
        status: TrackerStatus,
    },
    TaskRemoved {
        task_id: TaskId,
    },
    /// A move of the task's data to another directory has started. The
    /// snapshot carries `moving_to` until `TaskMoved`/`TaskMoveFailed`.
    TaskMoveStarted {
        task_id: TaskId,
        from: String,
        to: String,
    },
    /// The data arrived; `save_path` is the new durable destination.
    TaskMoved {
        task_id: TaskId,
        save_path: String,
    },
    /// The move failed; the task stays at its old `save_path`.
    TaskMoveFailed {
        task_id: TaskId,
        message: String,
    },
    /// An activity entry was added or merged; the snapshot carries the log.
    ActivityChanged {
        event: ActivityEvent,
    },
    Shutdown,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TorrentState;

    #[test]
    fn tracker_schemes_are_whitelisted_and_filtered() {
        for good in [
            "udp://tracker.example:80/announce",
            "https://tracker.example/announce",
            "wss://tracker.example/announce",
        ] {
            assert!(tracker_scheme_allowed(good), "{good}");
        }
        for bad in ["file:///etc/passwd", "gopher://x", "tracker.example", ""] {
            assert!(!tracker_scheme_allowed(bad), "{bad}");
        }
        let (kept, dropped) = filter_trackers(vec![
            Tracker::new("udp://ok.example:80", 0),
            Tracker::new("file:///etc/passwd", 0),
        ]);
        assert_eq!(kept.len(), 1);
        assert_eq!(dropped, vec!["file:///etc/passwd".to_owned()]);
        assert!(validate_trackers(&[Tracker::new("file:///x", 0)]).is_err());
    }

    fn snapshot(wanted_bytes: u64, wanted_done_bytes: u64) -> TorrentSnapshot {
        TorrentSnapshot {
            task_id: TaskId::generate().expect("random task id"),
            state: TorrentState::Downloading,
            save_path: "C:\\downloads".to_owned(),
            moving_to: None,
            sequential: false,
            category: None,
            paused: false,
            name: None,
            files: Vec::new(),
            downloaded_bytes: wanted_done_bytes,
            uploaded_bytes: 0,
            download_rate: 0,
            upload_rate: 0,
            limits: TorrentLimits::default(),
            trackers: Vec::new(),
            tracker_statuses: Vec::new(),
            peers: 0,
            seeds: 0,
            leechers: 0,
            total_bytes: 6_291_456,
            wanted_bytes,
            wanted_done_bytes,
            added_at_ms: 0,
            info_hash: None,
            piece_count: 0,
            piece_length: 0,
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

    fn update(kind: TrackerUpdateKind, updated_at: u64) -> TrackerStatusUpdate {
        TrackerStatusUpdate {
            url: "udp://tracker.example:1337/announce".to_owned(),
            kind,
            updated_at,
        }
    }

    #[test]
    fn a_reply_marks_the_tracker_working_and_clears_the_message() {
        let mut status = TrackerStatus::new("udp://tracker.example:1337/announce");
        status.apply(&update(
            TrackerUpdateKind::Error {
                message: "timed out".to_owned(),
                times_in_row: 1,
                answered: false,
            },
            100,
        ));
        assert_eq!(status.state, TrackerState::Error);
        status.apply(&update(TrackerUpdateKind::Reply { peers: 42 }, 200));
        assert_eq!(status.state, TrackerState::Working);
        assert_eq!(status.peers, Some(42));
        assert_eq!(status.message, None);
        assert_eq!(status.updated_at, 200);
    }

    #[test]
    fn a_scrape_fills_counts_without_downgrading_a_working_tracker() {
        let mut status = TrackerStatus::new("udp://tracker.example:1337/announce");
        status.apply(&update(TrackerUpdateKind::Reply { peers: 42 }, 100));
        status.apply(&update(
            TrackerUpdateKind::Scrape {
                seeds: 12,
                leechers: 50,
            },
            110,
        ));
        assert_eq!(status.state, TrackerState::Working);
        assert_eq!(status.peers, Some(42));
        assert_eq!(status.seeds, Some(12));
        assert_eq!(status.leechers, Some(50));
        status.apply(&update(
            TrackerUpdateKind::ScrapeFailed {
                message: "scrape refused".to_owned(),
            },
            120,
        ));
        assert_eq!(status.state, TrackerState::Working);
        assert_eq!(status.message, None, "a failed scrape is not an error");
    }

    #[test]
    fn warning_and_error_keep_the_trackers_words() {
        let mut status = TrackerStatus::new("udp://tracker.example:1337/announce");
        status.apply(&update(
            TrackerUpdateKind::Warning {
                message: "announce less often".to_owned(),
            },
            100,
        ));
        assert_eq!(status.state, TrackerState::Warning);
        assert_eq!(status.message.as_deref(), Some("announce less often"));
        status.apply(&update(
            TrackerUpdateKind::Error {
                message: "unregistered torrent".to_owned(),
                times_in_row: 1,
                answered: true,
            },
            200,
        ));
        assert_eq!(status.state, TrackerState::Error);
        assert_eq!(status.message.as_deref(), Some("unregistered torrent"));
    }

    #[test]
    fn a_local_failure_does_not_flap_a_working_tracker() {
        let mut status = TrackerStatus::new("udp://tracker.example:1337/announce");
        status.apply(&update(TrackerUpdateKind::Reply { peers: 13 }, 100));
        // libtorrent skipping the announce as unreachable is a local
        // socket decision, not the tracker dying.
        status.apply(&update(
            TrackerUpdateKind::Error {
                message: "skipping tracker announce (unreachable)".to_owned(),
                times_in_row: 1,
                answered: false,
            },
            160,
        ));
        assert_eq!(status.state, TrackerState::Working);
        assert_eq!(status.peers, Some(13), "counts from the reply stay");
        assert_eq!(
            status.message.as_deref(),
            Some("skipping tracker announce (unreachable)")
        );
        // A second local failure in a row is a real error.
        status.apply(&update(
            TrackerUpdateKind::Error {
                message: "timed out".to_owned(),
                times_in_row: 2,
                answered: false,
            },
            220,
        ));
        assert_eq!(status.state, TrackerState::Error);
        // And a reply resets everything.
        status.apply(&update(TrackerUpdateKind::Reply { peers: 9 }, 300));
        assert_eq!(status.state, TrackerState::Working);
        assert_eq!(status.message, None);
    }

    #[test]
    fn an_answered_failure_is_an_error_at_once_even_when_working() {
        let mut status = TrackerStatus::new("udp://tracker.example:1337/announce");
        status.apply(&update(TrackerUpdateKind::Reply { peers: 13 }, 100));
        status.apply(&update(
            TrackerUpdateKind::Error {
                message: "unregistered torrent".to_owned(),
                times_in_row: 1,
                answered: true,
            },
            160,
        ));
        assert_eq!(status.state, TrackerState::Error);
    }

    #[test]
    fn a_warning_does_not_downgrade_a_working_tracker() {
        let mut status = TrackerStatus::new("udp://tracker.example:1337/announce");
        status.apply(&update(TrackerUpdateKind::Reply { peers: 13 }, 100));
        status.apply(&update(
            TrackerUpdateKind::Warning {
                message: "announce less often".to_owned(),
            },
            110,
        ));
        assert_eq!(status.state, TrackerState::Working);
        assert_eq!(status.message.as_deref(), Some("announce less often"));
    }

    #[test]
    fn progress_never_exceeds_one() {
        // A selection change can leave more bytes done than wanted.
        assert_eq!(snapshot(1_000, 4_000).progress(), Some(1.0));
    }

    #[test]
    fn peer_flags_map_to_qbittorrent_letters() {
        // Downloading over µTP from a DHT peer we dialed.
        let state = PeerFlagState {
            interesting: true,
            outgoing: true,
            utp: true,
            from_dht: true,
            ..PeerFlagState::default()
        };
        assert_eq!(peer_flag_letters(&state), "D H P");
        // Interested but choked, incoming, found via PEX.
        let state = PeerFlagState {
            interesting: true,
            choked: true,
            from_pex: true,
            ..PeerFlagState::default()
        };
        assert_eq!(peer_flag_letters(&state), "d I X");
        // Uploading, optimistic unchoke, encrypted.
        let state = PeerFlagState {
            remote_interested: true,
            optimistic_unchoke: true,
            outgoing: true,
            encrypted: true,
            ..PeerFlagState::default()
        };
        assert_eq!(peer_flag_letters(&state), "U O E");
        // They want pieces but we choke them; still handshaking.
        let state = PeerFlagState {
            remote_interested: true,
            remote_choked: true,
            handshake: true,
            outgoing: true,
            ..PeerFlagState::default()
        };
        assert_eq!(peer_flag_letters(&state), "u ?");
        // A plain outgoing connection with no interest either way.
        let state = PeerFlagState {
            outgoing: true,
            ..PeerFlagState::default()
        };
        assert_eq!(peer_flag_letters(&state), "");
    }

    #[test]
    fn only_established_peers_count_as_connected() {
        let established = PeerFlagState {
            outgoing: true,
            ..PeerFlagState::default()
        };
        assert!(peer_is_connected(&established));
        let handshaking = PeerFlagState {
            handshake: true,
            outgoing: true,
            ..PeerFlagState::default()
        };
        assert!(!peer_is_connected(&handshaking));
        let connecting = PeerFlagState {
            connecting: true,
            outgoing: true,
            ..PeerFlagState::default()
        };
        assert!(!peer_is_connected(&connecting));
    }
}
