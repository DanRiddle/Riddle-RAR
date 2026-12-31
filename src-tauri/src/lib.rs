//! Riddle RAR application: Tauri commands the UI calls.

pub mod engine;
mod jobs;
mod passwords;
mod settings;
mod shell;

use engine::model::*;
use jobs::{JobDone, JobSpec, Jobs};
use serde::{Deserialize, Serialize};
use settings::Settings;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};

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
    /// Running from a portable folder (a `portable.txt` file next to the exe).
    portable: bool,
    settings: Mutex<Settings>,
    startup: Mutex<Option<shell::Request>>,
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
    portable: bool,
}

#[tauri::command]
async fn app_info(app: AppHandle) -> CmdResult<AppInfo> {
    let state = app.state::<AppState>();
    let config_dir = state.config_dir.clone();
    let portable = state.portable;
    let version = app.package_info().version.to_string();
    blocking(move || {
        Ok(AppInfo {
            version,
            engine_path: engine::sevenzip::engine().ok().map(|p| p.to_string_lossy().to_string()),
            engine_version: engine::sevenzip::version().ok(),
            themes_dir: settings::themes_dir(&config_dir).to_string_lossy().to_string(),
            config_dir: config_dir.to_string_lossy().to_string(),
            platform: std::env::consts::OS.to_string(),
            portable,
        })
    })
    .await
}

/// What Riddle RAR was launched to do (double-click, "Open with", or an
/// Explorer menu item). Later launches arrive as `external-request` events.
#[tauri::command]
fn take_startup_request(state: State<AppState>) -> Option<shell::Request> {
    state.startup.lock().expect("state poisoned").take()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExplorerMenu {
    supported: bool,
    installed: bool,
}

#[tauri::command]
fn explorer_menu_status() -> ExplorerMenu {
    ExplorerMenu { supported: shell::supported(), installed: shell::installed() }
}

#[tauri::command]
fn set_explorer_menu(state: State<AppState>, enabled: bool) -> CmdResult<ExplorerMenu> {
    if enabled {
        shell::install()?;
    } else {
        shell::uninstall()?;
    }
    let mut s = state.settings.lock().expect("state poisoned");
    s.explorer_menu = Some(enabled);
    settings::save(&state.config_dir, &s)?;
    Ok(explorer_menu_status())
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

#[tauri::command]
fn default_profiles() -> Vec<settings::Profile> {
    settings::builtin_profiles()
}

// ------------------------------------------------------------ saved passwords

#[tauri::command]
fn get_saved_passwords(state: State<AppState>) -> Vec<passwords::SavedPassword> {
    passwords::load(&state.config_dir)
}

#[tauri::command]
fn set_saved_passwords(state: State<AppState>, list: Vec<passwords::SavedPassword>) -> CmdResult<Vec<passwords::SavedPassword>> {
    let list = passwords::normalize(list);
    passwords::save(&state.config_dir, &list)?;
    Ok(list)
}

#[tauri::command]
fn remember_password(state: State<AppState>, password: String, label: Option<String>) -> CmdResult<()> {
    if !password.is_empty() {
        passwords::remember(&state.config_dir, &password, label.as_deref().unwrap_or(""))?;
    }
    Ok(())
}

/// Saved passwords to try automatically, newest first (empty when the user
/// turned that off).
fn saved_candidates(state: &AppState) -> Vec<String> {
    if !state.settings.lock().expect("state poisoned").try_saved_passwords {
        return Vec::new();
    }
    passwords::load(&state.config_dir).into_iter().map(|p| p.password).collect()
}

/// Looks for a saved password that opens `archive`. Returns it, or `None`
/// when no saved password works (the UI then asks).
#[tauri::command]
async fn find_saved_password(app: AppHandle, archive: String) -> CmdResult<Option<String>> {
    let candidates = saved_candidates(&app.state::<AppState>());
    if candidates.is_empty() {
        return Ok(None);
    }
    blocking(move || {
        let cancel = CancelToken::default();
        match engine::find_password(Path::new(&archive), &candidates, &cancel) {
            Ok(Some(i)) => Ok(Some(candidates[i].clone())),
            Ok(None) | Err(_) => Ok(None),
        }
    })
    .await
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SpaceInfo {
    /// Total size of the files to pack.
    source_bytes: u64,
    /// The least the archive can take (videos, photos and archives at full size).
    least_bytes: u64,
    /// Free space on the destination drive, when it can be read.
    dest_free: Option<u64>,
    same_drive: bool,
}

/// Sizes for the hint under "Save as" in the create dialog.
#[tauri::command]
async fn space_info(sources: Vec<String>, dest: String, store: bool) -> CmdResult<SpaceInfo> {
    blocking(move || {
        let sources: Vec<PathBuf> = sources.iter().map(PathBuf::from).collect();
        let size = engine::space::measure(&sources);
        let level = if store { engine::model::Level::Store } else { engine::model::Level::Balanced };
        let dest = PathBuf::from(dest);
        let dir = dest.parent().map(Path::to_path_buf).unwrap_or_default();
        Ok(SpaceInfo {
            source_bytes: size.compressed + size.other,
            least_bytes: engine::space::least_archive_size(size, level),
            dest_free: engine::space::free_space(&dir),
            same_drive: sources.first().is_some_and(|s| engine::space::same_drive(s, &dir)),
        })
    })
    .await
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
        // Listing first gives the warning for incomplete archives and the size
        // for the speed display. If it fails, extracting reports the reason.
        let (warning, total) = look_inside(&req.archive, &req.password, &req.items);
        let mut progress = |p: Progress| progress(Progress { bytes: share_of(p.percent, total), ..p });
        let lost = engine::extract(
            Path::new(&req.archive),
            Path::new(&req.dest),
            &req.items,
            &req.base,
            pw(&req.password),
            req.overwrite,
            cancel,
            &mut progress,
        )?;
        Ok(JobDone { warning: engine::join_warnings(warning, lost), ..Default::default() })
    })
}

/// The warning for an archive that can only be partly read, and the unpacked
/// size of `items` (everything when empty).
fn look_inside(archive: &str, password: &Option<String>, items: &[String]) -> (Option<String>, Option<u64>) {
    // Compressed TAR files would have to be read in full just to list them.
    if engine::tarball::detect(Path::new(archive)).is_some() {
        return (None, None);
    }
    match engine::list(Path::new(archive), pw(password)) {
        Ok(l) => {
            let total = l.entries.iter().filter(|e| !e.is_dir && is_selected(&e.path, items)).map(|e| e.size).sum();
            (l.warning(), Some(total))
        }
        Err(_) => (None, None),
    }
}

fn share_of(percent: f32, total: Option<u64>) -> Option<u64> {
    total.map(|t| (f64::from(percent) / 100.0 * t as f64) as u64)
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
    #[serde(default)]
    sfx: bool,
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
            sfx: req.sfx,
        };
        let warning = engine::create(&r, cancel, progress)?;
        // A split archive starts at "name.7z.001".
        let first = engine::volume_path(r.dest, 1);
        let output = (!r.dest.exists() && first.exists()).then(|| first.to_string_lossy().to_string());
        Ok(JobDone { output, warning, ..Default::default() })
    })
}

#[tauri::command]
fn start_rename(app: AppHandle, archive: String, from: String, new_name: String, password: Option<String>) -> u64 {
    let spec = JobSpec {
        kind: "rename",
        title: format!("Renaming {} to {new_name}", file_name(&from)),
        output: None,
        archive: Some(archive.clone()),
    };
    jobs::spawn(&app, spec, move |cancel, progress| {
        let listing = engine::list(Path::new(&archive), pw(&password))?;
        engine::rename_entry(Path::new(&archive), &listing.entries, &from, &new_name, pw(&password), cancel, &mut *progress)?;
        engine::recovery::refresh(Path::new(&archive), cancel, progress)
    })
}

#[tauri::command]
fn start_protect(app: AppHandle, archive: String, percent: u32) -> u64 {
    let spec = JobSpec {
        kind: "protect",
        title: format!("Adding recovery data to {}", file_name(&archive)),
        output: None,
        archive: Some(archive.clone()),
    };
    jobs::spawn(&app, spec, move |cancel, progress| {
        let rec = engine::recovery::create(Path::new(&archive), percent, cancel, progress)?;
        Ok(JobDone { output: Some(rec.to_string_lossy().to_string()), result: None, ..Default::default() })
    })
}

#[tauri::command]
fn start_check_recovery(app: AppHandle, archive: String) -> u64 {
    let spec = JobSpec { kind: "verify", title: format!("Checking {} for damage", file_name(&archive)), output: None, archive: None };
    jobs::spawn(&app, spec, move |cancel, progress| {
        let health = engine::recovery::check(Path::new(&archive), cancel, progress)?;
        Ok(JobDone { output: None, result: serde_json::to_value(health).ok(), ..Default::default() })
    })
}

#[tauri::command]
fn start_repair(app: AppHandle, archive: String) -> u64 {
    let spec = JobSpec { kind: "repair", title: format!("Repairing {}", file_name(&archive)), output: None, archive: None };
    jobs::spawn(&app, spec, move |cancel, progress| {
        let fixed = engine::recovery::repair(Path::new(&archive), cancel, progress)?;
        Ok(JobDone { output: Some(fixed.to_string_lossy().to_string()), result: None, ..Default::default() })
    })
}

#[tauri::command]
fn start_scan(app: AppHandle, path: String) -> u64 {
    let spec = JobSpec { kind: "scan", title: format!("Scanning {} for viruses", file_name(&path)), output: None, archive: None };
    jobs::spawn(&app, spec, move |cancel, progress| {
        let report = engine::defender::scan(Path::new(&path), cancel, progress)?;
        Ok(JobDone { output: None, result: serde_json::to_value(report).ok(), ..Default::default() })
    })
}

#[tauri::command]
fn start_convert(
    app: AppHandle,
    archive: String,
    format: CreateFormat,
    level: Level,
    password: Option<String>,
    new_password: Option<String>,
) -> u64 {
    let spec = JobSpec {
        kind: "convert",
        title: format!("Converting {} to {}", file_name(&archive), format.extension().to_uppercase()),
        output: None,
        archive: None,
    };
    jobs::spawn(&app, spec, move |cancel, progress| {
        let (warning, _) = look_inside(&archive, &password, &[]);
        let out = engine::convert(Path::new(&archive), format, level, pw(&password), pw(&new_password), cancel, progress)?;
        Ok(JobDone { output: Some(out.to_string_lossy().to_string()), result: None, warning })
    })
}

#[tauri::command]
fn start_make_sfx(app: AppHandle, archive: String) -> u64 {
    let spec = JobSpec { kind: "sfx", title: format!("Making {} self-extracting", file_name(&archive)), output: None, archive: None };
    jobs::spawn(&app, spec, move |_cancel, _progress| {
        let module = engine::sevenzip::sfx_module()?;
        let exe = engine::make_sfx(Path::new(&archive), &module)?;
        Ok(JobDone { output: Some(exe.to_string_lossy().to_string()), result: None, ..Default::default() })
    })
}

#[tauri::command]
fn start_checksum(app: AppHandle, path: String) -> u64 {
    let spec = JobSpec { kind: "checksum", title: format!("Calculating checksums of {}", file_name(&path)), output: None, archive: None };
    jobs::spawn(&app, spec, move |cancel, progress| {
        let c = engine::checksum(Path::new(&path), cancel, progress)?;
        Ok(JobDone { output: None, result: serde_json::to_value(c).ok(), ..Default::default() })
    })
}

#[tauri::command]
fn start_benchmark(app: AppHandle) -> u64 {
    let spec = JobSpec { kind: "benchmark", title: "Running the 7-Zip benchmark".into(), output: None, archive: None };
    jobs::spawn(&app, spec, move |cancel, progress| {
        progress(Progress { percent: 10.0, current: Some("Measuring compression and decompression speed…".into()), bytes: None });
        let b = engine::sevenzip::benchmark(cancel)?;
        Ok(JobDone { output: None, result: serde_json::to_value(b).ok(), ..Default::default() })
    })
}

#[tauri::command]
fn sfx_available() -> bool {
    engine::sevenzip::sfx_module().is_ok()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PreviewData {
    /// `image`, `text` or `none`.
    kind: String,
    data_url: Option<String>,
    text: Option<String>,
    truncated: bool,
    note: Option<String>,
}

static PREVIEW: Mutex<Option<CancelToken>> = Mutex::new(None);
static PREVIEW_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

const PREVIEW_MAX: u64 = 40 * 1024 * 1024;
const TEXT_MAX: usize = 256 * 1024;

fn image_mime(name: &str) -> Option<&'static str> {
    let ext = name.rsplit('.').next()?.to_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        _ => return None,
    })
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Text is anything without NUL bytes that decodes as UTF-8 (or nearly so).
fn looks_like_text(data: &[u8]) -> bool {
    let sample = &data[..data.len().min(8192)];
    !sample.contains(&0) && String::from_utf8_lossy(sample).chars().filter(|c| *c == '\u{FFFD}').count() < 8
}

/// Extracts one file to a temp folder and returns something to show in the
/// preview pane: an image as a data URL, or the first 256 KB of text.
#[tauri::command]
async fn preview_file(archive: String, entry: String, size: u64, password: Option<String>) -> CmdResult<PreviewData> {
    blocking(move || {
        let none = |note: &str| PreviewData { kind: "none".into(), data_url: None, text: None, truncated: false, note: Some(note.into()) };
        if size > PREVIEW_MAX {
            return Ok(none("Too large to preview. Double-click to open it."));
        }
        // Only the newest preview matters: stop the one before it, which in a
        // big solid archive may still be decoding.
        let cancel = CancelToken::default();
        if let Some(old) = PREVIEW.lock().expect("preview poisoned").replace(cancel.clone()) {
            old.cancel();
        }
        let n = PREVIEW_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dest = temp_root().join(format!("preview-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dest);
        let parent = entry.rfind('/').map(|i| entry[..i].to_string()).unwrap_or_default();
        let extracted = engine::extract(Path::new(&archive), &dest, std::slice::from_ref(&entry), &parent, pw(&password), Overwrite::Overwrite, &cancel, &mut |_| {});
        let data = extracted.and_then(|_| Ok(std::fs::read(dest.join(file_name(&entry)))?));
        let _ = std::fs::remove_dir_all(&dest);
        let data = data?;
        if let Some(mime) = image_mime(&entry) {
            return Ok(PreviewData { kind: "image".into(), data_url: Some(format!("data:{mime};base64,{}", base64(&data))), text: None, truncated: false, note: None });
        }
        if looks_like_text(&data) {
            let truncated = data.len() > TEXT_MAX;
            let text = String::from_utf8_lossy(&data[..data.len().min(TEXT_MAX)]).to_string();
            return Ok(PreviewData { kind: "text".into(), data_url: None, text: Some(text), truncated, note: None });
        }
        Ok(none("No preview for this kind of file. Double-click to open it."))
    })
    .await
}

#[tauri::command]
fn start_add(app: AppHandle, archive: String, sources: Vec<String>, inside: String, password: Option<String>) -> u64 {
    let level = app.state::<AppState>().settings.lock().expect("state poisoned").create_level;
    let spec = JobSpec {
        kind: "add",
        title: format!("Adding {} item(s) to {}", sources.len(), file_name(&archive)),
        output: Some(archive.clone()),
        archive: Some(archive.clone()),
    };
    jobs::spawn(&app, spec, move |cancel, progress| {
        let sources: Vec<PathBuf> = sources.iter().map(PathBuf::from).collect();
        let warning = engine::add_to(Path::new(&archive), &sources, &inside, level, pw(&password), cancel, &mut *progress)?;
        engine::recovery::refresh(Path::new(&archive), cancel, progress)?;
        Ok(JobDone { warning, ..Default::default() })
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
        engine::delete(Path::new(&archive), &items, pw(&password), cancel, &mut *progress)?;
        engine::recovery::refresh(Path::new(&archive), cancel, progress)
    })
}

#[tauri::command]
fn start_test(app: AppHandle, archive: String, password: Option<String>) -> u64 {
    let spec = JobSpec { kind: "test", title: format!("Testing {}", file_name(&archive)), output: None, archive: None };
    jobs::spawn(&app, spec, move |cancel, progress| {
        let (warning, total) = look_inside(&archive, &password, &[]);
        let mut progress = |p: Progress| progress(Progress { bytes: share_of(p.percent, total), ..p });
        engine::test(Path::new(&archive), pw(&password), cancel, &mut progress)?;
        Ok(JobDone { warning, ..Default::default() })
    })
}

#[tauri::command]
fn start_batch_extract(app: AppHandle, archives: Vec<String>, dest: Option<String>, overwrite: Overwrite) -> u64 {
    let saved = saved_candidates(&app.state::<AppState>());
    let spec = JobSpec {
        kind: "batch-extract",
        title: format!("Extracting {} archives", archives.len()),
        output: dest.clone(),
        archive: None,
    };
    jobs::spawn(&app, spec, move |cancel, progress| {
        let archives: Vec<PathBuf> = archives.iter().map(PathBuf::from).collect();
        let dest = match dest {
            Some(d) if !d.is_empty() => engine::batch::BatchDest::Into(PathBuf::from(d)),
            _ => engine::batch::BatchDest::Beside,
        };
        let report = engine::batch::extract_many(&archives, &dest, overwrite, &saved, cancel, progress)?;
        Ok(JobDone { output: None, result: serde_json::to_value(report).ok(), ..Default::default() })
    })
}

#[tauri::command]
fn start_batch_test(app: AppHandle, archives: Vec<String>) -> u64 {
    let saved = saved_candidates(&app.state::<AppState>());
    let spec = JobSpec { kind: "batch-test", title: format!("Testing {} archives", archives.len()), output: None, archive: None };
    jobs::spawn(&app, spec, move |cancel, progress| {
        let archives: Vec<PathBuf> = archives.iter().map(PathBuf::from).collect();
        let report = engine::batch::test_many(&archives, &saved, cancel, progress)?;
        Ok(JobDone { output: None, result: serde_json::to_value(report).ok(), ..Default::default() })
    })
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

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TempChanged {
    path: String,
}

/// Files opened from archives that are being watched for edits.
static WATCHED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn stamp(path: &Path) -> Option<(std::time::SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Watches a file that was opened from an archive. When the app that opened
/// it saves a change, the UI gets `temp-file-changed` and offers to put the
/// file back into the archive. Watching stops when the file is deleted or
/// after 24 hours.
#[tauri::command]
fn watch_temp_file(app: AppHandle, path: String) {
    let file = PathBuf::from(&path);
    {
        let mut w = WATCHED.lock().expect("watch list poisoned");
        if w.contains(&file) {
            return;
        }
        w.push(file.clone());
    }
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let mut last = stamp(&file);
        // A change is reported once the file has stopped changing for a
        // moment, so a program that saves in several writes is reported once.
        let mut pending: Option<(std::time::SystemTime, u64)> = None;
        while last.is_some() && started.elapsed() < std::time::Duration::from_secs(24 * 3600) {
            std::thread::sleep(std::time::Duration::from_millis(1000));
            let now = stamp(&file);
            if now.is_none() {
                // Some editors save by deleting and re-creating the file.
                std::thread::sleep(std::time::Duration::from_millis(1500));
                if stamp(&file).is_none() {
                    break;
                }
                continue;
            }
            if now != last {
                pending = now;
                last = now;
                continue;
            }
            if pending.take().is_some() {
                let _ = app.emit("temp-file-changed", TempChanged { path: path.clone() });
            }
        }
        WATCHED.lock().expect("watch list poisoned").retain(|p| p != &file);
    });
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

/// Keeps the Explorer menu pointing at this exe (it moves when updated).
fn sync_explorer_menu(state: &AppState) {
    if !shell::supported() {
        return;
    }
    let mut s = state.settings.lock().expect("state poisoned");
    match s.explorer_menu {
        // A portable copy leaves the PC as it found it unless asked.
        None if state.portable => {}
        None => {
            if shell::install().is_ok() {
                s.explorer_menu = Some(true);
                let _ = settings::save(&state.config_dir, &s);
            }
        }
        Some(true) => {
            let _ = shell::install();
        }
        Some(false) => {}
    }
}

/// A `portable.txt` file next to the exe turns on portable mode: settings,
/// themes and saved passwords then live in a `data` folder beside the exe, so
/// the whole folder can go on a USB stick.
fn portable_data_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    dir.join("portable.txt").is_file().then(|| dir.join("data"))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Must be first: later launches (for example one per file selected in
        // Explorer) hand their arguments to this window and exit.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if let Some(req) = shell::parse_args(argv) {
                let _ = app.emit("external-request", req);
            }
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_drag::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .manage(Jobs::default())
        .setup(|app| {
            engine::sevenzip::init(app.path().resource_dir().ok());
            let portable_dir = portable_data_dir();
            let portable = portable_dir.is_some();
            let config_dir = portable_dir.unwrap_or_else(|| {
                app.path()
                    .app_config_dir()
                    .unwrap_or_else(|_| std::env::temp_dir().join("Riddle-RAR-config"))
            });
            let s = settings::load(&config_dir);
            app.manage(AppState {
                config_dir,
                portable,
                settings: Mutex::new(s),
                startup: Mutex::new(shell::parse_args(std::env::args())),
            });
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                clean_old_temp();
                sync_explorer_menu(&handle.state::<AppState>());
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                window.state::<Jobs>().cancel_all();
            }
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            take_startup_request,
            explorer_menu_status,
            set_explorer_menu,
            start_rename,
            start_protect,
            start_check_recovery,
            start_repair,
            start_scan,
            start_convert,
            start_make_sfx,
            start_checksum,
            start_benchmark,
            sfx_available,
            preview_file,
            get_settings,
            save_settings,
            forget_recent,
            custom_themes,
            default_profiles,
            get_saved_passwords,
            set_saved_passwords,
            remember_password,
            find_saved_password,
            start_batch_extract,
            start_batch_test,
            open_archive,
            path_kind,
            extract_target,
            suggest_archive_path,
            space_info,
            start_extract,
            start_create,
            start_add,
            start_delete,
            start_test,
            cancel_job,
            extract_temp,
            drag_icon_path,
            watch_temp_file,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Riddle RAR");
}
