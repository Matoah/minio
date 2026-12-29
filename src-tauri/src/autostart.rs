use crate::errors::{AppError, AppResult};
use std::path::PathBuf;

const AGENT_LABEL: &str = "com.matoah.minio-desktop";

/// Path of the LaunchAgent plist that launches the app at login.
pub fn launch_agent_path() -> AppResult<PathBuf> {
    let home = dirs::home_dir()
        .ok_or_else(|| AppError::new("no_home", "无法确定用户主目录"))?;
    Ok(home
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{AGENT_LABEL}.plist")))
}

/// Escape XML special characters for plist string values.
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub fn plist_content(executable: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{AGENT_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#,
        exe = xml_escape(executable)
    )
}

/// Apply the login-start setting. Returns Ok(false) when the app is not
/// running from an `.app` bundle (e.g. dev builds), so we never write a
/// LaunchAgent pointing at a cargo target binary.
pub fn apply_login_start(enabled: bool) -> AppResult<bool> {
    let Some(exe) = std::env::current_exe().ok() else {
        return Ok(false);
    };
    let exe_str = exe.to_string_lossy().to_string();
    let is_bundle = exe_str.contains(".app/Contents/MacOS/");
    let plist = launch_agent_path()?;

    if !enabled {
        if plist.exists() {
            std::fs::remove_file(&plist)?;
        }
        return Ok(true);
    }
    if !is_bundle {
        // Dev build: remember the preference, but do not register a login item.
        return Ok(false);
    }
    if let Some(parent) = plist.parent() {
        std::fs::create_dir_all(parent)?;
    }
    crate::runtime::write_file_atomic(&plist, plist_content(&exe_str).as_bytes())?;
    Ok(true)
}

pub fn is_login_start_registered() -> bool {
    launch_agent_path().map(|p| p.exists()).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_contains_escaped_executable() {
        let content = plist_content("/Applications/MinIO & <Desktop>.app/Contents/MacOS/minio-desktop");
        assert!(content.contains("<key>Label</key>"));
        assert!(content.contains(AGENT_LABEL));
        assert!(content.contains("MinIO &amp; &lt;Desktop&gt;.app"));
        assert!(!content.contains("MinIO & <Desktop>"));
    }

    #[test]
    fn launch_agent_path_is_under_library() {
        let p = launch_agent_path().unwrap();
        assert!(p.ends_with("Library/LaunchAgents/com.matoah.minio-desktop.plist"));
    }
}
