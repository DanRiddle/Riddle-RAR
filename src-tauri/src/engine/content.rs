//! Looks at what is about to be compressed. Videos, photos, music and other
//! archives are already compressed: squeezing them again takes a long time
//! and saves almost nothing, so they are stored as they are (see
//! `create_split` in the engine).

use super::model::{CancelToken, EngineResult};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Extensions whose data is already compressed.
const COMPRESSED: &[&str] = &[
    // video
    "mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "flv", "mpg", "mpeg", "m2ts", "mts", "3gp",
    // (plain ".ts" is left out: it is far more often TypeScript code than video)
    // pictures
    "jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "avif", "jxl",
    // audio
    "mp3", "aac", "m4a", "ogg", "opus", "flac", "wma",
    // archives and packages
    "zip", "7z", "rar", "gz", "tgz", "xz", "txz", "bz2", "zst", "tzst", "cab", "jar", "apk", "msi", "dmg",
    // office files are zip inside
    "docx", "xlsx", "pptx", "odt", "ods", "odp", "epub",
];

pub fn is_compressed_name(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| COMPRESSED.iter().any(|c| c.eq_ignore_ascii_case(e)))
}

/// Smaller files compress in no time, so their content is not sampled.
const SAMPLE_MIN_FILE: u64 = 4 * 1024 * 1024;
const SAMPLE_LEN: usize = 64 * 1024;
const SAMPLES: u64 = 8;

/// True when the file's data does not shrink: encrypted files, game data,
/// videos with unusual names. Reads small pieces spread over the file, and
/// every one of them must be incompressible, so a file that is only partly
/// compressed is still compressed normally.
fn is_incompressible(path: &Path, len: u64) -> bool {
    if len < SAMPLE_MIN_FILE {
        return false;
    }
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut buf = vec![0u8; SAMPLE_LEN];
    let step = (len - SAMPLE_LEN as u64) / (SAMPLES - 1);
    (0..SAMPLES).all(|i| {
        f.seek(SeekFrom::Start(i * step)).is_ok()
            && f.read_exact(&mut buf).is_ok()
            && zstd::bulk::compress(&buf, 1).is_ok_and(|c| c.len() * 100 >= SAMPLE_LEN * 98)
    })
}

/// Files under `cwd/<names>`, as paths relative to `cwd`, sorted into those
/// that are already compressed and the rest.
#[derive(Default)]
pub struct Split {
    pub stored: Vec<String>,
    pub stored_bytes: u64,
    pub others: Vec<String>,
    pub other_bytes: u64,
    /// Folders or files the walk couldn't open (no permission and the like),
    /// relative to `cwd`. 7-Zip skips them too, with only a warning.
    pub unreadable: Vec<String>,
}

pub fn split(cwd: &Path, names: &[String], cancel: &CancelToken) -> EngineResult<Split> {
    let mut s = Split::default();
    for name in names {
        for entry in walkdir::WalkDir::new(cwd.join(name)).follow_links(true) {
            cancel.check()?;
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    let p = e.path().map(|p| p.strip_prefix(cwd).unwrap_or(p).to_string_lossy().to_string());
                    s.unreadable.push(p.unwrap_or_else(|| name.clone()));
                    continue;
                }
            };
            if !entry.file_type().is_file() {
                continue;
            }
            let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
            let Ok(rel) = entry.path().strip_prefix(cwd) else { continue };
            let text = rel.to_string_lossy().to_string();
            if is_compressed_name(rel) || is_incompressible(entry.path(), len) {
                s.stored.push(text);
                s.stored_bytes += len;
            } else {
                s.others.push(text);
                s.other_bytes += len;
            }
        }
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_already_compressed_files() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("f/sub")).unwrap();
        std::fs::write(d.path().join("f/sub/clip.MP4"), vec![0u8; 900]).unwrap();
        std::fs::write(d.path().join("f/notes.txt"), vec![0u8; 100]).unwrap();
        let s = split(d.path(), &["f".to_string()], &CancelToken::default()).unwrap();
        assert_eq!((s.stored_bytes, s.others.len(), s.other_bytes), (900, 1, 100));
        assert_eq!(s.stored, vec![Path::new("f").join("sub").join("clip.MP4").to_string_lossy().to_string()]);
        assert!(is_compressed_name(Path::new("a.tar.zst")));
        assert!(!is_compressed_name(Path::new("a.txt")));
        assert!(!is_compressed_name(Path::new("app.ts")));
    }

    /// Random bytes, like encrypted or already-compressed data.
    fn noise(len: usize) -> Vec<u8> {
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    #[test]
    fn samples_unknown_files() {
        let d = tempfile::tempdir().unwrap();
        let len = 5 * 1024 * 1024;
        let check = |name: &str, data: &[u8]| {
            let p = d.path().join(name);
            std::fs::write(&p, data).unwrap();
            is_incompressible(&p, data.len() as u64)
        };
        assert!(check("game.pak", &noise(len)));
        assert!(!check("log.txt", &b"a line of text\n".repeat(len / 15 + 1)));
        // Half noise, half zeros: still worth compressing.
        let mut half = noise(len / 2);
        half.resize(len, 0);
        assert!(!check("half.bin", &half));
        // Too small to bother reading twice.
        assert!(!check("small.bin", &noise(1000)));
    }
}
