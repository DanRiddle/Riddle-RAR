//! User settings and custom themes, stored as plain files in the app config
//! folder (`%APPDATA%\com.riddlecoding.riddlerar` on Windows).

use crate::engine::model::{CreateFormat, Level, Overwrite};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const MAX_RECENT: usize = 12;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// `system`, a built-in theme id, or `custom:<file name>`.
    pub theme: String,
    pub recent: Vec<String>,
    pub overwrite: Overwrite,
    pub create_format: CreateFormat,
    pub create_level: Level,
    pub open_folder_after_extract: bool,
    pub confirm_delete: bool,
    pub show_ratio: bool,
    /// Explorer right-click menu: `None` until first run decides (on by default).
    pub explorer_menu: Option<bool>,
    pub show_preview: bool,
    pub recovery_percent: u32,
    /// Download and install new versions when the app starts.
    pub auto_update: bool,
    /// Try saved passwords before asking when an archive is locked.
    pub try_saved_passwords: bool,
    /// Compression presets shown in the Create dialog.
    pub profiles: Vec<Profile>,
}

/// A named set of Create dialog choices, such as "Email (ZIP, 25 MB parts)".
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub name: String,
    pub format: CreateFormat,
    pub level: Level,
    #[serde(default)]
    pub encrypt_names: bool,
    #[serde(default)]
    pub volume_size: Option<u64>,
    #[serde(default)]
    pub sfx: bool,
    /// Ask for a password when this profile is picked.
    #[serde(default)]
    pub ask_password: bool,
}

const MB: u64 = 1024 * 1024;

pub fn builtin_profiles() -> Vec<Profile> {
    let p = |name: &str, format, level, volume_size, sfx, ask_password| Profile {
        name: name.into(),
        format,
        level,
        encrypt_names: ask_password,
        volume_size,
        sfx,
        ask_password,
    };
    vec![
        p("Email attachment (ZIP, 25 MB parts)", CreateFormat::Zip, Level::Balanced, Some(25 * MB), false, false),
        p("Backup (7z, smallest)", CreateFormat::SevenZ, Level::Smallest, None, false, false),
        p("Private (7z, password, hidden names)", CreateFormat::SevenZ, Level::Balanced, None, false, true),
        p("Quick (ZIP, fast)", CreateFormat::Zip, Level::Fast, None, false, false),
        p("Self-extracting program (.exe)", CreateFormat::SevenZ, Level::Balanced, None, true, false),
        p("Linux / server (tar.zst)", CreateFormat::TarZst, Level::Balanced, None, false, false),
        p("Big backup, fastest (tar.zst, all cores)", CreateFormat::TarZst, Level::Fast, None, false, false),
    ]
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: "dark".into(),
            recent: Vec::new(),
            overwrite: Overwrite::Rename,
            create_format: CreateFormat::SevenZ,
            create_level: Level::Balanced,
            open_folder_after_extract: true,
            confirm_delete: true,
            show_ratio: true,
            explorer_menu: None,
            show_preview: true,
            recovery_percent: 5,
            auto_update: true,
            try_saved_passwords: true,
            profiles: builtin_profiles(),
        }
    }
}

fn file(dir: &Path) -> PathBuf {
    dir.join("settings.json")
}

pub fn load(dir: &Path) -> Settings {
    std::fs::read_to_string(file(dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(dir: &Path, s: &Settings) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join("settings.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(s)?)?;
    std::fs::rename(tmp, file(dir))
}

pub fn push_recent(s: &mut Settings, path: &str) {
    s.recent.retain(|p| !p.eq_ignore_ascii_case(path));
    s.recent.insert(0, path.to_string());
    s.recent.truncate(MAX_RECENT);
}

#[derive(Debug, Clone, Serialize)]
pub struct CustomTheme {
    pub id: String,
    pub name: String,
    pub css: String,
}

pub fn themes_dir(dir: &Path) -> PathBuf {
    dir.join("themes")
}

/// Reads every `*.css` file in the themes folder. A theme can name itself with
/// a first-line comment such as `/* name: Ocean */`.
pub fn custom_themes(dir: &Path) -> Vec<CustomTheme> {
    let Ok(read) = std::fs::read_dir(themes_dir(dir)) else { return Vec::new() };
    let mut out: Vec<CustomTheme> = read
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("css")))
        .filter_map(|p| {
            let css = std::fs::read_to_string(&p).ok()?;
            let stem = p.file_stem()?.to_string_lossy().to_string();
            let name = css
                .lines()
                .next()
                .and_then(|l| l.split_once("name:"))
                .map(|(_, n)| n.trim_end_matches("*/").trim().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| stem.clone());
            Some(CustomTheme { id: format!("custom:{stem}"), name, css })
        })
        .collect();
    out.sort_by_key(|t| t.name.to_lowercase());
    out
}

pub const SAMPLE_THEME: &str = r#"/* name: My Theme */
/* Copy this file, rename it, and change the colours. Riddle RAR picks up every
   .css file in this folder: choose it under Settings > Theme. Restart is not needed,
   just reopen the Theme menu. */
:root[data-theme="custom:sample-theme"] {
  --bg: #14161a;
  --bg-elev: #1b1e24;
  --bg-sunken: #0f1114;
  --bg-hover: #242830;
  --bg-active: #2c313b;
  --border: #2a2f38;
  --text: #e8eaee;
  --text-dim: #9aa1ad;
  --accent: #4fd1c5;
  --accent-text: #0b1515;
  --danger: #ff6b6b;
  --ok: #51cf66;
  --warn: #fcc419;
  color-scheme: dark;
}
"#;

pub fn ensure_sample_theme(dir: &Path) {
    let td = themes_dir(dir);
    if std::fs::create_dir_all(&td).is_ok() {
        let p = td.join("sample-theme.css");
        if !p.exists() {
            let _ = std::fs::write(p, SAMPLE_THEME);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_is_deduplicated_and_capped() {
        let mut s = Settings::default();
        for i in 0..20 {
            push_recent(&mut s, &format!("/a/{i}.zip"));
        }
        push_recent(&mut s, "/a/5.zip");
        assert_eq!(s.recent.len(), MAX_RECENT);
        assert_eq!(s.recent[0], "/a/5.zip");
        assert_eq!(s.recent.iter().filter(|p| *p == "/a/5.zip").count(), 1);
    }

    #[test]
    fn reads_custom_theme_names() {
        let d = tempfile::tempdir().unwrap();
        ensure_sample_theme(d.path());
        let t = custom_themes(d.path());
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].name, "My Theme");
        assert_eq!(t[0].id, "custom:sample-theme");
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let s: Settings = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
        assert_eq!(s.theme, "light");
        assert!(s.confirm_delete);
        assert!(s.try_saved_passwords);
        assert_eq!(s.profiles, builtin_profiles());
    }

    #[test]
    fn profiles_round_trip() {
        let s = Settings::default();
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"volumeSize\":26214400"));
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back.profiles, s.profiles);
    }
}
