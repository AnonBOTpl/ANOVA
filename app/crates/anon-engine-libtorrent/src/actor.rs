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
use std::sync::Arc;
use std::time::Duration;

use anon_engine_core::{
    BackendAddRequest, BackendStatus, EngineError, FileEntry, SessionLimits, TaskId, TorrentKey,
    TorrentSource, TorrentState,
};
use rbtorrent::{
    AddTorrentParams, DownloadPriority, RemoveFlags, Session, SettingsPack, TorrentFlags,
    TorrentHandle,
};
use tokio::sync::{mpsc, oneshot};

use crate::config::{SessionConfig, new_session};
use crate::mapping::{key_from_params, map_engine_error, map_state};

const ADD_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) enum Command {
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
        let mut shutdown_reply = None;
        loop {
            tokio::select! {
                command = commands.recv() => match command {
                    Some(Command::Shutdown { reply }) => {
                        shutdown_reply = Some(reply);
                        break;
                    }
                    Some(command) => handle(command, &session, &mut keys).await,
                    None => break,
                },
                batch = alerts.next_batch() => drain_alerts(batch),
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

/// Alerts are drained so that request futures can resolve. Translating them
/// into domain events needs the event sink and arrives with the next step.
fn drain_alerts(batch: Result<rbtorrent::Batch<'_, '_>, rbtorrent::Error>) {
    let _ = batch.map(|batch| batch.iter().count());
}

async fn handle(command: Command, session: &Session, keys: &mut HashMap<TaskId, TorrentKey>) {
    match command {
        Command::Add {
            task_id,
            request,
            reply,
        } => {
            let _ = reply.send(add(session, keys, task_id, request).await);
        }
        Command::CancelAdd { task_id, reply } => {
            let _ = reply.send(cancel_add(keys, task_id));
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
    session: &Session,
    keys: &mut HashMap<TaskId, TorrentKey>,
    task_id: TaskId,
    request: BackendAddRequest,
) -> Result<(), EngineError> {
    let params = params_for(&request)?;
    let key = key_from_params(&params)?;

    // The add future resolves as a side effect of polling the alert stream.
    let mut add_alerts = session.alerts();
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
            batch = add_alerts.next_batch() => drain_alerts(batch),
            () = &mut timeout => {
                return Err(EngineError::Engine {
                    message: "the engine did not accept the torrent within 30 s".to_owned(),
                });
            }
        }
    }
}

fn cancel_add(keys: &mut HashMap<TaskId, TorrentKey>, task_id: TaskId) -> Result<(), EngineError> {
    if keys.contains_key(&task_id) {
        // libtorrent accepts a torrent before metadata arrives, so by the time
        // this command is processed the add has completed. Removing is then the
        // only honest operation.
        return Err(EngineError::InvalidState {
            task_id,
            operation: "cancel_add",
            state: None,
        });
    }
    Err(EngineError::NotFound { task_id })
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

fn files(
    session: &Session,
    keys: &HashMap<TaskId, TorrentKey>,
    task_id: &TaskId,
) -> Result<Vec<FileEntry>, EngineError> {
    let handle = find_handle(session, keys, task_id)?;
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
    let handle = find_handle(session, keys, task_id)?;
    let status = handle.status(0).map_err(map_engine_error)?;
    Ok(Some(BackendStatus {
        state: map_state(status.state()),
        paused: handle.is_paused(),
        error: status.error().map(|error| error.to_string()),
        downloaded_bytes: status.total_payload_download().max(0) as u64,
        uploaded_bytes: status.total_payload_upload().max(0) as u64,
        total_bytes: status.total_wanted().max(0) as u64,
    }))
}

fn apply_session_limits(session: &Session, limits: SessionLimits) -> Result<(), EngineError> {
    let mut settings = SettingsPack::new();
    settings
        .download_rate_limit(limits.download_bps_i32())
        .upload_rate_limit(limits.upload_bps_i32());
    session.apply_settings(&settings).map_err(map_engine_error)
}
