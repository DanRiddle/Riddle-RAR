//! Looks at what is about to be compressed. Videos, photos, music and other
//! archives are already compressed: squeezing them again takes a long time
//! and saves almost nothing, so they are stored as they are (see
//! `create_split` in the engine).

use std::path::Path;

/// Extensions whose data is already compressed.
const COMPRESSED: &[&str] = &[
    // video
    "mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "flv", "mpg", "mpeg", "ts", "m2ts", "3gp",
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

/// Files under `cwd/<names>` that are already compressed, as paths relative
/// to `cwd`, plus the byte counts of both kinds.
pub struct Split {
    pub stored: Vec<String>,
    pub stored_bytes: u64,
    pub other_files: u64,
    pub other_bytes: u64,
}

pub fn split(cwd: &Path, names: &[String]) -> Split {
    let mut s = Split { stored: Vec::new(), stored_bytes: 0, other_files: 0, other_bytes: 0 };
    for name in names {
        for entry in walkdir::WalkDir::new(cwd.join(name)).into_iter().filter_map(Result::ok) {
            if !entry.file_type().is_file() {
                continue;
            }
            let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
            match entry.path().strip_prefix(cwd) {
                Ok(rel) if is_compressed_name(rel) => {
                    s.stored.push(rel.to_string_lossy().to_string());
                    s.stored_bytes += len;
                }
                _ => {
                    s.other_files += 1;
                    s.other_bytes += len;
                }
            }
        }
    }
    s
}

/// 7-Zip switches that leave already-compressed files out of a pass.
pub fn exclude_switches() -> Vec<String> {
    COMPRESSED.iter().map(|e| format!("-xr!*.{e}")).collect()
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
        let s = split(d.path(), &["f".to_string()]);
        assert_eq!((s.stored_bytes, s.other_files, s.other_bytes), (900, 1, 100));
        assert_eq!(s.stored, vec![Path::new("f").join("sub").join("clip.MP4").to_string_lossy().to_string()]);
        assert!(is_compressed_name(Path::new("a.tar.zst")));
        assert!(!is_compressed_name(Path::new("a.txt")));
    }
}
