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
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anon_engine_core::{
    BackendAddRequest, BackendEvent, BackendStatus, EngineError, EngineState, FileEntry,
    SessionLimits, TaskId, TorrentKey, TorrentSource, TorrentState,
};
use rbtorrent::{
    AddTorrentParams, DownloadPriority, RemoveFlags, Session, SettingsPack, TorrentFlags,
    TorrentHandle,
};
use tokio::sync::mpsc::{self, UnboundedSender};
use tokio::sync::oneshot;

use crate::config::{SessionConfig, new_session};
use crate::mapping::{key_from_params, map_engine_error, map_state};

const ADD_TIMEOUT: Duration = Duration::from_secs(30);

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
    Remove {
        task_id: TaskId,
        delete_data: bool,
        reply: oneshot::Sender<Result<(), EngineError>>,
    },
    Files {
        task_id: TaskId,
        reply: oneshot::Sender<Result<Vec<FileEntry>, EngineError>>,
    },
    SetSelection {
        task_id: TaskId,
        selected: Vec<u32>,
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
        let mut keys: HashMap<TaskId, TorrentKey> = HashMap::new();
        let mut sink: Option<UnboundedSender<BackendEvent>> = None;
        let mut shutdown_reply = None;
        loop {
            // The batch is relayed inside the branch, so the alert receiver is
            // borrowed only for the duration of the `select!` expression.
            let command = tokio::select! {
                command = commands.recv() => command,
                batch = alerts.next_batch() => {
                    relay_alerts(batch, &keys, sink.as_ref());
                    continue;
                }
            };
            match command {
                Some(Command::Shutdown { reply }) => {
                    shutdown_reply = Some(reply);
                    break;
                }
                Some(command) => handle(command, &session, &mut alerts, &mut keys, &mut sink).await,
                None => break,
            }
        }
        // Closing the session releases libtorrent threads; do it before the
        // caller is told that shutdown finished.
        drop(alerts);
        session.close().await;
        if let Some(reply) = shutdown_reply {
            let _ = reply.send(Ok(()));
        }
    });
}

/// Turns the alerts this release cares about into domain notifications.
///
/// Everything else is dropped: alerts are drained so request futures can
/// resolve, but only metadata and torrent errors have a meaning above the
/// adapter today.
fn relay_alerts(
    batch: Result<rbtorrent::Batch<'_, '_>, rbtorrent::Error>,
    keys: &HashMap<TaskId, TorrentKey>,
    sink: Option<&UnboundedSender<BackendEvent>>,
) {
    let Ok(batch) = batch else {
        return;
    };
    let Some(sink) = sink else {
        return;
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
        if !metadata && !failed {
            continue;
        }
        // A batch-scoped handle is enough here: the alert is still alive.
        let Some(handle) = raw.torrent_handle() else {
            continue;
        };
        let Some(task_id) = task_for(keys, handle.info_hashes()) else {
            continue;
        };
        if metadata {
            if let Ok(files) = collect_files(&handle) {
                let _ = sink.send(BackendEvent::MetadataReceived { task_id, files });
            }
        } else {
            let _ = sink.send(BackendEvent::TorrentError {
                task_id,
                message: raw.message(),
            });
        }
    }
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

async fn handle(
    command: Command,
    session: &Session,
    alerts: &mut rbtorrent::Alerts<'_>,
    keys: &mut HashMap<TaskId, TorrentKey>,
    sink: &mut Option<UnboundedSender<BackendEvent>>,
) {
    match command {
        Command::SetEventSink { sink: new_sink } => *sink = Some(new_sink),
        Command::Add {
            task_id,
            request,
            reply,
        } => {
            let _ = reply.send(add(alerts, session, keys, task_id, request, sink.as_ref()).await);
        }
        Command::CancelAdd { task_id, reply } => {
            let _ = reply.send(cancel_add(session, keys, &task_id));
        }
        Command::Pause { task_id, reply } => {
            let _ = reply.send(pause(session, keys, &task_id));
        }
        Command::Resume { task_id, reply } => {
            let _ = reply.send(resume(session, keys, &task_id));
        }
        Command::Remove {
            task_id,
            delete_data,
            reply,
        } => {
            let _ = reply.send(remove(session, keys, &task_id, delete_data));
        }
        Command::Files { task_id, reply } => {
            let _ = reply.send(files(session, keys, &task_id));
        }
        Command::SetSelection {
            task_id,
            selected,
            reply,
        } => {
            let _ = reply.send(set_selection(session, keys, &task_id, &selected));
        }
        Command::Status { task_id, reply } => {
            let _ = reply.send(status(session, keys, &task_id));
        }
        Command::SetSessionLimits { limits, reply } => {
            let _ = reply.send(apply_session_limits(session, limits));
        }
        Command::ListenPort { reply } => {
            let _ = reply.send(listen_port(session));
        }
        Command::ConnectPeer {
            task_id,
            addr,
            reply,
        } => {
            let _ = reply.send(connect_peer(session, keys, &task_id, addr));
        }
        // Intercepted by the loop; kept exhaustive on purpose.
        Command::Shutdown { reply } => {
            let _ = reply.send(Ok(()));
        }
    }
}

fn params_for(request: &BackendAddRequest) -> Result<AddTorrentParams, EngineError> {
    let mut params = match &request.source {
        TorrentSource::Magnet(uri) => {
            AddTorrentParams::from_magnet_uri(uri).map_err(map_engine_error)?
        }
        TorrentSource::TorrentFile(path) => {
            AddTorrentParams::from_torrent_file(path.as_str()).map_err(map_engine_error)?
        }
    };
    params.set_save_path(&request.save_path);
    // Nothing downloads until the user picks files, and an unexpected
    // duplicate is an error rather than a silent attach to another torrent.
    let flags =
        (params.flags() | TorrentFlags::DEFAULT_DONT_DOWNLOAD | TorrentFlags::DUPLICATE_IS_ERROR)
            & !TorrentFlags::PAUSED
            & !TorrentFlags::AUTO_MANAGED;
    params.set_flags(flags);
    Ok(params)
}

async fn add(
    alerts: &mut rbtorrent::Alerts<'_>,
    session: &Session,
    keys: &mut HashMap<TaskId, TorrentKey>,
    task_id: TaskId,
    request: BackendAddRequest,
    sink: Option<&UnboundedSender<BackendEvent>>,
) -> Result<(), EngineError> {
    let params = params_for(&request)?;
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
                keys.insert(task_id, key);
                return Ok(());
            }
            batch = alerts.next_batch() => relay_alerts(batch, keys, sink),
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
) -> Result<(), EngineError> {
    // libtorrent accepts a torrent before metadata arrives, so a cancelled add
    // is a torrent the engine already holds. Dropping it without touching the
    // data is the operation the user asked for; there is no separate "cancel"
    // in the engine for a torrent that exists.
    remove(session, keys, task_id, false)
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

fn remove(
    session: &Session,
    keys: &mut HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
    delete_data: bool,
) -> Result<(), EngineError> {
    let handle = find_handle(session, keys, task_id)?;
    let flags = if delete_data {
        RemoveFlags::DELETE_FILES | RemoveFlags::DELETE_PARTFILE
    } else {
        RemoveFlags::empty()
    };
    handle.remove(flags);
    keys.remove(task_id);
    Ok(())
}

fn collect_files(handle: &TorrentHandle<'_>) -> Result<Vec<FileEntry>, EngineError> {
    let Some(info) = handle.torrent_file().map_err(map_engine_error)? else {
        // No metadata yet: the list is genuinely unknown, not empty by choice.
        return Ok(Vec::new());
    };
    let mut files = Vec::new();
    for file in info.files() {
        let index = file.index();
        files.push(FileEntry {
            index: index.max(0) as u32,
            path: file.path(),
            size: file.size().max(0) as u64,
            selected: handle.file_priority(index).value() != 0,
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

fn set_selection(
    session: &Session,
    keys: &HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
    selected: &[u32],
) -> Result<(), EngineError> {
    let handle = find_handle(session, keys, task_id)?;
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
        let priority = if wanted.contains(&(index.max(0) as u32)) {
            DownloadPriority::DEFAULT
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
    let files = collect_files(&handle)?;
    let has_metadata = !files.is_empty();
    let any_selected = files.iter().any(|file| file.selected);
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
        state,
        paused: handle.is_paused(),
        error: status.error().map(|error| error.to_string()),
        downloaded_bytes,
        uploaded_bytes: status.total_payload_upload().max(0) as u64,
        // The size of the torrent, not of the wanted subset: before a selection
        // the wanted size is zero and the user still needs to see the size.
        total_bytes: status.total().max(0) as u64,
        wanted_bytes: status.total_wanted().max(0) as u64,
        wanted_done_bytes: status.total_wanted_done().max(0) as u64,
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

fn apply_session_limits(session: &Session, limits: SessionLimits) -> Result<(), EngineError> {
    let mut settings = SettingsPack::new();
    settings
        .download_rate_limit(limits.download_bps_i32())
        .upload_rate_limit(limits.upload_bps_i32());
    session.apply_settings(&settings).map_err(map_engine_error)
}
