//! Native backend for compressed tarballs (`.tar.gz`, `.tar.xz`, `.tar.bz2`,
//! `.tar.zst`). 7-Zip shows these as a single nested `.tar`, so Riddle RAR reads
//! and writes them itself to show the real file list. Compression runs
//! multi-threaded for xz and zstd.

use super::model::*;
use std::collections::BTreeMap;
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

/// What the readers below return once the job is cancelled. Not
/// `ErrorKind::Interrupted`: that means "try again", which would never end.
fn stopped() -> io::Error {
    io::Error::other("cancelled")
}

/// Reports a cancelled job as cancelled, whatever error stopping it caused.
fn or_cancelled<T>(result: EngineResult<T>, cancel: &CancelToken) -> EngineResult<T> {
    match result {
        Err(_) if cancel.is_cancelled() => Err(EngineError::Cancelled),
        r => r,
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
            return Err(stopped());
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
    list_entries(archive, &CancelToken::default())
}

fn list_entries(archive: &Path, cancel: &CancelToken) -> EngineResult<Listing> {
    let codec = detect(archive).ok_or_else(|| EngineError::Unsupported("Not a compressed tarball".into()))?;
    let file = File::open(archive)?;
    let size = file.metadata()?.len();
    let mut tar = tar::Archive::new(decoder(codec, Cancellable { inner: BufReader::new(file), cancel: cancel.clone() })?);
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
    EngineError::Failed(format!("The archive could not be read: {e}"))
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

/// Extracts `items` (all when empty). Returns a warning when links in the
/// archive could not be followed.
pub fn extract(
    archive: &Path,
    dest: &Path,
    items: &[String],
    overwrite: Overwrite,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<Option<String>> {
    or_cancelled(extract_entries(archive, dest, items, overwrite, cancel, on_progress), cancel)
}

/// A link inside the archive, extracted as a copy of what it points to.
struct Link {
    /// Its own path in the archive.
    path: String,
    /// The archive path it points to; `None` when that is outside the archive.
    points_to: Option<String>,
}

/// Where a symbolic link leads, as a path inside the archive.
fn resolve_link(path: &str, link: &str) -> Option<String> {
    if link.starts_with(['/', '\\']) || link.contains(':') {
        return None;
    }
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    for p in link.split(['/', '\\']) {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    Some(parts.join("/"))
}

fn extract_entries(
    archive: &Path,
    dest: &Path,
    items: &[String],
    overwrite: Overwrite,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<Option<String>> {
    let codec = detect(archive).ok_or_else(|| EngineError::Unsupported("Not a compressed tarball".into()))?;
    let file = File::open(archive)?;
    // Progress needs the total unpacked size, which a tarball only reveals by
    // reading it, so do a quick listing pass first (cheap next to writing files).
    let all_bytes: u64 = list_entries(archive, cancel)?
        .entries
        .iter()
        .filter(|e| !e.is_dir && is_selected(&e.path, items))
        .map(|e| e.size)
        .sum();
    let reader = Cancellable { inner: BufReader::new(file), cancel: cancel.clone() };
    let mut tar = tar::Archive::new(decoder(codec, reader)?);
    tar.set_preserve_mtime(true);
    std::fs::create_dir_all(dest)?;
    let zone = super::zone::read(archive);
    // Extracted files by archive path, and the links to turn into copies of
    // them at the end: a link may come before the file it points to.
    let mut written: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut links: Vec<Link> = Vec::new();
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
        let Some(target) = safe_join(dest, &path) else { continue };
        if kind.is_dir() {
            std::fs::create_dir_all(&target)?;
            continue;
        }
        if !(kind.is_file() || kind.is_symlink() || kind.is_hard_link()) {
            continue;
        }
        if kind.is_hard_link() || kind.is_symlink() {
            let link = e.link_name().ok().flatten().map(|l| l.to_string_lossy().to_string()).unwrap_or_default();
            // Hard links name their file from the top of the archive.
            let points_to = if kind.is_hard_link() { Some(clean_path(&link)) } else { resolve_link(&path, &link) };
            links.push(Link { path, points_to });
            continue;
        }
        let Some(target) = make_room(target, overwrite)? else {
            // Skipped: links to it still get the file that was kept.
            written.extend(safe_join(dest, &path).map(|kept| (path, kept)));
            continue;
        };
        e.unpack(&target).map_err(bad_archive)?;
        if let Some(zone) = &zone {
            let modified = e.header().mtime().ok();
            super::zone::mark(&target, zone);
            // Marking counts as a change, so set the file's own date again.
            if let Some(t) = modified {
                let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(t);
                let file = std::fs::OpenOptions::new().write(true).open(&target);
                let _ = file.and_then(|f| f.set_times(std::fs::FileTimes::new().set_modified(time)));
            }
        }
        done_bytes += e.header().size().unwrap_or(0);
        let pct = if all_bytes == 0 { 0.0 } else { (done_bytes as f32 / all_bytes as f32 * 100.0).min(99.0) };
        if (pct - last_pct).abs() >= 0.5 {
            last_pct = pct;
            on_progress(Progress { percent: pct, current: Some(path.clone()), bytes: None });
        }
        written.insert(path, target);
    }
    let lost = copy_links(dest, links, written, overwrite, cancel)?;
    on_progress(Progress { percent: 100.0, current: None, bytes: None });
    Ok((!lost.is_empty()).then(|| {
        format!(
            "{} not extracted, because what {} not in the extracted files: {}.",
            if lost.len() == 1 { "1 link was".to_string() } else { format!("{} links were", lost.len()) },
            if lost.len() == 1 { "it points to is" } else { "they point to is" },
            super::name_some(&lost)
        )
    }))
}

/// Makes sure `target` can be written, following the overwrite rule. `None`
/// means the existing file stays.
fn make_room(target: PathBuf, overwrite: Overwrite) -> EngineResult<Option<PathBuf>> {
    let mut target = target;
    if target.exists() {
        match overwrite {
            Overwrite::Skip => return Ok(None),
            Overwrite::Rename => target = free_name(&target),
            Overwrite::Overwrite => {
                let _ = std::fs::remove_file(&target);
            }
        }
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(Some(target))
}

/// Links need special rights on Windows, so write copies of what they point
/// to. Only files from this archive are copied, never others on the disk.
/// Returns the links that could not be followed.
fn copy_links(
    dest: &Path,
    links: Vec<Link>,
    mut written: BTreeMap<String, PathBuf>,
    overwrite: Overwrite,
    cancel: &CancelToken,
) -> EngineResult<Vec<String>> {
    let copy = |path: &str, from: &Path| -> EngineResult<Option<PathBuf>> {
        cancel.check()?;
        let Some(target) = safe_join(dest, path) else { return Ok(None) };
        let Some(target) = make_room(target, overwrite)? else { return Ok(None) };
        std::fs::copy(from, &target)?;
        Ok(Some(target))
    };
    // Links to files, until no more can be followed (a link may lead to a link).
    let mut left = links;
    loop {
        let before = left.len();
        let mut next = Vec::new();
        for l in left {
            match l.points_to.as_ref().and_then(|p| written.get(p)).cloned() {
                Some(from) => {
                    if let Some(target) = copy(&l.path, &from)? {
                        written.insert(l.path, target);
                    }
                }
                None => next.push(l),
            }
        }
        left = next;
        if left.len() == before || left.is_empty() {
            break;
        }
    }
    // Then links to folders. They copy real files only, not each other's
    // copies, so links that point around in circles can't grow without end.
    let mut lost = Vec::new();
    let folders: Vec<(String, String)> = left.iter().filter_map(|l| Some((l.path.clone(), l.points_to.clone()?))).collect();
    for l in &left {
        let inside = |p: &str, folder: &str| p.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'));
        let found: Vec<(&String, &PathBuf)> = match &l.points_to {
            Some(folder) if !folder.is_empty() && !inside(&l.path, folder) => {
                written.range(format!("{folder}/")..).take_while(|(p, _)| inside(p, folder)).collect()
            }
            _ => Vec::new(),
        };
        if found.is_empty() {
            lost.push(l.path.clone());
            continue;
        }
        let folder = l.points_to.as_deref().unwrap_or_default();
        for (p, from) in found {
            copy(&format!("{}{}", l.path, &p[folder.len()..]), from)?;
        }
        lost.extend(folders.iter().filter(|(p, _)| inside(p, folder)).map(|(p, _)| format!("{}{}", l.path, &p[folder.len()..])));
    }
    Ok(lost)
}


/// Sums file sizes under every source so creation can report real progress.
fn total_size(sources: &[PathBuf]) -> u64 {
    sources
        .iter()
        .flat_map(|s| walkdir::WalkDir::new(s).follow_links(true).into_iter().filter_map(Result::ok))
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
            return Err(stopped());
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

/// Passes on exactly `left` bytes, the size already written in the archive.
/// Anything else would shift every file after it and break the archive. A file
/// that grew is cut there; one that shrank is filled up with zeros.
struct ExactSize<'a, R> {
    inner: R,
    left: u64,
    changed: &'a mut bool,
}

impl<R: Read> Read for ExactSize<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 || buf.is_empty() {
            return Ok(0);
        }
        let want = buf.len().min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let mut n = self.inner.read(&mut buf[..want])?;
        if n == 0 {
            *self.changed = true;
            buf[..want].fill(0);
            n = want;
        }
        self.left -= n as u64;
        Ok(n)
    }
}

/// Files that need a word in the finished job's warning.
#[derive(Default)]
struct Notes {
    changed: Vec<String>,
    gone: Vec<String>,
    loops: Vec<String>,
}

impl Notes {
    fn warning(&self) -> Option<String> {
        let mut out = Vec::new();
        if !self.changed.is_empty() {
            out.push(format!(
                "Changed while the archive was being made, so the copy in the archive may be incomplete: {}.",
                super::name_some(&self.changed)
            ));
        }
        if !self.gone.is_empty() {
            out.push(format!("Not in the archive, because it was deleted or moved, or is a broken link: {}.", super::name_some(&self.gone)));
        }
        if !self.loops.is_empty() {
            out.push(format!("Not in the archive, because it is a link back to a folder it is in: {}.", super::name_some(&self.loops)));
        }
        (!out.is_empty()).then(|| out.join(" "))
    }
}

fn unreadable(name: &str, e: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(format!(
        "\"{name}\" could not be read, so the archive was not kept ({e}). Check that it can be opened (not in use by another program, not blocked by antivirus) and try again."
    ))
}

/// Writes `sources` (files or folders) into a new compressed tarball at `dest`.
/// Each source is stored under its own name, like 7-Zip does. Every file gets
/// in, or the job fails, or the returned warning names it.
pub fn create(
    dest: &Path,
    sources: &[PathBuf],
    codec: Codec,
    level: Level,
    cancel: &CancelToken,
    on_progress: ProgressFn,
) -> EngineResult<Option<String>> {
    let tmp = dest.with_extension("riddlerar-partial");
    let result = or_cancelled(write_all(&tmp, dest, sources, codec, level, cancel, &mut *on_progress), cancel);
    match result {
        Ok(notes) => {
            if dest.exists() {
                std::fs::remove_file(dest)?;
            }
            std::fs::rename(&tmp, dest)?;
            on_progress(Progress { percent: 100.0, current: None, bytes: None });
            Ok(notes.warning())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn write_all(
    tmp: &Path,
    dest: &Path,
    sources: &[PathBuf],
    codec: Codec,
    level: Level,
    cancel: &CancelToken,
    mut on_progress: ProgressFn,
) -> EngineResult<Notes> {
    let total = total_size(sources);
    let out = BufWriter::with_capacity(1 << 20, File::create(tmp)?);
    let mut builder = tar::Builder::new(encoder(codec, level, out)?);
    let mut notes = Notes::default();
    let mut done = 0u64;
    let mut last = -1.0f32;
    for src in sources {
        let base = src.parent().unwrap_or(Path::new(""));
        let name_of = |p: &Path| p.strip_prefix(base).unwrap_or(p).to_string_lossy().replace('\\', "/");
        // Links go in as what they point to, like in 7z and ZIP archives.
        for entry in walkdir::WalkDir::new(src).follow_links(true).sort_by_file_name() {
            cancel.check()?;
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    let name = name_of(e.path().unwrap_or(src));
                    if e.loop_ancestor().is_some() {
                        notes.loops.push(name);
                    } else if e.io_error().is_some_and(|e| e.kind() == io::ErrorKind::NotFound) {
                        notes.gone.push(name);
                    } else {
                        return Err(unreadable(&name, e));
                    }
                    continue;
                }
            };
            // The archive may be saved inside the folder that is being packed.
            if entry.path() == tmp || entry.path() == dest {
                continue;
            }
            let name = name_of(entry.path());
            if entry.file_type().is_dir() {
                builder.append_dir(&name, entry.path())?;
            } else if entry.file_type().is_file() {
                let file = match File::open(entry.path()) {
                    Ok(f) => f,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        notes.gone.push(name);
                        continue;
                    }
                    Err(e) => return Err(unreadable(&name, e)),
                };
                let meta = file.metadata().map_err(|e| unreadable(&name, e))?;
                let mut header = tar::Header::new_gnu();
                header.set_metadata(&meta);
                let mut changed = false;
                let reader = ProgressReader {
                    inner: ExactSize { inner: &file, left: meta.len(), changed: &mut changed },
                    done: &mut done,
                    total,
                    last: &mut last,
                    name: name.clone(),
                    cancel,
                    on_progress: &mut on_progress,
                };
                builder.append_data(&mut header, &name, reader).map_err(|e| unreadable(&name, e))?;
                if changed || file.metadata().is_ok_and(|now| now.len() != meta.len()) {
                    notes.changed.push(name);
                }
            }
        }
    }
    let mut w = builder.into_inner()?;
    w.flush()?;
    Ok(notes)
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

    fn paths(l: &Listing) -> Vec<&str> {
        let mut v: Vec<_> = l.entries.iter().map(|e| e.path.as_str()).collect();
        v.sort();
        v
    }

    /// Runs `f` on its own thread and fails instead of hanging the test run.
    fn within_a_minute<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(f()));
        rx.recv_timeout(std::time::Duration::from_secs(60)).expect("still running after a minute")
    }

    /// A log that a program keeps writing to: the archive gets the part that
    /// was there at the start and stays readable.
    #[test]
    fn a_file_that_changes_size_does_not_break_the_archive() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("f");
        std::fs::create_dir(&src).unwrap();
        let log = src.join("a.log");
        std::fs::write(src.join("b.txt"), "important").unwrap();
        for grows in [true, false] {
            std::fs::write(&log, vec![b'a'; 8_000_000]).unwrap();
            let arc = dir.path().join(format!("{grows}.tar.zst"));
            let mut changed = false;
            let log2 = log.clone();
            let warning = create(&arc, std::slice::from_ref(&src), Codec::Zstd, Level::Fast, &CancelToken::default(), &mut |p| {
                if !changed && p.current.as_deref() == Some("f/a.log") {
                    changed = true;
                    let mut f = std::fs::OpenOptions::new().append(true).open(&log2).unwrap();
                    if grows {
                        f.write_all(&vec![b'b'; 3_000_000]).unwrap();
                    } else {
                        drop(f);
                        std::fs::OpenOptions::new().write(true).open(&log2).unwrap().set_len(1000).unwrap();
                    }
                }
            })
            .unwrap();
            assert!(changed);
            assert!(warning.expect("a warning").contains("a.log"));
            assert_eq!(paths(&list(&arc).unwrap()), ["f", "f/a.log", "f/b.txt"]);
            let out = dir.path().join(format!("out-{grows}"));
            extract(&arc, &out, &[], Overwrite::Overwrite, &CancelToken::default(), &mut |_| {}).unwrap();
            assert_eq!(std::fs::metadata(out.join("f/a.log")).unwrap().len(), 8_000_000);
            assert_eq!(std::fs::read(out.join("f/b.txt")).unwrap(), b"important");
        }
    }

    #[test]
    fn cancel_stops_in_the_middle_of_a_big_file() {
        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("big.bin");
        std::fs::write(&big, vec![5u8; 30_000_000]).unwrap();
        for codec in [Codec::Gzip, Codec::Xz, Codec::Bzip2, Codec::Zstd] {
            let arc = dir.path().join(format!("n.{}", codec.name()));
            let (b, a) = (big.clone(), arc.clone());
            let r = within_a_minute(move || {
                let cancel = CancelToken::default();
                let stop = cancel.clone();
                create(&a, &[b], codec, Level::Fast, &cancel, &mut |_| stop.cancel())
            });
            assert!(matches!(r, Err(EngineError::Cancelled)), "{codec:?} {r:?}");
            assert!(!arc.exists());

            create(&arc, std::slice::from_ref(&big), codec, Level::Fast, &CancelToken::default(), &mut |_| {}).unwrap();
            let (a, out) = (arc.clone(), dir.path().join(format!("x-{}", codec.name())));
            let r = within_a_minute(move || {
                let cancel = CancelToken::default();
                cancel.cancel();
                extract(&a, &out, &[], Overwrite::Overwrite, &cancel, &mut |_| {})
            });
            assert!(matches!(r, Err(EngineError::Cancelled)), "{codec:?} {r:?}");
            // The reader stops too, not only the check between files.
            let cancel = CancelToken::default();
            cancel.cancel();
            let a = arc.clone();
            let r = within_a_minute(move || {
                let r = Cancellable { inner: File::open(&a).unwrap(), cancel };
                io::copy(&mut decoder(codec, r).unwrap(), &mut io::sink())
            });
            assert!(r.is_err(), "{codec:?}");
        }
    }

    /// Saving into the folder that is being packed must not pack the archive
    /// into itself.
    #[test]
    fn an_archive_does_not_swallow_itself() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("f");
        std::fs::create_dir(&src).unwrap();
        std::fs::write(src.join("a.txt"), "a").unwrap();
        let arc = src.join("backup.tar.gz");
        assert_eq!(create(&arc, std::slice::from_ref(&src), Codec::Gzip, Level::Fast, &CancelToken::default(), &mut |_| {}).unwrap(), None);
        assert_eq!(paths(&list(&arc).unwrap()), ["f", "f/a.txt"]);
    }

    /// Links go in as what they point to, like in 7z and ZIP archives.
    #[cfg(unix)]
    #[test]
    fn links_are_packed_as_their_contents() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("app");
        std::fs::create_dir_all(src.join("real")).unwrap();
        std::fs::write(src.join("real/a.txt"), "a").unwrap();
        symlink("real/a.txt", src.join("link.txt")).unwrap();
        symlink("real", src.join("folder")).unwrap();
        symlink("nowhere", src.join("broken")).unwrap();
        symlink("..", src.join("real/loop")).unwrap();
        let arc = dir.path().join("a.tar.gz");
        let warning = create(&arc, std::slice::from_ref(&src), Codec::Gzip, Level::Fast, &CancelToken::default(), &mut |_| {}).unwrap().expect("a warning");
        assert!(warning.contains("broken") && warning.contains("loop"), "{warning}");
        assert_eq!(paths(&list(&arc).unwrap()), ["app", "app/folder", "app/folder/a.txt", "app/link.txt", "app/real", "app/real/a.txt"]);
        let out = dir.path().join("out");
        extract(&arc, &out, &[], Overwrite::Overwrite, &CancelToken::default(), &mut |_| {}).unwrap();
        assert_eq!(std::fs::read(out.join("app/link.txt")).unwrap(), b"a");
    }

    /// Links in archives made on Linux become copies of what they point to.
    #[test]
    fn links_in_an_archive_are_extracted_as_copies() {
        let dir = tempfile::tempdir().unwrap();
        let arc = dir.path().join("linux.tar.gz");
        let gz = flate2::write::GzEncoder::new(File::create(&arc).unwrap(), flate2::Compression::fast());
        let mut b = tar::Builder::new(gz);
        let link = |b: &mut tar::Builder<_>, kind, name: &str, to: &str| {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(kind);
            h.set_size(0);
            h.set_mode(0o777);
            b.append_link(&mut h, name, to).unwrap();
        };
        // A link may come before the file it points to, or point to a link.
        link(&mut b, tar::EntryType::Symlink, "app/bin/run", "../lib/run.js");
        link(&mut b, tar::EntryType::Symlink, "app/bin/run2", "run");
        link(&mut b, tar::EntryType::Symlink, "app/current", "lib");
        link(&mut b, tar::EntryType::Symlink, "app/escape", "../../outside.txt");
        link(&mut b, tar::EntryType::Symlink, "app/self", ".");
        let mut h = tar::Header::new_gnu();
        h.set_size(3);
        h.set_mode(0o644);
        b.append_data(&mut h, "app/lib/run.js", &b"run"[..]).unwrap();
        link(&mut b, tar::EntryType::Link, "app/hard.js", "app/lib/run.js");
        b.into_inner().unwrap().finish().unwrap();

        std::fs::write(dir.path().join("outside.txt"), "private").unwrap();
        let out = dir.path().join("out");
        let warning = extract(&arc, &out, &[], Overwrite::Overwrite, &CancelToken::default(), &mut |_| {}).unwrap().expect("a warning");
        assert!(warning.contains("app/escape") && warning.contains("app/self") && !warning.contains("run"), "{warning}");
        for f in ["app/bin/run", "app/bin/run2", "app/current/run.js", "app/hard.js"] {
            assert_eq!(std::fs::read(out.join(f)).unwrap(), b"run", "{f}");
        }
        assert!(!out.join("app/escape").exists() && !out.join("app/self").exists());
    }
}
