use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::models::Language;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
#[allow(dead_code)]
pub const GITHUB_REPO: &str = "Titu5z/UnityBP";
pub const RELEASES_API_URL: &str = "https://api.github.com/repos/Titu5z/UnityBP/releases/latest";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub lang: Language,
    pub auto_check_updates: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            lang: Language::Hu,
            auto_check_updates: true,
        }
    }
}

fn settings_path() -> Option<PathBuf> {
    let base = env::var_os("APPDATA")
        .or_else(|| env::var_os("LOCALAPPDATA"))
        .map(PathBuf::from)?;
    Some(base.join("UnityBP").join("settings.json"))
}

pub fn load_settings() -> AppSettings {
    if let Some(p) = settings_path() {
        if let Ok(text) = fs::read_to_string(p) {
            if let Ok(s) = serde_json::from_str::<AppSettings>(&text) {
                return s;
            }
        }
    }
    AppSettings::default()
}

pub fn save_settings(settings: &AppSettings) {
    if let Some(p) = settings_path() {
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(settings) {
            let _ = fs::write(p, text);
        }
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct UpdateInfo {
    pub latest_version: String,
    pub download_url: String,
    pub release_url: String,
    pub notes: String,
}

#[derive(Debug)]
pub enum UpdateMsg {
    UpToDate(String),
    UpdateAvailable(UpdateInfo),
    CheckFailed(String),
    DownloadFinished(Result<PathBuf, String>),
}

/// Parses `"v1.2.3"` / `"1.2.3"` into `(major, minor, patch)`.
pub fn parse_semver(tag: &str) -> Option<(u32, u32, u32)> {
    let clean = tag.trim().trim_start_matches(['v', 'V']);
    let mut parts = clean.split('.');
    let maj = parts.next()?.parse::<u32>().ok()?;
    let min = parts.next().unwrap_or("0").split('-').next()?.parse::<u32>().ok()?;
    let pat = parts.next().unwrap_or("0").split('-').next()?.parse::<u32>().ok()?;
    Some((maj, min, pat))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(c), Some(l)) => l > c,
        _ => false,
    }
}

fn hidden_curl() -> Command {
    let mut cmd = Command::new("curl.exe");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Queries the public GitHub Releases API for the latest `UnityBP` release.
pub fn check_latest_release() -> Result<Option<UpdateInfo>, String> {
    let output = hidden_curl()
        .args([
            "-fsSL",
            "--max-time",
            "10",
            "-H",
            &format!("User-Agent: UnityBP/{CURRENT_VERSION}"),
            "-H",
            "Accept: application/vnd.github+json",
            RELEASES_API_URL,
        ])
        .output()
        .map_err(|e| format!("curl error: {e}"))?;

    if !output.status.success() {
        return Err(format!("GitHub API request failed ({})", output.status));
    }

    let val: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|e| format!("invalid JSON: {e}"))?;
    let tag = val
        .get("tag_name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing tag_name in release JSON".to_string())?;
    let release_url = val
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("https://github.com/Titu5z/UnityBP/releases")
        .to_string();
    let notes = val
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    if !is_newer_version(CURRENT_VERSION, tag) {
        return Ok(None);
    }

    // Locate UnityBP.exe asset URL
    let mut download_url = String::new();
    if let Some(assets) = val.get("assets").and_then(|v| v.as_array()) {
        for a in assets {
            let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if name.eq_ignore_ascii_case("UnityBP.exe") {
                if let Some(url) = a.get("browser_download_url").and_then(|v| v.as_str()) {
                    download_url = url.to_string();
                    break;
                }
            }
        }
        // Fallback: first .exe asset
        if download_url.is_empty() {
            for a in assets {
                let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
                if name.to_ascii_lowercase().ends_with(".exe") {
                    if let Some(url) = a.get("browser_download_url").and_then(|v| v.as_str()) {
                        download_url = url.to_string();
                        break;
                    }
                }
            }
        }
    }

    if download_url.is_empty() {
        return Err("newer release found, but no UnityBP.exe asset is attached".into());
    }

    Ok(Some(UpdateInfo {
        latest_version: tag.trim().to_string(),
        download_url,
        release_url,
        notes,
    }))
}

/// Downloads the updated executable next to the running binary and validates its PE `MZ` header.
pub fn download_update(download_url: &str) -> Result<PathBuf, String> {
    let exe_path = env::current_exe().map_err(|e| format!("cannot locate current exe: {e}"))?;
    let exe_dir = exe_path
        .parent()
        .ok_or_else(|| "current exe has no parent dir".to_string())?;
    let temp_exe = exe_dir.join("UnityBP_update_new.exe");

    let output = hidden_curl()
        .args([
            "-fsSL",
            "--max-time",
            "120",
            "-H",
            &format!("User-Agent: UnityBP/{CURRENT_VERSION}"),
            "-o",
        ])
        .arg(&temp_exe)
        .arg(download_url)
        .output()
        .map_err(|e| format!("download failed: {e}"))?;

    if !output.status.success() {
        let _ = fs::remove_file(&temp_exe);
        return Err(format!("download exited with {}", output.status));
    }

    let bytes = fs::read(&temp_exe).map_err(|e| format!("cannot verify downloaded exe: {e}"))?;
    if bytes.len() < 1024 * 100 || &bytes[..2] != b"MZ" {
        let _ = fs::remove_file(&temp_exe);
        return Err("downloaded file is not a valid Windows executable".into());
    }

    Ok(temp_exe)
}

/// Spawns a detached helper script that waits for `UnityBP.exe` to exit, replaces it with
/// `new_exe`, restarts the new version, and deletes itself.
pub fn apply_update_and_restart(new_exe: &PathBuf) -> Result<(), String> {
    let current_exe = env::current_exe().map_err(|e| format!("cannot locate current exe: {e}"))?;
    let script_path = env::temp_dir().join("unitybp_self_update.cmd");

    let cur_str = current_exe.display().to_string();
    let new_str = new_exe.display().to_string();

    let script = format!(
        "@echo off\r\n\
        setlocal\r\n\
        set \"TARGET={cur_str}\"\r\n\
        set \"SOURCE={new_str}\"\r\n\
        for /L %%I in (1,1,30) do (\r\n\
            move /Y \"%SOURCE%\" \"%TARGET%\" >nul 2>&1\r\n\
            if not errorlevel 1 goto LAUNCH\r\n\
            ping -n 2 127.0.0.1 >nul\r\n\
        )\r\n\
        goto END\r\n\
        :LAUNCH\r\n\
        start \"\" \"%TARGET%\"\r\n\
        :END\r\n\
        del \"%~f0\" >nul 2>&1\r\n"
    );

    fs::write(&script_path, script).map_err(|e| format!("failed to write updater script: {e}"))?;

    let mut cmd = Command::new("cmd.exe");
    cmd.arg("/C").arg(&script_path);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000 | 0x0000_0008); // CREATE_NO_WINDOW | DETACHED_PROCESS
    }
    cmd.spawn()
        .map_err(|e| format!("failed to launch updater script: {e}"))?;
    Ok(())
}
