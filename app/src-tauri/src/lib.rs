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

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use anon_engine_core::{
    AddInput, AddOptions, AdvancedOptions, CommitOptions, EngineError, EngineService, EventStream,
    EventStreamError, FileSelection, SessionLimits, Snapshot, TaskId, TorrentEngine, TorrentLimits,
    Tracker,
};
use anon_engine_libtorrent::{LibtorrentBackend, SessionConfig};
use ipc::{
    AddOutcomeDto, CommitPreviewDto, EventEnvelope, FileDto, IpcError, LimitsDto, PeerDto,
    PreviewDto, PreviewStartDto, SnapshotDto,
};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};

/// Sent once when a subscriber joins and again after it loses events.
const SNAPSHOT_EVENT: &str = "engine-snapshot";
/// One versioned envelope per engine event.
const EVENT_CHANNEL: &str = "engine-event";
/// Cleared when the window starts closing: emitting into a destroyed
/// window floods the console with PostMessage errors, and nobody is
/// left to read the events anyway.
static EVENTS_OPEN: AtomicBool = AtomicBool::new(true);

/// Palettes the window can apply. This list is the validation source: the
/// window's `theme.ts` carries the same ids, and a value outside both is
/// replaced by the default instead of leaving the window unstyled.
const THEMES: &[&str] = &[
    "grafit",
    "nocny-blekit",
    "miedz",
    "oliwka",
    "monochrom",
    "jasny",
    "grafit-fiolet",
    "dracula",
];
const DEFAULT_THEME: &str = "grafit";

fn known_theme(theme: &str) -> bool {
    THEMES.contains(&theme)
}

fn default_theme() -> String {
    DEFAULT_THEME.to_owned()
}

/// Persisted application settings, kept beside the engine state.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub name: String,
    pub dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub limits: SessionLimits,
    pub download_dir: String,
    #[serde(default)]
    pub categories: Vec<Category>,
    /// Palette id from [`THEMES`]; missing in older files, hence the default.
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Closing the window hides it to the tray instead of quitting, so
    /// transfers keep running in the background. On by default; the tray
    /// menu's Quit always exits for real.
    #[serde(default = "default_close_to_tray")]
    pub close_to_tray: bool,
    /// Ask GitHub once at startup whether a newer release exists.
    #[serde(default = "default_check_updates")]
    pub check_updates: bool,
    /// Chosen eMule-style `ipfilter.dat` blocklist, if any. Its ranges
    /// join `bans.txt` in the session IP filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipfilter_path: Option<String>,
    /// Last window geometry (physical pixels), restored at startup so a
    /// maximized window does not come back small after a restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowGeometry>,
    /// Last app version whose release notes the user has seen (or the
    /// version of the first start). Missing means first start: the
    /// current version is recorded without showing the changelog banner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_version: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowGeometry {
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
    pub maximized: bool,
}

fn default_check_updates() -> bool {
    true
}

fn default_close_to_tray() -> bool {
    true
}

struct LoadedSettings {
    settings: Settings,
    warnings: Vec<String>,
    /// False when the file existed but could not be parsed; such a file must
    /// not be rewritten over the preserved copy.
    parsed: bool,
}

impl Settings {
    /// Reads `settings.json`, falling back to unlimited and the default
    /// download directory. A broken file is preserved next to the original and
    /// reported: falling back silently would turn a configured limit off.
    fn load(path: &Path, default_download_dir: &Path) -> LoadedSettings {
        let settings = Settings {
            limits: SessionLimits::unlimited(),
            download_dir: default_download_dir.to_string_lossy().into_owned(),
            categories: Vec::new(),
            theme: default_theme(),
            close_to_tray: default_close_to_tray(),
            check_updates: default_check_updates(),
            ipfilter_path: None,
            window: None,
            last_seen_version: None,
        };
        let Ok(contents) = fs::read(path) else {
            return LoadedSettings {
                settings,
                warnings: Vec::new(),
                parsed: true,
            };
        };
        match serde_json::from_slice::<Settings>(&contents) {
            Ok(mut settings) => {
                let mut warnings = Vec::new();
                if !known_theme(&settings.theme) {
                    warnings.push(format!(
                        "settings.json names an unknown theme \"{}\"; using {DEFAULT_THEME}",
                        settings.theme
                    ));
                    settings.theme = default_theme();
                }
                LoadedSettings {
                    settings,
                    warnings,
                    parsed: true,
                }
            }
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
                    parsed: false,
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

    /// Rewrites the file when it is not already in the current shape, which is
    /// how an older `settings.json` migrates its keys on the next start.
    fn save_if_changed(&self, path: &Path) -> Result<bool, EngineError> {
        let encoded = serde_json::to_vec_pretty(self).map_err(|error| EngineError::Storage {
            message: format!("could not encode the settings: {error}"),
        })?;
        if fs::read(path).is_ok_and(|current| current == encoded) {
            return Ok(false);
        }
        self.save(path)?;
        Ok(true)
    }
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0)
}

/// Lifetime payload counters per task.
///
/// libtorrent reports only the bytes of the current session, so a restart would
/// show a task that already downloaded gigabytes starting from zero. The shell
/// keeps the sum of finished sessions next to the same task id and adds the
/// running session on top of it.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Totals {
    #[serde(default)]
    tasks: HashMap<String, Counters>,
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
struct Counters {
    #[serde(default)]
    downloaded: u64,
    #[serde(default)]
    uploaded: u64,
}

impl Totals {
    /// A missing file is a first run; a broken one is reported and starts from
    /// zero rather than stopping the window.
    fn load(path: &Path) -> (Totals, Option<String>) {
        match fs::read(path) {
            Ok(bytes) => match serde_json::from_slice::<Totals>(&bytes) {
                Ok(totals) => (totals, None),
                Err(error) => (
                    Totals::default(),
                    Some(format!(
                        "totals.json is unreadable ({error}); the counters start from zero"
                    )),
                ),
            },
            Err(_) => (Totals::default(), None),
        }
    }

    fn save(&self, path: &Path) -> Result<(), EngineError> {
        let json = serde_json::to_vec_pretty(self).map_err(|error| EngineError::Storage {
            message: format!("could not encode the totals: {error}"),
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

/// The saved base plus what the running session has measured so far.
fn merged_counts(totals: &Totals, task_id: &str, downloaded: u64, uploaded: u64) -> (u64, u64) {
    match totals.tasks.get(task_id) {
        Some(base) => (
            downloaded.saturating_add(base.downloaded),
            uploaded.saturating_add(base.uploaded),
        ),
        None => (downloaded, uploaded),
    }
}

/// Folds one session into the saved totals and forgets tasks that no longer
/// exist, so a removed torrent cannot come back with an old counter.
fn fold_counts(totals: &mut Totals, current: &[(String, u64, u64)]) {
    let mut keep = std::collections::HashSet::new();
    for (task_id, downloaded, uploaded) in current {
        keep.insert(task_id.clone());
        let entry = totals.tasks.entry(task_id.clone()).or_default();
        entry.downloaded = entry.downloaded.saturating_add(*downloaded);
        entry.uploaded = entry.uploaded.saturating_add(*uploaded);
    }
    totals.tasks.retain(|task_id, _| keep.contains(task_id));
}

struct AppState {
    // `EngineService` owns the session pump, so it is shared by reference
    // rather than cloned.
    engine: Arc<EngineService<LibtorrentBackend>>,
    settings_path: PathBuf,
    settings: Mutex<Settings>,
    totals_path: PathBuf,
    totals: Mutex<Totals>,
    /// Folding twice would count the running session twice.
    totals_folded: AtomicBool,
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

/// The command body. Kept separate from the `#[tauri::command]` wrapper so it
/// can be tested without a window.
#[cfg(test)]
async fn snapshot_of(state: &AppState) -> Result<SnapshotDto, IpcError> {
    snapshot_for_task(state, None).await
}

/// Snapshot carrying the file list of the selected task only; polling
/// every task's files each second stalled thousand-file torrents.
async fn snapshot_for_task(
    state: &AppState,
    task_id: Option<&str>,
) -> Result<SnapshotDto, IpcError> {
    let files_for = task_id.map(parse_task_id).transpose()?;
    let snapshot = state
        .engine
        .snapshot_for(files_for.as_ref())
        .await
        .map_err(IpcError::from)?;
    let mut dto = SnapshotDto::from(snapshot);
    let totals = state.totals.lock().unwrap_or_else(PoisonError::into_inner);
    for task in &mut dto.tasks {
        let (downloaded, uploaded) = merged_counts(
            &totals,
            &task.task_id,
            task.downloaded_bytes,
            task.uploaded_bytes,
        );
        task.downloaded_bytes = downloaded;
        task.uploaded_bytes = uploaded;
    }
    Ok(dto)
}

/// Opens the folder of a task known to the engine. The command takes a task id
/// rather than a path, so the window cannot use it to open arbitrary locations.
async fn open_task_folder_of(state: &AppState, task_id: &str) -> Result<(), IpcError> {
    let task_id = parse_task_id(task_id)?;
    let snapshot = state
        .engine
        .snapshot_for(Some(&task_id))
        .await
        .map_err(IpcError::from)?;
    let task = snapshot
        .tasks
        .iter()
        .find(|task| task.task_id == task_id)
        .ok_or_else(|| IpcError::new("not_found", "the task is not in the snapshot"))?;
    // A torrent with its own top folder lands inside it; open that folder
    // rather than its parent.
    let mut path = PathBuf::from(&task.save_path);
    if let Some(first) = task.files.first() {
        if let Some((root, _)) = first.path.split_once(['/', '\\']) {
            let inner = path.join(root);
            if inner.is_dir() {
                path = inner;
            }
        }
    }
    if !path.is_dir() {
        return Err(IpcError::new(
            "storage",
            format!("the download folder {} is not available", path.display()),
        ));
    }
    open_folder(&path)
}

fn open_folder(path: &Path) -> Result<(), IpcError> {
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("explorer");
        command.arg(path);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(path);
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(path);
        command
    };
    command.spawn().map_err(|error| {
        IpcError::new(
            "internal",
            format!("could not open {}: {error}", path.display()),
        )
    })?;
    Ok(())
}

/// Adds the session that is ending to the saved totals. Called once, from the
/// exit path, so the next start continues where this one stopped.
fn fold_session_totals(state: &AppState, snapshot: &Snapshot) {
    if state.totals_folded.swap(true, Ordering::SeqCst) {
        return;
    }
    let current: Vec<(String, u64, u64)> = snapshot
        .tasks
        .iter()
        .map(|task| {
            (
                task.task_id.to_string(),
                task.downloaded_bytes,
                task.uploaded_bytes,
            )
        })
        .collect();
    let mut totals = state.totals.lock().unwrap_or_else(PoisonError::into_inner);
    fold_counts(&mut totals, &current);
    if let Err(error) = totals.save(&state.totals_path) {
        eprintln!("ANOVA: could not save the counters: {error}");
    }
}

#[tauri::command]
async fn snapshot(
    state: tauri::State<'_, AppState>,
    task_id: Option<String>,
) -> Result<SnapshotDto, IpcError> {
    snapshot_for_task(state.inner(), task_id.as_deref()).await
}

/// Largest `.torrent` the window may hand over; real files are far smaller.
const MAX_TORRENT_BYTES: usize = 20 * 1024 * 1024;

/// Keeps only characters a file name can carry, so a name sent by the window
/// cannot escape the temp directory.
fn safe_torrent_name(name: Option<&str>) -> String {
    let mut cleaned = String::new();
    for ch in name.unwrap_or("picked.torrent").chars() {
        let mapped = if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            ch
        } else {
            '_'
        };
        // A run of dots would read as a parent-directory segment; a leading dot
        // would make the staged file hidden.
        if mapped == '.' && (cleaned.is_empty() || cleaned.ends_with('.')) {
            continue;
        }
        cleaned.push(mapped);
    }
    if cleaned.is_empty() {
        cleaned.push_str("picked");
    }
    if cleaned.to_ascii_lowercase().ends_with(".torrent") {
        cleaned
    } else {
        format!("{cleaned}.torrent")
    }
}

/// Stages a picked `.torrent` so the engine can read it from a path.
///
/// The file input in a webview exposes content, not an absolute path, and
/// adding a dialog plugin would be a new dependency for one button. The engine
/// copies the torrent into its state directory, so the staged file is removed
/// as soon as the add finishes.
fn stage_picked_torrent(bytes: &[u8], name: Option<&str>) -> Result<PathBuf, IpcError> {
    if bytes.is_empty() {
        return Err(IpcError::new(
            "invalid_input",
            "the picked .torrent file is empty",
        ));
    }
    if bytes.len() > MAX_TORRENT_BYTES {
        return Err(IpcError::new(
            "invalid_input",
            format!("the picked .torrent file is larger than {MAX_TORRENT_BYTES} bytes"),
        ));
    }
    let path = std::env::temp_dir().join(format!(
        "anova-{}-{}",
        now_millis(),
        safe_torrent_name(name)
    ));
    fs::write(&path, bytes).map_err(|error| {
        IpcError::new(
            "storage",
            format!("could not stage {}: {error}", path.display()),
        )
    })?;
    Ok(path)
}

/// Resolves the one source the window sent and stages a picked `.torrent`.
/// The staged path is returned so the caller removes it after the engine has
/// read it, whatever the outcome.
fn resolve_input(
    magnet: Option<String>,
    torrent_bytes: Option<Vec<u8>>,
    torrent_name: Option<String>,
) -> Result<(AddInput, Option<PathBuf>), IpcError> {
    let staged = match torrent_bytes.as_deref() {
        Some(bytes) => Some(stage_picked_torrent(bytes, torrent_name.as_deref())?),
        None => None,
    };
    // No torrentPath: the window sends picked files as bytes, so IPC
    // never becomes "read any file on disk".
    let sources = usize::from(magnet.is_some()) + usize::from(staged.is_some());
    if sources != 1 {
        if let Some(path) = &staged {
            let _ = fs::remove_file(path);
        }
        return Err(IpcError::new(
            "invalid_input",
            "pass exactly one of magnet or torrentBytes",
        ));
    }
    let input = if let Some(magnet) = magnet {
        AddInput::Magnet(magnet)
    } else if let Some(path) = &staged {
        AddInput::TorrentFile(path.clone())
    } else {
        // `sources` above guarantees that one branch runs.
        return Err(IpcError::new(
            "invalid_input",
            "pass exactly one of magnet or torrentBytes",
        ));
    };
    Ok((input, staged))
}

/// A destination the dialog may create, but never a blank or a file.
fn prepare_save_path(state: &AppState, save_path: Option<String>) -> Result<PathBuf, IpcError> {
    let path = match save_path {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(IpcError::new(
                    "invalid_input",
                    "the save path must not be empty",
                ));
            }
            PathBuf::from(trimmed)
        }
        None => current_download_dir(state),
    };
    fs::create_dir_all(&path).map_err(|error| {
        IpcError::new(
            "storage",
            format!("could not create {}: {error}", path.display()),
        )
    })?;
    if !path.is_dir() {
        return Err(IpcError::new(
            "storage",
            format!("{} is not a directory", path.display()),
        ));
    }
    Ok(path)
}

async fn add_to(
    state: &AppState,
    magnet: Option<String>,
    torrent_bytes: Option<Vec<u8>>,
    torrent_name: Option<String>,
    save_path: Option<String>,
    advanced: AdvancedOptions,
) -> Result<AddOutcomeDto, IpcError> {
    let (input, staged) = resolve_input(magnet, torrent_bytes, torrent_name)?;
    let save_path = save_path
        .map(PathBuf::from)
        .unwrap_or_else(|| current_download_dir(state));
    let result = async {
        fs::create_dir_all(&save_path).map_err(|error| {
            IpcError::new(
                "storage",
                format!("could not create {}: {error}", save_path.display()),
            )
        })?;
        let mut options = AddOptions::at(save_path);
        options.advanced = advanced;
        state
            .engine
            .add(input, options)
            .await
            .map(AddOutcomeDto::from)
            .map_err(IpcError::from)
    }
    .await;
    if let Some(path) = &staged {
        let _ = fs::remove_file(path);
    }
    result
}

#[tauri::command]
async fn add(
    state: tauri::State<'_, AppState>,
    magnet: Option<String>,
    torrent_bytes: Option<Vec<u8>>,
    torrent_name: Option<String>,
    save_path: Option<String>,
    advanced: Option<AdvancedOptions>,
) -> Result<AddOutcomeDto, IpcError> {
    add_to(
        state.inner(),
        magnet,
        torrent_bytes,
        torrent_name,
        save_path,
        advanced.unwrap_or_default(),
    )
    .await
}

async fn start_preview_to(
    state: &AppState,
    magnet: Option<String>,
    torrent_bytes: Option<Vec<u8>>,
    torrent_name: Option<String>,
    save_path: Option<String>,
) -> Result<PreviewStartDto, IpcError> {
    let (input, staged) = resolve_input(magnet, torrent_bytes, torrent_name)?;
    let save_path = prepare_save_path(state, save_path);
    let result = async {
        let save_path = save_path?;
        state
            .engine
            .start_preview(input, save_path)
            .await
            .map(PreviewStartDto::from)
            .map_err(IpcError::from)
    }
    .await;
    if let Some(path) = &staged {
        let _ = fs::remove_file(path);
    }
    result
}

#[tauri::command]
async fn start_preview(
    state: tauri::State<'_, AppState>,
    magnet: Option<String>,
    torrent_bytes: Option<Vec<u8>>,
    torrent_name: Option<String>,
    save_path: Option<String>,
) -> Result<PreviewStartDto, IpcError> {
    start_preview_to(
        state.inner(),
        magnet,
        torrent_bytes,
        torrent_name,
        save_path,
    )
    .await
}

async fn preview_status_of(state: &AppState, preview_id: &str) -> Result<PreviewDto, IpcError> {
    let preview_id = parse_task_id(preview_id)?;
    state
        .engine
        .preview_status(&preview_id)
        .await
        .map(PreviewDto::from)
        .map_err(IpcError::from)
}

#[tauri::command]
async fn preview_status(
    state: tauri::State<'_, AppState>,
    preview_id: String,
) -> Result<PreviewDto, IpcError> {
    preview_status_of(state.inner(), &preview_id).await
}

async fn cancel_preview_of(state: &AppState, preview_id: &str) -> Result<(), IpcError> {
    let preview_id = parse_task_id(preview_id)?;
    state
        .engine
        .cancel_preview(&preview_id)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
async fn cancel_preview(
    state: tauri::State<'_, AppState>,
    preview_id: String,
) -> Result<(), IpcError> {
    cancel_preview_of(state.inner(), &preview_id).await
}

async fn commit_preview_to(
    state: &AppState,
    request: CommitPreviewDto,
) -> Result<AddOutcomeDto, IpcError> {
    let preview_id = parse_task_id(&request.preview_id)?;
    // A blank path is rejected before the engine sees the preview.
    let save_path = match request.save_path {
        Some(path) => Some(prepare_save_path(state, Some(path))?),
        None => None,
    };
    let limits = match request.limits {
        Some(dto) => TorrentLimits::try_from(dto).map_err(IpcError::from)?,
        None => TorrentLimits::default(),
    };
    state
        .engine
        .commit_preview(
            &preview_id,
            CommitOptions {
                save_path,
                selected: request.selected,
                paused: request.paused,
                advanced: request.advanced.unwrap_or_default(),
                trackers: request.trackers,
                limits,
            },
        )
        .await
        .map(AddOutcomeDto::from)
        .map_err(IpcError::from)
}

#[tauri::command]
async fn set_preview_trackers(
    state: tauri::State<'_, AppState>,
    preview_id: String,
    trackers: Vec<Tracker>,
) -> Result<(), IpcError> {
    let preview_id = parse_task_id(&preview_id)?;
    state
        .engine
        .set_preview_trackers(&preview_id, trackers)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
async fn commit_preview(
    state: tauri::State<'_, AppState>,
    request: CommitPreviewDto,
) -> Result<AddOutcomeDto, IpcError> {
    commit_preview_to(state.inner(), request).await
}

#[tauri::command]
async fn set_sequential(
    state: tauri::State<'_, AppState>,
    task_id: String,
    sequential: bool,
) -> Result<(), IpcError> {
    let task_id = parse_task_id(&task_id)?;
    state
        .engine
        .set_sequential(&task_id, sequential)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
async fn set_category(
    state: tauri::State<'_, AppState>,
    task_id: String,
    category: Option<String>,
) -> Result<(), IpcError> {
    let task_id = parse_task_id(&task_id)?;
    state
        .engine
        .set_category(&task_id, category)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
async fn set_trackers(
    state: tauri::State<'_, AppState>,
    task_id: String,
    trackers: Vec<Tracker>,
) -> Result<(), IpcError> {
    let task_id = parse_task_id(&task_id)?;
    state
        .engine
        .set_trackers(&task_id, trackers)
        .await
        .map_err(IpcError::from)
}

#[tauri::command]
async fn open_task_folder(
    state: tauri::State<'_, AppState>,
    task_id: String,
) -> Result<(), IpcError> {
    open_task_folder_of(state.inner(), &task_id).await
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
async fn recheck(state: tauri::State<'_, AppState>, task_id: String) -> Result<(), IpcError> {
    let task_id = parse_task_id(&task_id)?;
    state.engine.recheck(&task_id).await.map_err(IpcError::from)
}

#[tauri::command]
async fn reannounce(state: tauri::State<'_, AppState>, task_id: String) -> Result<(), IpcError> {
    let task_id = parse_task_id(&task_id)?;
    state
        .engine
        .reannounce(&task_id)
        .await
        .map_err(IpcError::from)
}

/// Moves the task's data to `new_dir`. Resolves when the move finishes;
/// while it runs the snapshot carries `movingTo` and conflicting commands
/// for the task are refused by the engine.
#[tauri::command]
async fn move_task(
    state: tauri::State<'_, AppState>,
    task_id: String,
    new_dir: String,
) -> Result<(), IpcError> {
    let task_id = parse_task_id(&task_id)?;
    state
        .engine
        .move_task(&task_id, PathBuf::from(new_dir))
        .await
        .map_err(IpcError::from)
}

/// Points the task at data already in `new_dir` and rechecks it there.
#[tauri::command]
async fn relocate_task(
    state: tauri::State<'_, AppState>,
    task_id: String,
    new_dir: String,
) -> Result<(), IpcError> {
    let task_id = parse_task_id(&task_id)?;
    state
        .engine
        .relocate_task(&task_id, PathBuf::from(new_dir))
        .await
        .map_err(IpcError::from)
}

/// System folder picker (tauri-plugin-dialog): the same native window the
/// .torrent file input shows, `None` when the user cancels.
#[tauri::command]
async fn pick_directory(
    app: tauri::AppHandle,
    start: Option<String>,
) -> Result<Option<String>, IpcError> {
    use tauri_plugin_dialog::DialogExt;
    let mut builder = app.dialog().file().set_title("Wybierz katalog");
    if let Some(start) = start.filter(|path| Path::new(path).is_dir()) {
        builder = builder.set_directory(start);
    }
    let picked = tokio::task::spawn_blocking(move || builder.blocking_pick_folder())
        .await
        .map_err(|error| IpcError::new("engine", format!("folder picker failed: {error}")))?;
    Ok(picked.map(|path| path.to_string()))
}

#[tauri::command]
async fn set_file_priorities(
    state: tauri::State<'_, AppState>,
    task_id: String,
    priorities: Vec<(u32, u8)>,
) -> Result<(), IpcError> {
    let task_id = parse_task_id(&task_id)?;
    state
        .engine
        .set_file_priorities(&task_id, priorities)
        .await
        .map_err(IpcError::from)
}

/// Opens a downloaded file in its default application, or reveals it in
/// Explorer. The path comes from the task's own file list joined with its
/// save directory in the UI.
/// True when `target` is `dir` itself or below it, comparing canonical
/// paths component by component: a sibling folder whose name merely
/// starts with the same text, a `..` escape and a junction pointing out
/// all fail, because canonicalization resolves them first.
fn path_within(dir: &Path, target: &Path) -> bool {
    let (Ok(dir), Ok(target)) = (dir.canonicalize(), target.canonicalize()) else {
        return false;
    };
    target.starts_with(&dir)
}

#[tauri::command]
async fn open_path(
    state: tauri::State<'_, AppState>,
    path: String,
    reveal: bool,
) -> Result<(), IpcError> {
    let target = std::path::Path::new(&path);
    // The window only ever opens files from a task's own list; anything
    // outside every task's save directory is refused, so a crafted path
    // cannot turn this command into "open any file on disk".
    let snapshot = state.engine.snapshot().await.map_err(IpcError::from)?;
    if !snapshot
        .tasks
        .iter()
        .any(|task| path_within(Path::new(&task.save_path), target))
    {
        return Err(IpcError::new(
            "invalid_input",
            "the path is outside every task's download folder",
        ));
    }
    if !target.exists() {
        return Err(IpcError::new(
            "not_found",
            format!("plik nie istnieje jeszcze na dysku: {path}"),
        ));
    }
    let mut command = std::process::Command::new("explorer.exe");
    if reveal {
        command.arg(format!("/select,{path}"));
    } else {
        command.arg(&path);
    }
    command
        .spawn()
        .map_err(|error| IpcError::new("engine", format!("nie udało się otworzyć: {error}")))?;
    Ok(())
}

#[tauri::command]
async fn magnet_link(
    state: tauri::State<'_, AppState>,
    task_id: String,
) -> Result<String, IpcError> {
    let task_id = parse_task_id(&task_id)?;
    state
        .engine
        .magnet_link(&task_id)
        .await
        .map_err(IpcError::from)
}

/// Save dialog first, then the engine writes the `.torrent` there.
/// `None` when the user cancels the dialog.
#[tauri::command]
async fn export_torrent(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    task_id: String,
    suggested_name: String,
) -> Result<Option<String>, IpcError> {
    use tauri_plugin_dialog::DialogExt;
    let task_id = parse_task_id(&task_id)?;
    let builder = app
        .dialog()
        .file()
        .set_title("Eksportuj plik .torrent")
        .set_file_name(suggested_name)
        .add_filter("Plik torrent", &["torrent"]);
    let picked = tokio::task::spawn_blocking(move || builder.blocking_save_file())
        .await
        .map_err(|error| IpcError::new("engine", format!("save dialog failed: {error}")))?;
    let Some(path) = picked else {
        return Ok(None);
    };
    let destination = PathBuf::from(path.to_string());
    state
        .engine
        .export_torrent(&task_id, destination.clone())
        .await
        .map_err(IpcError::from)?;
    Ok(Some(destination.to_string_lossy().into_owned()))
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

/// Peers of one task, polled by the Peers tab while it is open. Kept out
/// of the snapshot: only the selected task, only while the tab shows.
#[tauri::command]
async fn peers(
    state: tauri::State<'_, AppState>,
    task_id: String,
) -> Result<Vec<PeerDto>, IpcError> {
    let task_id = parse_task_id(&task_id)?;
    let peers = state.engine.peers(&task_id).await.map_err(IpcError::from)?;
    Ok(peers.into_iter().map(PeerDto::from).collect())
}

/// Bans one peer IP for the whole session; returns the full ban list.
/// The address lands in `bans.txt` and is reapplied at startup.
#[tauri::command]
async fn ban_peer(state: tauri::State<'_, AppState>, ip: String) -> Result<Vec<String>, IpcError> {
    state.engine.ban_peer(&ip).await.map_err(IpcError::from)
}

#[tauri::command]
async fn unban_peer(state: tauri::State<'_, AppState>, ip: String) -> Result<Vec<String>, IpcError> {
    state.engine.unban_peer(&ip).await.map_err(IpcError::from)
}

#[tauri::command]
async fn list_bans(state: tauri::State<'_, AppState>) -> Result<Vec<String>, IpcError> {
    state.engine.list_bans().await.map_err(IpcError::from)
}

/// Opens `bans.txt` in the default text editor, creating it with its
/// header comment first when it does not exist yet. The path comes
/// from the engine state, never from the window.
#[tauri::command]
async fn open_bans_file(state: tauri::State<'_, AppState>) -> Result<(), IpcError> {
    let path = state.engine.bans_file().await.map_err(IpcError::from)?;
    std::process::Command::new("explorer.exe")
        .arg(&path)
        .spawn()
        .map_err(|error| IpcError::new("engine", format!("nie udało się otworzyć: {error}")))?;
    Ok(())
}

/// Chooses (or clears) the `ipfilter.dat` blocklist: the engine loads
/// it into the session filter first, and only then is the path saved,
/// so settings never point at a file the filter refused. Returns the
/// number of blocking ranges.
#[tauri::command]
async fn set_ipfilter_file(
    state: tauri::State<'_, AppState>,
    path: Option<String>,
) -> Result<usize, IpcError> {
    let count = state
        .engine
        .set_ipfilter_file(path.clone().map(PathBuf::from))
        .await
        .map_err(IpcError::from)?;
    let mut settings = state
        .settings
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    settings.ipfilter_path = path;
    settings.save(&state.settings_path).map_err(IpcError::from)?;
    Ok(count)
}

#[tauri::command]
async fn ipfilter_count(state: tauri::State<'_, AppState>) -> Result<usize, IpcError> {
    state.engine.ipfilter_count().await.map_err(IpcError::from)
}

/// Native file picker for the blocklist, like the folder picker.
#[tauri::command]
async fn pick_ipfilter_file(
    app: tauri::AppHandle,
    start: Option<String>,
) -> Result<Option<String>, IpcError> {
    use tauri_plugin_dialog::DialogExt;
    let mut builder = app
        .dialog()
        .file()
        .set_title("Wybierz plik ipfilter.dat")
        .add_filter("ipfilter.dat", &["dat", "txt"]);
    if let Some(dir) = start
        .as_deref()
        .and_then(|path| Path::new(path).parent())
        .filter(|dir| dir.is_dir())
    {
        builder = builder.set_directory(dir);
    }
    let picked = tokio::task::spawn_blocking(move || builder.blocking_pick_file())
        .await
        .map_err(|error| IpcError::new("engine", format!("file picker failed: {error}")))?;
    Ok(picked.map(|path| path.to_string()))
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
async fn set_torrent_limits(
    state: tauri::State<'_, AppState>,
    task_id: String,
    download_bps: i64,
    upload_bps: i64,
) -> Result<LimitsDto, IpcError> {
    let task_id = parse_task_id(&task_id)?;
    let limits = TorrentLimits::new(download_bps, upload_bps).map_err(IpcError::from)?;
    state
        .engine
        .set_torrent_limits(&task_id, limits)
        .await
        .map_err(IpcError::from)?;
    Ok(LimitsDto::from(limits))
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

fn set_download_dir_of(state: &AppState, path: String) -> Result<Settings, IpcError> {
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
fn set_download_dir(state: tauri::State<'_, AppState>, path: String) -> Result<Settings, IpcError> {
    set_download_dir_of(state.inner(), path)
}

fn set_theme_of(state: &AppState, theme: String) -> Result<Settings, IpcError> {
    if !known_theme(&theme) {
        return Err(IpcError::new(
            "invalid_input",
            format!("unknown theme: {theme}"),
        ));
    }
    let mut settings = state
        .settings
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    settings.theme = theme;
    // Persisted only after validation, so the file never names a palette the
    // window cannot resolve.
    settings
        .save(&state.settings_path)
        .map_err(IpcError::from)?;
    Ok(settings.clone())
}

#[tauri::command]
fn set_theme(state: tauri::State<'_, AppState>, theme: String) -> Result<Settings, IpcError> {
    set_theme_of(state.inner(), theme)
}

fn set_close_to_tray_of(state: &AppState, enabled: bool) -> Result<Settings, IpcError> {
    let mut settings = state
        .settings
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    settings.close_to_tray = enabled;
    settings
        .save(&state.settings_path)
        .map_err(IpcError::from)?;
    Ok(settings.clone())
}

#[tauri::command]
fn set_close_to_tray(
    state: tauri::State<'_, AppState>,
    enabled: bool,
) -> Result<Settings, IpcError> {
    set_close_to_tray_of(state.inner(), enabled)
}

#[tauri::command]
fn set_check_updates(
    state: tauri::State<'_, AppState>,
    enabled: bool,
) -> Result<Settings, IpcError> {
    let mut settings = state
        .settings
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    settings.check_updates = enabled;
    settings
        .save(&state.settings_path)
        .map_err(IpcError::from)?;
    Ok(settings.clone())
}

#[tauri::command]
fn set_last_seen_version(
    state: tauri::State<'_, AppState>,
    version: String,
) -> Result<Settings, IpcError> {
    let valid = !version.is_empty()
        && version.len() <= 32
        && version
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.');
    if !valid {
        return Err(IpcError::new("invalid_input", "not a version number"));
    }
    let mut settings = state
        .settings
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    settings.last_seen_version = Some(version);
    settings
        .save(&state.settings_path)
        .map_err(IpcError::from)?;
    Ok(settings.clone())
}

/// Opens an https link from the release notes in the default browser.
/// Only https is accepted, so note text cannot launch local programs.
#[tauri::command]
fn open_external_url(url: String) -> Result<(), IpcError> {
    if !url.starts_with("https://") || url.len() > 2048 {
        return Err(IpcError::new("invalid_input", "not an https url"));
    }
    open_url(&url)
}

fn open_url(url: &str) -> Result<(), IpcError> {
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("explorer");
        command.arg(url);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(url);
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(url);
        command
    };
    command.spawn().map_err(|error| {
        IpcError::new("internal", format!("could not open {url}: {error}"))
    })?;
    Ok(())
}

/// Opens the GitHub release page for a version in the default browser.
/// The URL is built here from a validated version, never taken from the UI.
#[tauri::command]
fn open_release_page(version: String) -> Result<(), IpcError> {
    let valid = !version.is_empty()
        && version.len() <= 32
        && version
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.');
    if !valid {
        return Err(IpcError::new("invalid_input", "not a version number"));
    }
    let url = format!("https://github.com/AnonBOTpl/ANOVA/releases/tag/v{version}");
    open_url(&url)
}

/// Brings the main window back from the tray.
fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Tray icon with Show/Quit. Labels are bilingual because the UI language
/// lives in the webview's localStorage, which the shell cannot read.
fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let show = MenuItem::with_id(app, "show", "Pokaż / Show", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Wyjdź / Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip("ANOVA")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => show_main_window(app),
            "quit" => {
                if let Some(window) = app.get_webview_window("main") {
                    save_geometry_values(
                        app,
                        window.is_maximized().unwrap_or(false),
                        window.is_minimized().unwrap_or(false),
                        window.inner_size().ok(),
                        window.outer_position().ok(),
                        true,
                    );
                }
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

fn set_categories_of(state: &AppState, categories: Vec<Category>) -> Result<Settings, IpcError> {
    let mut settings = state
        .settings
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    settings.categories = categories;
    settings
        .save(&state.settings_path)
        .map_err(IpcError::from)?;
    Ok(settings.clone())
}

#[tauri::command]
fn set_categories(
    state: tauri::State<'_, AppState>,
    categories: Vec<Category>,
) -> Result<Settings, IpcError> {
    set_categories_of(state.inner(), categories)
}

fn diagnostics_of(state: &AppState) -> Diagnostics {
    Diagnostics {
        warnings: state.startup.clone(),
    }
}

#[tauri::command]
fn diagnostics(state: tauri::State<'_, AppState>) -> Diagnostics {
    diagnostics_of(state.inner())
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
                    if !EVENTS_OPEN.load(Ordering::SeqCst) {
                        break;
                    }
                    let _ = handle.emit(EVENT_CHANNEL, EventEnvelope::from(event));
                }
                Err(EventStreamError::Lagged(_)) => emit_snapshot(&handle, &engine).await,
                Err(EventStreamError::Closed) => break,
            }
        }
    });
}

async fn emit_snapshot(handle: &tauri::AppHandle, engine: &EngineService<LibtorrentBackend>) {
    if !EVENTS_OPEN.load(Ordering::SeqCst) {
        return;
    }
    match engine.snapshot().await {
        Ok(snapshot) => {
            let _ = handle.emit(SNAPSHOT_EVENT, SnapshotDto::from(snapshot));
        }
        Err(error) => eprintln!("ANOVA: the snapshot failed: {error}"),
    }
}

fn restore_window_geometry(window: &tauri::WebviewWindow, geometry: Option<WindowGeometry>) {
    let Some(geometry) = geometry else { return };
    if geometry.width < 400 || geometry.height < 300 {
        return;
    }
    let _ = window.set_size(tauri::PhysicalSize::new(geometry.width, geometry.height));
    let _ = window.set_position(tauri::PhysicalPosition::new(geometry.x, geometry.y));
    if geometry.maximized {
        let _ = window.maximize();
    }
}

/// Persists size/position/maximized into settings.json. Resize and move
/// events arrive in bursts while dragging, so writes are throttled;
/// closing always writes. A maximized window keeps its last normal
/// geometry, so unmaximizing after a restart lands where it should.
fn save_window_geometry(window: &tauri::Window, force: bool) {
    save_geometry_values(
        window.app_handle(),
        window.is_maximized().unwrap_or(false),
        window.is_minimized().unwrap_or(false),
        window.inner_size().ok(),
        window.outer_position().ok(),
        force,
    );
}

fn save_geometry_values(
    app: &tauri::AppHandle,
    maximized: bool,
    minimized: bool,
    size: Option<tauri::PhysicalSize<u32>>,
    position: Option<tauri::PhysicalPosition<i32>>,
    force: bool,
) {
    use std::sync::atomic::AtomicU64;
    static LAST_SAVE: AtomicU64 = AtomicU64::new(0);
    let now = now_millis() as u64;
    if !force && now.saturating_sub(LAST_SAVE.load(Ordering::SeqCst)) < 500 {
        return;
    }
    LAST_SAVE.store(now, Ordering::SeqCst);
    if minimized {
        return;
    }
    use tauri::Manager;
    let state = app.state::<AppState>();
    let mut settings = state
        .settings
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let previous = settings.window;
    let geometry = if maximized {
        match previous {
            Some(old) => WindowGeometry { maximized: true, ..old },
            // Maximizing straight from the default size: no normal
            // geometry was ever saved, and returning here lost the
            // maximized flag entirely (window came back small).
            None => {
                let (Some(size), Some(position)) = (size, position) else {
                    return;
                };
                WindowGeometry {
                    width: size.width,
                    height: size.height,
                    x: position.x,
                    y: position.y,
                    maximized: true,
                }
            }
        }
    } else {
        let (Some(size), Some(position)) = (size, position) else {
            return;
        };
        WindowGeometry {
            width: size.width,
            height: size.height,
            x: position.x,
            y: position.y,
            maximized: false,
        }
    };
    settings.window = Some(geometry);
    let _ = settings.save(&state.settings_path);
}

/// Builds and runs the window. Called once from `main`.
pub fn run() {
    tauri::Builder::default()
        // Single instance first: a second launch (e.g. from the Start menu
        // while ANOVA sits in the tray) restores this window instead of
        // opening another copy with its own engine session. The app takes
        // no command-line arguments, so there is nothing to forward yet;
        // when magnet/.torrent arguments arrive, handle them here.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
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
            let totals_path = app_dir.join("totals.json");
            let (totals, totals_warning) = Totals::load(&totals_path);
            warnings.extend(totals_warning);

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
            // before the first setting changes; migrate older keys when the
            // file was readable.
            if !settings_path.exists() {
                if let Err(error) = settings.save(&settings_path) {
                    warnings.push(format!("could not write the default settings: {error}"));
                }
            } else if loaded.parsed
                && let Err(error) = settings.save_if_changed(&settings_path)
            {
                warnings.push(format!("could not migrate settings.json: {error}"));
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

            // The ipfilter ranges join bans.txt in the filter before
            // any task is restored, like the bans themselves.
            if let Some(path) = &settings.ipfilter_path {
                if let Err(error) = tauri::async_runtime::block_on(
                    engine.set_ipfilter_file(Some(PathBuf::from(path))),
                ) {
                    warnings.push(format!(
                        "ipfilter.dat at {path} could not be loaded: {error}"
                    ));
                }
            }
            let stream = engine.subscribe();
            for (task_id, error) in tauri::async_runtime::block_on(engine.restore()) {
                warnings.push(format!("task {task_id} stays not running: {error}"));
            }

            if let Some(window) = app.get_webview_window("main") {
                restore_window_geometry(&window, settings.window);
            }
            app.manage(AppState {
                engine: Arc::clone(&engine),
                settings_path,
                settings: Mutex::new(settings),
                totals_path,
                totals: Mutex::new(totals),
                totals_folded: AtomicBool::new(false),
                startup: warnings,
            });
            forward_events(app.handle().clone(), engine, stream);
            // A missing tray must not stop the app: closing then quits,
            // exactly as before this feature existed.
            if let Err(error) = build_tray(app) {
                eprintln!("ANOVA: the tray icon could not be created: {error}");
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            match event {
                tauri::WindowEvent::Resized(_) | tauri::WindowEvent::Moved(_) => {
                    save_window_geometry(window, false);
                }
                _ => {}
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                save_window_geometry(window, true);
                let state = window.state::<AppState>();
                let hide = state
                    .settings
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .close_to_tray;
                if hide {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            add,
            start_preview,
            preview_status,
            cancel_preview,
            set_preview_trackers,
            set_sequential,
            set_category,
            set_categories,
            commit_preview,
            set_trackers,
            open_task_folder,
            cancel_add,
            pause,
            resume,
            recheck,
            reannounce,
            move_task,
            relocate_task,
            pick_directory,
            set_file_priorities,
            open_path,
            magnet_link,
            export_torrent,
            remove,
            files,
            peers,
            ban_peer,
            unban_peer,
            list_bans,
            open_bans_file,
            set_ipfilter_file,
            ipfilter_count,
            pick_ipfilter_file,
            set_selection,
            set_torrent_limits,
            set_session_limits,
            snapshot,
            settings,
            set_download_dir,
            set_theme,
            set_close_to_tray,
            set_check_updates,
            set_last_seen_version,
            open_external_url,
            open_release_page,
            diagnostics
        ])
        .build(tauri::generate_context!())
        .expect("ANOVA could not create the window")
        .run(|handle, event| {
            // Closing the window must close the engine, not abandon it.
            if let tauri::RunEvent::Exit = event {
                EVENTS_OPEN.store(false, Ordering::SeqCst);
                let state = handle.state::<AppState>();
                // The counters are read before the session closes: afterwards
                // libtorrent no longer reports this run's bytes.
                if let Ok(snapshot) = tauri::async_runtime::block_on(state.engine.snapshot()) {
                    fold_session_totals(state.inner(), &snapshot);
                }
                if let Err(error) = tauri::async_runtime::block_on(state.engine.shutdown()) {
                    eprintln!("ANOVA: the engine did not shut down cleanly: {error}");
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_within_rejects_escapes_and_lookalike_siblings() {
        let dir = test_dir("path-within");
        let save = dir.join("downloads");
        let inside = save.join("film.mkv");
        let sibling = dir.join("downloads-evil").join("film.mkv");
        fs::create_dir_all(&save).expect("save dir");
        fs::create_dir_all(sibling.parent().expect("sibling parent")).expect("sibling dir");
        fs::write(&inside, b"x").expect("inside file");
        fs::write(&sibling, b"x").expect("sibling file");

        assert!(path_within(&save, &inside));
        assert!(path_within(&save, &save));
        assert!(!path_within(&save, &sibling), "lookalike sibling");
        assert!(
            !path_within(&save, &save.join("..").join("downloads-evil").join("film.mkv")),
            "dot-dot escape"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    fn test_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "anova-shell-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// The commands are tested through the same bodies the window invokes,
    /// with a real loopback session behind them. The Tauri mock runtime cannot
    /// start in this environment, so the IPC plumbing itself stays covered by
    /// the serialization tests in `ipc`.
    fn test_state(dir: &Path) -> AppState {
        let download = dir.join("download");
        fs::create_dir_all(&download).expect("download dir");
        let limits = SessionLimits::unlimited();
        let backend = LibtorrentBackend::start(SessionConfig::loopback()).expect("session");
        let engine = tauri::async_runtime::block_on(EngineService::open(
            backend,
            dir.join("engine"),
            limits,
        ))
        .expect("engine");
        AppState {
            engine: Arc::new(engine),
            settings_path: dir.join("settings.json"),
            settings: Mutex::new(Settings {
                limits,
                download_dir: download.to_string_lossy().into_owned(),
                categories: Vec::new(),
                theme: default_theme(),
                close_to_tray: default_close_to_tray(),
                check_updates: default_check_updates(),
                ipfilter_path: None,
                window: None,
                last_seen_version: None,
            }),
            totals_path: dir.join("totals.json"),
            totals: Mutex::new(Totals::default()),
            totals_folded: AtomicBool::new(false),
            startup: vec!["test warning".to_owned()],
        }
    }

    fn stop(state: &AppState, dir: &Path) {
        tauri::async_runtime::block_on(state.engine.shutdown()).expect("shutdown");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn snapshot_and_diagnostics_come_from_the_command_bodies() {
        let dir = test_dir("commands-snapshot");
        let state = test_state(&dir);

        let snapshot = tauri::async_runtime::block_on(snapshot_of(&state)).expect("snapshot");
        assert!(snapshot.tasks.is_empty());
        assert_eq!(snapshot.limits.download_bps, 0);
        assert_eq!(snapshot.sequence, 0);

        let diagnostics = diagnostics_of(&state);
        assert_eq!(diagnostics.warnings, vec!["test warning".to_owned()]);

        stop(&state, &dir);
    }

    #[test]
    fn add_rejects_ambiguous_input_with_a_stable_code() {
        let dir = test_dir("commands-add");
        let state = test_state(&dir);

        let error = tauri::async_runtime::block_on(add_to(
            &state,
            Some("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".to_owned()),
            Some(vec![1, 2, 3]),
            None,
            None,
            AdvancedOptions::default(),
        ))
        .expect_err("both inputs must be rejected");
        assert_eq!(error.code, "invalid_input");
        assert!(
            error.message.contains("exactly one"),
            "unexpected message: {}",
            error.message
        );

        stop(&state, &dir);
    }

    #[test]
    fn preview_commands_reject_ambiguous_input_and_empty_paths() {
        let dir = test_dir("commands-preview-input");
        let state = test_state(&dir);
        let magnet = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".to_owned();

        let ambiguous = tauri::async_runtime::block_on(start_preview_to(
            &state,
            Some(magnet.clone()),
            Some(vec![1, 2, 3]),
            None,
            None,
        ))
        .expect_err("both inputs must be rejected");
        assert_eq!(ambiguous.code, "invalid_input");

        let empty = tauri::async_runtime::block_on(start_preview_to(
            &state,
            Some(magnet),
            None,
            None,
            Some("   ".to_owned()),
        ))
        .expect_err("an empty save path must be rejected");
        assert_eq!(empty.code, "invalid_input");
        assert!(
            empty.message.contains("must not be empty"),
            "unexpected message: {}",
            empty.message
        );

        let preview_id = TaskId::generate().expect("preview id");
        let blank = tauri::async_runtime::block_on(commit_preview_to(
            &state,
            CommitPreviewDto {
                preview_id: preview_id.to_string(),
                selected: Vec::new(),
                save_path: Some(String::new()),
                paused: false,
                advanced: None,
                trackers: None,
                limits: None,
            },
        ))
        .expect_err("an empty commit path must be rejected before the engine");
        assert_eq!(blank.code, "invalid_input");

        stop(&state, &dir);
    }

    #[test]
    fn a_preview_starts_and_cancels_without_a_task() {
        let dir = test_dir("commands-preview");
        let state = test_state(&dir);
        let start = tauri::async_runtime::block_on(start_preview_to(
            &state,
            Some("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".to_owned()),
            None,
            None,
            None,
        ))
        .expect("start a preview");
        let PreviewStartDto::Started { preview_id } = start else {
            panic!("expected a new preview, got {start:?}");
        };
        assert!(
            tauri::async_runtime::block_on(snapshot_of(&state))
                .expect("snapshot")
                .tasks
                .is_empty(),
            "a preview must not become a task"
        );

        tauri::async_runtime::block_on(cancel_preview_of(&state, &preview_id)).expect("cancel");
        let missing = tauri::async_runtime::block_on(preview_status_of(&state, &preview_id))
            .expect_err("a cancelled preview must be gone");
        assert_eq!(missing.code, "not_found");

        stop(&state, &dir);
    }

    #[test]
    fn a_picked_torrent_is_staged_under_a_safe_name() {
        let bytes = b"d4:infod4:name4:teste".to_vec();
        let path = stage_picked_torrent(&bytes, Some("..\\..\\evil name.torrent"))
            .expect("stage a picked torrent");
        assert_eq!(fs::read(&path).expect("read staged file"), bytes);
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .expect("file name");
        assert!(name.ends_with(".torrent"), "unexpected name: {name}");
        assert!(!name.contains(".."), "the name must be sanitized: {name}");
        assert!(!name.contains(' '), "the name must be sanitized: {name}");
        let _ = fs::remove_file(&path);

        let empty = stage_picked_torrent(&[], Some("empty.torrent"))
            .expect_err("an empty pick must be rejected");
        assert_eq!(empty.code, "invalid_input");
    }

    #[test]
    fn lifetime_counters_add_the_saved_base_to_the_running_session() {
        let mut totals = Totals::default();
        assert_eq!(
            merged_counts(&totals, "task-a", 500, 5),
            (500, 5),
            "a task seen for the first time shows this session only"
        );

        totals.tasks.insert(
            "task-a".to_owned(),
            Counters {
                downloaded: 1_000,
                uploaded: 50,
            },
        );
        assert_eq!(
            merged_counts(&totals, "task-a", 500, 5),
            (1_500, 55),
            "the saved base must survive the restart"
        );

        fold_counts(&mut totals, &[("task-a".to_owned(), 500, 5)]);
        assert_eq!(totals.tasks["task-a"].downloaded, 1_500);
        assert_eq!(totals.tasks["task-a"].uploaded, 55);
    }

    #[test]
    fn folding_forgets_tasks_that_were_removed_and_is_saved() {
        let dir = test_dir("totals");
        let path = dir.join("totals.json");
        let mut totals = Totals::default();
        totals.tasks.insert(
            "gone".to_owned(),
            Counters {
                downloaded: 10,
                uploaded: 1,
            },
        );
        totals.tasks.insert(
            "kept".to_owned(),
            Counters {
                downloaded: 20,
                uploaded: 2,
            },
        );
        fold_counts(&mut totals, &[("kept".to_owned(), 5, 5)]);
        assert!(
            !totals.tasks.contains_key("gone"),
            "a removed task must not keep a counter: {:?}",
            totals.tasks
        );
        totals.save(&path).expect("save totals");

        let (reloaded, warning) = Totals::load(&path);
        assert!(warning.is_none(), "{warning:?}");
        assert_eq!(reloaded.tasks["kept"].downloaded, 25);
        assert_eq!(reloaded.tasks["kept"].uploaded, 7);

        fs::write(&path, b"not json").expect("write broken totals");
        let (empty, warning) = Totals::load(&path);
        assert!(empty.tasks.is_empty());
        assert!(
            warning
                .as_deref()
                .is_some_and(|text| text.contains("totals.json")),
            "a broken file must be reported: {warning:?}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_save_path_that_is_a_file_is_a_storage_error() {
        let dir = test_dir("commands-save-path");
        let state = test_state(&dir);
        let blocker = dir.join("blocker");
        fs::write(&blocker, b"not a directory").expect("write blocker");
        let save_path = blocker.join("downloads");

        let error = tauri::async_runtime::block_on(add_to(
            &state,
            Some("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".to_owned()),
            None,
            None,
            Some(save_path.to_string_lossy().into_owned()),
            AdvancedOptions::default(),
        ))
        .expect_err("an impossible download folder must be reported");
        assert_eq!(error.code, "storage");
        assert!(
            error.message.contains("could not create"),
            "unexpected message: {}",
            error.message
        );

        stop(&state, &dir);
    }

    #[test]
    fn set_download_dir_persists_camel_case_settings() {
        let dir = test_dir("commands-download-dir");
        let state = test_state(&dir);

        let empty = set_download_dir_of(&state, "   ".to_owned())
            .expect_err("an empty folder must be rejected");
        assert_eq!(empty.code, "invalid_input");

        let target = dir.join("new-download");
        let saved = set_download_dir_of(&state, target.to_string_lossy().into_owned())
            .expect("set download dir");
        assert_eq!(saved.download_dir, target.to_string_lossy());

        let raw = fs::read_to_string(dir.join("settings.json")).expect("settings file");
        assert!(
            raw.contains("\"downloadDir\""),
            "missing downloadDir: {raw}"
        );
        assert!(
            raw.contains("\"downloadBytesPerSec\""),
            "limits must be camelCase: {raw}"
        );
        assert!(
            !raw.contains("download_bytes_per_sec"),
            "old keys must not be written: {raw}"
        );

        stop(&state, &dir);
    }

    #[test]
    fn an_old_settings_file_migrates_without_losing_limits() {
        let dir = test_dir("settings-migration");
        let path = dir.join("settings.json");
        let old = serde_json::json!({
            "limits": {
                "download_bytes_per_sec": 262_144,
                "upload_bytes_per_sec": 1_024,
            },
            "downloadDir": dir.join("downloads").to_string_lossy(),
        });
        fs::write(&path, serde_json::to_vec_pretty(&old).expect("json")).expect("write old");

        let loaded = Settings::load(&path, &dir);
        assert!(loaded.parsed, "an old file must still parse");
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(loaded.settings.limits.download_bytes_per_sec(), 262_144);

        assert!(
            loaded.settings.save_if_changed(&path).expect("migrate"),
            "an old file must be rewritten"
        );
        let raw = fs::read_to_string(&path).expect("migrated file");
        assert!(raw.contains("\"downloadBytesPerSec\""), "{raw}");
        assert!(!raw.contains("download_bytes_per_sec"), "{raw}");

        let reloaded = Settings::load(&path, &dir);
        assert_eq!(reloaded.settings.limits, loaded.settings.limits);
        assert!(
            !loaded
                .settings
                .save_if_changed(&path)
                .expect("second write"),
            "an unchanged file must not be rewritten"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unknown_theme_falls_back_to_the_default_with_a_warning() {
        let dir = test_dir("settings-unknown-theme");
        let path = dir.join("settings.json");
        let file = serde_json::json!({
            "limits": { "downloadBytesPerSec": 0, "uploadBytesPerSec": 0 },
            "downloadDir": dir.join("downloads").to_string_lossy(),
            "theme": "neon",
        });
        fs::write(&path, serde_json::to_vec_pretty(&file).expect("json")).expect("write");

        let loaded = Settings::load(&path, &dir);
        assert_eq!(loaded.settings.theme, DEFAULT_THEME);
        assert_eq!(loaded.warnings.len(), 1, "{:?}", loaded.warnings);
        assert!(
            loaded.warnings[0].contains("neon"),
            "the warning must name the rejected value: {:?}",
            loaded.warnings
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_theme_rejects_unknown_palettes_and_persists_known_ones() {
        let dir = test_dir("commands-theme");
        let state = test_state(&dir);

        let rejected = set_theme_of(&state, "neon".to_owned()).expect_err("unknown theme");
        assert_eq!(rejected.code, "invalid_input");

        let saved = set_theme_of(&state, "dracula".to_owned()).expect("set theme");
        assert_eq!(saved.theme, "dracula");
        let raw = fs::read_to_string(dir.join("settings.json")).expect("settings file");
        assert!(raw.contains("\"theme\": \"dracula\""), "{raw}");

        let reloaded = Settings::load(&dir.join("settings.json"), &dir);
        assert_eq!(reloaded.settings.theme, "dracula");
        assert!(reloaded.warnings.is_empty(), "{:?}", reloaded.warnings);

        stop(&state, &dir);
    }
}
