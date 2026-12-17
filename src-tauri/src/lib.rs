//! Riddle-RAR application: Tauri commands the UI calls.

pub mod engine;
mod jobs;
mod settings;

use engine::model::*;
use jobs::{JobSpec, Jobs};
use serde::{Deserialize, Serialize};
use settings::Settings;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, Manager, State};

/// Error shape the UI receives: a kind it can branch on plus a readable message.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CmdError {
    kind: String,
    message: String,
}

impl From<EngineError> for CmdError {
    fn from(e: EngineError) -> Self {
        CmdError { kind: e.kind().into(), message: e.to_string() }
    }
}

impl From<std::io::Error> for CmdError {
    fn from(e: std::io::Error) -> Self {
        EngineError::Io(e).into()
    }
}

type CmdResult<T> = Result<T, CmdError>;

struct AppState {
    config_dir: PathBuf,
    settings: Mutex<Settings>,
    startup_file: Mutex<Option<String>>,
}

fn file_name(p: &str) -> String {
    Path::new(p).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.to_string())
}

fn pw(password: &Option<String>) -> Option<&str> {
    password.as_deref().filter(|p| !p.is_empty())
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| CmdError { kind: "failed".into(), message: e.to_string() })?
}

// ------------------------------------------------------------ app and settings

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppInfo {
    version: String,
    engine_path: Option<String>,
    engine_version: Option<String>,
    config_dir: String,
    themes_dir: String,
    platform: String,
}

#[tauri::command]
async fn app_info(app: AppHandle) -> CmdResult<AppInfo> {
    let state = app.state::<AppState>();
    let config_dir = state.config_dir.clone();
    let version = app.package_info().version.to_string();
    blocking(move || {
        Ok(AppInfo {
            version,
            engine_path: engine::sevenzip::engine().ok().map(|p| p.to_string_lossy().to_string()),
            engine_version: engine::sevenzip::version().ok(),
            themes_dir: settings::themes_dir(&config_dir).to_string_lossy().to_string(),
            config_dir: config_dir.to_string_lossy().to_string(),
            platform: std::env::consts::OS.to_string(),
        })
    })
    .await
}

/// The archive Riddle-RAR was launched with (double-click or "Open with").
#[tauri::command]
fn take_startup_file(state: State<AppState>) -> Option<String> {
    state.startup_file.lock().expect("state poisoned").take()
}

#[tauri::command]
fn get_settings(state: State<AppState>) -> Settings {
    state.settings.lock().expect("state poisoned").clone()
}

#[tauri::command]
fn save_settings(state: State<AppState>, value: Settings) -> CmdResult<Settings> {
    let mut s = state.settings.lock().expect("state poisoned");
    *s = value;
    settings::save(&state.config_dir, &s)?;
    Ok(s.clone())
}

#[tauri::command]
fn forget_recent(state: State<AppState>, path: Option<String>) -> CmdResult<Settings> {
    let mut s = state.settings.lock().expect("state poisoned");
    match path {
        Some(p) => s.recent.retain(|r| r != &p),
        None => s.recent.clear(),
    }
    settings::save(&state.config_dir, &s)?;
    Ok(s.clone())
}

#[tauri::command]
fn custom_themes(state: State<AppState>) -> Vec<settings::CustomTheme> {
    settings::ensure_sample_theme(&state.config_dir);
    settings::custom_themes(&state.config_dir)
}

// ------------------------------------------------------------ browsing

#[tauri::command]
async fn open_archive(app: AppHandle, path: String, password: Option<String>) -> CmdResult<Listing> {
    let p = path.clone();
    let listing = blocking(move || Ok(engine::list(Path::new(&p), pw(&password))?)).await?;
    let state = app.state::<AppState>();
    let mut s = state.settings.lock().expect("state poisoned");
    settings::push_recent(&mut s, &path);
    let _ = settings::save(&state.config_dir, &s);
    Ok(listing)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PathKind {
    exists: bool,
    is_dir: bool,
    size: u64,
}

#[tauri::command]
fn path_kind(path: String) -> PathKind {
    match std::fs::metadata(&path) {
        Ok(m) => PathKind { exists: true, is_dir: m.is_dir(), size: m.len() },
        Err(_) => PathKind { exists: false, is_dir: false, size: 0 },
    }
}

#[tauri::command]
fn extract_target(archive: String, single_root: bool) -> String {
    engine::smart_target(Path::new(&archive), single_root).to_string_lossy().to_string()
}

/// Suggests `<folder>/<name>.<ext>` for a new archive made from `sources`.
#[tauri::command]
fn suggest_archive_path(sources: Vec<String>, extension: String) -> String {
    let Some(first) = sources.first().map(PathBuf::from) else { return String::new() };
    let parent = first.parent().map(Path::to_path_buf).unwrap_or_default();
    let base = if sources.len() == 1 {
        if first.is_dir() {
            first.file_name().map(|n| n.to_string_lossy().to_string())
        } else {
            first.file_stem().map(|n| n.to_string_lossy().to_string())
        }
    } else {
        parent.file_name().map(|n| n.to_string_lossy().to_string())
    }
    .unwrap_or_else(|| "Archive".into());
    let mut candidate = parent.join(format!("{base}.{extension}"));
    let mut n = 2;
    while candidate.exists() {
        candidate = parent.join(format!("{base} ({n}).{extension}"));
        n += 1;
    }
    candidate.to_string_lossy().to_string()
}

// ------------------------------------------------------------ jobs

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExtractRequest {
    archive: String,
    dest: String,
    #[serde(default)]
    items: Vec<String>,
    #[serde(default)]
    base: String,
    password: Option<String>,
    overwrite: Overwrite,
}

#[tauri::command]
fn start_extract(app: AppHandle, req: ExtractRequest) -> u64 {
    let title = if req.items.is_empty() {
        format!("Extracting {}", file_name(&req.archive))
    } else {
        format!("Extracting {} item(s) from {}", req.items.len(), file_name(&req.archive))
    };
    let spec = JobSpec { kind: "extract", title, output: Some(req.dest.clone()), archive: None };
    jobs::spawn(&app, spec, move |cancel, progress| {
        engine::extract(
            Path::new(&req.archive),
            Path::new(&req.dest),
            &req.items,
            &req.base,
            pw(&req.password),
            req.overwrite,
            cancel,
            progress,
        )
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateRequestDto {
    dest: String,
    sources: Vec<String>,
    format: CreateFormat,
    level: Level,
    password: Option<String>,
    #[serde(default)]
    encrypt_names: bool,
    volume_size: Option<u64>,
}

#[tauri::command]
fn start_create(app: AppHandle, req: CreateRequestDto) -> u64 {
    let spec = JobSpec {
        kind: "create",
        title: format!("Creating {}", file_name(&req.dest)),
        output: Some(req.dest.clone()),
        archive: Some(req.dest.clone()),
    };
    jobs::spawn(&app, spec, move |cancel, progress| {
        let sources: Vec<PathBuf> = req.sources.iter().map(PathBuf::from).collect();
        let r = engine::CreateRequest {
            dest: Path::new(&req.dest),
            sources: &sources,
            format: req.format,
            level: req.level,
            password: pw(&req.password),
            encrypt_names: req.encrypt_names,
            volume_size: req.volume_size,
        };
        engine::create(&r, cancel, progress)
    })
}

#[tauri::command]
fn start_add(app: AppHandle, archive: String, sources: Vec<String>, inside: String, password: Option<String>) -> u64 {
    let spec = JobSpec {
        kind: "add",
        title: format!("Adding {} item(s) to {}", sources.len(), file_name(&archive)),
        output: Some(archive.clone()),
        archive: Some(archive.clone()),
    };
    jobs::spawn(&app, spec, move |cancel, progress| {
        let sources: Vec<PathBuf> = sources.iter().map(PathBuf::from).collect();
        engine::add_to(Path::new(&archive), &sources, &inside, pw(&password), cancel, progress)
    })
}

#[tauri::command]
fn start_delete(app: AppHandle, archive: String, items: Vec<String>, password: Option<String>) -> u64 {
    let spec = JobSpec {
        kind: "delete",
        title: format!("Deleting {} item(s) from {}", items.len(), file_name(&archive)),
        output: None,
        archive: Some(archive.clone()),
    };
    jobs::spawn(&app, spec, move |cancel, progress| {
        engine::delete(Path::new(&archive), &items, pw(&password), cancel, progress)
    })
}

#[tauri::command]
fn start_test(app: AppHandle, archive: String, password: Option<String>) -> u64 {
    let spec = JobSpec { kind: "test", title: format!("Testing {}", file_name(&archive)), output: None, archive: None };
    jobs::spawn(&app, spec, move |cancel, progress| engine::test(Path::new(&archive), pw(&password), cancel, progress))
}

#[tauri::command]
fn cancel_job(jobs: State<Jobs>, id: u64) {
    jobs.cancel(id);
}

fn temp_root() -> PathBuf {
    std::env::temp_dir().join("Riddle-RAR")
}

/// Extracts items to a temporary folder and returns their paths, for opening
/// a file with its default app or dragging files out to Explorer.
#[tauri::command]
async fn extract_temp(archive: String, items: Vec<String>, base: String, password: Option<String>) -> CmdResult<Vec<String>> {
    blocking(move || {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let dest = temp_root().join(format!("{stamp}"));
        let cancel = CancelToken::default();
        engine::extract(
            Path::new(&archive),
            &dest,
            &items,
            &base,
            pw(&password),
            Overwrite::Overwrite,
            &cancel,
            &mut |_| {},
        )?;
        let base_clean = clean_path(&base);
        Ok(items
            .iter()
            .map(|i| {
                let rel = clean_path(i);
                let rel = rel.strip_prefix(&format!("{base_clean}/")).unwrap_or(&rel).to_string();
                dest.join(rel).to_string_lossy().to_string()
            })
            .collect())
    })
    .await
}

/// Small picture shown under the cursor while dragging files out.
#[tauri::command]
fn drag_icon_path() -> CmdResult<String> {
    static ICON: &[u8] = include_bytes!("../icons/64x64.png");
    let p = temp_root().join("drag-icon.png");
    if !p.exists() {
        std::fs::create_dir_all(temp_root())?;
        std::fs::write(&p, ICON)?;
    }
    Ok(p.to_string_lossy().to_string())
}

/// Removes temp folders older than a day, left from opened or dragged files.
fn clean_old_temp() {
    let Ok(read) = std::fs::read_dir(temp_root()) else { return };
    let day = std::time::Duration::from_secs(24 * 3600);
    for e in read.filter_map(Result::ok) {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > day);
        if old && e.path().is_dir() {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

fn startup_file_from_args() -> Option<String> {
    std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .find(|a| Path::new(a).is_file())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_drag::init())
        .manage(Jobs::default())
        .setup(|app| {
            engine::sevenzip::init(app.path().resource_dir().ok());
            let config_dir = app
                .path()
                .app_config_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("Riddle-RAR-config"));
            let s = settings::load(&config_dir);
            app.manage(AppState {
                config_dir,
                settings: Mutex::new(s),
                startup_file: Mutex::new(startup_file_from_args()),
            });
            std::thread::spawn(clean_old_temp);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                window.state::<Jobs>().cancel_all();
            }
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            take_startup_file,
            get_settings,
            save_settings,
            forget_recent,
            custom_themes,
            open_archive,
            path_kind,
            extract_target,
            suggest_archive_path,
            start_extract,
            start_create,
            start_add,
            start_delete,
            start_test,
            cancel_job,
            extract_temp,
            drag_icon_path,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Riddle-RAR");
}
