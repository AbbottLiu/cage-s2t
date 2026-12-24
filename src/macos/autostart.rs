use std::fs;
use std::path::PathBuf;
use std::process::Command;

const LAUNCH_AGENT_LABEL: &str = "com.cages2t.app";

fn plist_path() -> Result<PathBuf, String> {
    let home = std::env::var("HOME").map_err(|_| "HOME environment variable not set".to_string())?;
    Ok(PathBuf::from(home)
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{LAUNCH_AGENT_LABEL}.plist")))
}

pub fn is_autostart_enabled() -> bool {
    plist_path().map(|p| p.exists()).unwrap_or(false)
}

pub fn set_autostart_enabled(enable: bool) -> Result<(), String> {
    let path = plist_path()?;
    if enable {
        let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
        let exe_str = escape_xml(&exe.to_string_lossy());
        let log_dir = crate::config::AppConfig::default_config_dir();
        let _ = fs::create_dir_all(&log_dir);
        let stdout_log = escape_xml(&log_dir.join("launchd.stdout.log").to_string_lossy());
        let stderr_log = escape_xml(&log_dir.join("launchd.stderr.log").to_string_lossy());

        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create LaunchAgents dir failed: {e}"))?;
        }

        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LAUNCH_AGENT_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe_str}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <false/>
    <key>ProcessType</key>
    <string>Interactive</string>
    <key>StandardOutPath</key>
    <string>{stdout_log}</string>
    <key>StandardErrorPath</key>
    <string>{stderr_log}</string>
</dict>
</plist>
"#
        );
        fs::write(&path, plist).map_err(|e| format!("write plist failed: {e}"))?;
        let _ = Command::new("/bin/launchctl")
            .args(["unload", &path.to_string_lossy()])
            .status();
        let _ = Command::new("/bin/launchctl")
            .args(["load", "-w", &path.to_string_lossy()])
            .status();
        Ok(())
    } else {
        if path.exists() {
            let _ = Command::new("/bin/launchctl")
                .args(["unload", "-w", &path.to_string_lossy()])
                .status();
            fs::remove_file(&path).map_err(|e| format!("remove plist failed: {e}"))?;
        }
        Ok(())
    }
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
