//! Windows marks downloaded files with a hidden "Zone.Identifier" note, which
//! makes SmartScreen and Office careful with them. 7-Zip passes the mark on to
//! the files it extracts (`-snz`); this does the same for the files Riddle RAR
//! writes itself. Other systems have no such mark, so nothing happens there.

use std::path::Path;

#[cfg(windows)]
fn stream(path: &Path) -> std::path::PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(":Zone.Identifier");
    s.into()
}

/// The mark of a downloaded file, or `None` when it has none.
#[cfg(windows)]
pub fn read(path: &Path) -> Option<Vec<u8>> {
    std::fs::read(stream(path)).ok()
}

/// Marks `path`. Drives without support for it (FAT, some network shares) are
/// skipped, as 7-Zip does.
#[cfg(windows)]
pub fn mark(path: &Path, zone: &[u8]) {
    let _ = std::fs::write(stream(path), zone);
}

#[cfg(not(windows))]
pub fn read(_: &Path) -> Option<Vec<u8>> {
    None
}

#[cfg(not(windows))]
pub fn mark(_: &Path, _: &[u8]) {}

/// Copies the mark of `from`, if it has one, to `to`.
pub fn copy(from: &Path, to: &Path) {
    if let Some(zone) = read(from) {
        mark(to, &zone);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::super::{convert, create, extract, make_sfx, model::*, CreateRequest};
    use super::*;

    /// Every way out of a downloaded archive keeps the mark.
    #[test]
    fn files_from_a_downloaded_archive_stay_marked() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        std::fs::write(src.join("setup.exe"), "MZ").unwrap();
        let zone = b"[ZoneTransfer]\r\nZoneId=3\r\n";
        let cancel = CancelToken::default();
        let sources = [src];
        for (format, name) in [(CreateFormat::SevenZ, "a.7z"), (CreateFormat::Zip, "a.zip"), (CreateFormat::TarZst, "a.tar.zst")] {
            let arc = dir.path().join(name);
            let req = CreateRequest {
                dest: &arc, sources: &sources, format, level: Level::Fast,
                password: None, encrypt_names: false, volume_size: None, sfx: false,
            };
            create(&req, &cancel, &mut |_| {}).unwrap();
            let get = |out: &Path, items: &[String], base: &str| {
                extract(&arc, out, items, base, None, Overwrite::Overwrite, &cancel, &mut |_| {}).unwrap();
            };
            let plain = dir.path().join(format!("plain-{name}"));
            get(&plain, &[], "");
            assert!(read(&plain.join("src/setup.exe")).is_none(), "{name}");
            mark(&arc, zone);
            let out = dir.path().join(format!("out-{name}"));
            get(&out, &[], "");
            assert!(read(&out.join("src/setup.exe")).is_some(), "{name}");
            let part = dir.path().join(format!("part-{name}"));
            get(&part, &["src/setup.exe".into()], "src");
            assert!(read(&part.join("setup.exe")).is_some(), "{name}");
            let converted = convert(&arc, CreateFormat::Zip, Level::Fast, None, None, &cancel, &mut |_| {}).unwrap();
            assert!(read(&converted).is_some(), "{name}");
        }
        let module = dir.path().join("7z.sfx");
        std::fs::write(&module, "MZ").unwrap();
        assert!(read(&make_sfx(&dir.path().join("a.7z"), &module).unwrap()).is_some());
    }
}
