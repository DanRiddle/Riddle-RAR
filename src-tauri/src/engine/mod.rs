//! Archive engine facade. The UI only talks to this module; it decides which
//! backend handles a file, so a backend can be replaced without touching the UI.

pub mod batch;
pub mod content;
pub mod defender;
pub mod model;
pub mod recovery;
pub mod sevenzip;
pub mod space;
pub mod tarball;
pub mod zone;

use model::*;
use std::path::{Path, PathBuf};

pub fn list(archive: &Path, password: Option<&str>) -> EngineResult<Listing> {
    let mut listing = if tarball::detect(archive).is_some() {
        tarball::list(archive)?
    } else {
        sevenzip::list(archive, password)?
    };
    listing.has_recovery = recovery::record_path(archive).is_file();
    Ok(listing)
}

/// Extracts `items` (or everything) into `dest`.
///
/// Returns a warning when something could not be extracted.
///
/// When `base` is set (the folder the user is browsing inside the archive),
/// that prefix is stripped, so extracting `docs/a.txt` while inside `docs`
/// lands as `dest/a.txt`, like WinRAR does.
#[allow(clippy::too_many_arguments)]
pub fn extract(
    archive: &Path,
    dest: &Path,
    items: &[String],
    base: &str,
    password: Option<&str>,
    overwrite: Overwrite,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<Option<String>> {
    let base = clean_path(base);
    check_extract_space(archive, dest, items, password)?;
    std::fs::create_dir_all(dest)?;
    if base.is_empty() {
        return extract_raw(archive, dest, items, password, overwrite, cancel, on_progress);
    }
    let staging = unique_dir(dest, ".riddlerar-staging");
    std::fs::create_dir_all(&staging)?;
    let result = extract_raw(archive, &staging, items, password, Overwrite::Overwrite, cancel, on_progress)
        .and_then(|warning| {
            let inner = tarball::safe_join(&staging, &base)
                .ok_or_else(|| EngineError::Failed("Invalid folder inside the archive.".into()))?;
            if inner.is_dir() {
                for child in std::fs::read_dir(&inner)? {
                    let child = child?;
                    move_merge(&child.path(), &dest.join(child.file_name()), overwrite)?;
                }
            }
            Ok(warning)
        });
    let _ = std::fs::remove_dir_all(&staging);
    result
}

/// Stops an extraction that can't fit before any file is written. The sizes
/// come from the archive's own listing (cheap for 7z, ZIP and RAR; skipped for
/// compressed TAR files, which would have to be read in full to list).
fn check_extract_space(archive: &Path, dest: &Path, items: &[String], password: Option<&str>) -> EngineResult<()> {
    if tarball::detect(archive).is_some() {
        return Ok(());
    }
    let Ok(listing) = sevenzip::list(archive, password) else {
        return Ok(()); // The extraction itself reports why the archive can't be read.
    };
    let wanted = |path: &str| {
        items.is_empty()
            || items.iter().any(|i| {
                let i = clean_path(i);
                path == i || path.strip_prefix(i.as_str()).is_some_and(|rest| rest.starts_with('/'))
            })
    };
    let needed: u64 = listing.entries.iter().filter(|e| !e.is_dir && wanted(&e.path)).map(|e| e.size).sum();
    space::ensure(dest, needed)
}

pub fn join_warnings(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(a), Some(b)) => Some(format!("{a} {b}")),
        (a, b) => a.or(b),
    }
}

fn extract_raw(
    archive: &Path,
    dest: &Path,
    items: &[String],
    password: Option<&str>,
    overwrite: Overwrite,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<Option<String>> {
    if tarball::detect(archive).is_some() {
        tarball::extract(archive, dest, items, overwrite, cancel, on_progress)
    } else {
        sevenzip::extract(archive, dest, items, password, overwrite, cancel, on_progress).map(|()| None)
    }
}

fn unique_dir(parent: &Path, prefix: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    parent.join(format!("{prefix}-{}-{stamp}", std::process::id()))
}

/// Moves `src` to `dst`, merging folders and applying the overwrite rule to files.
fn move_merge(src: &Path, dst: &Path, overwrite: Overwrite) -> EngineResult<()> {
    if src.is_dir() {
        if dst.is_file() {
            return Err(EngineError::Failed(format!("{} already exists as a file.", dst.display())));
        }
        if !dst.exists() {
            if std::fs::rename(src, dst).is_ok() {
                return Ok(());
            }
            std::fs::create_dir_all(dst)?;
        }
        for child in std::fs::read_dir(src)? {
            let child = child?;
            move_merge(&child.path(), &dst.join(child.file_name()), overwrite)?;
        }
        return Ok(());
    }
    let target = if dst.exists() {
        match overwrite {
            Overwrite::Skip => return Ok(()),
            Overwrite::Rename => tarball::free_name(dst),
            Overwrite::Overwrite => {
                std::fs::remove_file(dst)?;
                dst.to_path_buf()
            }
        }
    } else {
        dst.to_path_buf()
    };
    if std::fs::rename(src, &target).is_err() {
        std::fs::copy(src, &target)?;
        std::fs::remove_file(src)?;
    }
    Ok(())
}

pub fn test(archive: &Path, password: Option<&str>, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<()> {
    if tarball::detect(archive).is_some() {
        // Reading every entry through the decoder verifies the compressed stream.
        let tmp = unique_dir(&std::env::temp_dir(), "riddlerar-test");
        let r = tarball::extract(archive, &tmp, &[], Overwrite::Overwrite, cancel, on_progress);
        let _ = std::fs::remove_dir_all(&tmp);
        r.map(|_| ())
    } else {
        sevenzip::test(archive, password, cancel, on_progress)
    }
}

/// Finds which of `candidates` opens `archive`.
///
/// Returns `Ok(None)` when the archive needs no password, `Ok(Some(i))` with
/// the index of the first password that works, or `PasswordRequired` when
/// none does. Archives with encrypted names are checked by listing; others by
/// testing their smallest encrypted file, which is quick even for big archives.
pub fn find_password(archive: &Path, candidates: &[String], cancel: &CancelToken) -> EngineResult<Option<usize>> {
    if tarball::detect(archive).is_some() {
        return Ok(None);
    }
    let probe = match sevenzip::list(archive, None) {
        Ok(listing) => {
            let smallest = listing
                .entries
                .iter()
                .filter(|e| e.encrypted && !e.is_dir)
                .min_by_key(|e| e.size)
                .map(|e| e.path.clone());
            match smallest {
                Some(p) => Some(p),
                None => return Ok(None),
            }
        }
        Err(EngineError::PasswordRequired) | Err(EngineError::WrongPassword) => None,
        Err(e) => return Err(e),
    };
    for (i, pw) in candidates.iter().enumerate() {
        cancel.check()?;
        if pw.is_empty() {
            continue;
        }
        let ok = match &probe {
            None => sevenzip::list(archive, Some(pw)).is_ok(),
            Some(entry) => sevenzip::test_items(archive, std::slice::from_ref(entry), Some(pw), cancel, &mut |_| {}).is_ok(),
        };
        if ok {
            return Ok(Some(i));
        }
    }
    Err(EngineError::PasswordRequired)
}

#[derive(Clone, Copy)]
pub struct CreateRequest<'a> {
    pub dest: &'a Path,
    pub sources: &'a [PathBuf],
    pub format: CreateFormat,
    pub level: Level,
    pub password: Option<&'a str>,
    pub encrypt_names: bool,
    pub volume_size: Option<u64>,
    pub sfx: bool,
}

pub fn create(req: &CreateRequest, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<Option<String>> {
    if req.sources.is_empty() {
        return Err(EngineError::Failed("Nothing to add.".into()));
    }
    let codec = tarball::Codec::from_format(req.format);
    if codec.is_some() && req.password.is_some_and(|p| !p.is_empty()) {
        return Err(EngineError::Unsupported("Compressed TAR archives cannot be password protected. Use 7z or ZIP.".into()));
    }
    let volume = req.volume_size.filter(|v| *v > 0);
    // Checked before anything is written or cleaned up, so the parts of an
    // older archive are never touched.
    if volume.is_some() {
        if let Some(old) = space::parts_of(req.dest).first() {
            return Err(EngineError::Failed(format!(
                "{} already exists. Delete or rename the old parts first.",
                old.display()
            )));
        }
    }
    if let Some(parent) = req.dest.parent() {
        std::fs::create_dir_all(parent)?;
        // Cutting an archive into parts needs room for one part more.
        let least = space::least_archive_size(space::measure(req.sources), req.level);
        space::ensure(parent, least + volume.unwrap_or(0).min(least))?;
    }
    // Replacing an archive: build the new one beside it and swap only when it
    // is complete, so a cancel or failure never costs the old one.
    let replacing = volume.is_none() && req.dest.is_file();
    let building = if replacing { replacement_path(req.dest) } else { req.dest.to_path_buf() };
    let _ = std::fs::remove_file(&building);
    let job = CreateRequest { dest: &building, ..*req };
    let result = match codec {
        Some(codec) => tarball::create(job.dest, job.sources, codec, job.level, cancel, on_progress),
        None => create_7z(&job, cancel, on_progress),
    };
    if result.is_err() {
        // Cancelled or failed: don't leave a half-written archive or parts behind.
        // Without splitting, numbered parts belong to another archive.
        let _ = std::fs::remove_file(&building);
        if volume.is_some() {
            for part in space::parts_of(&building) {
                let _ = std::fs::remove_file(part);
            }
        }
        let _ = std::fs::remove_file(with_suffix(&building, ".tmp"));
        return result;
    }
    if replacing {
        // The new archive is complete; if the old one can't be removed (open in
        // another program), keep the new one under its own name.
        if let Err(e) = std::fs::remove_file(req.dest).and_then(|()| std::fs::rename(&building, req.dest)) {
            return Err(EngineError::Failed(format!(
                "The new archive is ready, but {} couldn't be replaced ({e}). It may be open in another program. The new archive was saved as {}.",
                req.dest.display(),
                building.display()
            )));
        }
    }
    // A recovery file next to a replaced archive belongs to the old one.
    recovery::discard(req.dest);
    result
}

/// `photos.zip` is rebuilt as `photos.riddlerar-new.zip`: same folder (so the
/// final rename is instant), same extension (7-Zip's self-extractor and the
/// TAR codecs go by it).
fn replacement_path(dest: &Path) -> PathBuf {
    let name = dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let new_name = match name.split_once('.') {
        Some((stem, ext)) => format!("{stem}.riddlerar-new.{ext}"),
        None => format!("{name}.riddlerar-new"),
    };
    dest.with_file_name(new_name)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

fn create_7z(req: &CreateRequest, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<Option<String>> {
    let (cwd, names) = relative_sources(req.sources);
    let args = sevenzip::CreateArgs {
        sfx: req.sfx,
        format: req.format,
        level: req.level,
        password: req.password,
        encrypt_names: req.encrypt_names,
        volume_size: req.volume_size,
    };
    create_planned(req, &cwd, &names, &args, cancel, on_progress)
}

/// Below this much already-compressed data a second pass isn't worth it.
const SPLIT_MIN_BYTES: u64 = 16 * 1024 * 1024;

/// Videos, photos, music and archives barely shrink but take most of the
/// time to compress. So compress everything else first, then add those files
/// stored as they are.
fn create_planned(
    req: &CreateRequest,
    cwd: &Path,
    names: &[String],
    args: &sevenzip::CreateArgs,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<Option<String>> {
    // Two passes need a format with levels, and sources named relative to one folder.
    let same_folder = req.sources.iter().all(|s| s.parent() == Some(cwd));
    if !same_folder {
        return sevenzip::add(req.dest, cwd, names, args, cancel, on_progress).map(|()| None);
    }
    // The plan lists every file, so the finished archive can be checked
    // against it: 7-Zip skips a locked file or a folder it can't open with
    // only a warning.
    let plan = content::split(cwd, names, cancel)?;
    let check = |archive: &Path| check_complete(archive, cwd, &plan, args.password);
    let can_split = matches!(req.format, CreateFormat::SevenZ | CreateFormat::Zip) && req.level != Level::Store;
    if !can_split || plan.stored_bytes < SPLIT_MIN_BYTES {
        let total = plan.stored_bytes + plan.other_bytes;
        let mut progress = |p: Progress| on_progress(with_bytes(p, total));
        sevenzip::add(req.dest, cwd, names, args, cancel, &mut progress)?;
        // A split archive is read from its first part.
        let first = if req.volume_size.is_some_and(|v| v > 0) { volume_path(req.dest, 1) } else { req.dest.to_path_buf() };
        return check(&first);
    }
    let Some(size) = req.volume_size.filter(|v| *v > 0) else {
        two_passes(req.dest, cwd, names, args, &plan, cancel, on_progress)?;
        return check(req.dest);
    };
    // 7-Zip can't update a split archive, so make one file and cut it up.
    let whole = with_suffix(req.dest, ".partial");
    let _ = std::fs::remove_file(&whole);
    let one = sevenzip::CreateArgs { volume_size: None, ..*args };
    let result = (|| {
        let mut progress = |p: Progress| on_progress(Progress { percent: p.percent * 0.6, ..p });
        two_passes(&whole, cwd, names, &one, &plan, cancel, &mut progress)?;
        let warning = check(&whole)?;
        let mut progress = |p: Progress| on_progress(Progress { percent: 60.0 + p.percent * 0.4, ..p });
        cut_into_volumes(&whole, req.dest, size, cancel, &mut progress)?;
        Ok(warning)
    })();
    let _ = std::fs::remove_file(&whole);
    let _ = std::fs::remove_file(with_suffix(&whole, ".tmp"));
    result
}

fn with_bytes(p: Progress, total: u64) -> Progress {
    Progress { bytes: Some((f64::from(p.percent) / 100.0 * total as f64) as u64), ..p }
}

/// `photos.7z` part 2 is `photos.7z.002`.
pub fn volume_path(dest: &Path, number: u64) -> PathBuf {
    with_suffix(dest, &format!(".{number:03}"))
}

/// Cuts `whole` into parts of `size` bytes, the same plain split 7-Zip makes.
/// Works from the end and shortens the file as it goes, so it needs free
/// space for one extra part only, and the first part is never copied.
fn cut_into_volumes(whole: &Path, dest: &Path, size: u64, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<()> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let total = std::fs::metadata(whole)?.len();
    let parts = total.div_ceil(size).max(1);
    let mut made: Vec<PathBuf> = Vec::new();
    let result = (|| -> EngineResult<()> {
        let mut src = std::fs::OpenOptions::new().read(true).write(true).open(whole)?;
        let mut buf = vec![0u8; 1 << 20];
        let mut copied = 0u64;
        for n in (2..=parts).rev() {
            let start = (n - 1) * size;
            let path = volume_path(dest, n);
            let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| {
                EngineError::Failed(format!("Couldn't write {}: {e}", path.display()))
            })?;
            made.push(path);
            src.seek(SeekFrom::Start(start))?;
            loop {
                cancel.check()?;
                let got = src.read(&mut buf)?;
                if got == 0 {
                    break;
                }
                out.write_all(&buf[..got])?;
                copied += got as u64;
                on_progress(Progress {
                    percent: copied as f32 / total as f32 * 100.0,
                    current: Some(format!("Splitting into {parts} parts")),
                    bytes: None,
                });
            }
            out.flush()?;
            src.set_len(start)?;
        }
        drop(src);
        std::fs::rename(whole, volume_path(dest, 1))?;
        Ok(())
    })();
    if result.is_err() {
        for p in made {
            let _ = std::fs::remove_file(p);
        }
    }
    result
}

/// Compresses `plan.others` and stores `plan.stored` in one archive, which may
/// already exist.
fn two_passes(
    dest: &Path,
    cwd: &Path,
    names: &[String],
    args: &sevenzip::CreateArgs,
    plan: &content::Split,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<()> {
    // Compressing is slower per byte than storing; weigh the passes for a
    // smoother progress bar.
    let work_first = plan.other_bytes as f32 * 4.0;
    let first_share = if plan.others.is_empty() { 0.0 } else { work_first / (work_first + plan.stored_bytes as f32) };
    // Both passes name the stored files exactly, one path per line. Wildcards
    // such as "*.zip" would also match a folder called "old backup.zip" and
    // silently leave out everything inside it.
    let list = sevenzip::ListFile::new(plan.stored.iter().map(String::as_str))?;
    if !plan.others.is_empty() {
        let mut progress = |p: Progress| {
            let p = with_bytes(p, plan.other_bytes);
            on_progress(Progress { percent: p.percent * first_share, ..p })
        };
        let exclude = ["-scsUTF-8".to_string(), format!("-x@{}", list.path().display())];
        sevenzip::add_with(dest, cwd, names, args, &exclude, cancel, &mut progress)?;
    }
    cancel.check()?;
    // The first pass already put the self-extractor in front.
    let sfx = args.sfx && plan.others.is_empty();
    let stored = sevenzip::CreateArgs { level: Level::Store, sfx, ..*args };
    let mut progress = |p: Progress| {
        let bytes = with_bytes(p.clone(), plan.stored_bytes).bytes.map(|b| b + plan.other_bytes);
        on_progress(Progress { percent: first_share * 100.0 + p.percent * (1.0 - first_share), current: p.current, bytes })
    };
    sevenzip::add_list(dest, cwd, list.path(), &stored, cancel, &mut progress)
}

/// The first few names, for a message: `"a", "b", "c", and 5 more`.
fn name_some<S: AsRef<str>>(files: &[S]) -> String {
    let mut names: Vec<String> = files.iter().take(3).map(|p| format!("\"{}\"", p.as_ref())).collect();
    if files.len() > 3 {
        names.push(format!("and {} more", files.len() - 3));
    }
    names.join(", ")
}

/// Never report success for an archive that is missing files. Files that
/// were deleted or moved while the job ran (such as a download's temporary
/// file) only give a warning: the archive has everything that still exists.
fn check_complete(archive: &Path, cwd: &Path, plan: &content::Split, password: Option<&str>) -> EngineResult<Option<String>> {
    let listing = sevenzip::list(archive, password)?;
    let have: std::collections::HashSet<String> =
        listing.entries.iter().filter(|e| !e.is_dir).map(|e| e.path.to_lowercase()).collect();
    let missing: Vec<&String> =
        plan.stored.iter().chain(&plan.others).filter(|p| !have.contains(&clean_path(p).to_lowercase())).collect();
    let (gone, mut unreadable): (Vec<&String>, Vec<&String>) = missing.into_iter().partition(|p| !cwd.join(p).exists());
    unreadable.extend(plan.unreadable.iter());
    if !unreadable.is_empty() {
        return Err(EngineError::Failed(format!(
            "{} of the selected files could not be added, so the archive was not kept: {}. Check that these files can be opened (not in use by another program, not blocked by antivirus) and try again.",
            unreadable.len(),
            name_some(&unreadable)
        )));
    }
    Ok((!gone.is_empty()).then(|| {
        format!(
            "{} {} deleted or moved while the archive was being made, so {} not in it: {}. Everything else was added.",
            gone.len(),
            if gone.len() == 1 { "file was" } else { "files were" },
            if gone.len() == 1 { "it is" } else { "they are" },
            name_some(&gone)
        )
    }))
}

/// Sources that share a parent folder are passed by name from that folder, so
/// the archive stores `photos/...` rather than full paths.
fn relative_sources(sources: &[PathBuf]) -> (PathBuf, Vec<String>) {
    let parent = sources[0].parent().map(Path::to_path_buf).unwrap_or_default();
    if sources.iter().all(|s| s.parent() == Some(parent.as_path())) {
        let names = sources
            .iter()
            .filter_map(|s| s.file_name().map(|n| n.to_string_lossy().to_string()))
            .collect();
        (parent, names)
    } else {
        (parent, sources.iter().map(|s| s.to_string_lossy().to_string()).collect())
    }
}

fn format_of(archive: &Path) -> EngineResult<CreateFormat> {
    let name = archive.to_string_lossy().to_lowercase();
    if name.ends_with(".7z") {
        Ok(CreateFormat::SevenZ)
    } else if name.ends_with(".zip") {
        Ok(CreateFormat::Zip)
    } else if name.ends_with(".tar") {
        Ok(CreateFormat::Tar)
    } else {
        Err(EngineError::Unsupported(
            "Files can only be added to 7z, ZIP and TAR archives. Create a new archive instead.".into(),
        ))
    }
}

/// Adds files or folders to an existing archive, inside folder `inside`.
#[allow(clippy::too_many_arguments)]
pub fn add_to(
    archive: &Path,
    sources: &[PathBuf],
    inside: &str,
    level: Level,
    password: Option<&str>,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<Option<String>> {
    if sources.is_empty() {
        return Err(EngineError::Failed("Nothing to add.".into()));
    }
    // 7-Zip writes the changed archive to "<name>.tmp" first. A cancelled job
    // would leave that copy behind.
    let tmp = with_suffix(archive, ".tmp");
    let had_tmp = tmp.exists();
    let result = add_files(archive, sources, inside, level, password, cancel, on_progress);
    if result.is_err() && !had_tmp {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn add_files(
    archive: &Path,
    sources: &[PathBuf],
    inside: &str,
    level: Level,
    password: Option<&str>,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<Option<String>> {
    let format = format_of(archive)?;
    if format != CreateFormat::Tar {
        check_password(archive, password, cancel)?;
    }
    let args = sevenzip::CreateArgs { sfx: false, format, level, password, encrypt_names: false, volume_size: None };
    let inside = clean_path(inside);
    if inside.is_empty() {
        let (cwd, names) = relative_sources(sources);
        return add_planned(archive, &cwd, &names, &args, cancel, on_progress);
    }
    // 7-Zip stores paths relative to its working folder, so build the target
    // folder structure in a staging area (hard links, so no data is copied on
    // the same drive) and add its top folder.
    let staging = unique_dir(&staging_parent(&sources[0]), ".riddlerar-add");
    let result = (|| {
        let target = tarball::safe_join(&staging, &inside)
            .ok_or_else(|| EngineError::Failed("Invalid folder inside the archive.".into()))?;
        std::fs::create_dir_all(&target)?;
        for s in sources {
            let name = s.file_name().ok_or_else(|| EngineError::Failed("Invalid source".into()))?;
            link_or_copy(s, &target.join(name))?;
        }
        let top = inside.split('/').next().unwrap_or(&inside).to_string();
        add_planned(archive, &staging, &[top], &args, cancel, on_progress)
    })();
    let _ = std::fs::remove_dir_all(&staging);
    result
}

/// 7-Zip adds files to a locked archive without a password, or with a different
/// one, and says nothing. Make sure the archive's own password is used.
fn check_password(archive: &Path, password: Option<&str>, cancel: &CancelToken) -> EngineResult<()> {
    let given: Vec<String> = password.filter(|p| !p.is_empty()).map(String::from).into_iter().collect();
    match find_password(archive, &given, cancel) {
        Err(EngineError::PasswordRequired) if !given.is_empty() => Err(EngineError::WrongPassword),
        other => other.map(|_| ()),
    }
}

/// Hard links only work within one drive. When the files are on another drive
/// than the temp folder, stage next to them so big files aren't copied.
fn staging_parent(source: &Path) -> PathBuf {
    let temp = std::env::temp_dir();
    let Some(parent) = source.parent() else { return temp };
    if parent.components().next() == temp.components().next() {
        return temp;
    }
    let probe = unique_dir(parent, ".riddlerar-probe");
    if std::fs::create_dir(&probe).is_ok() {
        let _ = std::fs::remove_dir(&probe);
        parent.to_path_buf()
    } else {
        temp
    }
}

/// Like [`create_planned`], for an archive that already has files in it.
fn add_planned(
    archive: &Path,
    cwd: &Path,
    names: &[String],
    args: &sevenzip::CreateArgs,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<Option<String>> {
    if !names.iter().all(|n| Path::new(n).is_relative()) {
        return sevenzip::add(archive, cwd, names, args, cancel, on_progress).map(|()| None);
    }
    let plan = content::split(cwd, names, cancel)?;
    let can_split = matches!(args.format, CreateFormat::SevenZ | CreateFormat::Zip) && args.level != Level::Store;
    // Every pass copies the whole archive, so with a mix of files a second
    // pass into a huge archive would cost more than it saves.
    let current = std::fs::metadata(archive).map(|m| m.len()).unwrap_or(0);
    let worth_it = plan.others.is_empty() || current < plan.stored_bytes.saturating_mul(4);
    if !can_split || plan.stored_bytes < SPLIT_MIN_BYTES || !worth_it {
        let total = plan.stored_bytes + plan.other_bytes;
        let mut progress = |p: Progress| on_progress(with_bytes(p, total));
        sevenzip::add(archive, cwd, names, args, cancel, &mut progress)?;
        return check_complete(archive, cwd, &plan, args.password);
    }
    two_passes(archive, cwd, names, args, &plan, cancel, on_progress)?;
    check_complete(archive, cwd, &plan, args.password)
}

fn link_or_copy(src: &Path, dst: &Path) -> EngineResult<()> {
    if src.is_dir() {
        std::fs::create_dir_all(dst)?;
        for child in std::fs::read_dir(src)? {
            let child = child?;
            link_or_copy(&child.path(), &dst.join(child.file_name()))?;
        }
        Ok(())
    } else {
        if std::fs::hard_link(src, dst).is_err() {
            std::fs::copy(src, dst)?;
        }
        Ok(())
    }
}

pub fn delete(archive: &Path, items: &[String], password: Option<&str>, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<()> {
    format_of(archive)?;
    sevenzip::delete(archive, items, password, cancel, on_progress)
}

/// Renames one entry (file or folder) inside a 7z, ZIP or TAR archive.
/// Returns an error if the new name is taken.
pub fn rename_entry(
    archive: &Path,
    listing: &[Entry],
    from: &str,
    new_name: &str,
    password: Option<&str>,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<()> {
    format_of(archive)?;
    let from = clean_path(from);
    if new_name.is_empty() || new_name.contains('/') || new_name.contains('\\') {
        return Err(EngineError::Failed("A name can't be empty or contain slashes.".into()));
    }
    let parent = match from.rfind('/') {
        Some(i) => &from[..i + 1],
        None => "",
    };
    let to = format!("{parent}{new_name}");
    if listing.iter().any(|e| e.path == to) {
        return Err(EngineError::Failed(format!("Something named \"{new_name}\" already exists here.")));
    }
    let prefix = format!("{from}/");
    let pairs: Vec<(String, String)> = listing
        .iter()
        .filter(|e| e.path == from || e.path.starts_with(&prefix))
        .map(|e| (e.path.clone(), format!("{to}{}", &e.path[from.len()..])))
        .collect();
    if pairs.is_empty() {
        return Err(EngineError::Failed("That item is no longer in the archive.".into()));
    }
    sevenzip::rename(archive, &pairs, password, cancel, on_progress)
}

/// Re-packs an archive in another format, for example RAR to 7z or ZIP.
/// Returns the new archive's path (never overwrites an existing file).
#[allow(clippy::too_many_arguments)]
pub fn convert(
    archive: &Path,
    format: CreateFormat,
    level: Level,
    password: Option<&str>,
    new_password: Option<&str>,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<PathBuf> {
    let parent = archive.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = archive_stem(archive);
    let mut dest = parent.join(format!("{stem}.{}", format.extension()));
    let mut n = 2;
    while dest.exists() {
        dest = parent.join(format!("{stem} ({n}).{}", format.extension()));
        n += 1;
    }
    let tmp = unique_dir(&std::env::temp_dir(), "riddlerar-convert");
    let result = (|| {
        extract_raw(archive, &tmp, &[], password, Overwrite::Overwrite, cancel, &mut |p: Progress| {
            on_progress(Progress { percent: p.percent * 0.5, current: p.current, bytes: None })
        })?;
        let mut sources: Vec<PathBuf> = std::fs::read_dir(&tmp)?.filter_map(Result::ok).map(|e| e.path()).collect();
        sources.sort();
        if sources.is_empty() {
            return Err(EngineError::Failed("The archive is empty, so there is nothing to convert.".into()));
        }
        let req = CreateRequest {
            dest: &dest,
            sources: &sources,
            format,
            level,
            password: new_password,
            encrypt_names: new_password.is_some() && format == CreateFormat::SevenZ,
            volume_size: None,
            sfx: false,
        };
        create(&req, cancel, &mut |p: Progress| on_progress(Progress { percent: 50.0 + p.percent * 0.5, current: p.current, bytes: None }))
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    result.map(|_| {
        zone::copy(archive, &dest);
        dest
    })
}

/// Turns an existing 7z archive into a self-extracting .exe by putting the
/// 7-Zip SFX module in front of it (this is exactly what an SFX file is).
pub fn make_sfx(archive: &Path, module: &Path) -> EngineResult<PathBuf> {
    let name = archive.to_string_lossy().to_lowercase();
    if !name.ends_with(".7z") {
        return Err(EngineError::Unsupported(
            "Only 7z archives can become self-extracting. Convert it to 7z first.".into(),
        ));
    }
    let parent = archive.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = archive_stem(archive);
    let mut dest = parent.join(format!("{stem}.exe"));
    let mut n = 2;
    while dest.exists() {
        dest = parent.join(format!("{stem} ({n}).exe"));
        n += 1;
    }
    let tmp = dest.with_extension("exe.partial");
    let result = (|| -> EngineResult<()> {
        let mut out = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        std::io::copy(&mut std::fs::File::open(module)?, &mut out)?;
        std::io::copy(&mut std::fs::File::open(archive)?, &mut out)?;
        std::io::Write::flush(&mut out)?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            std::fs::rename(&tmp, &dest)?;
            zone::copy(archive, &dest);
            Ok(dest)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Checksums {
    pub path: String,
    pub size: u64,
    pub crc32: String,
    pub sha256: String,
}

/// CRC32 and SHA-256 of a file on disk, read once.
pub fn checksum(path: &Path, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<Checksums> {
    use sha2::Digest;
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let size = f.metadata()?.len();
    let mut crc = crc32fast::Hasher::new();
    let mut sha = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut done = 0u64;
    loop {
        cancel.check()?;
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        crc.update(&buf[..n]);
        sha.update(&buf[..n]);
        done += n as u64;
        on_progress(Progress { percent: done as f32 / size.max(1) as f32 * 100.0, current: None, bytes: None });
    }
    Ok(Checksums {
        path: path.to_string_lossy().to_string(),
        size,
        crc32: format!("{:08X}", crc.finalize()),
        sha256: sha.finalize().iter().map(|b| format!("{b:02x}")).collect(),
    })
}

/// Folder WinRAR-style "Extract to <name>\" would use, but smarter: when the
/// archive already holds a single top folder, extract next to the archive so
/// you never get `name/name/...`.
pub fn smart_target(archive: &Path, single_root: bool) -> PathBuf {
    let parent = archive.parent().map(Path::to_path_buf).unwrap_or_default();
    if single_root {
        return parent;
    }
    parent.join(archive_stem(archive))
}

pub fn archive_stem(archive: &Path) -> String {
    let name = archive.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let lower = name.to_lowercase();
    for ext in [
        ".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst", ".tar.zstd", ".7z.001", ".zip.001", ".part1.rar", ".part01.rar",
    ] {
        if lower.ends_with(ext) {
            return name[..name.len() - ext.len()].to_string();
        }
    }
    match name.rfind('.') {
        Some(i) if i > 0 => name[..i].to_string(),
        _ => format!("{name} files"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stems() {
        assert_eq!(archive_stem(Path::new("/a/photos.tar.gz")), "photos");
        assert_eq!(archive_stem(Path::new("/a/Game.part1.rar")), "Game");
        assert_eq!(archive_stem(Path::new("/a/x.zip")), "x");
    }

    #[test]
    fn smart_target_avoids_double_folder() {
        assert_eq!(smart_target(Path::new("/d/x.zip"), true), Path::new("/d"));
        assert_eq!(smart_target(Path::new("/d/x.zip"), false), Path::new("/d/x"));
    }

    /// An archive with unreadable data after it, or one cut short, still
    /// opens, with a warning saying files may be missing.
    #[test]
    fn incomplete_archives_open_with_a_warning() {
        if sevenzip::engine().is_err() {
            eprintln!("7-Zip not found, skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        for i in 0..4 {
            std::fs::write(src.join(format!("f{i}.bin")), vec![i as u8; 300_000]).unwrap();
        }
        let good = dir.path().join("good.zip");
        let sources = vec![src.clone()];
        let req = CreateRequest {
            dest: &good,
            sources: &sources,
            format: CreateFormat::Zip,
            level: Level::Store,
            password: None,
            encrypt_names: false,
            volume_size: None,
            sfx: false,
        };
        create(&req, &CancelToken::default(), &mut |_| {}).unwrap();
        let bytes = std::fs::read(&good).unwrap();
        assert!(list(&good, None).unwrap().problems.is_empty());

        let padded = dir.path().join("padded.zip");
        let mut p = bytes.clone();
        p.extend_from_slice(&vec![0u8; 2_000_000]);
        std::fs::write(&padded, p).unwrap();
        let l = list(&padded, None).unwrap();
        assert_eq!(l.problems.len(), 1, "{:?}", l.problems);
        assert!(l.problems[0].contains("can't be read"), "{:?}", l.problems);

        let report = batch::test_many(&[good.clone(), padded.clone()], &[], &CancelToken::default(), &mut |_| {}).unwrap();
        assert!(report.items[0].warning.is_none() && report.items[1].ok && report.items[1].warning.is_some(), "{report:?}");
        let to = batch::BatchDest::Into(dir.path().join("batch-out"));
        let report = batch::extract_many(std::slice::from_ref(&padded), &to, Overwrite::Overwrite, &[], &CancelToken::default(), &mut |_| {}).unwrap();
        assert!(report.items[0].warning.is_some(), "{report:?}");

        let cut = dir.path().join("cut.zip");
        std::fs::write(&cut, &bytes[..bytes.len() * 2 / 3]).unwrap();
        let l = list(&cut, None).unwrap();
        assert!(!l.entries.is_empty());
        assert!(l.problems.iter().any(|p| p.contains("ends too early")), "{:?}", l.problems);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_read_stops_the_job() {
        use std::os::unix::fs::PermissionsExt;
        if sevenzip::engine().is_err() || unsafe { libc::geteuid() } == 0 {
            eprintln!("7-Zip not found or running as root, skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(src.join("blocked")).unwrap();
        std::fs::write(src.join("ok.txt"), "ok").unwrap();
        std::fs::write(src.join("blocked/secret.txt"), "x").unwrap();
        std::fs::set_permissions(src.join("blocked"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let arc = dir.path().join("a.zip");
        let sources = vec![src.clone()];
        let req = CreateRequest {
            dest: &arc,
            sources: &sources,
            format: CreateFormat::Zip,
            level: Level::Fast,
            password: None,
            encrypt_names: false,
            volume_size: None,
            sfx: false,
        };
        let err = create(&req, &CancelToken::default(), &mut |_| {}).unwrap_err().to_string();
        std::fs::set_permissions(src.join("blocked"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(err.contains("blocked"), "{err}");
        assert!(!arc.exists());
    }

    #[test]
    fn replacing_keeps_the_old_archive_until_the_new_one_is_done() {
        if sevenzip::engine().is_err() {
            eprintln!("7-Zip not found, skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("new.txt"), "new").unwrap();
        let arc = dir.path().join("my.data.7z");
        std::fs::write(&arc, b"old archive").unwrap();
        let sources = vec![src.clone()];
        let mut req = CreateRequest {
            dest: &arc,
            sources: &sources,
            format: CreateFormat::SevenZ,
            level: Level::Fast,
            password: None,
            encrypt_names: false,
            volume_size: None,
            sfx: false,
        };
        // Cancelled: the old archive is untouched and nothing is left over.
        let cancel = CancelToken::default();
        cancel.cancel();
        assert!(create(&req, &cancel, &mut |_| {}).is_err());
        assert_eq!(std::fs::read(&arc).unwrap(), b"old archive");
        assert!(!replacement_path(&arc).exists());
        assert_eq!(replacement_path(&arc).file_name().unwrap(), "my.riddlerar-new.data.7z");
        // Finished: the new archive takes the old one's place.
        req.level = Level::Balanced;
        create(&req, &CancelToken::default(), &mut |_| {}).unwrap();
        assert!(list(&arc, None).unwrap().entries.iter().any(|e| e.path == "src/new.txt"));
        assert!(!replacement_path(&arc).exists());
    }

    #[test]
    fn vanished_files_warn_and_unreadable_files_fail() {
        if sevenzip::engine().is_err() {
            eprintln!("7-Zip not found, skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("src");
        std::fs::create_dir_all(cwd.join("f")).unwrap();
        std::fs::write(cwd.join("f/a.txt"), "a").unwrap();
        let arc = dir.path().join("a.7z");
        let args = sevenzip::CreateArgs {
            sfx: false,
            format: CreateFormat::SevenZ,
            level: Level::Fast,
            password: None,
            encrypt_names: false,
            volume_size: None,
        };
        sevenzip::add(&arc, &cwd, &["f".to_string()], &args, &CancelToken::default(), &mut |_| {}).unwrap();
        // A download's temporary file that was counted, then disappeared.
        let plan = content::Split { others: vec!["f/a.txt".into(), "f/download.tmp".into()], ..Default::default() };
        let warning = check_complete(&arc, &cwd, &plan, None).unwrap().expect("a warning");
        assert!(warning.contains("download.tmp"), "{warning}");
        // A file that is still there but didn't get in stops the job.
        std::fs::write(cwd.join("f/download.tmp"), "x").unwrap();
        let err = check_complete(&arc, &cwd, &plan, None).unwrap_err().to_string();
        assert!(err.contains("download.tmp") && err.contains("not kept"), "{err}");
        let all = content::Split { others: vec!["f/a.txt".into()], ..Default::default() };
        assert_eq!(check_complete(&arc, &cwd, &all, None).unwrap(), None);
    }

    /// Videos are stored, text is compressed, and every file arrives.
    #[test]
    fn media_is_stored_and_the_rest_compressed() {
        if sevenzip::engine().is_err() {
            eprintln!("7-Zip not found, skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("Vids");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        // Pseudo-random bytes, like real video: they don't compress.
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        let noise: Vec<u8> = (0..20 * 1024 * 1024)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        std::fs::write(src.join("sub/Clip.MP4"), &noise).unwrap();
        std::fs::write(src.join("notes.txt"), "hello ".repeat(10_000)).unwrap();
        // A folder named like an archive must not be skipped with its contents.
        std::fs::create_dir_all(src.join("old backup.zip/inner")).unwrap();
        std::fs::write(src.join("old backup.zip/inner/readme.txt"), "keep me").unwrap();
        std::fs::write(src.join("app.ts"), "export const x = 1;\n".repeat(500)).unwrap();
        let cancel = CancelToken::default();
        for (format, ext) in [(CreateFormat::SevenZ, "7z"), (CreateFormat::Zip, "zip")] {
            let arc = dir.path().join(format!("v.{ext}"));
            let sources = vec![src.clone()];
            let req = CreateRequest {
                dest: &arc,
                sources: &sources,
                format,
                level: Level::Balanced,
                password: Some("pw"),
                encrypt_names: true,
                volume_size: None,
                sfx: false,
            };
            let mut last = 0.0f32;
            create(&req, &cancel, &mut |p| last = last.max(p.percent)).unwrap();
            assert!(last <= 100.0);
            let listing = list(&arc, Some("pw")).unwrap();
            let get = |p: &str| listing.entries.iter().find(|e| e.path == p).unwrap_or_else(|| panic!("{p} missing in {ext}"));
            let clip = get("Vids/sub/Clip.MP4");
            let notes = get("Vids/notes.txt");
            get("Vids/old backup.zip/inner/readme.txt");
            get("Vids/app.ts");
            let m = |e: &Entry| e.method.clone().unwrap_or_default();
            assert!(m(clip).contains("Copy") || m(clip).contains("Store"), "{ext}: clip method {}", m(clip));
            assert!(!m(notes).contains("Copy") && !m(notes).contains("Store"), "{ext}: notes method {}", m(notes));
            if format == CreateFormat::SevenZ {
                // Names stay hidden after the second pass.
                assert!(matches!(list(&arc, None), Err(EngineError::PasswordRequired)));
            }
            let out = dir.path().join(format!("out-{ext}"));
            extract(&arc, &out, &[], "", Some("pw"), Overwrite::Overwrite, &cancel, &mut |_| {}).unwrap();
            assert_eq!(std::fs::read(out.join("Vids/sub/Clip.MP4")).unwrap(), noise);
        }
    }

    /// A folder with a 20 MB "video", text, a folder named like an archive,
    /// a Persian name and TypeScript code. Returns the folder and the video data.
    fn mixed_folder(dir: &Path) -> (PathBuf, Vec<u8>) {
        let src = dir.join("Mixed");
        std::fs::create_dir_all(src.join("old backup.zip")).unwrap();
        std::fs::create_dir_all(src.join("empty")).unwrap();
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        let noise: Vec<u8> = (0..20 * 1024 * 1024)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        std::fs::write(src.join("clip.mp4"), &noise).unwrap();
        std::fs::write(src.join("game.pak"), &noise[..6 * 1024 * 1024]).unwrap();
        std::fs::write(src.join("old backup.zip/letter.txt"), "letter ".repeat(1000)).unwrap();
        std::fs::write(src.join("\u{641}\u{6cc}\u{644}\u{645}.txt"), "persian ".repeat(1000)).unwrap();
        std::fs::write(src.join("main.ts"), "const a = 1;\n".repeat(5000)).unwrap();
        (src, noise)
    }

    fn assert_mixed_arrived(out: &Path, noise: &[u8]) {
        assert!(std::fs::read(out.join("clip.mp4")).unwrap() == noise);
        assert!(std::fs::read(out.join("game.pak")).unwrap() == noise[..6 * 1024 * 1024]);
        assert_eq!(std::fs::read_to_string(out.join("old backup.zip/letter.txt")).unwrap(), "letter ".repeat(1000));
        assert_eq!(std::fs::read_to_string(out.join("\u{641}\u{6cc}\u{644}\u{645}.txt")).unwrap(), "persian ".repeat(1000));
        assert_eq!(std::fs::read_to_string(out.join("main.ts")).unwrap().len(), 65_000);
    }

    fn method(l: &Listing, path: &str) -> String {
        l.entries.iter().find(|e| e.path == path).unwrap_or_else(|| panic!("{path} missing")).method.clone().unwrap_or_default()
    }

    fn is_stored(m: &str) -> bool {
        m.contains("Copy") || m.contains("Store")
    }

    /// Split archives also store videos, and 7-Zip reads the parts we cut.
    #[test]
    fn split_archives_store_media() {
        if sevenzip::engine().is_err() {
            eprintln!("7-Zip not found, skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (src, noise) = mixed_folder(dir.path());
        let cancel = CancelToken::default();
        for (format, ext) in [(CreateFormat::SevenZ, "7z"), (CreateFormat::Zip, "zip")] {
            let dest = dir.path().join(format!("parts.{ext}"));
            let size = 5 * 1024 * 1024;
            let sources = [src.clone()];
            let req = CreateRequest {
                dest: &dest,
                sources: &sources,
                format,
                level: Level::Balanced,
                password: Some("pw"),
                encrypt_names: true,
                volume_size: Some(size),
                sfx: false,
            };
            create(&req, &cancel, &mut |p| assert!(p.percent <= 100.0)).unwrap();
            let len = |n| std::fs::metadata(volume_path(&dest, n)).unwrap().len();
            assert_eq!((len(1), len(5)), (size, size));
            assert!(len(6) < size && !volume_path(&dest, 7).exists());
            assert!(!dest.exists() && !dir.path().join(format!("parts.{ext}.partial")).exists());
            let first = volume_path(&dest, 1);
            let l = list(&first, Some("pw")).unwrap();
            assert!(is_stored(&method(&l, "Mixed/clip.mp4")) && is_stored(&method(&l, "Mixed/game.pak")));
            assert!(!is_stored(&method(&l, "Mixed/main.ts")));
            let out = dir.path().join(format!("out-{ext}"));
            extract(&first, &out, &[], "", Some("pw"), Overwrite::Overwrite, &cancel, &mut |_| {}).unwrap();
            assert_mixed_arrived(&out.join("Mixed"), &noise);
            // Never mixes new parts with old ones, and never deletes the old ones.
            assert!(create(&req, &cancel, &mut |_| {}).is_err());
            assert_eq!((len(1), len(5)), (size, size));
            // Cancelling while the parts are cut leaves nothing behind.
            let stopped = dir.path().join(format!("stopped.{ext}"));
            let token = CancelToken::default();
            let stop = token.clone();
            let req = CreateRequest { dest: &stopped, ..req };
            let r = create(&req, &token, &mut |p| {
                if p.percent > 70.0 {
                    stop.cancel();
                }
            });
            assert!(matches!(r, Err(EngineError::Cancelled)), "{r:?}");
            let left: Vec<_> = std::fs::read_dir(dir.path())
                .unwrap()
                .filter_map(|e| e.unwrap().file_name().into_string().ok())
                .filter(|n| n.starts_with("stopped"))
                .collect();
            assert!(left.is_empty(), "{left:?}");
        }
    }

    /// Self-extracting files keep the extractor in front after the second pass.
    #[test]
    fn self_extracting_archives_store_media() {
        let Ok(module) = sevenzip::sfx_module() else {
            eprintln!("7z.sfx not found, skipping");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let (src, noise) = mixed_folder(dir.path());
        let cancel = CancelToken::default();
        let dest = dir.path().join("setup.exe");
        let sources = [src.clone()];
        let only_video = [src.join("clip.mp4")];
        for (sources, inner) in [(&sources[..], "Mixed/clip.mp4"), (&only_video[..], "clip.mp4")] {
            let req = CreateRequest {
                dest: &dest,
                sources,
                format: CreateFormat::SevenZ,
                level: Level::Balanced,
                password: None,
                encrypt_names: false,
                volume_size: None,
                sfx: true,
            };
            create(&req, &cancel, &mut |_| {}).unwrap();
            let stub = std::fs::read(&module).unwrap();
            assert!(std::fs::read(&dest).unwrap().starts_with(&stub), "the extractor is no longer in front");
            let l = list(&dest, None).unwrap();
            assert!(is_stored(&method(&l, inner)));
            assert!(l.problems.is_empty(), "{:?}", l.problems);
        }
        let req = CreateRequest {
            dest: &dest, sources: &sources, format: CreateFormat::SevenZ, level: Level::Balanced,
            password: None, encrypt_names: false, volume_size: None, sfx: true,
        };
        create(&req, &cancel, &mut |_| {}).unwrap();
        let out = dir.path().join("out");
        extract(&dest, &out, &[], "", None, Overwrite::Overwrite, &cancel, &mut |_| {}).unwrap();
        assert_mixed_arrived(&out.join("Mixed"), &noise);
    }

    /// Adding to an archive stores videos too, keeps what was there, and keeps
    /// hidden names hidden.
    #[test]
    fn adding_stores_media() {
        if sevenzip::engine().is_err() {
            eprintln!("7-Zip not found, skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (src, noise) = mixed_folder(dir.path());
        let first = dir.path().join("first.txt");
        std::fs::write(&first, "already here").unwrap();
        let cancel = CancelToken::default();
        for (format, ext) in [(CreateFormat::SevenZ, "7z"), (CreateFormat::Zip, "zip")] {
            for inside in ["", "some/folder"] {
                let arc = dir.path().join(format!("add{}.{ext}", inside.len()));
                let sources = [first.clone()];
                let req = CreateRequest {
                    dest: &arc,
                    sources: &sources,
                    format,
                    level: Level::Balanced,
                    password: Some("pw"),
                    encrypt_names: true,
                    volume_size: None,
                    sfx: false,
                };
                create(&req, &cancel, &mut |_| {}).unwrap();
                add_to(&arc, std::slice::from_ref(&src), inside, Level::Balanced, Some("pw"), &cancel, &mut |p| assert!(p.percent <= 100.0)).unwrap();
                let l = list(&arc, Some("pw")).unwrap();
                let root = if inside.is_empty() { "Mixed".to_string() } else { format!("{inside}/Mixed") };
                assert!(is_stored(&method(&l, &format!("{root}/clip.mp4"))), "{ext} {inside}");
                assert!(!is_stored(&method(&l, &format!("{root}/main.ts"))), "{ext} {inside}");
                if format == CreateFormat::SevenZ {
                    assert!(matches!(list(&arc, None), Err(EngineError::PasswordRequired)));
                }
                let out = dir.path().join(format!("out{}{ext}", inside.len()));
                extract(&arc, &out, &[], "", Some("pw"), Overwrite::Overwrite, &cancel, &mut |_| {}).unwrap();
                assert_eq!(std::fs::read_to_string(out.join("first.txt")).unwrap(), "already here");
                assert_mixed_arrived(&out.join(&root), &noise);
            }
        }
        let left = std::fs::read_dir(dir.path()).unwrap().filter_map(Result::ok).any(|e| e.file_name().to_string_lossy().starts_with(".riddlerar"));
        assert!(!left, "staging folder left behind");
    }

    /// Full round trip through the real 7-Zip engine. Skipped when no engine is
    /// installed (set RIDDLERAR_7Z or put 7zz in src-tauri/bin).
    #[test]
    fn sevenzip_round_trip() {
        if sevenzip::engine().is_err() {
            eprintln!("7-Zip not found, skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(src.join("docs/sub")).unwrap();
        std::fs::write(src.join("docs/a.txt"), b"alpha").unwrap();
        std::fs::write(src.join("docs/sub/b.txt"), b"beta").unwrap();
        std::fs::write(src.join("top.txt"), b"top").unwrap();
        let cancel = CancelToken::default();
        for (format, ext) in [(CreateFormat::SevenZ, "7z"), (CreateFormat::Zip, "zip"), (CreateFormat::Tar, "tar")] {
            let arc = dir.path().join(format!("t.{ext}"));
            let sources = vec![src.join("docs"), src.join("top.txt")];
            let password = if format == CreateFormat::Tar { None } else { Some("pw") };
            let req = CreateRequest {
                dest: &arc,
                sources: &sources,
                format,
                level: Level::Fast,
                password,
                encrypt_names: true,
                volume_size: None,
                sfx: false,
            };
            let mut last = 0.0;
            create(&req, &cancel, &mut |p| last = p.percent).unwrap();
            let l = list(&arc, password).unwrap();
            let paths: Vec<_> = l.entries.iter().map(|e| e.path.as_str()).collect();
            assert!(paths.contains(&"docs/sub/b.txt"), "{ext}: {paths:?}");
            assert!(paths.contains(&"top.txt"));

            if format != CreateFormat::Tar {
                let err = extract(&arc, &dir.path().join("nopw"), &[], "", None, Overwrite::Overwrite, &cancel, &mut |_| {});
                assert!(matches!(err, Err(EngineError::PasswordRequired)), "{ext}: {err:?}");
                let err = extract(&arc, &dir.path().join("badpw"), &[], "", Some("nope"), Overwrite::Overwrite, &cancel, &mut |_| {});
                assert!(matches!(err, Err(EngineError::WrongPassword)), "{ext}: {err:?}");
            }

            // Extract only docs/sub while browsing inside docs: lands as out/sub/b.txt.
            let out = dir.path().join(format!("out-{ext}"));
            extract(&arc, &out, &["docs/sub".into()], "docs", password, Overwrite::Overwrite, &cancel, &mut |_| {}).unwrap();
            assert_eq!(std::fs::read(out.join("sub/b.txt")).unwrap(), b"beta");
            assert!(!out.join("docs").exists());

            // Add a file inside a subfolder, then delete it again.
            std::fs::write(dir.path().join("new.txt"), b"new").unwrap();
            add_to(&arc, &[dir.path().join("new.txt")], "docs/sub", Level::Balanced, password, &cancel, &mut |_| {}).unwrap();
            let l = list(&arc, password).unwrap();
            assert!(l.entries.iter().any(|e| e.path == "docs/sub/new.txt"), "{ext}");
            delete(&arc, &["docs/sub/new.txt".into()], password, &cancel, &mut |_| {}).unwrap();
            let l = list(&arc, password).unwrap();
            assert!(!l.entries.iter().any(|e| e.path == "docs/sub/new.txt"));
            test(&arc, password, &cancel, &mut |_| {}).unwrap();

            // Rename a folder (with its contents), then a file.
            let l = list(&arc, password).unwrap();
            rename_entry(&arc, &l.entries, "docs/sub", "renamed", password, &cancel, &mut |_| {}).unwrap();
            let l = list(&arc, password).unwrap();
            assert!(l.entries.iter().any(|e| e.path == "docs/renamed/b.txt"), "{ext}");
            assert!(!l.entries.iter().any(|e| e.path.starts_with("docs/sub")));
            assert!(rename_entry(&arc, &l.entries, "top.txt", "docs", password, &cancel, &mut |_| {}).is_err());
        }

        // Convert the zip to tar.zst and to 7z with a new password.
        let zip = dir.path().join("t.zip");
        let out = convert(&zip, CreateFormat::TarZst, Level::Fast, Some("pw"), None, &cancel, &mut |_| {}).unwrap();
        assert!(out.to_string_lossy().ends_with("t.tar.zst"));
        let l = list(&out, None).unwrap();
        assert!(l.entries.iter().any(|e| e.path == "docs/renamed/b.txt"));
        let out7 = convert(&zip, CreateFormat::SevenZ, Level::Fast, Some("pw"), Some("new"), &cancel, &mut |_| {}).unwrap();
        assert!(list(&out7, None).is_err());
        assert!(list(&out7, Some("new")).is_ok());
    }

    #[test]
    fn sfx_is_module_plus_archive() {
        let dir = tempfile::tempdir().unwrap();
        let module = dir.path().join("7z.sfx");
        std::fs::write(&module, b"MZ-module").unwrap();
        let arc = dir.path().join("pack.7z");
        std::fs::write(&arc, b"7z-bytes").unwrap();
        let exe = make_sfx(&arc, &module).unwrap();
        assert_eq!(exe.file_name().unwrap(), "pack.exe");
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ-module7z-bytes");
        assert!(make_sfx(&dir.path().join("x.zip"), &module).is_err());
    }

    #[test]
    fn checksums_match_known_values() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("abc.txt");
        std::fs::write(&f, b"abc").unwrap();
        let c = checksum(&f, &CancelToken::default(), &mut |_| {}).unwrap();
        assert_eq!(c.crc32, "352441C2");
        assert_eq!(c.sha256, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    fn request<'a>(dest: &'a Path, sources: &'a [PathBuf], format: CreateFormat) -> CreateRequest<'a> {
        CreateRequest { dest, sources, format, level: Level::Fast, password: None, encrypt_names: false, volume_size: None, sfx: false }
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut v: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }

    /// `photos.7z.001` and up are an older split backup, not leftovers of the
    /// cancelled `photos.7z`.
    #[test]
    fn a_cancelled_job_keeps_an_older_split_archive() {
        if sevenzip::engine().is_err() {
            eprintln!("7-Zip not found, skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("photos");
        std::fs::create_dir(&src).unwrap();
        std::fs::write(src.join("a.txt"), "a").unwrap();
        for n in ["001", "002", "003"] {
            std::fs::write(dir.path().join(format!("photos.7z.{n}")), "old backup").unwrap();
        }
        let cancel = CancelToken::default();
        cancel.cancel();
        let dest = dir.path().join("photos.7z");
        assert!(create(&request(&dest, &[src], CreateFormat::SevenZ), &cancel, &mut |_| {}).is_err());
        assert_eq!(names_in(dir.path()), ["photos", "photos.7z.001", "photos.7z.002", "photos.7z.003"]);
    }

    /// Any old part stops a new split archive, not only the first one.
    #[test]
    fn a_split_archive_never_overwrites_an_old_part() {
        if sevenzip::engine().is_err() {
            eprintln!("7-Zip not found, skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.bin");
        std::fs::write(&src, vec![7u8; 5000]).unwrap();
        let old = dir.path().join("s.7z.002");
        std::fs::write(&old, "old").unwrap();
        let dest = dir.path().join("s.7z");
        let sources = [src];
        let req = CreateRequest { volume_size: Some(1000), level: Level::Store, ..request(&dest, &sources, CreateFormat::SevenZ) };
        let err = create(&req, &CancelToken::default(), &mut |_| {}).unwrap_err().to_string();
        assert!(err.contains("s.7z.002"), "{err}");
        assert_eq!(std::fs::read(&old).unwrap(), b"old");
        assert_eq!(names_in(dir.path()), ["a.bin", "s.7z.002"]);
    }

    /// A new file must never sit unprotected inside a locked archive.
    #[test]
    fn adding_to_a_locked_archive_needs_its_password() {
        if sevenzip::engine().is_err() {
            eprintln!("7-Zip not found, skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (secret, later) = (dir.path().join("secret.txt"), dir.path().join("later.txt"));
        std::fs::write(&secret, "one").unwrap();
        std::fs::write(&later, "two").unwrap();
        let cancel = CancelToken::default();
        for (format, name) in [(CreateFormat::SevenZ, "a.7z"), (CreateFormat::Zip, "a.zip")] {
            let arc = dir.path().join(name);
            let sources = [secret.clone()];
            create(&CreateRequest { password: Some("pw"), ..request(&arc, &sources, format) }, &cancel, &mut |_| {}).unwrap();
            let add = |pw| add_to(&arc, std::slice::from_ref(&later), "", Level::Fast, pw, &cancel, &mut |_| {});
            assert!(matches!(add(None), Err(EngineError::PasswordRequired)), "{name}");
            assert!(matches!(add(Some("typo")), Err(EngineError::WrongPassword)), "{name}");
            assert_eq!(list(&arc, None).unwrap().entries.len(), 1, "{name}");
            add(Some("pw")).unwrap();
            let l = list(&arc, None).unwrap();
            assert!(l.entries.len() == 2 && l.entries.iter().all(|e| e.encrypted), "{name}: {:?}", l.entries);
        }
    }

    /// Windows allows about 32,000 characters on a command line, so big
    /// selections go through a list file.
    #[test]
    fn thousands_of_selected_files_work() {
        if sevenzip::engine().is_err() {
            eprintln!("7-Zip not found, skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a folder with a long name for holiday photos");
        std::fs::create_dir(&src).unwrap();
        let count = 1200;
        let mut sources = Vec::new();
        for i in 0..count {
            let p = src.join(format!("\u{639}\u{6a9}\u{633} holiday {i:05}.txt"));
            std::fs::write(&p, "x").unwrap();
            sources.push(p);
        }
        // Names that a list file would trim if they weren't quoted.
        let odd = src.join(" leading space.txt");
        std::fs::write(&odd, "odd").unwrap();
        sources.push(odd);
        let cancel = CancelToken::default();
        for (format, name) in [(CreateFormat::SevenZ, "m.7z"), (CreateFormat::Zip, "m.zip")] {
            let arc = dir.path().join(name);
            // Every file on its own, then the folder that holds them.
            create(&request(&arc, &sources, format), &cancel, &mut |_| {}).unwrap();
            assert_eq!(list(&arc, None).unwrap().entries.len(), count + 1, "{name}");
            add_to(&arc, std::slice::from_ref(&src), "", Level::Fast, None, &cancel, &mut |_| {}).unwrap();
            let l = list(&arc, None).unwrap();
            rename_entry(&arc, &l.entries, "a folder with a long name for holiday photos", "photos", None, &cancel, &mut |_| {}).unwrap();
            let l = list(&arc, None).unwrap();
            let picked: Vec<String> = l.entries.iter().filter(|e| e.path.starts_with("photos/")).map(|e| e.path.clone()).collect();
            assert_eq!(picked.len(), count + 1, "{name}");
            let out = dir.path().join(format!("out-{name}"));
            extract(&arc, &out, &picked, "photos", None, Overwrite::Overwrite, &cancel, &mut |_| {}).unwrap();
            assert_eq!(names_in(&out).len(), count + 1, "{name}");
            assert_eq!(std::fs::read(out.join(" leading space.txt")).unwrap(), b"odd");
            delete(&arc, &picked, None, &cancel, &mut |_| {}).unwrap();
            assert!(!list(&arc, None).unwrap().entries.iter().any(|e| !e.is_dir && e.path.starts_with("photos/")), "{name}");
        }
    }

    #[test]
    fn a_zip_password_outside_ascii_is_refused_clearly() {
        if sevenzip::engine().is_err() {
            eprintln!("7-Zip not found, skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.txt");
        std::fs::write(&src, "a").unwrap();
        let (arc, sources) = (dir.path().join("a.zip"), [src]);
        let req = CreateRequest { password: Some("\u{631}\u{645}\u{632}"), ..request(&arc, &sources, CreateFormat::Zip) };
        let err = create(&req, &CancelToken::default(), &mut |_| {}).unwrap_err().to_string();
        assert!(err.contains("ZIP passwords"), "{err}");
    }

    /// 7-Zip on Windows drops quote marks from its command line, which turned
    /// `a"b` into another password that no other program could guess.
    #[test]
    fn passwords_with_quotes_are_exact() {
        let Ok(engine) = sevenzip::engine() else {
            eprintln!("7-Zip not found, skipping");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.txt");
        std::fs::write(&src, "a").unwrap();
        let sources = [src];
        let cancel = CancelToken::default();
        // ZIP passwords are limited to ASCII.
        for (format, name, pw) in [
            (CreateFormat::SevenZ, "q.7z", "my \"\u{631}\u{645}\u{632}\" pw\\"),
            (CreateFormat::Zip, "q.zip", "my \"secret\" pw\\"),
        ] {
            let arc = dir.path().join(name);
            create(&CreateRequest { password: Some(pw), encrypt_names: true, ..request(&arc, &sources, format) }, &cancel, &mut |_| {}).unwrap();
            assert!(list(&arc, Some(pw)).is_ok(), "{name}");
            test(&arc, Some(pw), &cancel, &mut |_| {}).unwrap();
            // Changing the archive takes the same password.
            let more = dir.path().join("b.txt");
            std::fs::write(&more, "b").unwrap();
            add_to(&arc, &[more], "", Level::Fast, Some(pw), &cancel, &mut |_| {}).unwrap();
            let l = list(&arc, Some(pw)).unwrap();
            rename_entry(&arc, &l.entries, "a.txt", "c.txt", Some(pw), &cancel, &mut |_| {}).unwrap();
            delete(&arc, &["b.txt".into()], Some(pw), &cancel, &mut |_| {}).unwrap();
            let l = list(&arc, Some(pw)).unwrap();
            assert!(l.entries.len() == 1 && l.entries[0].path == "c.txt" && l.entries[0].encrypted, "{name}: {:?}", l.entries);
            if format == CreateFormat::SevenZ {
                assert!(list(&arc, None).is_err(), "names must stay hidden");
            }
            assert!(matches!(test(&arc, Some("my \"other\""), &cancel, &mut |_| {}), Err(EngineError::WrongPassword)), "{name}");
            // What Windows used to make of it is a different password.
            let mangled = pw.replace('"', "\\");
            assert!(test(&arc, Some(&mangled), &cancel, &mut |_| {}).is_err(), "{name}");
            // Checked against 7-Zip on its own, where the command line is exact.
            if cfg!(unix) {
                let ok = std::process::Command::new(engine).arg("t").arg(format!("-p{pw}")).arg(&arc).output().unwrap().status.success();
                assert!(ok, "{name}");
            }
        }
    }
}
