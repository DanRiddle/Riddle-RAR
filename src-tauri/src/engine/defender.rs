//! Virus scan through Microsoft Defender's command-line scanner (MpCmdRun.exe),
//! which ships with Windows 10 and 11. Defender looks inside archives itself.
//! Riddle RAR only reports what it finds and never deletes anything.

use super::model::*;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScanReport {
    pub clean: bool,
    pub threats: Vec<String>,
    pub scanner: String,
}

/// Finds MpCmdRun.exe: the newest platform folder first, then the classic location.
pub fn scanner() -> Option<PathBuf> {
    let program_data = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    let platform = program_data.join(r"Microsoft\Windows Defender\Platform");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(&platform)
        .map(|r| r.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.join("MpCmdRun.exe").is_file()).collect())
        .unwrap_or_default();
    versions.sort();
    if let Some(latest) = versions.pop() {
        return Some(latest.join("MpCmdRun.exe"));
    }
    let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    let classic = program_files.join(r"Windows Defender\MpCmdRun.exe");
    classic.is_file().then_some(classic)
}

/// Pulls threat names out of MpCmdRun's output.
pub fn parse_threats(output: &str) -> Vec<String> {
    let mut threats: Vec<String> = output
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            let (k, v) = l.split_once(':')?;
            (k.trim().eq_ignore_ascii_case("Threat")).then(|| v.trim().to_string())
        })
        .filter(|t| !t.is_empty())
        .collect();
    threats.dedup();
    threats
}

/// Scans a file or folder. Exit code 0 means clean, 2 means threats were found.
pub fn scan(path: &Path, cancel: &CancelToken, on_progress: ProgressFn) -> EngineResult<ScanReport> {
    let exe = scanner().ok_or_else(|| {
        EngineError::Unsupported("Microsoft Defender's scanner (MpCmdRun.exe) was not found on this PC.".into())
    })?;
    on_progress(Progress { percent: 5.0, current: Some("Microsoft Defender is scanning…".into()), bytes: None });
    let mut c = Command::new(&exe);
    c.args(["-Scan", "-ScanType", "3", "-DisableRemediation", "-File"]).arg(path);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let mut child = c.spawn()?;
    let mut out = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut out, &mut s);
        s
    });
    cancel.attach(child);
    let status = cancel.wait()?;
    let text = reader.join().unwrap_or_default();
    if cancel.is_cancelled() {
        return Err(EngineError::Cancelled);
    }
    let threats = parse_threats(&text);
    match status.code() {
        Some(0) => Ok(ScanReport { clean: true, threats: Vec::new(), scanner: exe.to_string_lossy().into() }),
        Some(2) => Ok(ScanReport { clean: false, threats, scanner: exe.to_string_lossy().into() }),
        code => Err(EngineError::Failed(format!(
            "Microsoft Defender could not scan this file (code {}). {}",
            code.unwrap_or(-1),
            text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_threat_lines() {
        let out = "Scan starting...\nScan finished.\nScanning C:\\x.zip found 1 threats.\n\n<===========================LIST OF DETECTED THREATS==========================>\n----------------------------- Threat information ------------------------------\nThreat                  : Virus:DOS/EICAR_Test_File\nResources               : 1 total\n    file                : C:\\x.zip->eicar.com\n";
        assert_eq!(parse_threats(out), vec!["Virus:DOS/EICAR_Test_File".to_string()]);
        assert!(parse_threats("Scan finished. found no threats").is_empty());
    }
}
