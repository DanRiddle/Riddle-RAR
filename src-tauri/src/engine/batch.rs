//! Batch jobs: extract or test many archives in one go, with one summary.

use super::model::*;
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Where batch extraction puts each archive's files.
#[derive(Debug, Clone)]
pub enum BatchDest {
    /// A folder next to each archive (or right beside it when the archive
    /// already holds one main folder), like "Extract here (smart)".
    Beside,
    /// One folder per archive inside `root`.
    Into(PathBuf),
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchItem {
    pub archive: String,
    pub ok: bool,
    /// Where the files went (extract only).
    pub output: Option<String>,
    pub error: Option<String>,
    /// It worked, but the archive is incomplete or has other problems.
    pub warning: Option<String>,
    /// True when a saved password opened the archive.
    pub used_saved_password: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchReport {
    pub items: Vec<BatchItem>,
    pub ok: usize,
    pub failed: usize,
}

impl BatchReport {
    fn new(items: Vec<BatchItem>) -> Self {
        let ok = items.iter().filter(|i| i.ok).count();
        BatchReport { failed: items.len() - ok, ok, items }
    }
}

/// True when every entry sits inside one top-level folder.
pub fn single_root(entries: &[Entry]) -> bool {
    let mut root: Option<&str> = None;
    for e in entries {
        let p = e.path.trim_matches('/');
        let (top, nested) = match p.split_once('/') {
            Some((t, _)) => (t, true),
            None => (p, e.is_dir),
        };
        if !nested {
            return false;
        }
        match root {
            None => root = Some(top),
            Some(r) if r == top => {}
            Some(_) => return false,
        }
    }
    root.is_some()
}

/// Skips extra parts of multi-volume sets, so `x.part2.rar` or `x.7z.002`
/// is not extracted again after `x.part1.rar` / `x.7z.001` did the whole set.
pub fn is_secondary_volume(path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if let Some(stem) = name.strip_suffix(".rar") {
        if let Some((_, n)) = stem.rsplit_once(".part") {
            return n.parse::<u32>().is_ok_and(|n| n > 1);
        }
    }
    if let Some((_, n)) = name.rsplit_once('.') {
        if n.len() == 3 && n.chars().all(|c| c.is_ascii_digit()) {
            return n != "001";
        }
    }
    false
}

/// Picks the password for one archive: none, the first saved one that works,
/// or an error when it is locked and no saved password opens it.
fn password_for(archive: &Path, saved: &[String], cancel: &CancelToken) -> EngineResult<Option<String>> {
    match super::find_password(archive, saved, cancel)? {
        None => Ok(None),
        Some(i) => Ok(Some(saved[i].clone())),
    }
}

fn locked_message(saved: &[String]) -> String {
    if saved.is_empty() {
        "Password protected. Open it on its own to type the password.".into()
    } else {
        "Password protected, and none of your saved passwords open it.".into()
    }
}

fn failure(archive: &Path, e: EngineError, saved: &[String]) -> BatchItem {
    let error = match e {
        EngineError::PasswordRequired | EngineError::WrongPassword => locked_message(saved),
        other => other.to_string(),
    };
    BatchItem { archive: archive.to_string_lossy().to_string(), ok: false, output: None, error: Some(error), warning: None, used_saved_password: false }
}

/// Spreads one archive's 0-100 progress over its slice of the whole batch.
fn scaled<'a>(index: usize, total: usize, name: &'a str, on_progress: ProgressFn<'a>) -> impl FnMut(Progress) + 'a {
    move |p: Progress| {
        let percent = (index as f32 + p.percent / 100.0) / total as f32 * 100.0;
        let file = p.current.map(|c| format!(" – {c}")).unwrap_or_default();
        on_progress(Progress { percent, current: Some(format!("{} of {total}: {name}{file}", index + 1)), bytes: None });
    }
}

pub fn extract_many(
    archives: &[PathBuf],
    dest: &BatchDest,
    overwrite: Overwrite,
    saved: &[String],
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<BatchReport> {
    let archives: Vec<&PathBuf> = archives.iter().filter(|a| !is_secondary_volume(a)).collect();
    let total = archives.len().max(1);
    let mut items = Vec::new();
    for (i, archive) in archives.iter().enumerate() {
        cancel.check()?;
        let name = archive.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let mut run = || -> EngineResult<(PathBuf, bool, Option<String>)> {
            let password = password_for(archive, saved, cancel)?;
            let listing = super::list(archive, password.as_deref())?;
            let one_root = single_root(&listing.entries);
            let target = match dest {
                BatchDest::Beside => super::smart_target(archive, one_root),
                BatchDest::Into(root) if one_root => root.clone(),
                BatchDest::Into(root) => root.join(super::archive_stem(archive)),
            };
            let mut progress = scaled(i, total, &name, &mut *on_progress);
            let lost = super::extract(archive, &target, &[], "", password.as_deref(), overwrite, cancel, &mut progress)?;
            Ok((target, password.is_some(), super::join_warnings(listing.warning(), lost)))
        };
        items.push(match run() {
            Ok((target, used, warning)) => BatchItem {
                archive: archive.to_string_lossy().to_string(),
                ok: true,
                output: Some(target.to_string_lossy().to_string()),
                error: None,
                warning,
                used_saved_password: used,
            },
            Err(EngineError::Cancelled) => return Err(EngineError::Cancelled),
            Err(e) => failure(archive, e, saved),
        });
    }
    Ok(BatchReport::new(items))
}

pub fn test_many(archives: &[PathBuf], saved: &[String], cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<BatchReport> {
    let archives: Vec<&PathBuf> = archives.iter().filter(|a| !is_secondary_volume(a)).collect();
    let total = archives.len().max(1);
    let mut items = Vec::new();
    for (i, archive) in archives.iter().enumerate() {
        cancel.check()?;
        let name = archive.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let mut run = || -> EngineResult<(bool, Option<String>)> {
            let password = password_for(archive, saved, cancel)?;
            let mut progress = scaled(i, total, &name, &mut *on_progress);
            super::test(archive, password.as_deref(), cancel, &mut progress)?;
            // Compressed TAR files were just read in full; listing would do it again.
            let warning = match super::tarball::detect(archive) {
                Some(_) => None,
                None => super::list(archive, password.as_deref())?.warning(),
            };
            Ok((password.is_some(), warning))
        };
        items.push(match run() {
            Ok((used, warning)) => BatchItem {
                archive: archive.to_string_lossy().to_string(),
                ok: true,
                output: None,
                error: None,
                warning,
                used_saved_password: used,
            },
            Err(EngineError::Cancelled) => return Err(EngineError::Cancelled),
            Err(e) => failure(archive, e, saved),
        });
    }
    Ok(BatchReport::new(items))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(path: &str, is_dir: bool) -> Entry {
        Entry { path: path.into(), is_dir, size: 0, packed: None, modified: None, encrypted: false, crc: None, method: None }
    }

    #[test]
    fn detects_single_root() {
        assert!(single_root(&[e("a", true), e("a/x.txt", false), e("a/b/y", false)]));
        assert!(single_root(&[e("a/x.txt", false)]));
        assert!(!single_root(&[e("a/x.txt", false), e("b.txt", false)]));
        assert!(!single_root(&[e("x.txt", false)]));
        assert!(!single_root(&[]));
    }

    #[test]
    fn skips_secondary_volumes() {
        assert!(!is_secondary_volume(Path::new("a.part1.rar")));
        assert!(!is_secondary_volume(Path::new("a.part01.rar")));
        assert!(is_secondary_volume(Path::new("a.part2.rar")));
        assert!(is_secondary_volume(Path::new("a.part02.rar")));
        assert!(!is_secondary_volume(Path::new("a.7z.001")));
        assert!(is_secondary_volume(Path::new("a.7z.002")));
        assert!(!is_secondary_volume(Path::new("a.zip")));
        assert!(!is_secondary_volume(Path::new("my.party.rar")));
    }

    /// Extracts and tests a mix of plain, locked and broken archives.
    #[test]
    fn batch_with_saved_passwords() {
        if super::super::sevenzip::engine().is_err() {
            eprintln!("7-Zip not found, skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(src.join("folder")).unwrap();
        std::fs::write(src.join("folder/a.txt"), b"alpha").unwrap();
        std::fs::write(src.join("b.txt"), b"beta").unwrap();
        let cancel = CancelToken::default();
        let make = |name: &str, sources: Vec<PathBuf>, password: Option<&str>, encrypt_names: bool| {
            let dest = dir.path().join(name);
            let req = super::super::CreateRequest {
                dest: &dest,
                sources: &sources,
                format: if name.ends_with(".zip") { CreateFormat::Zip } else { CreateFormat::SevenZ },
                level: Level::Fast,
                password,
                encrypt_names,
                volume_size: None,
                sfx: false,
            };
            super::super::create(&req, &cancel, &mut |_| {}).unwrap();
            dest
        };
        let plain = make("plain.7z", vec![src.join("folder")], None, false);
        let zip = make("locked.zip", vec![src.join("b.txt")], Some("zip-pw"), false);
        let hidden = make("hidden.7z", vec![src.join("b.txt"), src.join("folder")], Some("7z-pw"), true);
        let unknown = make("unknown.7z", vec![src.join("b.txt")], Some("nobody-knows"), false);
        let broken = dir.path().join("broken.zip");
        std::fs::write(&broken, b"PK\x03\x04 this is not really a zip").unwrap();
        let all = vec![plain.clone(), zip.clone(), hidden.clone(), unknown.clone(), broken.clone()];
        let saved = vec!["wrong".to_string(), "7z-pw".to_string(), "zip-pw".to_string()];

        assert_eq!(super::super::find_password(&plain, &saved, &cancel).unwrap(), None);
        assert_eq!(super::super::find_password(&zip, &saved, &cancel).unwrap(), Some(2));
        assert_eq!(super::super::find_password(&hidden, &saved, &cancel).unwrap(), Some(1));
        assert!(matches!(super::super::find_password(&unknown, &saved, &cancel), Err(EngineError::PasswordRequired)));

        let mut last = 0.0f32;
        let report = test_many(&all, &saved, &cancel, &mut |p| last = p.percent).unwrap();
        assert_eq!((report.ok, report.failed), (3, 2), "{report:?}");
        assert!(report.items[1].used_saved_password && report.items[2].used_saved_password);
        assert!(report.items[3].error.as_deref().unwrap().contains("saved passwords"));
        assert!(last <= 100.0);

        let out = dir.path().join("out");
        let report = extract_many(&all, &BatchDest::Into(out.clone()), Overwrite::Overwrite, &saved, &cancel, &mut |_| {}).unwrap();
        assert_eq!((report.ok, report.failed), (3, 2), "{report:?}");
        // plain.7z holds one folder, so it is not wrapped in another.
        assert_eq!(std::fs::read(out.join("folder/a.txt")).unwrap(), b"alpha");
        assert_eq!(std::fs::read(out.join("locked/b.txt")).unwrap(), b"beta");
        assert_eq!(std::fs::read(out.join("hidden/folder/a.txt")).unwrap(), b"alpha");

        let report = extract_many(std::slice::from_ref(&zip), &BatchDest::Beside, Overwrite::Overwrite, &saved, &cancel, &mut |_| {}).unwrap();
        assert_eq!(report.items[0].output.as_deref(), Some(dir.path().join("locked").to_string_lossy().as_ref()));
        assert!(dir.path().join("locked/b.txt").is_file());
    }
}
