//! Saved archive passwords ("password manager").
//!
//! The list is kept in `passwords.dat` in the config folder. On Windows the
//! file is encrypted with DPAPI, so only the same Windows user on the same PC
//! can read it. On other systems it is a JSON file only the owner can read.
//! A list from another account (a portable folder on a second PC) is left as
//! it is, and this account's list goes in a file next to it.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavedPassword {
    /// Optional note so the user can tell passwords apart, such as "Work".
    #[serde(default)]
    pub label: String,
    pub password: String,
}

const MAX_SAVED: usize = 200;

/// `passwords.dat`, `passwords-2.dat`, … A portable folder holds one list per
/// Windows account that used it, because each account can only read its own.
fn numbered_file(dir: &Path, n: u32) -> PathBuf {
    dir.join(if n == 1 { "passwords.dat".to_string() } else { format!("passwords-{n}.dat") })
}

const MAX_LISTS: u32 = 50;

/// This account's list and its file. When there is none yet, an empty list and
/// a file name that is free, so a list that can't be read is never overwritten.
fn own_list(dir: &Path) -> std::io::Result<(PathBuf, Vec<SavedPassword>)> {
    let mut free = None;
    for n in 1..=MAX_LISTS {
        let path = numbered_file(dir, n);
        match std::fs::read(&path) {
            Ok(raw) => {
                if let Some(list) = unprotect(&raw).and_then(|plain| serde_json::from_slice(&plain).ok()) {
                    return Ok((path, list));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                free.get_or_insert(path);
            }
            // In use or blocked: it may well be this account's list.
            Err(e) => return Err(e),
        }
    }
    free.map(|path| (path, Vec::new())).ok_or_else(|| std::io::Error::other("There are too many password lists in the settings folder."))
}

pub fn load(dir: &Path) -> Vec<SavedPassword> {
    own_list(dir).map(|(_, list)| list).unwrap_or_default()
}

pub fn save(dir: &Path, list: &[SavedPassword]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let (path, _) = own_list(dir)?;
    if list.is_empty() {
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    let plain = serde_json::to_vec(list)?;
    let data = protect(&plain).ok_or_else(|| std::io::Error::other("Windows could not encrypt the password list."))?;
    let tmp = dir.join("passwords.dat.tmp");
    write_private(&tmp, &data)?;
    std::fs::rename(tmp, path)
}

/// Cleans up a list from the UI: trims labels, drops empty and duplicate
/// passwords, and keeps the newest first.
pub fn normalize(list: Vec<SavedPassword>) -> Vec<SavedPassword> {
    let mut out: Vec<SavedPassword> = Vec::new();
    for mut p in list {
        if p.password.is_empty() || out.iter().any(|o| o.password == p.password) {
            continue;
        }
        p.label = p.label.trim().to_string();
        out.push(p);
    }
    out.truncate(MAX_SAVED);
    out
}

/// Adds a password at the top of the list (or moves it there).
pub fn remember(dir: &Path, password: &str, label: &str) -> std::io::Result<Vec<SavedPassword>> {
    let (_, mut list) = own_list(dir)?;
    let old_label = list.iter().find(|p| p.password == password).map(|p| p.label.clone());
    list.retain(|p| p.password != password);
    let label = if label.trim().is_empty() { old_label.unwrap_or_default() } else { label.to_string() };
    list.insert(0, SavedPassword { label, password: password.to_string() });
    let list = normalize(list);
    save(dir, &list)?;
    Ok(list)
}

#[cfg(unix)]
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    f.write_all(data)
}

#[cfg(not(unix))]
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, data)
}

#[cfg(windows)]
mod dpapi {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    /// Extra secret mixed into the encryption so other apps that use DPAPI for
    /// the same user can't decrypt this file by accident.
    const ENTROPY: &[u8] = b"Riddle-RAR saved passwords v1";

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 }
    }

    fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        // SAFETY: on success DPAPI returns a LocalAlloc'd buffer of cbData bytes.
        unsafe {
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            v
        }
    }

    pub fn protect(data: &[u8]) -> Option<Vec<u8>> {
        let input = blob(data);
        let entropy = blob(ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: all pointers are valid for the duration of the call.
        let ok = unsafe {
            CryptProtectData(&input, std::ptr::null(), &entropy, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        (ok != 0).then(|| take(out))
    }

    pub fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
        let input = blob(data);
        let entropy = blob(ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: all pointers are valid for the duration of the call.
        let ok = unsafe {
            CryptUnprotectData(&input, std::ptr::null_mut(), &entropy, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        (ok != 0).then(|| take(out))
    }
}

#[cfg(windows)]
fn protect(data: &[u8]) -> Option<Vec<u8>> {
    dpapi::protect(data)
}

#[cfg(windows)]
fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
    dpapi::unprotect(data)
}

#[cfg(not(windows))]
fn protect(data: &[u8]) -> Option<Vec<u8>> {
    Some(data.to_vec())
}

#[cfg(not(windows))]
fn unprotect(data: &[u8]) -> Option<Vec<u8>> {
    Some(data.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sp(label: &str, password: &str) -> SavedPassword {
        SavedPassword { label: label.into(), password: password.into() }
    }

    #[test]
    fn round_trip_and_remember_moves_to_top() {
        let d = tempfile::tempdir().unwrap();
        assert!(load(d.path()).is_empty());
        save(d.path(), &[sp("a", "one"), sp("b", "two")]).unwrap();
        assert_eq!(load(d.path()), vec![sp("a", "one"), sp("b", "two")]);
        let l = remember(d.path(), "two", "").unwrap();
        assert_eq!(l, vec![sp("b", "two"), sp("a", "one")]);
        save(d.path(), &[]).unwrap();
        assert!(!numbered_file(d.path(), 1).exists());
    }

    #[test]
    fn normalize_drops_empty_and_duplicates() {
        let l = normalize(vec![sp(" x ", "p"), sp("y", ""), sp("z", "p"), sp("", "q")]);
        assert_eq!(l, vec![sp("x", "p"), sp("", "q")]);
    }

    /// A portable folder moves between PCs, and each Windows account can only
    /// read its own list. (Unreadable data stands in for the other PC's list.)
    #[test]
    fn a_list_from_another_pc_is_never_overwritten() {
        let d = tempfile::tempdir().unwrap();
        let other: &[u8] = b"\x01\x00encrypted on another PC";
        std::fs::write(numbered_file(d.path(), 1), other).unwrap();
        assert!(load(d.path()).is_empty());
        remember(d.path(), "mine", "").unwrap();
        remember(d.path(), "second", "").unwrap();
        assert_eq!(load(d.path()), vec![sp("", "second"), sp("", "mine")]);
        // Deleting all of mine leaves the other list alone.
        save(d.path(), &[]).unwrap();
        assert!(load(d.path()).is_empty());
        assert_eq!(std::fs::read(numbered_file(d.path(), 1)).unwrap(), other);
    }

    #[test]
    fn my_list_is_found_after_the_other_pc_deletes_its_own() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(numbered_file(d.path(), 1), b"\x01other").unwrap();
        remember(d.path(), "mine", "").unwrap();
        std::fs::remove_file(numbered_file(d.path(), 1)).unwrap();
        assert_eq!(load(d.path()), vec![sp("", "mine")]);
    }
}
