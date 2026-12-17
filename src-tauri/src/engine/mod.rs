//! Archive engine facade. The UI only talks to this module; it decides which
//! backend handles a file, so a backend can be replaced without touching the UI.

pub mod model;
pub mod sevenzip;
pub mod tarball;

use model::*;
use std::path::{Path, PathBuf};

pub fn list(archive: &Path, password: Option<&str>) -> EngineResult<Listing> {
    if tarball::detect(archive).is_some() {
        tarball::list(archive)
    } else {
        sevenzip::list(archive, password)
    }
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

pub struct CreateRequest<'a> {
    pub dest: &'a Path,
    pub sources: &'a [PathBuf],
    pub format: CreateFormat,
    pub level: Level,
    pub password: Option<&'a str>,
    pub encrypt_names: bool,
    pub volume_size: Option<u64>,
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
    if let Some(codec) = tarball::Codec::from_format(req.format) {
        if req.password.is_some_and(|p| !p.is_empty()) {
            return Err(EngineError::Unsupported(
                "Compressed TAR archives cannot be password protected. Use 7z or ZIP.".into(),
            ));
        }
        return tarball::create(req.dest, req.sources, codec, req.level, cancel, on_progress);
    }
    let (cwd, names) = relative_sources(req.sources);
    let args = sevenzip::CreateArgs {
        format: req.format,
        level: req.level,
        password: req.password,
        encrypt_names: req.encrypt_names,
        volume_size: req.volume_size,
    };
    let result = sevenzip::add(req.dest, &cwd, &names, &args, cancel, on_progress);
    if result.is_err() {
        let _ = std::fs::remove_file(req.dest);
    }
    result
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
    let args = sevenzip::CreateArgs { format, level: Level::Balanced, password, encrypt_names: false, volume_size: None };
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
        }
    }
}
