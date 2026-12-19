//! Native backend for compressed tarballs (`.tar.gz`, `.tar.xz`, `.tar.bz2`,
//! `.tar.zst`). 7-Zip shows these as a single nested `.tar`, so Riddle RAR reads
//! and writes them itself to show the real file list. Compression runs
//! multi-threaded for xz and zstd.

use super::model::*;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Gzip,
    Xz,
    Bzip2,
    Zstd,
}

impl Codec {
    pub fn name(self) -> &'static str {
        match self {
            Codec::Gzip => "tar.gz",
            Codec::Xz => "tar.xz",
            Codec::Bzip2 => "tar.bz2",
            Codec::Zstd => "tar.zst",
        }
    }

    pub fn from_format(f: CreateFormat) -> Option<Codec> {
        match f {
            CreateFormat::TarGz => Some(Codec::Gzip),
            CreateFormat::TarXz => Some(Codec::Xz),
            CreateFormat::TarBz2 => Some(Codec::Bzip2),
            CreateFormat::TarZst => Some(Codec::Zstd),
            _ => None,
        }
    }
}

/// Picks the codec from the file name, or `None` for anything 7-Zip should handle.
pub fn detect(path: &Path) -> Option<Codec> {
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    let ends = |s: &[&str]| s.iter().any(|e| name.ends_with(e));
    if ends(&[".tar.gz", ".tgz"]) {
        Some(Codec::Gzip)
    } else if ends(&[".tar.xz", ".txz"]) {
        Some(Codec::Xz)
    } else if ends(&[".tar.bz2", ".tbz2", ".tbz"]) {
        Some(Codec::Bzip2)
    } else if ends(&[".tar.zst", ".tzst", ".tar.zstd"]) {
        Some(Codec::Zstd)
    } else {
        None
    }
}

/// Stops a running decode as soon as the job is cancelled.
struct Cancellable<R> {
    inner: R,
    cancel: CancelToken,
}

impl<R: Read> Read for Cancellable<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        self.inner.read(buf)
    }
}

fn decoder<'a, R: Read + 'a>(codec: Codec, r: R) -> io::Result<Box<dyn Read + 'a>> {
    Ok(match codec {
        Codec::Gzip => Box::new(flate2::read::MultiGzDecoder::new(r)),
        Codec::Xz => Box::new(xz2::read::XzDecoder::new_multi_decoder(r)),
        Codec::Bzip2 => Box::new(bzip2::read::MultiBzDecoder::new(r)),
        Codec::Zstd => Box::new(zstd::stream::read::Decoder::new(r)?),
    })
}

fn fmt_time(secs: u64) -> Option<String> {
    use chrono::{Local, TimeZone};
    Local
        .timestamp_opt(secs as i64, 0)
        .single()
        .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
}

pub fn list(archive: &Path) -> EngineResult<Listing> {
    let codec = detect(archive).ok_or_else(|| EngineError::Unsupported("Not a compressed tarball".into()))?;
    let file = File::open(archive)?;
    let size = file.metadata()?.len();
    let mut tar = tar::Archive::new(decoder(codec, BufReader::new(file))?);
    let mut entries = Vec::new();
    for e in tar.entries().map_err(bad_archive)? {
        let e = e.map_err(bad_archive)?;
        let h = e.header();
        let path = clean_path(&String::from_utf8_lossy(&e.path_bytes()));
        if path.is_empty() {
            continue;
        }
        let kind = h.entry_type();
        if !(kind.is_file() || kind.is_dir() || kind.is_symlink() || kind.is_hard_link()) {
            continue;
        }
        entries.push(Entry {
            path,
            is_dir: kind.is_dir(),
            size: h.size().unwrap_or(0),
            packed: None,
            modified: h.mtime().ok().and_then(fmt_time),
            encrypted: false,
            crc: None,
            method: None,
        });
    }
    add_implicit_dirs(&mut entries);
    Ok(Listing {
        path: archive.to_string_lossy().to_string(),
        format: codec.name().to_string(),
        method: None,
        solid: true,
        physical_size: size,
        can_modify: false,
        comment: None,
        has_recovery: false,
        problems: Vec::new(),
        entries,
    })
}

fn bad_archive(e: io::Error) -> EngineError {
    if e.kind() == io::ErrorKind::Interrupted {
        EngineError::Cancelled
    } else {
        EngineError::Failed(format!("The archive could not be read: {e}"))
    }
}

/// Joins an archive path onto `dest`, refusing `..`, absolute paths and drive
/// prefixes so a hostile archive cannot write outside the target folder.
pub fn safe_join(dest: &Path, rel: &str) -> Option<PathBuf> {
    let mut out = dest.to_path_buf();
    for c in Path::new(rel).components() {
        match c {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if rel.contains(':') && cfg!(windows) {
        return None;
    }
    Some(out)
}

/// Finds a free name like `file (2).txt` for the Rename overwrite mode.
pub fn free_name(path: &Path) -> PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let parent = path.parent().unwrap_or(Path::new(""));
    (2..)
        .map(|n| parent.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .expect("infinite range")
}

pub fn extract(
    archive: &Path,
    dest: &Path,
    items: &[String],
    overwrite: Overwrite,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<()> {
    let codec = detect(archive).ok_or_else(|| EngineError::Unsupported("Not a compressed tarball".into()))?;
    let file = File::open(archive)?;
    // Progress needs the total unpacked size, which a tarball only reveals by
    // reading it, so do a quick listing pass first (cheap next to writing files).
    let all_bytes: u64 = list(archive)?
        .entries
        .iter()
        .filter(|e| !e.is_dir && is_selected(&e.path, items))
        .map(|e| e.size)
        .sum();
    let reader = Cancellable { inner: BufReader::new(file), cancel: cancel.clone() };
    let mut tar = tar::Archive::new(decoder(codec, reader)?);
    tar.set_preserve_mtime(true);
    std::fs::create_dir_all(dest)?;
    let mut last_pct = -1.0f32;
    let mut done_bytes: u64 = 0;
    for e in tar.entries().map_err(bad_archive)? {
        cancel.check()?;
        let mut e = e.map_err(bad_archive)?;
        let path = clean_path(&String::from_utf8_lossy(&e.path_bytes()));
        if path.is_empty() || !is_selected(&path, items) {
            continue;
        }
        let kind = e.header().entry_type();
        let Some(mut target) = safe_join(dest, &path) else { continue };
        if kind.is_dir() {
            std::fs::create_dir_all(&target)?;
            continue;
        }
        if !(kind.is_file() || kind.is_symlink() || kind.is_hard_link()) {
            continue;
        }
        if target.exists() {
            match overwrite {
                Overwrite::Skip => continue,
                Overwrite::Rename => target = free_name(&target),
                Overwrite::Overwrite => {
                    let _ = std::fs::remove_file(&target);
                }
            }
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if kind.is_hard_link() || kind.is_symlink() {
            // Links are rare in Windows workflows: materialise them as copies when possible.
            if let Ok(Some(link)) = e.link_name() {
                if let Some(src) = safe_join(dest, &clean_path(&link.to_string_lossy())) {
                    if src.is_file() {
                        std::fs::copy(&src, &target)?;
                    }
                }
            }
            continue;
        }
        e.unpack(&target).map_err(bad_archive)?;
        done_bytes += e.header().size().unwrap_or(0);
        let pct = if all_bytes == 0 { 0.0 } else { (done_bytes as f32 / all_bytes as f32 * 100.0).min(99.0) };
        if (pct - last_pct).abs() >= 0.5 {
            last_pct = pct;
            on_progress(Progress { percent: pct, current: Some(path.clone()), bytes: None });
        }
    }
    on_progress(Progress { percent: 100.0, current: None, bytes: None });
    Ok(())
}

/// Sums file sizes under every source so creation can report real progress.
fn total_size(sources: &[PathBuf]) -> u64 {
    sources
        .iter()
        .flat_map(|s| walkdir::WalkDir::new(s).into_iter().filter_map(Result::ok))
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

struct ProgressReader<'a, 'b, R> {
    inner: R,
    done: &'a mut u64,
    total: u64,
    last: &'a mut f32,
    name: String,
    cancel: &'a CancelToken,
    on_progress: &'a mut ProgressFn<'b>,
}

impl<R: Read> Read for ProgressReader<'_, '_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let n = self.inner.read(buf)?;
        *self.done += n as u64;
        let pct = (*self.done as f32 / self.total.max(1) as f32 * 100.0).min(99.5);
        if pct - *self.last >= 0.5 {
            *self.last = pct;
            (self.on_progress)(Progress { percent: pct, current: Some(self.name.clone()), bytes: None });
        }
        Ok(n)
    }
}

fn encoder(codec: Codec, level: Level, w: BufWriter<File>) -> io::Result<Box<dyn Write>> {
    let threads = std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1);
    Ok(match codec {
        Codec::Gzip => {
            let l = match level {
                Level::Store => 0,
                Level::Fast => 1,
                Level::Balanced => 6,
                Level::Smallest => 9,
            };
            Box::new(flate2::write::GzEncoder::new(w, flate2::Compression::new(l)))
        }
        Codec::Bzip2 => {
            let l = match level {
                Level::Store | Level::Fast => 1,
                Level::Balanced => 6,
                Level::Smallest => 9,
            };
            Box::new(bzip2::write::BzEncoder::new(w, bzip2::Compression::new(l)))
        }
        Codec::Xz => {
            let preset = match level {
                Level::Store => 0,
                Level::Fast => 1,
                Level::Balanced => 6,
                Level::Smallest => 9,
            };
            let stream = xz2::stream::MtStreamBuilder::new()
                .threads(threads)
                .preset(preset)
                .check(xz2::stream::Check::Crc64)
                .encoder()
                .map_err(io::Error::other)?;
            Box::new(xz2::write::XzEncoder::new_stream(w, stream))
        }
        Codec::Zstd => {
            let l = match level {
                Level::Store => 1,
                Level::Fast => 3,
                Level::Balanced => 9,
                Level::Smallest => 19,
            };
            let mut enc = zstd::stream::write::Encoder::new(w, l)?;
            enc.multithread(threads)?;
            enc.include_checksum(true)?;
            Box::new(enc.auto_finish())
        }
    })
}

/// Writes `sources` (files or folders) into a new compressed tarball at `dest`.
/// Each source is stored under its own name, like 7-Zip does.
pub fn create(
    dest: &Path,
    sources: &[PathBuf],
    codec: Codec,
    level: Level,
    cancel: &CancelToken,
    mut on_progress: ProgressFn,
) -> EngineResult<()> {
    let total = total_size(sources);
    let tmp = dest.with_extension("riddlerar-partial");
    let result = (|| -> EngineResult<()> {
        let out = BufWriter::with_capacity(1 << 20, File::create(&tmp)?);
        let mut builder = tar::Builder::new(encoder(codec, level, out)?);
        builder.follow_symlinks(false);
        let mut done = 0u64;
        let mut last = -1.0f32;
        for src in sources {
            let base = src.parent().unwrap_or(Path::new(""));
            for entry in walkdir::WalkDir::new(src).sort_by_file_name() {
                cancel.check()?;
                let entry = entry.map_err(|e| EngineError::Failed(e.to_string()))?;
                let rel = entry.path().strip_prefix(base).unwrap_or(entry.path());
                let name = rel.to_string_lossy().replace('\\', "/");
                if entry.file_type().is_dir() {
                    builder.append_dir(&name, entry.path())?;
                } else if entry.file_type().is_file() {
                    let meta = entry.metadata().map_err(|e| EngineError::Failed(e.to_string()))?;
                    let mut header = tar::Header::new_gnu();
                    header.set_metadata(&meta);
                    let f = File::open(entry.path())?;
                    let reader = ProgressReader {
                        inner: f,
                        done: &mut done,
                        total,
                        last: &mut last,
                        name: name.clone(),
                        cancel,
                        on_progress: &mut on_progress,
                    };
                    builder.append_data(&mut header, &name, reader).map_err(bad_archive)?;
                }
            }
        }
        let mut w = builder.into_inner()?;
        w.flush()?;
        drop(w);
        Ok(())
    })();
    match result {
        Ok(()) => {
            if dest.exists() {
                std::fs::remove_file(dest)?;
            }
            std::fs::rename(&tmp, dest)?;
            on_progress(Progress { percent: 100.0, current: None, bytes: None });
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_codecs() {
        assert_eq!(detect(Path::new("a.tar.gz")), Some(Codec::Gzip));
        assert_eq!(detect(Path::new("A.TZST")), Some(Codec::Zstd));
        assert_eq!(detect(Path::new("a.gz")), None);
        assert_eq!(detect(Path::new("a.7z")), None);
    }

    #[test]
    fn safe_join_blocks_traversal() {
        let d = Path::new("/out");
        assert!(safe_join(d, "../evil").is_none());
        assert!(safe_join(d, "/abs").is_none());
        assert_eq!(safe_join(d, "a/b.txt").unwrap(), Path::new("/out/a/b.txt"));
    }

    #[test]
    fn round_trips_every_codec() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("folder");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("a.txt"), b"hello riddle").unwrap();
        std::fs::write(src.join("sub/b.bin"), vec![7u8; 100_000]).unwrap();
        for codec in [Codec::Gzip, Codec::Xz, Codec::Bzip2, Codec::Zstd] {
            let arc = dir.path().join(format!("out.{}", codec.name()));
            let cancel = CancelToken::default();
            create(&arc, std::slice::from_ref(&src), codec, Level::Balanced, &cancel, &mut |_| {}).unwrap();
            let l = list(&arc).unwrap();
            let files: Vec<_> = l.entries.iter().filter(|e| !e.is_dir).map(|e| e.path.clone()).collect();
            assert!(files.contains(&"folder/a.txt".to_string()), "{codec:?} {files:?}");
            assert!(files.contains(&"folder/sub/b.bin".to_string()));
            let out = dir.path().join(format!("x-{}", codec.name()));
            extract(&arc, &out, &["folder/sub".to_string()], Overwrite::Overwrite, &cancel, &mut |_| {}).unwrap();
            assert_eq!(std::fs::read(out.join("folder/sub/b.bin")).unwrap().len(), 100_000);
            assert!(!out.join("folder/a.txt").exists());
        }
    }
}
