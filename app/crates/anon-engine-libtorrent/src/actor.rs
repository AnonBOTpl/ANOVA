//! The session actor.
//!
//! One thread owns the libtorrent session and its alert stream. The binding's
//! futures must be polled while the alert stream is polled, and handles borrow
//! the session, so both live in this single scope and nothing leaks out: the
//! rest of the adapter only sends commands and awaits replies.
//!
//! Torrents are located by info-hash (`find_torrent_v1`/`find_torrent_v2`)
//! instead of caching borrowed handles, which keeps the actor free of
//! self-referential state.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anon_engine_core::{
    ActivityCategory, ActivityLevel, AdvancedOptions, BackendAddRequest, BackendEvent,
    BackendStatus, EngineError, EngineState, FileEntry, Peer, PeerFlagState, SessionLimits,
    TaskId, TorrentKey, TorrentLimits, TorrentSource, TorrentState, Tracker, TrackerStatusUpdate,
    TrackerUpdateKind, peer_flag_letters, peer_is_connected,
};
use rbtorrent::{
    AddTorrentParams, Alert, DownloadPriority, IpFilter, RemoveFlags, Session, SettingsPack,
    TorrentFlags, TorrentHandle,
};
use tokio::sync::mpsc::{self, UnboundedSender};
use tokio::sync::oneshot;

use crate::config::{SessionConfig, new_session};
use crate::mapping::{key_from_params, map_engine_error, map_state};
use crate::rate::LimitController;

const ADD_TIMEOUT: Duration = Duration::from_secs(30);
const RESUME_TIMEOUT: Duration = Duration::from_secs(10);

/// One `add` command, grouped so the actor functions stay readable.
pub(crate) struct AddJob {
    task_id: TaskId,
    request: BackendAddRequest,
}

pub(crate) enum Command {
    SetEventSink {
        sink: UnboundedSender<BackendEvent>,
    },
    Add {
        task_id: TaskId,
        request: BackendAddRequest,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    CancelAdd {
        task_id: TaskId,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    Pause {
        task_id: TaskId,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    Resume {
        task_id: TaskId,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    Recheck {
        task_id: TaskId,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    Reannounce {
        task_id: TaskId,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    MoveStorage {
        task_id: TaskId,
        new_dir: String,
        relocate: bool,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    SetFilePriorities {
        task_id: TaskId,
        priorities: Vec<anon_engine_core::FilePriority>,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    InfoSection {
        task_id: TaskId,
        reply: oneshot::Sender<Result<Vec<u8>, EngineError>>,
    },
    Remove {
        task_id: TaskId,
        delete_data: bool,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    Files {
        task_id: TaskId,
        reply: oneshot::Sender<Result<Vec<FileEntry>, EngineError>>,
    },
    Peers {
        task_id: TaskId,
        reply: oneshot::Sender<Result<Vec<Peer>, EngineError>>,
    },
    SetSelection {
        task_id: TaskId,
        selected: Vec<u32>,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    SetAdvanced {
        task_id: TaskId,
        advanced: AdvancedOptions,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    SetTorrentLimits {
        task_id: TaskId,
        limits: TorrentLimits,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    SetTrackers {
        task_id: TaskId,
        trackers: Vec<Tracker>,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    Status {
        task_id: TaskId,
        reply: oneshot::Sender<Result<Option<BackendStatus>, EngineError>>,
    },
    SetSessionLimits {
        limits: SessionLimits,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    SetIpFilter {
        ranges: Vec<(IpAddr, IpAddr)>,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    ListenPort {
        reply: oneshot::Sender<Result<u16, EngineError>>,
    },
    ConnectPeer {
        task_id: TaskId,
        addr: SocketAddr,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    Shutdown {
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
}

pub(crate) fn spawn(
    config: SessionConfig,
    commands: mpsc::UnboundedReceiver<Command>,
    startup: std::sync::mpsc::Sender<Result<(), String>>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("anon-session".to_owned())
        .spawn(move || run(config, commands, startup))
}

fn run(
    config: SessionConfig,
    mut commands: mpsc::UnboundedReceiver<Command>,
    startup: std::sync::mpsc::Sender<Result<(), String>>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = startup.send(Err(format!("could not start the session runtime: {error}")));
            return;
        }
    };

    runtime.block_on(async move {
        let session = match new_session(&config) {
            Ok(session) => session,
            Err(error) => {
                let _ = startup.send(Err(error.to_string()));
                return;
            }
        };
        // Report readiness only after the session exists, so `start` can fail
        // loudly instead of handing out a backend that never works.
        let _ = startup.send(Ok(()));

        let mut alerts = session.alerts();
        let mut state = ActorState {
            keys: HashMap::new(),
            // Selections saved while the file list was still unknown; they are
            // applied as soon as the metadata alert arrives.
            pending: HashMap::new(),
            sink: None,
            // Keeps the measured average under the requested limit;
            // libtorrent's own limit overshoots the request (see `rate.rs`).
            limits: LimitController::new(SessionLimits::unlimited()),
            resume_dir: config.resume_dir.clone(),
        };
        let mut ticker = tokio::time::interval(Duration::from_secs(1));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut shutdown_reply = None;
        loop {
            // The batch is relayed inside the branch, so the alert receiver is
            // borrowed only for the duration of the `select!` expression.
            let command = tokio::select! {
                command = commands.recv() => command,
                batch = alerts.next_batch() => {
                    let _ = relay_alerts(batch, &state.keys, &mut state.pending, state.sink.as_ref());
                    continue;
                }
                _ = ticker.tick() => {
                    if let Err(error) = govern(&session, &state.keys, &mut state.limits) {
                        eprintln!("ANOVA: could not apply the rate limit: {error}");
                    }
                    continue;
                }
            };
            match command {
                Some(Command::Shutdown { reply }) => {
                    shutdown_reply = Some(reply);
                    break;
                }
                Some(command) => handle(command, &session, &mut alerts, &mut state).await,
                None => break,
            }
        }
        // Native resume data has to be written while the session and its alert
        // stream still exist; otherwise a restart re-checks every torrent.
        save_all_resume(
            &session,
            &mut alerts,
            &state.keys,
            state.resume_dir.as_deref(),
        )
        .await;
        // Closing the session releases libtorrent threads; do it before the
        // caller is told that shutdown finished.
        drop(alerts);
        session.close().await;
        if let Some(reply) = shutdown_reply {
            let _ = reply.send(Ok(()));
        }
    });
}

/// One alert as an activity event: category, level and a Polish message
/// the user can read. `None` for alerts the log does not show. Messages
/// are deliberately generic for frequent events (peers, pieces) so repeats
/// merge into one entry with a count instead of flooding the log.
fn activity_for(
    kind: rbtorrent::AlertType,
    raw: &rbtorrent::RawAlert<'_>,
) -> Option<(ActivityCategory, ActivityLevel, String)> {
    use rbtorrent::AlertType as T;
    let detail = raw.message();
    let with_detail = |text: &str| {
        if detail.trim().is_empty() {
            text.to_owned()
        } else {
            format!("{text}: {}", detail.trim())
        }
    };
    // Peer connect/disconnect and piece-finished alerts arrive hundreds of
    // times a minute on a busy torrent; as activity events they flooded the
    // UI event queue and delayed user commands such as pause. Peer bans
    // stay: they are warnings, not noise.
    if matches!(
        kind,
        T::PeerConnect | T::PeerDisconnected | T::PieceFinished
    ) {
        return None;
    }
    Some(match kind {
        T::TorrentFinished => (
            ActivityCategory::Task,
            ActivityLevel::Info,
            "Pobieranie ukończone".to_owned(),
        ),
        T::TorrentChecked => (
            ActivityCategory::Task,
            ActivityLevel::Info,
            "Sprawdzono dane na dysku".to_owned(),
        ),
        T::FileCompleted => (
            ActivityCategory::Piece,
            ActivityLevel::Info,
            "Ukończono plik".to_owned(),
        ),
        T::PieceFinished => (
            ActivityCategory::Piece,
            ActivityLevel::Info,
            "Ukończono kawałek".to_owned(),
        ),
        T::HashFailed => (
            ActivityCategory::Hash,
            ActivityLevel::Warning,
            "Kawałek nie przeszedł weryfikacji hash, pobierany ponownie".to_owned(),
        ),
        T::PeerConnect => (
            ActivityCategory::Peer,
            ActivityLevel::Info,
            "Połączono z peerem".to_owned(),
        ),
        T::PeerDisconnected => (
            ActivityCategory::Peer,
            ActivityLevel::Info,
            "Rozłączono peera".to_owned(),
        ),
        T::PeerBan => (
            ActivityCategory::Peer,
            ActivityLevel::Warning,
            "Zbanowano peera za błędne dane".to_owned(),
        ),
        T::FileError => (
            ActivityCategory::Error,
            ActivityLevel::Error,
            with_detail("Błąd pliku"),
        ),
        T::FastresumeRejected => (
            ActivityCategory::Error,
            ActivityLevel::Warning,
            with_detail("Odrzucono dane wznowienia, dane zostaną sprawdzone"),
        ),
        T::TorrentDeleteFailed => (
            ActivityCategory::Error,
            ActivityLevel::Error,
            with_detail("Nie udało się usunąć danych zadania"),
        ),
        T::SaveResumeDataFailed => (
            ActivityCategory::Error,
            ActivityLevel::Warning,
            with_detail("Nie udało się zapisać danych wznowienia"),
        ),
        T::Performance => (
            ActivityCategory::Error,
            ActivityLevel::Warning,
            with_detail("Ostrzeżenie wydajności"),
        ),
        T::ListenFailed => (
            ActivityCategory::Error,
            ActivityLevel::Error,
            with_detail("Nie udało się otworzyć portu nasłuchiwania"),
        ),
        T::PortmapError => (
            ActivityCategory::Error,
            ActivityLevel::Warning,
            with_detail("Mapowanie portu (UPnP/NAT-PMP) nie powiodło się"),
        ),
        T::Portmap => (
            ActivityCategory::Task,
            ActivityLevel::Info,
            "Zmapowano port (UPnP/NAT-PMP)".to_owned(),
        ),
        _ => return None,
    })
}

/// True for alerts that describe the session, not one torrent.
fn session_wide(kind: rbtorrent::AlertType) -> bool {
    matches!(
        kind,
        rbtorrent::AlertType::ListenFailed
            | rbtorrent::AlertType::PortmapError
            | rbtorrent::AlertType::Portmap
            | rbtorrent::AlertType::Performance
    )
}

/// Turns the alerts this release cares about into domain notifications.
///
/// Everything else is dropped: alerts are drained so request futures can
/// resolve, but only metadata, torrent errors, tracker status and the
/// activity set above have a meaning above the adapter today.
fn relay_alerts(
    batch: Result<rbtorrent::Batch<'_, '_>, rbtorrent::Error>,
    keys: &HashMap<TaskId, TorrentKey>,
    pending: &mut HashMap<TaskId, (Vec<u32>, Vec<anon_engine_core::FilePriority>, bool)>,
    sink: Option<&UnboundedSender<BackendEvent>>,
) -> Option<(TaskId, Vec<Peer>)> {
    // A peer-info alert is an answer to a `Peers` command, not an event:
    // it is captured and handed back to whoever is waiting for it.
    let mut captured_peers = None;
    let Ok(batch) = batch else {
        return captured_peers;
    };
    for alert in batch.iter() {
        let raw = alert.raw();
        let Some(kind) = raw.alert_type() else {
            continue;
        };
        let metadata = matches!(kind, rbtorrent::AlertType::MetadataReceived);
        let failed = matches!(
            kind,
            rbtorrent::AlertType::MetadataFailed | rbtorrent::AlertType::TorrentError
        );
        let storage = matches!(
            kind,
            rbtorrent::AlertType::StorageMoved | rbtorrent::AlertType::StorageMovedFailed
        );
        let tracker = matches!(
            kind,
            rbtorrent::AlertType::TrackerReply
                | rbtorrent::AlertType::TrackerError
                | rbtorrent::AlertType::TrackerWarning
                | rbtorrent::AlertType::ScrapeReply
                | rbtorrent::AlertType::ScrapeFailed
        );
        let activity = activity_for(kind, raw);
        let peer_info = matches!(kind, rbtorrent::AlertType::PeerInfo);
        if !metadata && !failed && !tracker && !storage && !peer_info && activity.is_none() {
            continue;
        }
        if session_wide(kind) {
            if let (Some(sink), Some((category, level, message))) = (sink, activity) {
                let _ = sink.send(BackendEvent::Activity {
                    task_id: None,
                    category,
                    level,
                    message,
                });
            }
            continue;
        }
        // A batch-scoped handle is enough here: the alert is still alive.
        let Some(handle) = raw.torrent_handle() else {
            continue;
        };
        let Some(task_id) = task_for(keys, handle.info_hashes()) else {
            continue;
        };
        if peer_info {
            if let Alert::PeerInfo(info) = &alert {
                captured_peers = Some((
                    task_id.clone(),
                    info.peers().iter().filter_map(peer_from_info).collect(),
                ));
            }
            continue;
        }
        if let (Some(sink), Some((category, level, message))) = (sink, activity) {
            let _ = sink.send(BackendEvent::Activity {
                task_id: Some(task_id.clone()),
                category,
                level,
                message,
            });
        }
        if metadata {
            if let Ok(files) = collect_files(&handle) {
                // A saved selection could not be applied before the file list
                // existed; now it can.
                if let Some((selected, priorities, select_all)) = pending.remove(&task_id) {
                    let selected = if select_all {
                        files.iter().map(|file| file.index).collect()
                    } else {
                        selected
                    };
                    let _ = apply_selection(&task_id, &handle, &selected);
                    let _ = apply_priorities(&handle, &priorities);
                }
                if let Some(sink) = sink {
                    let _ = sink.send(BackendEvent::MetadataReceived { task_id, files });
                }
            }
        } else if failed {
            if let Some(sink) = sink {
                let _ = sink.send(BackendEvent::TorrentError {
                    task_id,
                    message: raw.message(),
                });
            }
        } else if storage {
            // The typed alert carries the new path / the failure; the core
            // updates the record and the activity log from it, so no
            // generic activity entry is sent for these two.
            if let Some(sink) = sink {
                match &alert {
                    Alert::StorageMoved(moved) => {
                        let _ = sink.send(BackendEvent::StorageMoved {
                            task_id,
                            save_path: moved.storage_path().into_owned(),
                        });
                    }
                    Alert::StorageMovedFailed(failed) => {
                        let _ = sink.send(BackendEvent::StorageMovedFailed {
                            task_id,
                            message: storage_failed_message(failed, raw),
                        });
                    }
                    _ => {}
                }
            }
        } else if let Some(sink) = sink
            && let Some(update) = tracker_update(&alert, raw)
        {
            let _ = sink.send(BackendEvent::TrackerStatus { task_id, update });
        }
    }
    captured_peers
}

/// The fullest text a failed storage move carries: the error's own words,
/// the file it stumbled on, or the raw alert message as a last resort.
fn storage_failed_message(
    failed: &rbtorrent::alerts::StorageMovedFailedAlert<'_>,
    raw: &rbtorrent::RawAlert<'_>,
) -> String {
    let error = failed
        .error()
        .map(|error| error.message().to_owned())
        .filter(|message| !message.trim().is_empty());
    let file_path = failed.file_path().into_owned();
    match (error, file_path.trim().is_empty()) {
        (Some(error), false) => format!("{error} ({})", file_path.trim()),
        (Some(error), true) => error,
        (None, false) => format!("could not move {}", file_path.trim()),
        (None, true) => raw.message(),
    }
}

/// The fullest tracker-error text the alert carries. `failure_reason` is
/// the tracker's own words (or a short libtorrent summary like
/// "unreachable"); the error code message says why the announce failed
/// (timeout, DNS, refused), which is what tells a dead tracker from a
/// blocked socket. Both are kept when they differ.
fn tracker_error_message(reason: &str, code_message: Option<&str>, raw: &str) -> String {
    let reason = reason.trim();
    let code = code_message.map(str::trim).filter(|text| !text.is_empty());
    match (reason.is_empty(), code) {
        (false, Some(code)) if !reason.eq_ignore_ascii_case(code) => {
            format!("{reason} ({code})")
        }
        (false, _) => reason.to_owned(),
        (true, Some(code)) => code.to_owned(),
        (true, None) => raw.trim().to_owned(),
    }
}

/// True when libtorrent skipped the announce instead of sending it:
/// "skipping tracker announce (unreachable)".
///
/// libtorrent announces from every listen interface, and the unspecified
/// listen address expands to the concrete ones, loopback included. The
/// loopback (or link-local) endpoint cannot reach a public tracker, so
/// libtorrent skips the announce from that endpoint and reports it as a
/// tracker error, while the same tracker answers fine from the LAN
/// interface. The alert carries no local endpoint (rbtorrent does not
/// expose one), so the skip cannot be told apart from a real failure by
/// endpoint; the message is the only marker. A skip says nothing about
/// the tracker, so it is dropped entirely rather than shown as a hint:
/// left in, the per-endpoint skips arrive every announce cycle with a
/// growing `times_in_row` and eventually overwrite a working status.
fn tracker_announce_skipped(failure_reason: &str, raw_message: &str) -> bool {
    failure_reason
        .to_ascii_lowercase()
        .contains("skipping tracker announce")
        || raw_message
            .to_ascii_lowercase()
            .contains("skipping tracker announce")
}

/// True when the tracker itself answered with a failure reason, as
/// opposed to a local failure such as a timeout. Only an answered
/// failure proves the tracker rejected this torrent. Skipped announces
/// never reach this check; they are filtered out before.
fn tracker_answered(failure_reason: &str, raw_message: &str) -> bool {
    let reason = failure_reason.trim();
    !reason.is_empty()
        && !reason.eq_ignore_ascii_case("unreachable")
        && !tracker_announce_skipped(failure_reason, raw_message)
}

/// One tracker alert as a domain update; `None` without a tracker URL,
/// because a status that cannot be attributed is useless in the UI.
fn tracker_update(alert: &Alert<'_>, raw: &rbtorrent::RawAlert<'_>) -> Option<TrackerStatusUpdate> {
    let url = raw.tracker_url()?.into_owned();
    if url.trim().is_empty() {
        return None;
    }
    let kind = match alert {
        Alert::TrackerReply(reply) => TrackerUpdateKind::Reply {
            peers: reply.num_peers().max(0) as u32,
        },
        Alert::TrackerWarning(warning) => TrackerUpdateKind::Warning {
            message: warning.warning_message().into_owned(),
        },
        Alert::TrackerError(error) => {
            // A skipped announce is about one local endpoint (loopback
            // cannot reach a public tracker), not about the tracker;
            // the same tracker may be answering from the LAN interface.
            if tracker_announce_skipped(&error.failure_reason(), &raw.message()) {
                return None;
            }
            TrackerUpdateKind::Error {
                message: tracker_error_message(
                    &error.failure_reason(),
                    error.error().as_ref().map(|err| err.message()),
                    &raw.message(),
                ),
                times_in_row: error.times_in_row().max(0) as u32,
                answered: tracker_answered(&error.failure_reason(), &raw.message()),
            }
        }
        Alert::ScrapeReply(scrape) => TrackerUpdateKind::Scrape {
            seeds: scrape.complete().max(0) as u32,
            leechers: scrape.incomplete().max(0) as u32,
        },
        Alert::ScrapeFailed(failed) => {
            // Same per-endpoint skip as for announces, when libtorrent
            // phrases it that way; not news about the tracker either.
            if tracker_announce_skipped(&failed.error_message(), &raw.message()) {
                return None;
            }
            let message = failed.error_message().into_owned();
            TrackerUpdateKind::ScrapeFailed {
                message: if message.trim().is_empty() {
                    raw.message()
                } else {
                    message
                },
            }
        }
        _ => return None,
    };
    let updated_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    Some(TrackerStatusUpdate {
        url,
        kind,
        updated_at,
    })
}

fn task_for(keys: &HashMap<TaskId, TorrentKey>, hashes: rbtorrent::InfoHash) -> Option<TaskId> {
    let v1 = hashes.v1().map(|hash| hash.0);
    let v2 = hashes.v2().map(|hash| hash.0);
    keys.iter()
        .find(|(_, key)| {
            (v1.is_some() && key.v1() == v1.as_ref()) || (v2.is_some() && key.v2() == v2.as_ref())
        })
        .map(|(task_id, _)| task_id.clone())
}

/// Mutable state of the session loop, grouped so the command handler stays
/// readable and inside clippy's argument limit.
struct ActorState {
    keys: HashMap<TaskId, TorrentKey>,
    pending: HashMap<TaskId, (Vec<u32>, Vec<anon_engine_core::FilePriority>, bool)>,
    sink: Option<UnboundedSender<BackendEvent>>,
    limits: LimitController,
    resume_dir: Option<PathBuf>,
}

async fn handle(
    command: Command,
    session: &Session,
    alerts: &mut rbtorrent::Alerts<'_>,
    state: &mut ActorState,
) {
    match command {
        Command::SetEventSink { sink } => state.sink = Some(sink),
        Command::Add {
            task_id,
            request,
            reply,
        } => {
            let _ = reply.send(
                add(
                    alerts,
                    session,
                    &mut state.keys,
                    &mut state.pending,
                    AddJob { task_id, request },
                    state.sink.as_ref(),
                    state.resume_dir.as_deref(),
                )
                .await,
            );
        }
        Command::CancelAdd { task_id, reply } => {
            let _ = reply.send(cancel_add(
                session,
                &mut state.keys,
                &task_id,
                state.resume_dir.as_deref(),
            ));
        }
        Command::Pause { task_id, reply } => {
            let _ = reply.send(pause(session, &state.keys, &task_id));
        }
        Command::Resume { task_id, reply } => {
            let _ = reply.send(resume(session, &state.keys, &task_id));
        }
        Command::Recheck { task_id, reply } => {
            let _ = reply.send(recheck(session, &state.keys, &task_id));
        }
        Command::Reannounce { task_id, reply } => {
            let _ = reply.send(reannounce(session, &state.keys, &task_id));
        }
        Command::MoveStorage {
            task_id,
            new_dir,
            relocate,
            reply,
        } => {
            let _ = reply.send(move_storage(
                session,
                &state.keys,
                &task_id,
                &new_dir,
                relocate,
            ));
        }
        Command::Remove {
            task_id,
            delete_data,
            reply,
        } => {
            let _ = reply.send(remove(
                session,
                &mut state.keys,
                &task_id,
                delete_data,
                state.resume_dir.as_deref(),
            ));
        }
        Command::SetFilePriorities {
            task_id,
            priorities,
            reply,
        } => {
            let _ = reply.send(set_file_priorities(
                session,
                &state.keys,
                &task_id,
                &priorities,
            ));
        }
        Command::InfoSection { task_id, reply } => {
            let _ = reply.send(info_section(session, &state.keys, &task_id));
        }
        Command::Files { task_id, reply } => {
            let _ = reply.send(files(session, &state.keys, &task_id));
        }
        Command::Peers { task_id, reply } => {
            let _ = reply.send(
                peers(
                    alerts,
                    session,
                    &mut state.keys,
                    &mut state.pending,
                    state.sink.as_ref(),
                    &task_id,
                )
                .await,
            );
        }
        Command::SetSelection {
            task_id,
            selected,
            reply,
        } => {
            let _ = reply.send(set_selection(session, &state.keys, &task_id, &selected));
        }
        Command::SetAdvanced {
            task_id,
            advanced,
            reply,
        } => {
            let _ = reply.send(set_advanced(session, &state.keys, &task_id, advanced));
        }
        Command::SetTorrentLimits {
            task_id,
            limits,
            reply,
        } => {
            let _ = reply.send(set_torrent_limits(session, &state.keys, &task_id, limits));
        }
        Command::SetTrackers {
            task_id,
            trackers,
            reply,
        } => {
            let _ = reply.send(set_trackers(session, &state.keys, &task_id, &trackers));
        }
        Command::Status { task_id, reply } => {
            let _ = reply.send(status(session, &state.keys, &task_id));
        }
        Command::SetSessionLimits {
            limits: new_limits,
            reply,
        } => {
            let _ = reply.send(apply_session_limits(session, &mut state.limits, new_limits));
        }
        Command::SetIpFilter { ranges, reply } => {
            let _ = reply.send(apply_ip_filter(session, &ranges));
        }
        Command::ListenPort { reply } => {
            let _ = reply.send(listen_port(session));
        }
        Command::ConnectPeer {
            task_id,
            addr,
            reply,
        } => {
            let _ = reply.send(connect_peer(session, &state.keys, &task_id, addr));
        }
        // Intercepted by the loop; kept exhaustive on purpose.
        Command::Shutdown { reply } => {
            let _ = reply.send(Ok(()));
        }
    }
}

fn params_for(
    request: &BackendAddRequest,
    resume_dir: Option<&Path>,
) -> Result<AddTorrentParams, EngineError> {
    let mut params = match &request.source {
        TorrentSource::Magnet(uri) => {
            AddTorrentParams::from_magnet_uri(uri).map_err(map_engine_error)?
        }
        TorrentSource::TorrentFile(path) => {
            AddTorrentParams::from_torrent_file(path.as_str()).map_err(map_engine_error)?
        }
    };
    // Resume data carries the pieces, the info dictionary and the priorities
    // from the previous run; the policy below is still ours and is reapplied.
    if let Some(dir) = resume_dir.filter(|_| !request.preview) {
        let key = key_from_params(&params)?;
        if let Some(bytes) = read_resume_file(dir, &key) {
            match Session::read_resume_data(&bytes, None) {
                Ok((resumed, _extra)) => params = resumed,
                // A torn or foreign resume file must not stop the add; the
                // torrent simply starts from its URI or `.torrent` again.
                Err(error) => eprintln!("ANOVA: ignoring unreadable resume data: {error}"),
            }
        }
    }
    params.set_save_path(&request.save_path);
    // Nothing downloads until the user picks files, and an unexpected
    // duplicate is an error rather than a silent attach to another torrent.
    let mut flags =
        (params.flags() | TorrentFlags::DEFAULT_DONT_DOWNLOAD | TorrentFlags::DUPLICATE_IS_ERROR)
            & !TorrentFlags::AUTO_MANAGED;
    if request.paused {
        flags |= TorrentFlags::PAUSED;
    } else {
        flags &= !TorrentFlags::PAUSED;
    }
    // Apply all three switches explicitly: resume data may carry an earlier
    // value, and leaving a bit untouched would make the dialog's choice lie.
    flags = (flags & !advanced_mask()) | advanced_flags(request.advanced);
    params.set_flags(flags);
    // Set them at add time as well as at restore: a magnet may start payload
    // before the UI can issue a separate command. Zero removes the cap.
    params.set_download_limit(request.limits.download_bps_i32());
    params.set_upload_limit(request.limits.upload_bps_i32());
    // A `Some` list is the user's complete choice; `None` keeps the source
    // trackers from the magnet or `.torrent`.
    if let Some(trackers) = &request.trackers {
        params.clear_trackers();
        for tracker in trackers {
            params.add_tracker(&tracker.url, i32::from(tracker.tier));
        }
    }
    Ok(params)
}

async fn add(
    alerts: &mut rbtorrent::Alerts<'_>,
    session: &Session,
    keys: &mut HashMap<TaskId, TorrentKey>,
    pending: &mut HashMap<TaskId, (Vec<u32>, Vec<anon_engine_core::FilePriority>, bool)>,
    job: AddJob,
    sink: Option<&UnboundedSender<BackendEvent>>,
    resume_dir: Option<&Path>,
) -> Result<(), EngineError> {
    let AddJob { task_id, request } = job;
    let selected = request.selected.clone();
    let priorities = request.priorities.clone();
    let params = params_for(&request, resume_dir)?;
    let key = key_from_params(&params)?;

    // The add future resolves only while the session's single alert stream is
    // polled; that is also where metadata alerts arrive during the add.
    let add = session.add_torrent(&params, Arc::new(()));
    tokio::pin!(add);
    let timeout = tokio::time::sleep(ADD_TIMEOUT);
    tokio::pin!(timeout);
    loop {
        tokio::select! {
            result = &mut add => {
                result.map_err(map_engine_error)?;
                keys.insert(task_id.clone(), key);
                if !selected.is_empty() || request.select_all {
                    let applied = !request.select_all && match find_handle(session, keys, &task_id) {
                        Ok(handle) => {
                            apply_selection(&task_id, &handle, &selected).is_ok()
                                && apply_priorities(&handle, &priorities).is_ok()
                        }
                        Err(_) => false,
                    };
                    if !applied {
                        // A magnet has no file list yet; the metadata alert
                        // applies this instead of dropping the choice.
                        pending.insert(task_id, (selected, priorities, request.select_all));
                    }
                }
                return Ok(());
            }
            batch = alerts.next_batch() => { let _ = relay_alerts(batch, keys, pending, sink); }
            () = &mut timeout => {
                return Err(EngineError::Engine {
                    message: "the engine did not accept the torrent within 30 s".to_owned(),
                });
            }
        }
    }
}

fn cancel_add(
    session: &Session,
    keys: &mut HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
    resume_dir: Option<&Path>,
) -> Result<(), EngineError> {
    // libtorrent accepts a torrent before metadata arrives, so a cancelled add
    // is a torrent the engine already holds. Dropping it without touching the
    // data is the operation the user asked for; there is no separate "cancel"
    // in the engine for a torrent that exists.
    remove(session, keys, task_id, false, resume_dir)
}

fn advanced_mask() -> TorrentFlags {
    TorrentFlags::SUPER_SEEDING | TorrentFlags::DISABLE_PEX | TorrentFlags::DISABLE_DHT | TorrentFlags::SEQUENTIAL_DOWNLOAD
}

fn advanced_flags(advanced: AdvancedOptions) -> TorrentFlags {
    let mut flags = TorrentFlags::empty();
    if advanced.super_seeding {
        flags |= TorrentFlags::SUPER_SEEDING;
    }
    if advanced.sequential {
        flags |= TorrentFlags::SEQUENTIAL_DOWNLOAD;
    }
    if advanced.disable_pex {
        flags |= TorrentFlags::DISABLE_PEX;
    }
    if advanced.disable_dht {
        flags |= TorrentFlags::DISABLE_DHT;
    }
    flags
}

fn set_advanced(
    session: &Session,
    keys: &HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
    advanced: AdvancedOptions,
) -> Result<(), EngineError> {
    let handle = find_handle(session, keys, task_id)?;
    handle.set_flags(advanced_flags(advanced).bits(), advanced_mask().bits());
    // The sequential flag alone is only a preference; piece deadlines are
    // libtorrent's time-critical mechanism and actually pull the start of
    // the file first, which is what previewing a film needs.
    if advanced.sequential {
        if let Ok(Some(info)) = handle.torrent_file() {
            let pieces = info.num_pieces();
            for piece in 0..pieces {
                if !handle.have_piece(piece) {
                    handle.set_piece_deadline(piece, piece.saturating_mul(100), 0);
                }
            }
        }
    } else {
        handle.clear_piece_deadlines();
    }
    Ok(())
}

fn set_torrent_limits(
    session: &Session,
    keys: &HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
    limits: TorrentLimits,
) -> Result<(), EngineError> {
    let handle = find_handle(session, keys, task_id)?;
    handle
        .set_download_limit(limits.download_bps_i32())
        .map_err(map_engine_error)?;
    handle
        .set_upload_limit(limits.upload_bps_i32())
        .map_err(map_engine_error)
}

fn set_trackers(
    session: &Session,
    keys: &HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
    trackers: &[Tracker],
) -> Result<(), EngineError> {
    let handle = find_handle(session, keys, task_id)?;
    let pairs: Vec<(&str, u8)> = trackers
        .iter()
        .map(|tracker| (tracker.url.as_str(), tracker.tier))
        .collect();
    handle.replace_trackers(&pairs);
    // The replacement is what the user chose; announce it now rather than
    // waiting for the next scheduled interval.
    handle.force_reannounce(0, -1, 0);
    Ok(())
}

fn find_handle<'s>(
    session: &'s Session,
    keys: &HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
) -> Result<TorrentHandle<'s>, EngineError> {
    let key = keys.get(task_id).ok_or_else(|| EngineError::NotFound {
        task_id: task_id.clone(),
    })?;
    if let Some(v1) = key.v1()
        && let Some(handle) = session.find_torrent_v1(rbtorrent::Sha1Hash(*v1))
    {
        return Ok(handle);
    }
    if let Some(v2) = key.v2()
        && let Some(handle) = session.find_torrent_v2(rbtorrent::Sha256Hash(*v2))
    {
        return Ok(handle);
    }
    Err(EngineError::NotFound {
        task_id: task_id.clone(),
    })
}

fn pause(
    session: &Session,
    keys: &HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
) -> Result<(), EngineError> {
    find_handle(session, keys, task_id)?.pause(0);
    Ok(())
}

fn resume(
    session: &Session,
    keys: &HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
) -> Result<(), EngineError> {
    find_handle(session, keys, task_id)?.resume();
    Ok(())
}

fn recheck(
    session: &Session,
    keys: &HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
) -> Result<(), EngineError> {
    find_handle(session, keys, task_id)?.force_recheck();
    Ok(())
}

fn reannounce(
    session: &Session,
    keys: &HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
) -> Result<(), EngineError> {
    find_handle(session, keys, task_id)?.force_reannounce(0, -1, 0);
    Ok(())
}

/// Starts moving the task's data. `MOVE_FAIL_IF_EXIST` is the whole point:
/// a file already at the destination fails the move instead of being
/// overwritten, and the outcome arrives as a storage alert. The reply only
/// says the engine accepted the request.
fn move_storage(
    session: &Session,
    keys: &HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
    new_dir: &str,
    relocate: bool,
) -> Result<(), EngineError> {
    let handle = find_handle(session, keys, task_id)?;
    if handle.torrent_file().map_err(map_engine_error)?.is_none() {
        return Err(EngineError::InvalidState {
            task_id: task_id.clone(),
            operation: "move_task",
            state: Some(TorrentState::FetchingMetadata),
        });
    }
    // Relocate only repoints the save path at data already there;
    // libtorrent then checks the files it finds. A plain move must
    // never overwrite, hence fail-if-exist.
    let mode = if relocate {
        TorrentHandle::MOVE_RESET_SAVE_PATH
    } else {
        TorrentHandle::MOVE_FAIL_IF_EXIST
    };
    handle.move_storage(new_dir, mode);
    Ok(())
}

fn remove(
    session: &Session,
    keys: &mut HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
    delete_data: bool,
    resume_dir: Option<&Path>,
) -> Result<(), EngineError> {
    let handle = find_handle(session, keys, task_id)?;
    let flags = if delete_data {
        RemoveFlags::DELETE_FILES | RemoveFlags::DELETE_PARTFILE
    } else {
        RemoveFlags::empty()
    };
    handle.remove(flags);
    if let Some(key) = keys.remove(task_id)
        && let Some(dir) = resume_dir
    {
        // A removed task must not come back with its old pieces on re-add.
        delete_resume_file(dir, &key);
    }
    Ok(())
}

fn collect_files(handle: &TorrentHandle<'_>) -> Result<Vec<FileEntry>, EngineError> {
    let Some(info) = handle.torrent_file().map_err(map_engine_error)? else {
        // No metadata yet: the list is genuinely unknown, not empty by choice.
        return Ok(Vec::new());
    };
    let piece_length = info.piece_length().max(1) as u64;
    let mut files = Vec::new();
    for file in info.files() {
        let index = file.index();
        let size = file.size().max(0) as u64;
        // Per-file progress from the piece map: count owned pieces in the
        // file's range. Edge pieces are shared, so this is piece-granular,
        // which is exactly what a progress bar needs.
        let mut pieces: Vec<(u16, u16)> = Vec::new();
        let downloaded = if size == 0 {
            0
        } else {
            let first = info.map_file(index, 0, 1);
            let last = info.map_file(index, (size - 1) as i64, 1);
            match (first, last) {
                (Some(first), Some(last)) => {
                    // Map owned pieces to the file's own byte ranges.
                    // Counting pieces instead lied for files spanning few
                    // pieces: one owned edge piece painted half the bar,
                    // and downloaded counted the whole piece even when
                    // only a sliver of it belongs to this file.
                    let file_offset =
                        first.piece as u64 * piece_length + first.start.max(0) as u64;
                    let mut downloaded = 0u64;
                    for piece in first.piece..=last.piece {
                        if !handle.have_piece(piece) {
                            continue;
                        }
                        let piece_start = piece as u64 * piece_length;
                        let start = piece_start.max(file_offset) - file_offset;
                        let end = (piece_start + piece_length)
                            .min(file_offset + size)
                            - file_offset;
                        if end <= start {
                            continue;
                        }
                        downloaded += end - start;
                        // Permyriad (0-10000), not permille: a 4 MiB piece of
                        // a 6 GiB file is 0.65 permille and rounded up to a
                        // full permille it painted ~1.5x too wide, so a few
                        // dozen scattered pieces looked like tens of percent.
                        let from = (start * 10_000 / size) as u16;
                        let to = ((end * 10_000).div_ceil(size)).min(10_000) as u16;
                        match pieces.last_mut() {
                            Some((_, prev_to)) if *prev_to >= from => {
                                *prev_to = (*prev_to).max(to);
                            }
                            _ => pieces.push((from, to)),
                        }
                    }
                    downloaded.min(size)
                }
                _ => 0,
            }
        };
        files.push(FileEntry {
            index: index.max(0) as u32,
            path: file.path(),
            size,
            selected: handle.file_priority(index).value() != 0,
            priority: handle.file_priority(index).value(),
            downloaded,
            pieces,
        });
    }
    Ok(files)
}

fn files(
    session: &Session,
    keys: &HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
) -> Result<Vec<FileEntry>, EngineError> {
    collect_files(&find_handle(session, keys, task_id)?)
}

/// Asks libtorrent for the task's peer list and waits for the answer.
///
/// The answer is a peer-info alert on the same stream everything else
/// uses, so other alerts arriving meanwhile are relayed as usual. A task
/// the engine does not hold (restored, never resumed) simply has no
/// peers; a missing answer within the timeout is an empty list rather
/// than an error the tab would have to explain every second.
async fn peers(
    alerts: &mut rbtorrent::Alerts<'_>,
    session: &Session,
    keys: &mut HashMap<TaskId, TorrentKey>,
    pending: &mut HashMap<TaskId, (Vec<u32>, Vec<anon_engine_core::FilePriority>, bool)>,
    sink: Option<&UnboundedSender<BackendEvent>>,
    task_id: &TaskId,
) -> Result<Vec<Peer>, EngineError> {
    let Ok(handle) = find_handle(session, keys, task_id) else {
        return Ok(Vec::new());
    };
    handle.post_peer_info();
    let timeout = tokio::time::sleep(Duration::from_secs(2));
    tokio::pin!(timeout);
    loop {
        tokio::select! {
            batch = alerts.next_batch() => {
                if let Some((answered, peers)) = relay_alerts(batch, keys, pending, sink)
                    && &answered == task_id
                {
                    return Ok(peers);
                }
            }
            () = &mut timeout => return Ok(Vec::new()),
        }
    }
}

/// One libtorrent peer-info snapshot as the domain peer the UI shows.
/// Peers still dialing or handshaking are dropped: the tab lists only
/// connected peers.
fn peer_from_info(info: &rbtorrent::PeerInfo) -> Option<Peer> {
    let flags = info.flags();
    let source = info.source();
    let state = PeerFlagState {
        interesting: flags.contains(rbtorrent::PeerFlags::INTERESTING),
        choked: flags.contains(rbtorrent::PeerFlags::CHOKED),
        remote_interested: flags.contains(rbtorrent::PeerFlags::REMOTE_INTERESTED),
        remote_choked: flags.contains(rbtorrent::PeerFlags::REMOTE_CHOKED),
        optimistic_unchoke: flags.contains(rbtorrent::PeerFlags::OPTIMISTIC_UNCHOKE),
        snubbed: flags.contains(rbtorrent::PeerFlags::SNUBBED),
        outgoing: flags.contains(rbtorrent::PeerFlags::OUTGOING_CONNECTION),
        handshake: flags.contains(rbtorrent::PeerFlags::HANDSHAKE),
        connecting: flags.contains(rbtorrent::PeerFlags::CONNECTING),
        utp: flags.contains(rbtorrent::PeerFlags::UTP_SOCKET),
        encrypted: flags.contains(rbtorrent::PeerFlags::RC4_ENCRYPTED)
            || flags.contains(rbtorrent::PeerFlags::SSL_SOCKET),
        from_dht: source.contains(rbtorrent::PeerSourceFlags::DHT),
        from_pex: source.contains(rbtorrent::PeerSourceFlags::PEX),
    };
    if !peer_is_connected(&state) {
        return None;
    }
    let connection = if info
        .connection_type()
        .contains(rbtorrent::ConnectionType::WEB_SEED)
        || info
            .connection_type()
            .contains(rbtorrent::ConnectionType::HTTP_SEED)
    {
        "Web seed"
    } else if state.utp {
        "µTP"
    } else {
        "BT"
    };
    let endpoint = info.remote_endpoint();
    Some(Peer {
        ip: endpoint.map(|addr| addr.ip().to_string()).unwrap_or_default(),
        port: endpoint.map(|addr| addr.port()).unwrap_or(0),
        connection: connection.to_owned(),
        flags: peer_flag_letters(&state),
        client: info.client(),
        progress_permille: (info.progress_ppm().clamp(0, 1_000_000) / 1_000) as u32,
        download_rate: info.payload_down_speed().max(0) as u32,
        upload_rate: info.payload_up_speed().max(0) as u32,
        downloaded_bytes: info.total_download().max(0) as u64,
        uploaded_bytes: info.total_upload().max(0) as u64,
    })
}

fn set_file_priorities(
    session: &Session,
    keys: &HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
    priorities: &[anon_engine_core::FilePriority],
) -> Result<(), EngineError> {
    let handle = find_handle(session, keys, task_id)?;
    if handle.torrent_file().map_err(map_engine_error)?.is_none() {
        return Err(EngineError::InvalidState {
            task_id: task_id.clone(),
            operation: "set_file_priorities",
            state: Some(TorrentState::FetchingMetadata),
        });
    }
    apply_priorities(&handle, priorities)
}

fn apply_priorities(
    handle: &TorrentHandle<'_>,
    priorities: &[anon_engine_core::FilePriority],
) -> Result<(), EngineError> {
    for change in priorities {
        let priority = match change.priority {
            0 => DownloadPriority::DONT_DOWNLOAD,
            1 => DownloadPriority::new(1).unwrap_or(DownloadPriority::DEFAULT),
            7 => DownloadPriority::new(7).unwrap_or(DownloadPriority::DEFAULT),
            _ => DownloadPriority::DEFAULT,
        };
        handle
            .set_file_priority(change.index as i32, priority)
            .map_err(map_engine_error)?;
    }
    Ok(())
}

fn info_section(
    session: &Session,
    keys: &HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
) -> Result<Vec<u8>, EngineError> {
    let handle = find_handle(session, keys, task_id)?;
    let Some(info) = handle.torrent_file().map_err(map_engine_error)? else {
        return Err(EngineError::InvalidState {
            task_id: task_id.clone(),
            operation: "export_torrent",
            state: Some(TorrentState::FetchingMetadata),
        });
    };
    Ok(info.info_section().to_vec())
}

fn set_selection(
    session: &Session,
    keys: &HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
    selected: &[u32],
) -> Result<(), EngineError> {
    apply_selection(task_id, &find_handle(session, keys, task_id)?, selected)
}

/// Applies a selection to a torrent whose metadata must already be known.
fn apply_selection(
    task_id: &TaskId,
    handle: &TorrentHandle<'_>,
    selected: &[u32],
) -> Result<(), EngineError> {
    let Some(info) = handle.torrent_file().map_err(map_engine_error)? else {
        return Err(EngineError::InvalidState {
            task_id: task_id.clone(),
            operation: "set_selection",
            state: Some(TorrentState::FetchingMetadata),
        });
    };

    let indices: Vec<i32> = info.files().map(|file| file.index()).collect();
    let existing: HashSet<u32> = indices.iter().map(|index| (*index).max(0) as u32).collect();
    if let Some(missing) = selected.iter().find(|index| !existing.contains(index)) {
        return Err(EngineError::invalid_input(
            "selection",
            format!("file index {missing} does not exist"),
        ));
    }
    let wanted: HashSet<u32> = selected.iter().copied().collect();
    for index in indices {
        // Keep a chosen low/high priority when the file stays selected.
        let current = handle.file_priority(index);
        let priority = if wanted.contains(&(index.max(0) as u32)) {
            if current.value() == 0 {
                DownloadPriority::DEFAULT
            } else {
                current
            }
        } else {
            DownloadPriority::DONT_DOWNLOAD
        };
        handle
            .set_file_priority(index, priority)
            .map_err(map_engine_error)?;
    }
    Ok(())
}

fn status(
    session: &Session,
    keys: &HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
) -> Result<Option<BackendStatus>, EngineError> {
    if !keys.contains_key(task_id) {
        // Restored from disk, or the add has not reached the engine yet.
        // `None` says "not attached"; an error would break the whole snapshot.
        return Ok(None);
    }
    let handle = match find_handle(session, keys, task_id) {
        Ok(handle) => handle,
        // The torrent was removed between the two lookups.
        Err(EngineError::NotFound { .. }) => return Ok(None),
        Err(error) => return Err(error),
    };
    let status = handle.status(0).map_err(map_engine_error)?;
    // Not collect_files: status is polled every second for every task,
    // and rebuilding thousands of file entries (paths, piece ranges)
    // just to answer these two questions stalled the actor.
    let info = handle.torrent_file().map_err(map_engine_error)?;
    let has_metadata = info.is_some();
    let name = info
        .as_ref()
        .map(|info| info.name().into_owned())
        .filter(|name| !name.is_empty());
    let piece_count = info.as_ref().map_or(0, |info| info.num_pieces().max(0) as u32);
    let piece_length = info.as_ref().map_or(0, |info| info.piece_length().max(0) as u64);
    let any_selected = info.is_some_and(|info| {
        info.files()
            .any(|file| handle.file_priority(file.index()).value() != 0)
    });
    let downloaded_bytes = status.total_payload_download().max(0) as u64;
    let reported = map_state(status.state());
    let state = if has_metadata
        && !any_selected
        && downloaded_bytes == 0
        && reported == EngineState::Finished
    {
        // libtorrent reports `finished` when every priority is zero. Nothing was
        // chosen yet, so calling that finished would mislead the UI. Only the
        // finished state is reinterpreted: checking or downloading with no
        // selection stays what the engine says.
        EngineState::AwaitingSelection
    } else {
        reported
    };
    Ok(Some(BackendStatus {
        name,
        state,
        paused: handle.is_paused(),
        error: status.error().map(|error| error.to_string()),
        downloaded_bytes,
        uploaded_bytes: status.total_payload_upload().max(0) as u64,
        // The payload rates are the ones the governor steers, so the window
        // shows the same numbers the limit acts on.
        download_rate: status.download_payload_rate().max(0) as u32,
        upload_rate: status.upload_payload_rate().max(0) as u32,
        peers: status.num_peers().max(0) as u32,
        seeds: status.num_seeds().max(0) as u32,
        leechers: status.num_incomplete().max(0) as u32,
        // The size of the torrent, not of the wanted subset: before a selection
        // the wanted size is zero and the user still needs to see the size.
        total_bytes: status.total().max(0) as u64,
        wanted_bytes: status.total_wanted().max(0) as u64,
        wanted_done_bytes: status.total_wanted_done().max(0) as u64,
        piece_count,
        piece_length,
    }))
}

fn listen_port(session: &Session) -> Result<u16, EngineError> {
    if !session.is_listening().map_err(map_engine_error)? {
        return Ok(0);
    }
    session.listen_port().map_err(map_engine_error)
}

fn connect_peer(
    session: &Session,
    keys: &HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
    addr: SocketAddr,
) -> Result<(), EngineError> {
    find_handle(session, keys, task_id)?
        .connect_peer(addr)
        .map_err(map_engine_error)
}

/// Applies the new request immediately, starting below it, and lets the
/// governor close the gap once the measured average allows it.
fn apply_session_limits(
    session: &Session,
    controller: &mut LimitController,
    limits: SessionLimits,
) -> Result<(), EngineError> {
    controller.reset(limits);
    let (download, upload) = controller.applied();
    apply_engine_limits(session, download, upload)
}

fn apply_engine_limits(session: &Session, download: i32, upload: i32) -> Result<(), EngineError> {
    let mut settings = SettingsPack::new();
    settings
        .download_rate_limit(download)
        .upload_rate_limit(upload);
    session.apply_settings(&settings).map_err(map_engine_error)
}

/// Rebuilds the session IP filter from every blocked range (bans.txt
/// singles plus ipfilter.dat ranges) and applies it at once. This is
/// the ban filter (`set_ip_filter`), not the peer-class filter from
/// `config.rs` that puts LAN peers under the rate limits; the two are
/// independent in libtorrent. An empty list is a fresh filter that
/// allows everyone again.
fn apply_ip_filter(session: &Session, ranges: &[(IpAddr, IpAddr)]) -> Result<(), EngineError> {
    let mut filter = IpFilter::new().map_err(map_engine_error)?;
    for (first, last) in ranges {
        filter.add_rule(*first, *last, true).map_err(map_engine_error)?;
    }
    session.set_ip_filter(&filter).map_err(map_engine_error)
}

/// Sums the payload counters of every attached torrent and feeds the governor.
/// One apply covers the whole session, so all torrents are measured together.
fn govern(
    session: &Session,
    keys: &HashMap<TaskId, TorrentKey>,
    controller: &mut LimitController,
) -> Result<(), EngineError> {
    let mut download = 0_u64;
    let mut upload = 0_u64;
    for task_id in keys.keys() {
        let Ok(handle) = find_handle(session, keys, task_id) else {
            continue;
        };
        let Ok(status) = handle.status(0) else {
            continue;
        };
        download += status.total_payload_download().max(0) as u64;
        upload += status.total_payload_upload().max(0) as u64;
    }
    if let Some((download_limit, upload_limit)) =
        controller.sample(Instant::now(), download, upload)
    {
        apply_engine_limits(session, download_limit, upload_limit)?;
    }
    Ok(())
}

/// One resume file per torrent, named by its v1 info-hash (v2 for a v2-only
/// torrent), so it can be found before any metadata has arrived.
fn resume_file(dir: &Path, key: &TorrentKey) -> Option<PathBuf> {
    let name = key.v1_hex().or_else(|| key.v2_hex())?;
    Some(dir.join("resume").join(format!("{name}.fastresume")))
}

fn read_resume_file(dir: &Path, key: &TorrentKey) -> Option<Vec<u8>> {
    let path = resume_file(dir, key)?;
    match fs::read(&path) {
        Ok(bytes) if !bytes.is_empty() => Some(bytes),
        _ => None,
    }
}

fn write_resume_file(dir: &Path, key: &TorrentKey, bytes: &[u8]) -> std::io::Result<()> {
    let Some(path) = resume_file(dir, key) else {
        return Ok(());
    };
    fs::create_dir_all(dir.join("resume"))?;
    let tmp = path.with_extension("fastresume.tmp");
    {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, &path)
}

fn delete_resume_file(dir: &Path, key: &TorrentKey) {
    let Some(path) = resume_file(dir, key) else {
        return;
    };
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => eprintln!("ANOVA: could not remove {}: {error}", path.display()),
    }
}

/// Asks libtorrent for resume data for every attached torrent and writes it
/// before the session closes.
///
/// A failure is reported, never fatal: a missing resume file costs a re-check
/// on the next start, nothing more.
async fn save_all_resume(
    session: &Session,
    alerts: &mut rbtorrent::Alerts<'_>,
    keys: &HashMap<TaskId, TorrentKey>,
    resume_dir: Option<&Path>,
) {
    let Some(dir) = resume_dir else {
        return;
    };
    let mut requested = 0;
    for task_id in keys.keys() {
        let Ok(handle) = find_handle(session, keys, task_id) else {
            continue;
        };
        let flags = TorrentHandle::RESUME_FLUSH_DISK_CACHE | TorrentHandle::RESUME_SAVE_INFO_DICT;
        if handle.save_resume_data(flags) {
            requested += 1;
        }
    }
    if requested == 0 {
        return;
    }

    let started = Instant::now();
    let mut saved = 0;
    while saved < requested {
        if started.elapsed() >= RESUME_TIMEOUT {
            eprintln!("ANOVA: resume data did not arrive within {RESUME_TIMEOUT:?}");
            break;
        }
        let remaining = RESUME_TIMEOUT.saturating_sub(started.elapsed());
        let Ok(Ok(batch)) = tokio::time::timeout(remaining, alerts.next_batch()).await else {
            break;
        };
        for alert in batch.iter() {
            // Read the hashes before matching: the alert view borrows `alert`.
            let hashes = alert
                .raw()
                .torrent_handle()
                .map(|handle| handle.info_hashes());
            match alert {
                Alert::SaveResumeData(event) => {
                    let Some(hashes) = hashes else {
                        continue;
                    };
                    let Some(task_id) = task_for(keys, hashes) else {
                        continue;
                    };
                    let Some(key) = keys.get(&task_id) else {
                        continue;
                    };
                    match event.write_resume_data() {
                        Ok(bytes) => {
                            if let Err(error) = write_resume_file(dir, key, &bytes) {
                                eprintln!("ANOVA: could not write resume data: {error}");
                            }
                        }
                        Err(error) => {
                            eprintln!("ANOVA: could not serialize resume data: {error}");
                        }
                    }
                    saved += 1;
                }
                Alert::SaveResumeDataFailed(event) => {
                    eprintln!(
                        "ANOVA: libtorrent could not save resume data: {:?}",
                        event.error()
                    );
                    saved += 1;
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(advanced: AdvancedOptions) -> BackendAddRequest {
        BackendAddRequest {
            source: TorrentSource::Magnet(
                "magnet:?xt=urn:btih:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            ),
            save_path: "C:\\downloads".to_owned(),
            selected: Vec::new(),
            priorities: Vec::new(),
            paused: false,
            advanced,
            limits: TorrentLimits::default(),
            trackers: None,
            preview: false,
        }
    }

    #[test]
    fn only_a_trackers_own_failure_reason_counts_as_answered() {
        assert!(tracker_answered("unregistered torrent", "tracker error"));
        assert!(!tracker_answered("", "timed out"));
        assert!(!tracker_answered("unreachable", "tracker error"));
        assert!(!tracker_answered(
            "unreachable",
            "skipping tracker announce (unreachable)"
        ));
        assert!(!tracker_answered(
            "some reason",
            "skipping tracker announce (unreachable)"
        ));
    }

    #[test]
    fn skipped_announces_are_not_tracker_status() {
        // The per-endpoint skip, however libtorrent phrases the alert:
        // bare, prefixed with the endpoint or URL, or in the reason.
        assert!(tracker_announce_skipped(
            "unreachable",
            "skipping tracker announce (unreachable)"
        ));
        assert!(tracker_announce_skipped(
            "",
            "[127.0.0.1:6881] skipping tracker announce (unreachable)"
        ));
        assert!(tracker_announce_skipped(
            "skipping tracker announce (unreachable)",
            "tracker error"
        ));
        // Real failures still pass through to the status.
        assert!(!tracker_announce_skipped(
            "unregistered torrent",
            "tracker error"
        ));
        assert!(!tracker_announce_skipped("", "timed out"));
        assert!(!tracker_announce_skipped("unreachable", "tracker error"));
    }

    fn has(flags: TorrentFlags, flag: TorrentFlags) -> bool {
        flags.bits() & flag.bits() != 0
    }

    #[test]
    fn params_apply_each_advanced_flag_and_clear_it_when_off() {
        let off = params_for(&request(AdvancedOptions::default()), None).expect("params");
        assert!(!has(off.flags(), TorrentFlags::SUPER_SEEDING));
        assert!(!has(off.flags(), TorrentFlags::DISABLE_PEX));
        assert!(!has(off.flags(), TorrentFlags::DISABLE_DHT));

        let on = params_for(
            &request(AdvancedOptions {
                super_seeding: true,
                disable_pex: true,
                disable_dht: true,
            }),
            None,
        )
        .expect("params");
        assert!(has(on.flags(), TorrentFlags::SUPER_SEEDING));
        assert!(has(on.flags(), TorrentFlags::DISABLE_PEX));
        assert!(has(on.flags(), TorrentFlags::DISABLE_DHT));
    }

    #[test]
    fn params_carry_the_users_tracker_list() {
        let mut request = request(AdvancedOptions::default());
        request.trackers = Some(vec![
            Tracker::new("udp://tracker.example:80/announce", 0),
            Tracker::new("https://tracker.example/announce", 2),
        ]);
        let params = params_for(&request, None).expect("params");
        let trackers: Vec<(String, i32)> = params
            .trackers()
            .map(|(url, tier)| (url.into_owned(), tier))
            .collect();
        assert_eq!(trackers.len(), 2);
        assert_eq!(trackers[0].0, "udp://tracker.example:80/announce");
        assert_eq!(trackers[1].1, 2);
    }

    #[test]
    fn params_carry_per_torrent_limits() {
        let mut request = request(AdvancedOptions::default());
        request.limits = TorrentLimits::new(65_536, 32_768).expect("limits");
        let params = params_for(&request, None).expect("params");
        assert_eq!(params.download_limit(), 65_536);
        assert_eq!(params.upload_limit(), 32_768);
    }

    #[test]
    fn advanced_flags_only_touch_their_three_bits() {
        assert_eq!(advanced_flags(AdvancedOptions::default()).bits(), 0);
        assert_eq!(
            advanced_mask().bits(),
            TorrentFlags::SUPER_SEEDING.bits()
                | TorrentFlags::DISABLE_PEX.bits()
                | TorrentFlags::DISABLE_DHT.bits()
        );

        let flags = advanced_flags(AdvancedOptions {
            super_seeding: true,
            disable_pex: false,
            disable_dht: true,
        });
        assert!(has(flags, TorrentFlags::SUPER_SEEDING));
        assert!(!has(flags, TorrentFlags::DISABLE_PEX));
        assert!(has(flags, TorrentFlags::DISABLE_DHT));
    }
}