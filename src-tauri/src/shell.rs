//! Explorer right-click menu and command-line requests.
//!
//! The menu is a classic cascading "Riddle RAR" entry written under
//! HKEY_CURRENT_USER (no admin rights). On Windows 11 it appears under
//! "Show more options". Each item starts `riddle-rar.exe --action <name> "%1"`;
//! when several files are selected Explorer starts one process per file, and
//! the single-instance plugin funnels them all into the first window, which
//! gathers them into one job.

use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Request {
    /// `open`, `add`, `zip`, `7z`, `extract-here`, `extract-to`, `extract`, `scan`.
    pub action: String,
    pub paths: Vec<String>,
}

pub const ACTIONS: &[&str] = &["open", "add", "zip", "7z", "extract-here", "extract-to", "extract", "scan"];

/// Reads `[--action NAME] paths...` (the first item, the program, is skipped).
pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Option<Request> {
    let mut action = "open".to_string();
    let mut paths = Vec::new();
    let mut it = args.into_iter().skip(1);
    while let Some(a) = it.next() {
        if a == "--action" {
            if let Some(v) = it.next() {
                if ACTIONS.contains(&v.as_str()) {
                    action = v;
                }
            }
        } else if !a.starts_with("--") {
            paths.push(a);
        }
    }
    (!paths.is_empty()).then_some(Request { action, paths })
}

/// Archive types that get the extract items in their own menu.
#[cfg(windows)]
const ARCHIVE_EXTS: &[&str] = &[
    "7z", "zip", "rar", "tar", "gz", "tgz", "xz", "txz", "bz2", "tbz2", "zst", "tzst", "iso", "cab", "wim", "arj", "lzh", "001",
];

#[cfg(windows)]
mod imp {
    use super::ARCHIVE_EXTS;
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    /// Compress menu on every file and folder.
    const KEY: &str = "RiddleRAR";
    /// Extract menu on archive files. A separate key so Explorer never has to
    /// pick between two verbs with the same name.
    const ARCHIVE_KEY: &str = "RiddleRAR.Extract";

    fn roots() -> Vec<String> {
        let mut v = vec![r"Software\Classes\*\shell".to_string(), r"Software\Classes\Directory\shell".to_string()];
        v.extend(ARCHIVE_EXTS.iter().map(|e| format!(r"Software\Classes\SystemFileAssociations\.{e}\shell")));
        v
    }

    fn write_menu(root: &str, key: &str, label: &str, exe: &str, items: &[(&str, &str, &str)]) -> std::io::Result<()> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (menu, _) = hkcu.create_subkey(format!(r"{root}\{key}"))?;
        menu.set_value("MUIVerb", &label)?;
        menu.set_value("Icon", &format!("\"{exe}\",0"))?;
        menu.set_value("SubCommands", &"")?;
        menu.set_value("MultiSelectModel", &"Player")?;
        for (i, (id, label, action)) in items.iter().enumerate() {
            let (item, _) = menu.create_subkey(format!(r"shell\{:02}{id}", i + 1))?;
            item.set_value("MUIVerb", label)?;
            item.set_value("MultiSelectModel", &"Player")?;
            let (cmd, _) = item.create_subkey("command")?;
            cmd.set_value("", &format!("\"{exe}\" --action {action} \"%1\""))?;
        }
        Ok(())
    }

    pub fn install(exe: &str) -> std::io::Result<()> {
        let compress = [
            ("add", "Add to archive…", "add"),
            ("zip", "Compress to ZIP", "zip"),
            ("7z", "Compress to 7z", "7z"),
            ("scan", "Scan with Microsoft Defender", "scan"),
        ];
        write_menu(r"Software\Classes\*\shell", KEY, "Riddle RAR", exe, &compress)?;
        write_menu(r"Software\Classes\Directory\shell", KEY, "Riddle RAR", exe, &compress)?;
        let archive = [
            ("open", "Open in Riddle RAR", "open"),
            ("xhere", "Extract here (smart)", "extract-here"),
            ("xto", "Extract to its own folder", "extract-to"),
            ("x", "Extract files…", "extract"),
        ];
        for e in ARCHIVE_EXTS {
            write_menu(&format!(r"Software\Classes\SystemFileAssociations\.{e}\shell"), ARCHIVE_KEY, "Extract with Riddle RAR", exe, &archive)?;
        }
        Ok(())
    }

    pub fn uninstall() -> std::io::Result<()> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        for root in roots() {
            if let Ok(k) = hkcu.open_subkey_with_flags(&root, winreg::enums::KEY_ALL_ACCESS) {
                let _ = k.delete_subkey_all(KEY);
                let _ = k.delete_subkey_all(ARCHIVE_KEY);
            }
        }
        Ok(())
    }

    pub fn installed() -> bool {
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(format!(r"Software\Classes\*\shell\{KEY}"))
            .is_ok()
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn install(_exe: &str) -> std::io::Result<()> {
        Err(std::io::Error::other("The Explorer menu is only available on Windows."))
    }
    pub fn uninstall() -> std::io::Result<()> {
        Ok(())
    }
    pub fn installed() -> bool {
        false
    }
}

pub fn supported() -> bool {
    cfg!(windows)
}

pub fn install() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    imp::install(&exe.to_string_lossy())
}

pub fn uninstall() -> std::io::Result<()> {
    imp::uninstall()
}

pub fn installed() -> bool {
    imp::installed()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_actions_and_paths() {
        assert_eq!(parse_args(args(&["app"])), None);
        assert_eq!(
            parse_args(args(&["app", "C:\\a.zip"])),
            Some(Request { action: "open".into(), paths: vec!["C:\\a.zip".into()] })
        );
        assert_eq!(
            parse_args(args(&["app", "--action", "zip", "C:\\docs"])),
            Some(Request { action: "zip".into(), paths: vec!["C:\\docs".into()] })
        );
        // Unknown actions fall back to open; unknown switches are ignored.
        assert_eq!(parse_args(args(&["app", "--action", "format-c", "--x", "f"])).unwrap().action, "open");
    }
}
