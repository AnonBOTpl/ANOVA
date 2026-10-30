//! ANOVA desktop shell.
//!
//! One engine session is created in `setup`, restored from the app data
//! directory and shared through managed state. Commands never expose engine
//! types: they take and return the DTOs from [`ipc`], and engine events reach
//! the window as versioned envelopes.

mod ipc;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use anon_engine_core::EventStreamError;
use anon_engine_core::{
    AddInput, AddOptions, EngineError, EngineService, FileSelection, SessionLimits, TaskId,
    TorrentEngine,
};
use anon_engine_libtorrent::{LibtorrentBackend, SessionConfig};
use ipc::{AddOutcomeDto, EventEnvelope, FileDto, IpcError, LimitsDto, SnapshotDto};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};

/// Sent once when a subscriber joins and again after it loses events.
const SNAPSHOT_EVENT: &str = "engine-snapshot";
/// One versioned envelope per engine event.
const EVENT_CHANNEL: &str = "engine-event";

/// Persisted application settings, kept beside the engine state.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub limits: SessionLimits,
    pub download_dir: String,
}

impl Settings {
    /// Reads `settings.json`, falling back to unlimited and the default
    /// download directory. A broken file is reported, never fatal: the window
    /// must still open.
    fn load(path: &Path, default_download_dir: &Path) -> Settings {
        let fallback = Settings {
            limits: SessionLimits::unlimited(),
            download_dir: default_download_dir.to_string_lossy().into_owned(),
        };
        let Ok(contents) = fs::read(path) else {
            return fallback;
        };
        match serde_json::from_slice::<Settings>(&contents) {
            Ok(settings) => settings,
            Err(error) => {
                eprintln!(
                    "ANOVA: ignoring unreadable settings at {}: {error}",
                    path.display()
                );
                fallback
            }
        }
    }

    fn save(&self, path: &Path) -> Result<(), EngineError> {
        let json = serde_json::to_vec_pretty(self).map_err(|error| EngineError::Storage {
            message: format!("could not encode the settings: {error}"),
        })?;
        fs::write(path, json).map_err(|error| EngineError::Storage {
            message: format!("could not write {}: {error}", path.display()),
        })
    }
}

struct AppState {
    // `EngineService` owns the session pump, so it is shared by reference
    // rather than cloned.
    engine: Arc<EngineService<LibtorrentBackend>>,
    settings_path: PathBuf,
    settings: Mutex<Settings>,
}

fn parse_task_id(text: &str) -> Result<TaskId, IpcError> {
    TaskId::parse(text).map_err(IpcError::from)
}

fn current_download_dir(state: &AppState) -> PathBuf {
    PathBuf::from(
        state
            .settings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .download_dir
            .clone(),
    )
}

#[tauri::command]
async fn snapshot(state: tauri::State<'_, AppState>) -> Result<SnapshotDto, IpcError> {
    let snapshot = state.engine.snapshot().await.map_err(IpcError::from)?;
    Ok(SnapshotDto::from(snapshot))
}

#[tauri::command]
async fn add(
    state: tauri::State<'_, AppState>,
    magnet: Option<String>,
    torrent_path: Option<String>,
    save_path: Option<String>,
) -> Result<AddOutcomeDto, IpcError> {
    let input = match (magnet, torrent_path) {
        (Some(magnet), None) => AddInput::Magnet(magnet),
        (None, Some(path)) => AddInput::TorrentFile(PathBuf::from(path)),
        (Some(_), Some(_)) => {
            return Err(IpcError::new(
                "invalid_input",
                "pass either magnet or torrentPath, not both",
            ));
        }
        (None, None) => {
            return Err(IpcError::new(
                "invalid_input",
                "pass a magnet or a torrentPath",
            ));
        }
    };
    let save_path = save_path
        .map(PathBuf::from)
        .unwrap_or_else(|| current_download_dir(&state));
    fs::create_dir_all(&save_path).map_err(|error| {
        IpcError::new(
            "storage",
            format!("could not create {}: {error}", save_path.display()),
        )
    })?;
    let outcome = state
        .engine
        .add(input, AddOptions { save_path })
        .await
        .map_err(IpcError::from)?;
    Ok(AddOutcomeDto::from(outcome))
}

#[tauri::command]
async fn cancel_add(state: tauri::State<'_, AppState>, task_id: String) -> Result<(), IpcError> {
    let task_id = parse_task_id(&task_id)?;
    state
        .engine
        .cancel_add(&task_id)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
async fn pause(state: tauri::State<'_, AppState>, task_id: String) -> Result<(), IpcError> {
    let task_id = parse_task_id(&task_id)?;
    state.engine.pause(&task_id).await.map_err(IpcError::from)
}

#[tauri::command]
async fn resume(state: tauri::State<'_, AppState>, task_id: String) -> Result<(), IpcError> {
    let task_id = parse_task_id(&task_id)?;
    state.engine.resume(&task_id).await.map_err(IpcError::from)
}

#[tauri::command]
async fn remove(
    state: tauri::State<'_, AppState>,
    task_id: String,
    delete_data: bool,
) -> Result<(), IpcError> {
    let task_id = parse_task_id(&task_id)?;
    state
        .engine
        .remove(&task_id, delete_data)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
async fn files(
    state: tauri::State<'_, AppState>,
    task_id: String,
) -> Result<Vec<FileDto>, IpcError> {
    let task_id = parse_task_id(&task_id)?;
    let files = state.engine.files(&task_id).await.map_err(IpcError::from)?;
    Ok(files.into_iter().map(FileDto::from).collect())
}

#[tauri::command]
async fn set_selection(
    state: tauri::State<'_, AppState>,
    task_id: String,
    selected: Vec<u32>,
) -> Result<(), IpcError> {
    let task_id = parse_task_id(&task_id)?;
    state
        .engine
        .set_selection(&task_id, FileSelection { selected })
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
async fn set_session_limits(
    state: tauri::State<'_, AppState>,
    download_bps: i64,
    upload_bps: i64,
) -> Result<LimitsDto, IpcError> {
    let limits = SessionLimits::new(download_bps, upload_bps).map_err(IpcError::from)?;
    state
        .engine
        .set_session_limits(limits)
        .await
        .map_err(IpcError::from)?;
    {
        let mut settings = state
            .settings
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        settings.limits = limits;
        // Persisted after the engine accepted the limits, so the file never
        // promises something the session refused.
        settings
            .save(&state.settings_path)
            .map_err(IpcError::from)?;
    }
    Ok(LimitsDto::from(limits))
}

#[tauri::command]
fn settings(state: tauri::State<'_, AppState>) -> Result<Settings, IpcError> {
    let settings = state
        .settings
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    Ok(settings.clone())
}

#[tauri::command]
async fn shutdown(state: tauri::State<'_, AppState>) -> Result<(), IpcError> {
    state.engine.shutdown().await.map_err(IpcError::from)
}

/// Subscribes, publishes the first snapshot, then relays engine events.
///
/// The subscription happens before the snapshot, so events that land meanwhile
/// are queued instead of lost. When a subscriber falls behind, the snapshot is
/// re-sent and the window recovers from that, not by guessing what it missed.
fn forward_events(handle: tauri::AppHandle, engine: Arc<EngineService<LibtorrentBackend>>) {
    tauri::async_runtime::spawn(async move {
        let mut stream = engine.subscribe();
        emit_snapshot(&handle, &engine).await;
        loop {
            match stream.recv().await {
                Ok(event) => {
                    let _ = handle.emit(EVENT_CHANNEL, EventEnvelope::from(event));
                }
                Err(EventStreamError::Lagged(_)) => emit_snapshot(&handle, &engine).await,
                Err(EventStreamError::Closed) => break,
            }
        }
    });
}

async fn emit_snapshot(handle: &tauri::AppHandle, engine: &EngineService<LibtorrentBackend>) {
    match engine.snapshot().await {
        Ok(snapshot) => {
            let _ = handle.emit(SNAPSHOT_EVENT, SnapshotDto::from(snapshot));
        }
        Err(error) => eprintln!("ANOVA: the snapshot failed: {error}"),
    }
}

/// Builds and runs the window. Called once from `main`.
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let app_dir = app.path().app_data_dir()?;
            fs::create_dir_all(&app_dir)?;
            let default_download = app
                .path()
                .download_dir()
                .unwrap_or_else(|_| app_dir.join("downloads"));
            let settings_path = app_dir.join("settings.json");
            let settings = Settings::load(&settings_path, &default_download);
            fs::create_dir_all(&settings.download_dir)?;
            // Write the defaults once, so the file the user may edit exists
            // before the first setting changes.
            if !settings_path.exists()
                && let Err(error) = settings.save(&settings_path)
            {
                eprintln!("ANOVA: could not write the default settings: {error}");
            }

            // One session for the whole application lifetime. Limits are
            // applied in `open`, before any stored task is re-attached.
            let backend = LibtorrentBackend::start(SessionConfig::standard())?;
            let engine = Arc::new(tauri::async_runtime::block_on(EngineService::open(
                backend,
                app_dir.join("engine"),
                settings.limits,
            ))?);
            // A record that cannot be re-attached stays `NotRunning`; the rest
            // must still come back.
            for (task_id, error) in tauri::async_runtime::block_on(engine.restore()) {
                eprintln!("ANOVA: task {task_id} stays not running: {error}");
            }

            app.manage(AppState {
                engine: Arc::clone(&engine),
                settings_path,
                settings: Mutex::new(settings),
            });
            forward_events(app.handle().clone(), engine);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            add,
            cancel_add,
            pause,
            resume,
            remove,
            files,
            set_selection,
            set_session_limits,
            snapshot,
            settings,
            shutdown
        ])
        .build(tauri::generate_context!())
        .expect("ANOVA could not create the window")
        .run(|handle, event| {
            // Closing the window must close the engine, not abandon it.
            if let tauri::RunEvent::Exit = event {
                let state = handle.state::<AppState>();
                if let Err(error) = tauri::async_runtime::block_on(state.engine.shutdown()) {
                    eprintln!("ANOVA: the engine did not shut down cleanly: {error}");
                }
            }
        });
}
