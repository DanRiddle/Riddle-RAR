//! Shared types for every archive backend.

use serde::{Deserialize, Serialize};
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// One file or folder inside an archive. Paths always use `/`.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    /// Compressed size when the format reports it per file, otherwise `None`.
    pub packed: Option<u64>,
    /// Local time as `YYYY-MM-DD HH:MM:SS`, sortable as text.
    pub modified: Option<String>,
    pub encrypted: bool,
    pub crc: Option<String>,
    pub method: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    pub path: String,
    /// Human name of the format, such as `7z`, `zip`, `rar` or `tar.zst`.
    pub format: String,
    pub method: Option<String>,
    pub solid: bool,
    pub physical_size: u64,
    /// True when files can be added to or deleted from this archive in place.
    pub can_modify: bool,
    /// Archive comment (ZIP and RAR), if any.
    pub comment: Option<String>,
    /// True when a `.rrec` recovery file sits next to the archive.
    pub has_recovery: bool,
    /// Problems 7-Zip reported while reading, such as an incomplete download
    /// or unreadable data after the end. Empty when the archive looks fine.
    pub problems: Vec<String>,
    pub entries: Vec<Entry>,
}

impl Listing {
    /// All problems as one message, or `None` when the archive looks fine.
    pub fn warning(&self) -> Option<String> {
        (!self.problems.is_empty()).then(|| self.problems.join(" "))
    }
}

/// How to treat a file that already exists at the extraction target.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Overwrite {
    #[default]
    Overwrite,
    Skip,
    Rename,
}

/// Compression effort presets shown in the Create panel.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Store,
    Fast,
    #[default]
    Balanced,
    Smallest,
}

/// Formats Riddle RAR can write.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CreateFormat {
    #[serde(rename = "7z")]
    SevenZ,
    Zip,
    Tar,
    TarGz,
    TarXz,
    TarBz2,
    TarZst,
}

impl CreateFormat {
    pub fn extension(self) -> &'static str {
        match self {
            CreateFormat::SevenZ => "7z",
            CreateFormat::Zip => "zip",
            CreateFormat::Tar => "tar",
            CreateFormat::TarGz => "tar.gz",
            CreateFormat::TarXz => "tar.xz",
            CreateFormat::TarBz2 => "tar.bz2",
            CreateFormat::TarZst => "tar.zst",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Progress {
    pub percent: f32,
    pub current: Option<String>,
    /// Bytes handled so far, when known, for the speed shown in the jobs panel.
    pub bytes: Option<u64>,
}

/// Error kinds the UI reacts to differently (for example by asking for a password).
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("This archive is password protected.")]
    PasswordRequired,
    #[error("The password is wrong.")]
    WrongPassword,
    #[error("Cancelled.")]
    Cancelled,
    #[error("{0}")]
    Unsupported(String),
    #[error("The archive engine (7-Zip) was not found. Reinstall Riddle RAR.")]
    EngineMissing,
    #[error("{0}")]
    Failed(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

impl EngineError {
    pub fn kind(&self) -> &'static str {
        match self {
            EngineError::PasswordRequired => "passwordRequired",
            EngineError::WrongPassword => "wrongPassword",
            EngineError::Cancelled => "cancelled",
            EngineError::Unsupported(_) => "unsupported",
            EngineError::EngineMissing => "engineMissing",
            EngineError::Failed(_) => "failed",
            EngineError::Io(_) => "io",
        }
    }
}

pub type EngineResult<T> = Result<T, EngineError>;

/// Lets a running job be stopped from another thread. For 7-Zip jobs the child
/// process is registered here so cancelling kills it straight away.
#[derive(Clone, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl CancelToken {
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.child.lock() {
            if let Some(child) = guard.as_mut() {
                let _ = child.kill();
            }
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    pub fn check(&self) -> EngineResult<()> {
        if self.is_cancelled() {
            Err(EngineError::Cancelled)
        } else {
            Ok(())
        }
    }

    pub(crate) fn attach(&self, child: Child) {
        let mut guard = self.child.lock().expect("cancel token poisoned");
        *guard = Some(child);
        if self.is_cancelled() {
            if let Some(c) = guard.as_mut() {
                let _ = c.kill();
            }
        }
    }

    pub(crate) fn wait(&self) -> std::io::Result<std::process::ExitStatus> {
        let mut guard = self.child.lock().expect("cancel token poisoned");
        let mut child = guard.take().expect("no child attached");
        drop(guard);
        child.wait()
    }
}

pub type ProgressFn<'a> = &'a mut dyn FnMut(Progress);

/// Normalises an archive path to forward slashes without leading `./` or `/`.
pub fn clean_path(raw: &str) -> String {
    let mut p = raw.replace('\\', "/");
    while let Some(rest) = p.strip_prefix("./") {
        p = rest.to_string();
    }
    p.trim_start_matches('/').trim_end_matches('/').to_string()
}

/// Makes sure every parent folder of every entry exists as its own entry, so
/// the UI can always browse folder by folder.
pub fn add_implicit_dirs(entries: &mut Vec<Entry>) {
    use std::collections::HashSet;
    let mut known: HashSet<String> = entries
        .iter()
        .filter(|e| e.is_dir)
        .map(|e| e.path.clone())
        .collect();
    let mut extra = Vec::new();
    for e in entries.iter() {
        let mut parts: Vec<&str> = e.path.split('/').collect();
        parts.pop();
        let mut acc = String::new();
        for part in parts {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(part);
            if known.insert(acc.clone()) {
                extra.push(Entry {
                    path: acc.clone(),
                    is_dir: true,
                    size: 0,
                    packed: None,
                    modified: e.modified.clone(),
                    encrypted: false,
                    crc: None,
                    method: None,
                });
            }
        }
    }
    entries.extend(extra);
}

/// True when `path` is one of `items` or sits inside one of them.
pub fn is_selected(path: &str, items: &[String]) -> bool {
    items.is_empty()
        || items
            .iter()
            .any(|i| path == i || (path.len() > i.len() && path.starts_with(i.as_str()) && path.as_bytes()[i.len()] == b'/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_paths() {
        assert_eq!(clean_path("./a\\b/"), "a/b");
        assert_eq!(clean_path("/x/y"), "x/y");
    }

    #[test]
    fn selection_matches_folders_and_files() {
        let items = vec!["docs".to_string()];
        assert!(is_selected("docs", &items));
        assert!(is_selected("docs/a.txt", &items));
        assert!(!is_selected("docsx/a.txt", &items));
        assert!(is_selected("anything", &[]));
    }

    #[test]
    fn implicit_dirs_are_added_once() {
        let mut v = vec![Entry {
            path: "a/b/c.txt".into(),
            is_dir: false,
            size: 1,
            packed: None,
            modified: None,
            encrypted: false,
            crc: None,
            method: None,
        }];
        add_implicit_dirs(&mut v);
        let dirs: Vec<_> = v.iter().filter(|e| e.is_dir).map(|e| e.path.as_str()).collect();
        assert_eq!(dirs, vec!["a", "a/b"]);
    }
}
