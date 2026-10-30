//! ANOVA desktop shell.
//!
//! One engine session is created in `setup`, restored from the app data
//! directory and shared through managed state. Commands never expose engine
//! types: they take and return the DTOs from [`ipc`], and engine events reach
//! the window as versioned envelopes.
//!
//! Starting must never be a black window: an unusable download folder or an
//! unreadable state file is reported through `diagnostics` and worked around,
//! not turned into a failed process.

mod ipc;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use anon_engine_core::{
    AddInput, AddOptions, EngineError, EngineService, EventStream, EventStreamError, FileSelection,
    SessionLimits, TaskId, TorrentEngine,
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

struct LoadedSettings {
    settings: Settings,
    warnings: Vec<String>,
}

impl Settings {
    /// Reads `settings.json`, falling back to unlimited and the default
    /// download directory. A broken file is preserved next to the original and
    /// reported: falling back silently would turn a configured limit off.
    fn load(path: &Path, default_download_dir: &Path) -> LoadedSettings {
        let settings = Settings {
            limits: SessionLimits::unlimited(),
            download_dir: default_download_dir.to_string_lossy().into_owned(),
        };
        let Ok(contents) = fs::read(path) else {
            return LoadedSettings {
                settings,
                warnings: Vec::new(),
            };
        };
        match serde_json::from_slice::<Settings>(&contents) {
            Ok(settings) => LoadedSettings {
                settings,
                warnings: Vec::new(),
            },
            Err(error) => {
                let backup = path.with_extension(format!("json.broken-{}", now_millis()));
                let warning = match fs::copy(path, &backup) {
                    Ok(_) => format!(
                        "settings.json is unreadable ({error}); a copy is at {}. Limits stay unlimited until you set them again.",
                        backup.display()
                    ),
                    Err(copy_error) => format!(
                        "settings.json is unreadable ({error}) and could not be copied: {copy_error}"
                    ),
                };
                LoadedSettings {
                    settings,
                    warnings: vec![warning],
                }
            }
        }
    }

    /// Temp file + `sync_all` + rename, so a crash never leaves half a file
    /// that would later read as "no limits".
    fn save(&self, path: &Path) -> Result<(), EngineError> {
        let json = serde_json::to_vec_pretty(self).map_err(|error| EngineError::Storage {
            message: format!("could not encode the settings: {error}"),
        })?;
        let tmp = path.with_extension("json.tmp");
        {
            let mut file = fs::File::create(&tmp).map_err(|error| EngineError::Storage {
                message: format!("could not create {}: {error}", tmp.display()),
            })?;
            file.write_all(&json)
                .map_err(|error| EngineError::Storage {
                    message: format!("could not write {}: {error}", tmp.display()),
                })?;
            file.sync_all().map_err(|error| EngineError::Storage {
                message: format!("could not flush {}: {error}", tmp.display()),
            })?;
        }
        fs::rename(&tmp, path).map_err(|error| EngineError::Storage {
            message: format!("could not replace {}: {error}", path.display()),
        })
    }
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0)
}

struct AppState {
    // `EngineService` owns the session pump, so it is shared by reference
    // rather than cloned.
    engine: Arc<EngineService<LibtorrentBackend>>,
    settings_path: PathBuf,
    settings: Mutex<Settings>,
    /// Non-fatal problems found while starting, shown by the panel.
    startup: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Diagnostics {
    warnings: Vec<String>,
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
fn set_download_dir(state: tauri::State<'_, AppState>, path: String) -> Result<Settings, IpcError> {
    let path = PathBuf::from(path.trim());
    if path.as_os_str().is_empty() {
        return Err(IpcError::new(
            "invalid_input",
            "the download folder must not be empty",
        ));
    }
    fs::create_dir_all(&path).map_err(|error| {
        IpcError::new(
            "storage",
            format!("could not create {}: {error}", path.display()),
        )
    })?;
    let mut settings = state
        .settings
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    settings.download_dir = path.to_string_lossy().into_owned();
    settings
        .save(&state.settings_path)
        .map_err(IpcError::from)?;
    Ok(settings.clone())
}

#[tauri::command]
fn diagnostics(state: tauri::State<'_, AppState>) -> Diagnostics {
    Diagnostics {
        warnings: state.startup.clone(),
    }
}

#[tauri::command]
async fn shutdown(state: tauri::State<'_, AppState>) -> Result<(), IpcError> {
    state.engine.shutdown().await.map_err(IpcError::from)
}

/// Publishes the first snapshot, then relays engine events.
///
/// The subscription is created before `restore`, so a task that fails to
/// re-attach is reported in the window. When a subscriber falls behind, the
/// snapshot is re-sent and the window recovers from that instead of guessing
/// what it missed.
fn forward_events(
    handle: tauri::AppHandle,
    engine: Arc<EngineService<LibtorrentBackend>>,
    mut stream: EventStream,
) {
    tauri::async_runtime::spawn(async move {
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
            let loaded = Settings::load(&settings_path, &default_download);
            let mut warnings = loaded.warnings;
            let mut settings = loaded.settings;

            if let Err(error) = fs::create_dir_all(&settings.download_dir) {
                let fallback = app_dir.join("downloads");
                match fs::create_dir_all(&fallback) {
                    Ok(()) => {
                        warnings.push(format!(
                            "download folder {} is unusable ({error}); using {}",
                            settings.download_dir,
                            fallback.display()
                        ));
                        settings.download_dir = fallback.to_string_lossy().into_owned();
                    }
                    Err(fallback_error) => warnings.push(format!(
                        "download folders are unusable: {error}; the fallback also failed: {fallback_error}"
                    )),
                }
            }
            // Write the defaults once, so the file the user may edit exists
            // before the first setting changes.
            if !settings_path.exists()
                && let Err(error) = settings.save(&settings_path)
            {
                warnings.push(format!("could not write the default settings: {error}"));
            }

            let state_dir = app_dir.join("engine");
            let backend = LibtorrentBackend::start(
                SessionConfig::standard().with_resume_dir(state_dir.clone()),
            )?;
            let engine = match tauri::async_runtime::block_on(EngineService::open(
                backend.clone(),
                &state_dir,
                settings.limits,
            )) {
                Ok(engine) => engine,
                // An unreadable store is preserved, never deleted, and the
                // window still opens with an empty task list.
                Err(error @ EngineError::Storage { .. }) => {
                    let broken = state_dir.join(format!("tasks.json.broken-{}", now_millis()));
                    match fs::rename(state_dir.join("tasks.json"), &broken) {
                        Ok(()) => {
                            warnings.push(format!(
                                "tasks.json was unreadable ({error}); it was kept as {}",
                                broken.display()
                            ));
                            tauri::async_runtime::block_on(EngineService::open(
                                backend,
                                &state_dir,
                                settings.limits,
                            ))?
                        }
                        Err(rename_error) => {
                            warnings.push(format!(
                                "tasks.json is unreadable and could not be moved: {rename_error}"
                            ));
                            return Err(Box::new(error));
                        }
                    }
                }
                Err(error) => return Err(Box::new(error)),
            };
            let engine = Arc::new(engine);

            let stream = engine.subscribe();
            for (task_id, error) in tauri::async_runtime::block_on(engine.restore()) {
                warnings.push(format!("task {task_id} stays not running: {error}"));
            }

            app.manage(AppState {
                engine: Arc::clone(&engine),
                settings_path,
                settings: Mutex::new(settings),
                startup: warnings,
            });
            forward_events(app.handle().clone(), engine, stream);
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
            set_download_dir,
            diagnostics,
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
