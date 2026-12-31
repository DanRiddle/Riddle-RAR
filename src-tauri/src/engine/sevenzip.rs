//! Backend that drives the bundled 7-Zip command-line engine (`7z.exe` + `7z.dll`
//! on Windows, `7zz` elsewhere). 7-Zip reads RAR, 7z, ZIP, ISO, CAB and ~40 more
//! formats and writes 7z, ZIP and TAR.

use super::model::*;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

static ENGINE_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Remembers where the app's resources live so [`engine`] can find the bundled binary.
pub fn init(resource_dir: Option<PathBuf>) {
    let _ = ENGINE_PATH.set(locate(resource_dir));
}

fn locate(resource_dir: Option<PathBuf>) -> Option<PathBuf> {
    if let Ok(p) = std::env::var("RIDDLERAR_7Z") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    let names: &[&str] = if cfg!(windows) { &["7z.exe"] } else { &["7zz", "7z"] };
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(r) = resource_dir {
        dirs.push(r.join("bin"));
        dirs.push(r);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            dirs.push(d.join("bin"));
            dirs.push(d.to_path_buf());
        }
    }
    // Development fallback: src-tauri/bin next to the crate.
    dirs.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("bin"));
    for d in &dirs {
        for n in names {
            let p = d.join(n);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    // Last resort: whatever 7-Zip is on PATH.
    let path_names: &[&str] = if cfg!(windows) { &["7z.exe"] } else { &["7zz", "7z", "7za"] };
    if let Some(path) = std::env::var_os("PATH") {
        for d in std::env::split_paths(&path) {
            for n in path_names {
                let p = d.join(n);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

pub fn engine() -> EngineResult<&'static Path> {
    ENGINE_PATH
        .get_or_init(|| locate(None))
        .as_deref()
        .ok_or(EngineError::EngineMissing)
}

fn base_command() -> EngineResult<Command> {
    let mut c = Command::new(engine()?);
    c.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    Ok(c)
}

/// Hands the password to 7-Zip. Returns text to type into 7-Zip's password
/// prompt when it can't go on the command line: 7-Zip on Windows drops every
/// quote mark there, which would silently turn it into another password.
/// Needs `-sccUTF-8`, which also sets how 7-Zip reads the prompt.
fn add_password(c: &mut Command, password: Option<&str>) -> Option<String> {
    let p = password.filter(|p| !p.is_empty())?;
    if p.contains('"') {
        c.stdin(Stdio::piped());
        // Twice, for commands that first open an archive and then write one.
        Some(format!("{p}\n{p}\n"))
    } else {
        c.arg(format!("-p{p}"));
        None
    }
}

/// Windows refuses to start a program with a command line over 32,767
/// characters. File names past this many go through a list file instead.
const MAX_NAMES_LEN: usize = 8_000;
const MAX_COMMAND_LEN: usize = 32_000;

fn spawn(c: &mut Command, typed: Option<String>) -> EngineResult<Child> {
    debug_assert!(
        c.get_args().map(|a| a.to_string_lossy().encode_utf16().count() + 3).sum::<usize>() < MAX_COMMAND_LEN,
        "this command line is too long for Windows"
    );
    let mut child = c.spawn()?;
    if let (Some(text), Some(mut stdin)) = (typed, child.stdin.take()) {
        // Fails only when 7-Zip has already stopped; its exit code says why.
        let _ = stdin.write_all(text.as_bytes());
    }
    Ok(child)
}

/// A temporary text file of names for 7-Zip (`@list`), deleted when dropped.
pub struct ListFile(PathBuf);

impl ListFile {
    /// Names are quoted, or 7-Zip would trim spaces at their start and end.
    pub fn new<'a>(names: impl IntoIterator<Item = &'a str>) -> EngineResult<ListFile> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let list = ListFile(super::unique_dir(&std::env::temp_dir(), &format!("riddlerar-list{n}")).with_extension("txt"));
        let mut text = String::new();
        for name in names {
            text.push('"');
            text.push_str(name);
            text.push_str("\"\n");
        }
        std::fs::write(&list.0, text)?;
        Ok(list)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ListFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Adds the archive and the names after it, through a list file when there are
/// many. Keep the returned file until 7-Zip has finished.
fn add_names(c: &mut Command, archive: &Path, names: &[&str]) -> EngineResult<Option<ListFile>> {
    let len: usize = names.iter().map(|n| n.encode_utf16().count() + 3).sum();
    // "@list" only works without "--", so the archive must not look like a
    // switch or a list itself. Every path from the UI is absolute.
    if len <= MAX_NAMES_LEN || !archive.is_absolute() {
        c.arg("--").arg(archive).args(names);
        return Ok(None);
    }
    let list = ListFile::new(names.iter().copied())?;
    c.arg(archive).arg(format!("@{}", list.path().display()));
    Ok(Some(list))
}

/// Version line of the engine, such as `7-Zip 26.01`.
pub fn version() -> EngineResult<String> {
    let out = base_command()?.output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find(|l| l.contains("7-Zip")).unwrap_or("7-Zip");
    Ok(line.split(':').next().unwrap_or(line).trim().to_string())
}

/// Turns 7-Zip's console output into the error the UI should show.
fn classify_failure(code: Option<i32>, output: &str) -> EngineError {
    let lower = output.to_lowercase();
    if lower.contains("wrong password") {
        return EngineError::WrongPassword;
    }
    // With stdin closed, 7-Zip's password prompt ends in "Break signaled" (exit 255).
    if lower.contains("enter password")
        || lower.contains("can not open encrypted archive")
        || (code == Some(255) && lower.contains("break signaled"))
    {
        return EngineError::PasswordRequired;
    }
    if lower.contains("cannot open the file as archive") || lower.contains("can not open the file as archive") {
        return EngineError::Unsupported("This file is not an archive Riddle RAR can open, or it is damaged.".into());
    }
    let detail: Vec<&str> = output
        .lines()
        .map(str::trim)
        .filter(|l| {
            !l.is_empty()
                && !l.starts_with("7-Zip")
                && !l.starts_with("64-bit")
                && !l.starts_with("Scanning")
                && !l.starts_with("Break signaled")
        })
        .take(6)
        .collect();
    let msg = if detail.is_empty() {
        format!("7-Zip stopped with exit code {}.", code.unwrap_or(-1))
    } else {
        detail.join("\n")
    };
    EngineError::Failed(msg)
}

// ---------------------------------------------------------------- listing

pub fn list(archive: &Path, password: Option<&str>) -> EngineResult<Listing> {
    let mut c = base_command()?;
    c.args(["l", "-slt", "-sccUTF-8"]);
    let typed = add_password(&mut c, password);
    c.arg("--").arg(archive).stdout(Stdio::piped()).stderr(Stdio::piped());
    let out = spawn(&mut c, typed)?.wait_with_output()?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let failed = !out.status.success() && out.status.code() != Some(1);
    let mut listing = parse_slt(&stdout);
    // A damaged or cut-off archive still lists what can be read; show that
    // with a warning instead of refusing to open it.
    if failed && (listing.entries.is_empty() || listing.problems.is_empty()) {
        return Err(classify_failure(out.status.code(), &format!("{stdout}\n{stderr}")));
    }
    listing.path = archive.to_string_lossy().to_string();
    if listing.physical_size == 0 {
        listing.physical_size = std::fs::metadata(archive).map(|m| m.len()).unwrap_or(0);
    }
    Ok(listing)
}

fn parse_kv(line: &str) -> Option<(&str, &str)> {
    let (k, v) = line.split_once(" = ").or_else(|| line.strip_suffix(" =").map(|k| (k, "")))?;
    Some((k.trim(), v))
}

/// Parses `7z l -slt` output.
/// Turns 7-Zip's archive warnings into sentences for the user.
fn explain_problems(raw: &[String], tail_size: u64) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for r in raw {
        let l = r.to_lowercase();
        let msg = if l.contains("data after the end") {
            if tail_size >= 1_000_000 {
                format!(
                    "Only part of this file is a readable archive. The last {} can't be read, so files may be missing. The download is probably incomplete or damaged.",
                    super::space::human(tail_size)
                )
            } else {
                "There is extra data after the end of the archive. Some files may be missing.".to_string()
            }
        } else if l.contains("unexpected end") {
            "The archive ends too early, so the last files are missing. The download is probably incomplete.".to_string()
        } else if l.contains("headers error") || l.contains("crc failed") || l.contains("data error") {
            format!("The archive is damaged ({r}). Some files may not extract correctly.")
        } else if l.contains("is not archive") || l.contains("can not open") {
            continue;
        } else {
            format!("7-Zip reported: {r}")
        };
        if !out.contains(&msg) {
            out.push(msg);
        }
    }
    out
}

pub fn parse_slt(text: &str) -> Listing {
    let mut listing = Listing {
        path: String::new(),
        format: String::new(),
        method: None,
        solid: false,
        physical_size: 0,
        can_modify: false,
        comment: None,
        has_recovery: false,
        problems: Vec::new(),
        entries: Vec::new(),
    };
    let mut in_entries = false;
    // Inside an "ERRORS:" or "WARNINGS:" block of the archive header.
    let mut in_problems = false;
    let mut tail_size: u64 = 0;
    let mut cur: Vec<(String, String)> = Vec::new();

    let flush = |cur: &mut Vec<(String, String)>, entries: &mut Vec<Entry>| {
        if cur.is_empty() {
            return;
        }
        let get = |k: &str| cur.iter().find(|(kk, _)| kk == k).map(|(_, v)| v.as_str());
        if let Some(path) = get("Path") {
            let attrs = get("Attributes").unwrap_or("");
            let is_dir = get("Folder") == Some("+") || attrs.starts_with('D');
            let modified = get("Modified")
                .filter(|m| !m.is_empty())
                .map(|m| m.split('.').next().unwrap_or(m).to_string());
            let path = clean_path(path);
            if !path.is_empty() {
                entries.push(Entry {
                    path,
                    is_dir,
                    size: get("Size").and_then(|s| s.parse().ok()).unwrap_or(0),
                    packed: get("Packed Size").and_then(|s| s.parse().ok()),
                    modified,
                    encrypted: get("Encrypted") == Some("+"),
                    crc: get("CRC").filter(|s| !s.is_empty()).map(String::from),
                    method: get("Method").filter(|s| !s.is_empty()).map(String::from),
                });
            }
        }
        cur.clear();
    };

    for line in text.lines() {
        if line.starts_with("----------") {
            in_entries = true;
            continue;
        }
        if !in_entries {
            let t = line.trim();
            if t == "ERRORS:" || t == "WARNINGS:" {
                in_problems = true;
                continue;
            }
            if in_problems && parse_kv(line).is_none() && !t.is_empty() {
                listing.problems.push(t.to_string());
                continue;
            }
            in_problems = false;
            if let Some((k, v)) = parse_kv(line) {
                match k {
                    "Type" if listing.format.is_empty() => listing.format = v.to_lowercase(),
                    "Method" if listing.method.is_none() && !v.is_empty() => listing.method = Some(v.to_string()),
                    "Solid" => listing.solid = v == "+",
                    "Physical Size" => listing.physical_size = v.parse().unwrap_or(0),
                    "Tail Size" => tail_size = v.parse().unwrap_or(0),
                    "Comment" if !v.is_empty() => listing.comment = Some(v.to_string()),
                    _ => {}
                }
            }
            continue;
        }
        if line.trim().is_empty() {
            flush(&mut cur, &mut listing.entries);
        } else if let Some((k, v)) = parse_kv(line) {
            cur.push((k.to_string(), v.to_string()));
        }
    }
    flush(&mut cur, &mut listing.entries);
    if listing.solid {
        // Solid blocks report the whole block's packed size on their first file
        // only, which reads as nonsense per file, so leave packed sizes out.
        for e in &mut listing.entries {
            e.packed = None;
        }
    }
    add_implicit_dirs(&mut listing.entries);
    listing.problems = explain_problems(&listing.problems, tail_size);
    listing.can_modify = matches!(listing.format.as_str(), "7z" | "zip" | "tar");
    listing
}

// ---------------------------------------------------------------- running jobs

/// A 7-Zip command set up to print progress (`-bsp1`) and errors only. Switches
/// must come before `--`, so callers add theirs and then the `--` file list.
fn job_command(verb: &str) -> EngineResult<Command> {
    let mut c = base_command()?;
    c.arg(verb).args(["-bsp1", "-bso0", "-bse2", "-sccUTF-8", "-y"]);
    Ok(c)
}

/// Runs a [`job_command`], reporting percentages until it exits. `typed` is
/// what [`add_password`] returned.
fn run_with_progress(mut c: Command, typed: Option<String>, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<()> {
    c.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = spawn(&mut c, typed)?;
    let mut stdout = child.stdout.take().expect("stdout piped");
    let mut stderr = child.stderr.take().expect("stderr piped");
    cancel.attach(child);

    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });

    let mut buf = [0u8; 4096];
    let mut pending = String::new();
    let mut transcript = String::new();
    loop {
        let n = match stdout.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let chunk = String::from_utf8_lossy(&buf[..n]);
        for ch in chunk.chars() {
            if ch == '\u{8}' || ch == '\r' || ch == '\n' {
                if let Some(p) = parse_progress(&pending) {
                    on_progress(p);
                } else if !pending.trim().is_empty() && !pending.contains(" Scan") && transcript.len() < 8192 {
                    transcript.push_str(pending.trim());
                    transcript.push('\n');
                }
                pending.clear();
            } else {
                pending.push(ch);
            }
        }
    }
    if let Some(p) = parse_progress(&pending) {
        on_progress(p);
    }
    let status = cancel.wait()?;
    let err_text = err_thread.join().unwrap_or_default();
    if cancel.is_cancelled() {
        return Err(EngineError::Cancelled);
    }
    match status.code() {
        Some(0) | Some(1) => Ok(()),
        code => Err(classify_failure(code, &format!("{err_text}\n{transcript}"))),
    }
}

/// Reads a progress token such as `" 42% 17 - docs/file.txt"`.
pub fn parse_progress(token: &str) -> Option<Progress> {
    let t = token.trim();
    let pct_end = t.find('%')?;
    let percent: f32 = t[..pct_end].trim().parse().ok()?;
    let rest = t[pct_end + 1..].trim();
    let current = rest
        .split_once(" - ")
        .map(|(_, f)| f.trim().to_string())
        .or_else(|| rest.strip_prefix("- ").map(|f| f.trim().to_string()))
        .filter(|f| !f.is_empty());
    Some(Progress { percent, current, bytes: None })
}

fn overwrite_switch(o: Overwrite) -> &'static str {
    match o {
        Overwrite::Overwrite => "-aoa",
        Overwrite::Skip => "-aos",
        Overwrite::Rename => "-aou",
    }
}

/// Extracts `items` (all when empty) to `dest`, keeping archive paths.
pub fn extract(
    archive: &Path,
    dest: &Path,
    items: &[String],
    password: Option<&str>,
    overwrite: Overwrite,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<()> {
    let mut c = job_command("x")?;
    c.arg(format!("-o{}", dest.display())).arg(overwrite_switch(overwrite));
    // Files from a downloaded archive keep Windows' "downloaded from the
    // internet" mark, so SmartScreen and Office still protect the user.
    c.arg("-snz");
    let typed = add_password(&mut c, password);
    let items: Vec<&str> = items.iter().map(String::as_str).collect();
    let _list = add_names(&mut c, archive, &items)?;
    run_with_progress(c, typed, cancel, on_progress)
}

pub fn test(archive: &Path, password: Option<&str>, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<()> {
    test_items(archive, &[], password, cancel, on_progress)
}

/// Tests `items` (everything when empty).
pub fn test_items(archive: &Path, items: &[String], password: Option<&str>, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<()> {
    let mut c = job_command("t")?;
    let typed = add_password(&mut c, password);
    let items: Vec<&str> = items.iter().map(String::as_str).collect();
    let _list = add_names(&mut c, archive, &items)?;
    run_with_progress(c, typed, cancel, on_progress)
}

pub struct CreateArgs<'a> {
    /// Make a self-extracting .exe (7z only, needs the 7z.sfx module).
    pub sfx: bool,
    pub format: CreateFormat,
    pub level: Level,
    pub password: Option<&'a str>,
    pub encrypt_names: bool,
    /// Split into volumes of this many bytes (7z and zip only).
    pub volume_size: Option<u64>,
}

/// The least that still gives good compression, in MB.
const MIN_MEMORY_MB: u64 = 720;

/// `free_memory` is what the PC has free now. 7z compression may use half of
/// it; 7-Zip then runs fewer threads instead of making the PC swap. It never
/// shrinks its dictionary to fit, and the 256 MB one of `-mx=9` alone takes
/// 2.7 GB, so pick a smaller one here (measured: 128 MB takes 1.4 GB, 64 MB
/// takes 0.7 GB).
fn level_switches(format: CreateFormat, level: Level, free_memory: Option<u64>) -> Vec<String> {
    let mx = match level {
        Level::Store => 0,
        Level::Fast => 1,
        Level::Balanced => 5,
        Level::Smallest => 9,
    };
    let mut v = vec!["-mmt=on".to_string()];
    if format != CreateFormat::Tar {
        v.push(format!("-mx={mx}"));
    }
    if let (CreateFormat::SevenZ, true, Some(free)) = (format, level != Level::Store, free_memory) {
        let limit = (free / 2 / (1024 * 1024)).max(MIN_MEMORY_MB);
        v.push(format!("-mmemuse={limit}m"));
        if level == Level::Smallest {
            match limit {
                2800.. => {}
                1400..=2799 => v.push("-md=128m".into()),
                _ => v.push("-md=64m".into()),
            }
        }
    }
    v
}

/// Creates (or adds to) a 7z, zip or tar archive. `sources` are given relative
/// to `cwd` so their stored paths stay short and predictable.
pub fn add(
    dest: &Path,
    cwd: &Path,
    sources: &[String],
    args: &CreateArgs,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<()> {
    add_with(dest, cwd, sources, args, &[], cancel, on_progress)
}

/// Adds the files named in a UTF-8 list file (one path per line, relative
/// to `cwd`). 7-Zip only reads `@list` before any "--", so the archive path
/// must be absolute here, which also keeps it from looking like a switch.
pub fn add_list(dest: &Path, cwd: &Path, list: &Path, args: &CreateArgs, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<()> {
    if !dest.is_absolute() || !list.is_absolute() {
        return Err(EngineError::Failed("Internal error: list adds need absolute paths.".into()));
    }
    add_impl(dest, cwd, &[], args, &["-scsUTF-8".into()], Some(list), cancel, on_progress)
}

/// Like [`add`], with extra 7-Zip switches (such as exclusions or a list file charset).
pub fn add_with(
    dest: &Path,
    cwd: &Path,
    sources: &[String],
    args: &CreateArgs,
    extra: &[String],
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<()> {
    add_impl(dest, cwd, sources, args, extra, None, cancel, on_progress)
}

#[allow(clippy::too_many_arguments)]
fn add_impl(
    dest: &Path,
    cwd: &Path,
    sources: &[String],
    args: &CreateArgs,
    extra: &[String],
    list: Option<&Path>,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<()> {
    let t = match args.format {
        CreateFormat::SevenZ => "-t7z",
        CreateFormat::Zip => "-tzip",
        CreateFormat::Tar => "-ttar",
        other => return Err(EngineError::Unsupported(format!("7-Zip does not write {}", other.extension()))),
    };
    let mut c = job_command("a")?;
    c.current_dir(cwd).arg(t);
    c.args(level_switches(args.format, args.level, super::space::free_memory()));
    let mut typed = None;
    if let Some(p) = args.password.filter(|p| !p.is_empty()) {
        if args.format == CreateFormat::Tar {
            return Err(EngineError::Unsupported("TAR archives cannot be password protected. Use 7z or ZIP.".into()));
        }
        if args.format == CreateFormat::Zip && !p.is_ascii() {
            return Err(EngineError::Unsupported("ZIP passwords can only use English letters, digits and symbols. Pick another password, or use 7z.".into()));
        }
        typed = add_password(&mut c, Some(p));
        if typed.is_some() {
            // Tells 7-Zip to encrypt, and to ask for the password.
            c.arg("-p");
        }
        if args.format == CreateFormat::SevenZ && args.encrypt_names {
            c.arg("-mhe=on");
        }
        if args.format == CreateFormat::Zip {
            c.arg("-mem=AES256");
        }
    }
    if let Some(v) = args.volume_size.filter(|v| *v > 0) {
        c.arg(format!("-v{v}b"));
    }
    if args.sfx {
        if args.format != CreateFormat::SevenZ {
            return Err(EngineError::Unsupported("Self-extracting archives use the 7z format.".into()));
        }
        c.arg(format!("-sfx{}", sfx_module()?.display()));
    }
    // Case-insensitive name matching, as Windows itself does.
    c.arg("-ssc-");
    c.args(extra);
    let mut _names = None;
    if let Some(list) = list {
        c.arg(dest).arg(format!("@{}", list.display()));
    } else {
        let sources: Vec<&str> = sources.iter().map(String::as_str).collect();
        _names = add_names(&mut c, dest, &sources)?;
    }
    run_with_progress(c, typed, cancel, on_progress)
}

/// The 7-Zip GUI self-extractor module that sits next to 7z.exe.
pub fn sfx_module() -> EngineResult<PathBuf> {
    let dir = engine()?.parent().map(Path::to_path_buf).unwrap_or_default();
    let p = dir.join("7z.sfx");
    if p.is_file() {
        Ok(p)
    } else {
        Err(EngineError::Unsupported(
            "Self-extracting archives need the Windows 7z.sfx module, which isn't installed.".into(),
        ))
    }
}

/// Renames entries. `pairs` are (old path, new path) inside the archive; a
/// folder rename must list every entry below it too.
pub fn rename(archive: &Path, pairs: &[(String, String)], password: Option<&str>, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<()> {
    let mut c = job_command("rn")?;
    let typed = add_password(&mut c, password);
    let names: Vec<&str> = pairs.iter().flat_map(|(from, to)| [from.as_str(), to.as_str()]).collect();
    let _list = add_names(&mut c, archive, &names)?;
    run_with_progress(c, typed, cancel, on_progress)
}

#[derive(Debug, Clone, serde::Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Benchmark {
    /// Overall rating in MIPS (higher is faster).
    pub rating_mips: Option<u64>,
    pub compress_mips: Option<u64>,
    pub decompress_mips: Option<u64>,
    pub threads: Option<u32>,
    pub cpu: Option<String>,
    pub raw: String,
}

/// Runs the 7-Zip LZMA benchmark (one pass, all threads).
pub fn benchmark(cancel: &CancelToken) -> EngineResult<Benchmark> {
    let mut c = base_command()?;
    c.args(["b", "1", "-sccUTF-8"]).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn()?;
    let mut out = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    cancel.attach(child);
    let status = cancel.wait()?;
    let text = reader.join().unwrap_or_default();
    if cancel.is_cancelled() {
        return Err(EngineError::Cancelled);
    }
    if !status.success() {
        return Err(classify_failure(status.code(), &text));
    }
    Ok(parse_benchmark(&text))
}

pub fn parse_benchmark(text: &str) -> Benchmark {
    let nums = |line: &str| -> Vec<u64> { line.split_whitespace().filter_map(|t| t.parse().ok()).collect() };
    let mut b = Benchmark { rating_mips: None, compress_mips: None, decompress_mips: None, threads: None, cpu: None, raw: String::new() };
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Avr:") {
            // Avr:  usage  R/U  rating  |  usage  R/U  rating
            if let Some((c, d)) = rest.split_once('|') {
                b.compress_mips = nums(c).last().copied();
                b.decompress_mips = nums(d).last().copied();
            }
        } else if let Some(rest) = t.strip_prefix("Tot:") {
            b.rating_mips = nums(rest).last().copied();
        } else if t.contains("Threads:") {
            b.threads = t.split("Threads:").nth(1).and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse().ok());
        } else if b.cpu.is_none() && !t.is_empty() && !t.starts_with("7-Zip") && t.contains('(') && t.contains(')') && !t.contains(':') {
            b.cpu = Some(t.to_string());
        }
    }
    b.raw = text.lines().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
    b
}

pub fn delete(archive: &Path, items: &[String], password: Option<&str>, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<()> {
    let mut c = job_command("d")?;
    let typed = add_password(&mut c, password);
    let items: Vec<&str> = items.iter().map(String::as_str).collect();
    let _list = add_names(&mut c, archive, &items)?;
    run_with_progress(c, typed, cancel, on_progress)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_limit_follows_free_memory() {
        let gb = 1024 * 1024 * 1024;
        let has = |v: Vec<String>, s: &str| v.iter().any(|x| x == s);
        assert!(has(level_switches(CreateFormat::SevenZ, Level::Balanced, Some(8 * gb)), "-mmemuse=4096m"));
        assert!(has(level_switches(CreateFormat::SevenZ, Level::Smallest, Some(gb)), "-mmemuse=720m"));
        let smallest = |free| level_switches(CreateFormat::SevenZ, Level::Smallest, Some(free));
        assert!(has(smallest(gb), "-md=64m") && has(smallest(4 * gb), "-md=128m"));
        assert!(!smallest(8 * gb).iter().any(|x| x.starts_with("-md")));
        for (format, level, free) in [
            (CreateFormat::SevenZ, Level::Store, Some(gb)),
            (CreateFormat::Zip, Level::Balanced, Some(gb)),
            (CreateFormat::SevenZ, Level::Balanced, None),
        ] {
            assert!(!level_switches(format, level, free).iter().any(|x| x.starts_with("-mmemuse")));
        }
    }

    #[test]
    fn parses_progress_tokens() {
        let p = parse_progress(" 42% 17 - docs/file.txt").unwrap();
        assert_eq!(p.percent, 42.0);
        assert_eq!(p.current.as_deref(), Some("docs/file.txt"));
        assert_eq!(parse_progress("  0%").unwrap().percent, 0.0);
        assert!(parse_progress("Scanning").is_none());
    }

    #[test]
    fn parses_slt_listing() {
        let text = "Listing archive: x.7z\n\n--\nPath = x.7z\nType = 7z\nPhysical Size = 211\nMethod = LZMA2:12\nSolid = +\n\n----------\nPath = docs\nSize = 0\nPacked Size = 0\nModified = 2026-12-17 14:44:48.9108687\nAttributes = D drwxr-xr-x\nCRC = \nEncrypted = -\n\nPath = docs\\a.txt\nSize = 6\nPacked Size = 17\nModified = 2026-12-17 14:44:48\nAttributes = A -rw-r--r--\nCRC = 363A3020\nEncrypted = +\nMethod = LZMA2:12\n\n";
        let l = parse_slt(text);
        assert_eq!(l.format, "7z");
        assert!(l.solid);
        assert_eq!(l.physical_size, 211);
        assert_eq!(l.entries.len(), 2);
        assert!(l.entries[0].is_dir);
        assert_eq!(l.entries[1].path, "docs/a.txt");
        assert!(l.entries[1].encrypted);
        assert_eq!(l.entries[1].modified.as_deref(), Some("2026-12-17 14:44:48"));
        assert!(l.can_modify);
    }

    #[test]
    fn parses_benchmark_summary() {
        let text = "7-Zip (z) 26.01 (x64)\n\n Intel(R) Core(TM) i7 (906EA)\n1T CPU Freq (MHz): 3900\n\nRAM size: 16000 MB,  # CPU hardware threads:  12\nRAM usage: 2647 MB,  # Benchmark threads:     12\n\nAvr:  1035   4500  46500  |  1100   3900  42900\nTot:  1067   4200  44700\n";
        let b = parse_benchmark(text);
        assert_eq!(b.compress_mips, Some(46500));
        assert_eq!(b.decompress_mips, Some(42900));
        assert_eq!(b.rating_mips, Some(44700));
    }

    #[test]
    fn classifies_password_errors() {
        assert!(matches!(classify_failure(Some(2), "ERROR: x : Cannot open encrypted archive. Wrong password?"), EngineError::WrongPassword));
        assert!(matches!(classify_failure(Some(255), "Enter password:\nBreak signaled"), EngineError::PasswordRequired));
    }
}
