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
) -> EngineResult<()> {
    let base = clean_path(base);
    check_extract_space(archive, dest, items, password)?;
    std::fs::create_dir_all(dest)?;
    if base.is_empty() {
        return extract_raw(archive, dest, items, password, overwrite, cancel, on_progress);
    }
    let staging = unique_dir(dest, ".riddlerar-staging");
    std::fs::create_dir_all(&staging)?;
    let result = extract_raw(archive, &staging, items, password, Overwrite::Overwrite, cancel, on_progress)
        .and_then(|()| {
            let inner = tarball::safe_join(&staging, &base)
                .ok_or_else(|| EngineError::Failed("Invalid folder inside the archive.".into()))?;
            if inner.is_dir() {
                for child in std::fs::read_dir(&inner)? {
                    let child = child?;
                    move_merge(&child.path(), &dest.join(child.file_name()), overwrite)?;
                }
            }
            Ok(())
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

fn extract_raw(
    archive: &Path,
    dest: &Path,
    items: &[String],
    password: Option<&str>,
    overwrite: Overwrite,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<()> {
    if tarball::detect(archive).is_some() {
        tarball::extract(archive, dest, items, overwrite, cancel, on_progress)
    } else {
        sevenzip::extract(archive, dest, items, password, overwrite, cancel, on_progress)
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
        r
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

pub fn create(req: &CreateRequest, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<()> {
    if req.sources.is_empty() {
        return Err(EngineError::Failed("Nothing to add.".into()));
    }
    if let Some(parent) = req.dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if req.dest.exists() {
        std::fs::remove_file(req.dest)?;
    }
    // A recovery file next to a replaced archive belongs to the old one.
    recovery::discard(req.dest);
    let codec = tarball::Codec::from_format(req.format);
    if codec.is_some() && req.password.is_some_and(|p| !p.is_empty()) {
        return Err(EngineError::Unsupported("Compressed TAR archives cannot be password protected. Use 7z or ZIP.".into()));
    }
    if let Some(dir) = req.dest.parent() {
        space::ensure(dir, space::least_archive_size(space::measure(req.sources), req.level))?;
    }
    let result = match codec {
        Some(codec) => tarball::create(req.dest, req.sources, codec, req.level, cancel, on_progress),
        None => create_7z(req, cancel, on_progress),
    };
    if result.is_err() {
        // Cancelled or failed: don't leave a half-written archive or parts behind.
        space::remove_partial(req.dest);
    }
    result
}

fn create_7z(req: &CreateRequest, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<()> {
    let (cwd, names) = relative_sources(req.sources);
    let args = sevenzip::CreateArgs {
        sfx: req.sfx,
        format: req.format,
        level: req.level,
        password: req.password,
        encrypt_names: req.encrypt_names,
        volume_size: req.volume_size,
    };
    if worth_splitting(req, &cwd) {
        create_split(req.dest, &cwd, &names, &args, cancel, on_progress)
    } else {
        sevenzip::add(req.dest, &cwd, &names, &args, cancel, on_progress)
    }
}

/// Below this much already-compressed data a second pass isn't worth it.
const SPLIT_MIN_BYTES: u64 = 16 * 1024 * 1024;

/// Two passes need an archive that can be updated (no volumes, no SFX), a
/// level that compresses, and sources named relative to one folder.
fn worth_splitting(req: &CreateRequest, cwd: &Path) -> bool {
    matches!(req.format, CreateFormat::SevenZ | CreateFormat::Zip)
        && req.level != Level::Store
        && !req.sfx
        && req.volume_size.is_none()
        && req.sources.iter().all(|s| s.parent() == Some(cwd))
}

/// Videos, photos, music and archives barely shrink but take most of the
/// time to compress. Compress everything else first, then add those files
/// stored as they are. On a folder of videos this is about 5 times faster
/// than compressing everything, at practically the same size.
fn create_split(
    dest: &Path,
    cwd: &Path,
    names: &[String],
    args: &sevenzip::CreateArgs,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<()> {
    let plan = content::split(cwd, names);
    if plan.stored_bytes < SPLIT_MIN_BYTES {
        return sevenzip::add(dest, cwd, names, args, cancel, on_progress);
    }
    // Compressing is slower per byte than storing; weigh the passes for a
    // smoother progress bar.
    let work_first = plan.other_bytes as f32 * 4.0;
    let first_share = if plan.other_files == 0 { 0.0 } else { work_first / (work_first + plan.stored_bytes as f32) };
    // Both passes name the stored files exactly, one path per line. Wildcards
    // such as "*.zip" would also match a folder called "old backup.zip" and
    // silently leave out everything inside it.
    let list = unique_dir(&std::env::temp_dir(), "riddlerar-list").with_extension("txt");
    std::fs::write(&list, plan.stored.join("\n"))?;
    let r = (|| {
        if plan.other_files > 0 {
            let mut progress = |p: Progress| on_progress(Progress { percent: p.percent * first_share, current: p.current });
            let exclude = ["-scsUTF-8".to_string(), format!("-x@{}", list.display())];
            sevenzip::add_with(dest, cwd, names, args, &exclude, cancel, &mut progress)?;
        }
        cancel.check()?;
        let stored = sevenzip::CreateArgs { level: Level::Store, ..*args };
        let mut progress = |p: Progress| {
            on_progress(Progress { percent: first_share * 100.0 + p.percent * (1.0 - first_share), current: p.current })
        };
        sevenzip::add_list(dest, cwd, &list, &stored, cancel, &mut progress)
    })();
    let _ = std::fs::remove_file(&list);
    r?;
    // Never report success for an archive that is missing files.
    let expected = plan.other_files + plan.stored.len() as u64;
    let got = sevenzip::list(dest, args.password)?.entries.iter().filter(|e| !e.is_dir).count() as u64;
    if got != expected {
        return Err(EngineError::Failed(format!(
            "The archive has {got} files but {expected} were selected, so it was not kept. Check that every file can be read (none open in another program) and try again."
        )));
    }
    Ok(())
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
pub fn add_to(
    archive: &Path,
    sources: &[PathBuf],
    inside: &str,
    password: Option<&str>,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<()> {
    let format = format_of(archive)?;
    let args = sevenzip::CreateArgs { sfx: false, format, level: Level::Balanced, password, encrypt_names: false, volume_size: None };
    let inside = clean_path(inside);
    if inside.is_empty() {
        let (cwd, names) = relative_sources(sources);
        return sevenzip::add(archive, &cwd, &names, &args, cancel, on_progress);
    }
    // 7-Zip stores paths relative to its working folder, so build the target
    // folder structure in a staging area (hard links, so no data is copied on
    // the same drive) and add its top folder.
    let staging = unique_dir(&std::env::temp_dir(), "riddlerar-add");
    let result = (|| {
        let target = tarball::safe_join(&staging, &inside)
            .ok_or_else(|| EngineError::Failed("Invalid folder inside the archive.".into()))?;
        std::fs::create_dir_all(&target)?;
        for s in sources {
            let name = s.file_name().ok_or_else(|| EngineError::Failed("Invalid source".into()))?;
            link_or_copy(s, &target.join(name))?;
        }
        let top = inside.split('/').next().unwrap_or(&inside).to_string();
        sevenzip::add(archive, &staging, &[top], &args, cancel, on_progress)
    })();
    let _ = std::fs::remove_dir_all(&staging);
    result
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
            on_progress(Progress { percent: p.percent * 0.5, current: p.current })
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
        create(&req, cancel, &mut |p: Progress| on_progress(Progress { percent: 50.0 + p.percent * 0.5, current: p.current }))
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    result.map(|()| dest)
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
        on_progress(Progress { percent: done as f32 / size.max(1) as f32 * 100.0, current: None });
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

        let cut = dir.path().join("cut.zip");
        std::fs::write(&cut, &bytes[..bytes.len() * 2 / 3]).unwrap();
        let l = list(&cut, None).unwrap();
        assert!(!l.entries.is_empty());
        assert!(l.problems.iter().any(|p| p.contains("ends too early")), "{:?}", l.problems);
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
            add_to(&arc, &[dir.path().join("new.txt")], "docs/sub", password, &cancel, &mut |_| {}).unwrap();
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
}
