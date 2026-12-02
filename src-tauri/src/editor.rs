//! The video editor's commands (plan "SuiCap Editor"). The editor is a tab of the main
//! window, so only that window may call them.
//!
//! The page can only touch files that went through `editor_open` (each one resolved
//! inside the clips folder). Those files are also the only ones the asset protocol will
//! serve to the `<video>` element. Closing the window empties the command allowlist.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde::Serialize;
use suicap_core::{
    clips,
    edit::{
        audio_x, compat, estimate, export,
        ffmpeg::{
            encoders::{self, Encoder},
            runner::{Control, Progress},
            waveform::{self, WaveformState},
        },
        keyframes,
        model::{self, ExportRequest, PieceSpec},
        probe, thumb, tools,
    },
};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::state::AppState;

type CmdResult<T> = Result<T, String>;

/// The window the editor lives in, and the only one allowed to call its commands.
const HOST: &str = crate::tray::SETTINGS;

/// Files the editor may use this session.
#[derive(Default)]
pub struct EditorState {
    allowed: Mutex<HashSet<PathBuf>>,
    /// Paths already added to the asset scope, so repeats are skipped.
    scoped: Mutex<HashSet<PathBuf>>,
    /// The running export, if any. Only one at a time.
    job: Mutex<Option<Arc<Control>>>,
    waveform: Arc<WaveformState>,
}

/// Canonical path without the `\?\` prefix: what the page sees and the asset scope takes.
fn plain(path: &Path) -> String {
    clips::shell_path(path).to_string_lossy().into_owned()
}

impl EditorState {
    fn allow(&self, app: &AppHandle, path: &Path) {
        if let Ok(mut set) = self.allowed.lock() {
            set.insert(path.to_path_buf());
        }
        self.scope(app, path, false);
    }

    /// Adds a file or folder to the asset scope once.
    fn scope(&self, app: &AppHandle, path: &Path, dir: bool) {
        let fresh = self.scoped.lock().is_ok_and(|mut s| s.insert(path.to_path_buf()));
        if fresh {
            let scope = app.asset_protocol_scope();
            let plain = clips::shell_path(path);
            let _ = if dir {
                scope.allow_directory(plain, true)
            } else {
                scope.allow_file(plain)
            };
        }
    }

    /// Empties the allowlist. Asset scope entries stay: Tauri's scope
    /// has no "un-allow", and a forbidden entry overrides later allows, so forbidding here
    /// would stop the same clip from ever playing again until restart. The scope only ever
    /// holds library files the user opened, all inside the clips folder.
    pub fn clear(&self) {
        if let Ok(mut s) = self.allowed.lock() {
            s.clear();
        }
    }

    /// The canonical form of `path` when the editor was told about it.
    fn check(&self, path: &str) -> CmdResult<PathBuf> {
        let real = PathBuf::from(path)
            .canonicalize()
            .map_err(|_| "the file no longer exists".to_string())?;
        let ok = self.allowed.lock().is_ok_and(|s| s.contains(&real));
        if ok {
            Ok(real)
        } else {
            Err("that file is not open in the editor".into())
        }
    }
}

/// Lets the editor use library files: each is resolved inside the clips folder and added to
/// the allowlist and the asset scope. Returns the paths in the form the page loads them by.
#[tauri::command]
pub fn editor_open(
    window: tauri::WebviewWindow,
    app: AppHandle,
    app_state: State<'_, AppState>,
    state: State<'_, EditorState>,
    paths: Vec<String>,
) -> CmdResult<Vec<String>> {
    only(&window, &[HOST])?;
    let dir = app_state.clips_dir();
    let mut real = Vec::with_capacity(paths.len());
    for p in &paths {
        real.push(clips::resolve(&dir, Path::new(p))?);
    }
    for p in &real {
        state.allow(&app, p);
    }
    allow_cache(&app, &state, &app_state);
    Ok(real.iter().map(|p| plain(p)).collect())
}

/// Only the windows that need the editor commands may call them.
fn only(window: &tauri::WebviewWindow, labels: &[&str]) -> CmdResult<()> {
    if labels.contains(&window.label()) {
        Ok(())
    } else {
        Err("not available here".into())
    }
}

#[tauri::command]
pub async fn edit_probe(
    window: tauri::WebviewWindow,
    state: State<'_, EditorState>,
    path: String,
) -> CmdResult<probe::MediaInfo> {
    only(&window, &[HOST])?;
    let real = state.check(&path)?;
    let mut info = tauri::async_runtime::spawn_blocking(move || probe::probe(&real))
        .await
        .map_err(|e| e.to_string())??;
    // The page builds the asset URL from this, so hand back the form the scope was given.
    info.path = PathBuf::from(plain(&info.path));
    Ok(info)
}

#[tauri::command]
pub async fn edit_keyframes(
    window: tauri::WebviewWindow,
    state: State<'_, EditorState>,
    path: String,
    start: f64,
    end: f64,
) -> CmdResult<Vec<f64>> {
    only(&window, &[HOST])?;
    let real = state.check(&path)?;
    tauri::async_runtime::spawn_blocking(move || keyframes::keyframes_between(&real, start, end))
        .await
        .map_err(|e| e.to_string())?
}

/// Lossless copy of `[start, end]` beside the original; returns the new file's path.
#[tauri::command]
pub async fn edit_export_lossless(
    window: tauri::WebviewWindow,
    app: AppHandle,
    app_state: State<'_, AppState>,
    state: State<'_, EditorState>,
    path: String,
    start: f64,
    end: f64,
) -> CmdResult<String> {
    only(&window, &[HOST])?;
    let real = state.check(&path)?;
    let dir = app_state.clips_dir();
    let out = tauri::async_runtime::spawn_blocking(move || clips::trim(&dir, &real, start, end))
        .await
        .map_err(|e| e.to_string())??;
    if let Ok(canon) = out.canonicalize() {
        state.allow(&app, &canon);
    }
    let _ = app.emit("clips_changed", ());
    Ok(plain(&out))
}

#[tauri::command]
pub fn edit_tools_status(window: tauri::WebviewWindow) -> CmdResult<serde_json::Value> {
    only(&window, &[HOST])?;
    Ok(serde_json::json!({ "ffmpeg": tools::ffmpeg_path().is_some() }))
}

// ---- Phases 2-5: join, audio tracks, export -------------------------------------------

const PROGRESS_EVENT: &str = "edit_progress";
const FINISHED_EVENT: &str = "edit_finished";
/// Progress events are sent at most this often.
const PROGRESS_EVERY: Duration = Duration::from_millis(120);

/// Folder for per-track preview audio, inside the app's temp folder.
fn cache_root(app_state: &AppState) -> PathBuf {
    app_state.temp_dir().join("editor-cache")
}

/// Lets the asset protocol serve the preview audio files.
fn allow_cache(app: &AppHandle, state: &EditorState, app_state: &AppState) {
    let root = cache_root(app_state);
    if std::fs::create_dir_all(&root).is_err() {
        return;
    }
    if let Ok(real) = root.canonicalize() {
        state.scope(app, &real, true);
    }
}

/// Re-allows files from a saved project. Files that are gone or outside the clips folder
/// are skipped; the rest come back as plain paths.
#[tauri::command]
pub fn edit_allow(
    window: tauri::WebviewWindow,
    app: AppHandle,
    app_state: State<'_, AppState>,
    state: State<'_, EditorState>,
    paths: Vec<String>,
) -> CmdResult<Vec<String>> {
    only(&window, &[HOST])?;
    let dir = app_state.clips_dir();
    let mut out = Vec::new();
    for p in &paths {
        if let Ok(real) = clips::resolve(&dir, Path::new(p)) {
            state.allow(&app, &real);
            out.push(plain(&real));
        }
    }
    Ok(out)
}

/// Maps the paths the page sent to allowlisted canonical paths, or fails on the first
/// path that is not open in the editor.
fn check_pieces(state: &EditorState, pieces: &[PieceSpec]) -> CmdResult<HashMap<String, PathBuf>> {
    let mut map = HashMap::new();
    for p in pieces {
        if !map.contains_key(&p.path) {
            map.insert(p.path.clone(), state.check(&p.path)?);
        }
    }
    Ok(map)
}

fn plan_for(req: &ExportRequest, paths: &HashMap<String, PathBuf>) -> CmdResult<model::Plan> {
    model::plan(req, &|p| {
        paths
            .get(p)
            .cloned()
            .ok_or_else(|| "that file is not open in the editor".to_string())
    })
}

#[tauri::command]
pub async fn edit_compat(
    window: tauri::WebviewWindow,
    state: State<'_, EditorState>,
    pieces: Vec<PieceSpec>,
) -> CmdResult<compat::Compat> {
    only(&window, &[HOST])?;
    if pieces.is_empty() || pieces.len() > model::MAX_PIECES {
        return Err("choose between 1 and 200 pieces".into());
    }
    let map = check_pieces(&state, &pieces)?;
    let paths: Vec<PathBuf> = pieces.iter().filter_map(|p| map.get(&p.path).cloned()).collect();
    tauri::async_runtime::spawn_blocking(move || compat::check(&paths))
        .await
        .map_err(|e| e.to_string())?
}

/// Usable video encoders, best first inside each codec. The first call tests them (about a
/// second); later calls are instant.
#[tauri::command]
pub async fn edit_encoders(window: tauri::WebviewWindow) -> CmdResult<Vec<Encoder>> {
    only(&window, &[HOST])?;
    tauri::async_runtime::spawn_blocking(|| encoders::available().to_vec())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn edit_estimate(
    window: tauri::WebviewWindow,
    state: State<'_, EditorState>,
    req: ExportRequest,
) -> CmdResult<u64> {
    only(&window, &[HOST])?;
    let map = check_pieces(&state, &req.pieces)?;
    tauri::async_runtime::spawn_blocking(move || plan_for(&req, &map).map(|p| estimate::estimate_bytes(&p)))
        .await
        .map_err(|e| e.to_string())?
}

#[derive(Serialize, Clone)]
struct Finished {
    success: bool,
    cancelled: bool,
    message: String,
    output: Option<String>,
}

/// Clears the running-job slot when dropped, on every path out of the export thread.
struct JobSlot<'a>(&'a AppHandle);

impl Drop for JobSlot<'_> {
    fn drop(&mut self) {
        if let Ok(mut job) = self.0.state::<EditorState>().job.lock() {
            *job = None;
        }
    }
}

/// Asks where the export should go. `None` when cancelled. Only a folder returned here is
/// accepted as an export folder, so the page can't write anywhere the user didn't pick.
#[tauri::command]
pub async fn edit_pick_export_dir(
    window: tauri::WebviewWindow,
    app: AppHandle,
    app_state: State<'_, AppState>,
) -> CmdResult<Option<String>> {
    only(&window, &[HOST])?;
    crate::commands::pick_dir_starting_at(&app, app_state.clips_dir())
}

/// Shows a finished export in Explorer. Only files this session exported (or opened) qualify.
#[tauri::command]
pub fn edit_reveal(window: tauri::WebviewWindow, state: State<'_, EditorState>, path: String) -> CmdResult<()> {
    only(&window, &[HOST])?;
    let real = state.check(&path)?;
    let mut arg = std::ffi::OsString::from("/select,");
    arg.push(real.as_os_str());
    crate::commands::explorer(&[arg])
}

/// Starts an export in the background; progress and the result arrive as `edit_progress`
/// and `edit_finished` events on the editor window. Fails when another export is running.
#[tauri::command]
pub async fn edit_export(
    window: tauri::WebviewWindow,
    app: AppHandle,
    state: State<'_, EditorState>,
    req: ExportRequest,
) -> CmdResult<()> {
    only(&window, &[HOST])?;
    if let Some(dir) = &req.out_dir
        && !crate::commands::was_picked(dir)
    {
        return Err("Choose the export folder with the Browse button.".into());
    }
    let ctl = Arc::new(Control::default());
    {
        let mut job = state
            .job
            .lock()
            .map_err(|_| "export state is unavailable".to_string())?;
        if job.is_some() {
            return Err("An export is already running.".into());
        }
        *job = Some(ctl.clone());
    }
    // Until the thread owns the slot, any early return must free it.
    let early = JobSlot(&app);
    let map = check_pieces(&state, &req.pieces)?;
    let plan = tauri::async_runtime::spawn_blocking(move || plan_for(&req, &map))
        .await
        .map_err(|e| e.to_string())??;
    std::mem::forget(early);

    let handle = app.clone();
    std::thread::spawn(move || {
        let slot = JobSlot(&handle);
        let last = std::cell::Cell::new(None::<Instant>);
        let sender = handle.clone();
        let on_progress = |p: Progress| {
            let due = last.get().is_none_or(|t| t.elapsed() >= PROGRESS_EVERY);
            if due || p.percent >= 100.0 {
                last.set(Some(Instant::now()));
                let _ = sender.emit_to(HOST, PROGRESS_EVENT, &p);
            }
        };
        // A panic inside the export must still end with an `edit_finished` event. (Release
        // builds abort on panic, so there this only covers debug builds.)
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| export::run(&plan, &ctl, &on_progress)));
        let finished =
            match ran.unwrap_or_else(|_| Err(export::ExportError::Failed("The export stopped unexpectedly.".into()))) {
                Ok(out) => {
                    if let Ok(canon) = out.canonicalize() {
                        handle.state::<EditorState>().allow(&handle, &canon);
                    }
                    let _ = handle.emit("clips_changed", ());
                    Finished {
                        success: true,
                        cancelled: false,
                        message: "Export finished.".into(),
                        output: Some(plain(&out)),
                    }
                }
                Err(export::ExportError::Cancelled) => Finished {
                    success: false,
                    cancelled: true,
                    message: "Export cancelled.".into(),
                    output: None,
                },
                Err(export::ExportError::Failed(message)) => Finished {
                    success: false,
                    cancelled: false,
                    message,
                    output: None,
                },
            };
        // Free the slot before announcing, so the page can start the next export at once.
        drop(slot);
        let _ = handle.emit_to(HOST, FINISHED_EVENT, &finished);
    });
    Ok(())
}

/// Stops the running export and removes what it wrote.
#[tauri::command]
pub fn edit_cancel(window: tauri::WebviewWindow, state: State<'_, EditorState>) -> CmdResult<()> {
    only(&window, &[HOST])?;
    if let Ok(job) = state.job.lock()
        && let Some(ctl) = job.as_ref()
    {
        ctl.cancel();
    }
    Ok(())
}

#[derive(Serialize)]
pub struct AudioTrackFile {
    position: usize,
    index: u32,
    title: String,
    file: String,
}

/// One small playable file per audio stream of `path`, cached.
#[tauri::command]
pub async fn edit_audio_tracks(
    window: tauri::WebviewWindow,
    app: AppHandle,
    app_state: State<'_, AppState>,
    state: State<'_, EditorState>,
    path: String,
) -> CmdResult<Vec<AudioTrackFile>> {
    only(&window, &[HOST])?;
    let real = state.check(&path)?;
    allow_cache(&app, &state, &app_state);
    let root = cache_root(&app_state);
    let files = tauri::async_runtime::spawn_blocking(move || audio_x::prepare(&real, &root))
        .await
        .map_err(|e| e.to_string())??;
    Ok(files
        .into_iter()
        .map(|f| AudioTrackFile {
            position: f.position,
            index: f.index,
            title: f.title,
            file: plain(&f.file),
        })
        .collect())
}

/// Loudness (RMS 0..1) of audio position `position`, in `buckets` slices of the clip.
/// A new call for the same track cancels the one still running.
#[tauri::command]
pub async fn edit_waveform(
    window: tauri::WebviewWindow,
    state: State<'_, EditorState>,
    path: String,
    position: usize,
    buckets: usize,
) -> CmdResult<Vec<f32>> {
    only(&window, &[HOST])?;
    let real = state.check(&path)?;
    let wf = state.waveform.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let info = probe::probe(&real)?;
        if position >= info.audio.len() {
            return Err("that audio track does not exist".to_string());
        }
        waveform::compute(&wf, &real, position, info.duration, buckets)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// A PNG (base64, about 240 px wide) of the frame at `time` seconds, or null past the end.
#[tauri::command]
pub async fn edit_thumbnail(
    window: tauri::WebviewWindow,
    state: State<'_, EditorState>,
    path: String,
    time: f64,
) -> CmdResult<Option<String>> {
    only(&window, &[HOST])?;
    let real = state.check(&path)?;
    tauri::async_runtime::spawn_blocking(move || thumb::thumbnail(&real, time))
        .await
        .map_err(|e| e.to_string())?
}
