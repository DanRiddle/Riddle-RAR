//! Free disk space: checked before a job starts, so a big job fails at once
//! with a clear message instead of filling the disk halfway through.
//! Also reads the free memory, to keep 7-Zip from using all of it.

use super::model::{EngineError, EngineResult, Level};
use std::path::{Path, PathBuf};

/// Bytes free for the current user on the drive that holds `path` (or the
/// nearest folder above it that exists). `None` when it can't be read.
pub fn free_space(path: &Path) -> Option<u64> {
    let mut p = path;
    while !p.exists() {
        p = p.parent()?;
    }
    imp::free(p)
}

#[cfg(windows)]
mod imp {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    pub fn free(p: &std::path::Path) -> Option<u64> {
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut avail = 0u64;
        // SAFETY: `wide` is NUL-terminated and outlives the call; the other
        // out-parameters may be null.
        let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(avail)
    }
}

#[cfg(unix)]
mod imp {
    use std::os::unix::ffi::OsStrExt;

    pub fn free(p: &std::path::Path) -> Option<u64> {
        let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: `c` is a valid C string and `s` a writable statvfs.
        let rc = unsafe { libc::statvfs(c.as_ptr(), &mut s) };
        #[allow(clippy::unnecessary_cast)]
        (rc == 0).then(|| s.f_bavail as u64 * s.f_frsize as u64)
    }
}

#[cfg(not(any(windows, unix)))]
mod imp {
    pub fn free(_: &std::path::Path) -> Option<u64> {
        None
    }
}

/// Memory that programs can still use without slowing the PC down.
#[cfg(windows)]
pub fn free_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: MEMORYSTATUSEX is plain data, and `dwLength` is set as required.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    let ok = unsafe { GlobalMemoryStatusEx(&mut m) };
    (ok != 0).then_some(m.ullAvailPhys)
}

#[cfg(not(windows))]
pub fn free_memory() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
    line.trim().trim_end_matches("kB").trim().parse::<u64>().ok().map(|kb| kb * 1024)
}

/// Sizes of what is about to be packed: already-compressed files (which go in
/// at full size) and everything else.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SourceSize {
    pub compressed: u64,
    pub other: u64,
    pub files: u64,
}

pub fn measure(sources: &[PathBuf]) -> SourceSize {
    let mut s = SourceSize::default();
    for src in sources {
        for e in walkdir::WalkDir::new(src).follow_links(true).into_iter().filter_map(Result::ok) {
            if !e.file_type().is_file() {
                continue;
            }
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            s.files += 1;
            if super::content::is_compressed_name(e.path()) {
                s.compressed += len;
            } else {
                s.other += len;
            }
        }
    }
    s
}

/// The least an archive of these files can take. Videos and other archives
/// don't shrink; for the rest assume the best case (a tenth), so the check
/// only stops jobs that can't possibly fit.
pub fn least_archive_size(size: SourceSize, level: Level) -> u64 {
    match level {
        Level::Store => size.compressed + size.other,
        _ => size.compressed + size.other / 10,
    }
}

const SLACK: u64 = 64 * 1024 * 1024;

/// Fails when `needed` bytes clearly don't fit on the drive of `dir`.
pub fn ensure(dir: &Path, needed: u64) -> EngineResult<()> {
    match free_space(dir) {
        Some(free) if needed.saturating_add(SLACK) > free => Err(EngineError::Failed(format!(
            "Not enough free space. This needs at least {} on the drive of {}, but only {} is free. Free up space or pick another drive.",
            human(needed),
            dir.display(),
            human(free)
        ))),
        _ => Ok(()),
    }
}

pub fn human(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.0} MB", b / 1e6)
    } else {
        format!("{:.0} KB", (b / 1e3).max(1.0))
    }
}

/// Two paths on the same drive (letter or mount), where reading and writing
/// at once is slower on a hard disk.
pub fn same_drive(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        let root = |p: &Path| {
            p.components().next().map(|c| c.as_os_str().to_string_lossy().to_uppercase())
        };
        root(a).is_some() && root(a) == root(b)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let dev = |p: &Path| {
            let mut q = p;
            while !q.exists() {
                q = q.parent()?;
            }
            std::fs::metadata(q).ok().map(|m| m.dev())
        };
        dev(a).is_some() && dev(a) == dev(b)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (a, b);
        false
    }
}

/// Removes what a failed or cancelled create left behind: the archive and,
/// for split archives, its numbered parts (`name.7z.001`, `name.7z.002`, …).
pub fn remove_partial(dest: &Path) {
    let _ = std::fs::remove_file(dest);
    let (Some(dir), Some(name)) = (dest.parent(), dest.file_name().and_then(|n| n.to_str())) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(if dir.as_os_str().is_empty() { Path::new(".") } else { dir }) else {
        return;
    };
    for e in entries.filter_map(Result::ok) {
        let file = e.file_name();
        let Some(f) = file.to_str() else { continue };
        if f.len() > name.len() + 1
            && f.starts_with(name)
            && f.as_bytes()[name.len()] == b'.'
            && f[name.len() + 1..].bytes().all(|c| c.is_ascii_digit())
        {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_space_is_read() {
        let d = tempfile::tempdir().unwrap();
        assert!(free_space(&d.path().join("not/yet/there")).is_some_and(|f| f > 0));
        assert!(ensure(d.path(), 1).is_ok());
        assert!(ensure(d.path(), u64::MAX / 2).is_err());
    }

    #[test]
    fn free_memory_is_read() {
        if cfg!(any(windows, target_os = "linux")) {
            assert!(free_memory().is_some_and(|m| m > 1024 * 1024));
        }
    }

    #[test]
    fn partial_volumes_are_removed() {
        let d = tempfile::tempdir().unwrap();
        let dest = d.path().join("a.7z");
        for f in ["a.7z", "a.7z.001", "a.7z.002", "a.7z.bak", "a.7z.rrec", "b.7z.001"] {
            std::fs::write(d.path().join(f), b"x").unwrap();
        }
        remove_partial(&dest);
        let mut left: Vec<_> = std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["a.7z.bak", "a.7z.rrec", "b.7z.001"]);
    }

    #[test]
    fn least_size_assumes_media_stays_full_size() {
        let s = SourceSize { compressed: 1000, other: 1000, files: 2 };
        assert_eq!(least_archive_size(s, Level::Store), 2000);
        assert_eq!(least_archive_size(s, Level::Balanced), 1100);
        assert_eq!(human(1_500_000_000), "1.5 GB");
    }
}
