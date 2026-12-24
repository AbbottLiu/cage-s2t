use crate::config::AppConfig;

use super::objc::{
    class, msg_bool1, msg_i32_0, msg_id0, msg_id1, nsstring_to_rust, sel, with_autorelease_pool,
    Id, NSApplicationActivateIgnoringOtherApps, NSUInteger,
};

#[derive(Debug, Clone)]
pub struct FrontAppInfo {
    pub pid: i32,
    pub name: String,
    pub bundle_id: String,
    pub exe_name: String,
    pub is_self: bool,
    pub is_cage: bool,
}

pub struct CageDetector {
    target_names_lower: Vec<String>,
    target_exes_lower: Vec<String>,
    self_pid: i32,
}

impl CageDetector {
    pub fn new(cfg: &AppConfig) -> Self {
        let mut target_names_lower: Vec<String> = cfg
            .macos_target_apps
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        if target_names_lower.is_empty() {
            target_names_lower.push("cage".to_string());
            target_names_lower.push("claude cage".to_string());
        }

        let mut target_exes_lower: Vec<String> = cfg
            .target_process_names
            .iter()
            .map(|s| {
                let low = s.trim().to_ascii_lowercase();
                low.strip_suffix(".exe").unwrap_or(&low).to_string()
            })
            .filter(|s| !s.is_empty())
            .collect();
        if target_exes_lower.is_empty() {
            target_exes_lower.push("cage".to_string());
        }

        Self {
            target_names_lower,
            target_exes_lower,
            self_pid: std::process::id() as i32,
        }
    }

    pub fn frontmost_app(&self) -> Option<FrontAppInfo> {
        with_autorelease_pool(|| unsafe {
            let ws = msg_id0(class("NSWorkspace"), sel("sharedWorkspace"));
            if ws.is_null() {
                return None;
            }
            let app = msg_id0(ws, sel("frontmostApplication"));
            self.inspect_running_app(app)
        })
    }

    pub fn inspect_running_app(&self, app: Id) -> Option<FrontAppInfo> {
        if app.is_null() {
            return None;
        }
        unsafe {
            let pid = msg_i32_0(app, sel("processIdentifier"));
            let name = nsstring_to_rust(msg_id0(app, sel("localizedName")));
            let bundle_id = nsstring_to_rust(msg_id0(app, sel("bundleIdentifier")));
            let exe_url = msg_id0(app, sel("executableURL"));
            let exe_name = if !exe_url.is_null() {
                nsstring_to_rust(msg_id0(exe_url, sel("lastPathComponent")))
            } else {
                String::new()
            };

            let is_self = pid == self.self_pid;
            let is_cage = !is_self && self.matches_cage(&name, &bundle_id, &exe_name);

            Some(FrontAppInfo {
                pid,
                name,
                bundle_id,
                exe_name,
                is_self,
                is_cage,
            })
        }
    }

    fn matches_cage(&self, name: &str, bundle_id: &str, exe_name: &str) -> bool {
        let name_low = name.to_ascii_lowercase();
        let bundle_low = bundle_id.to_ascii_lowercase();
        let exe_low = exe_name.to_ascii_lowercase();

        // Never falsely match our own app bundle even if launched from another PID.
        if bundle_low.contains("cages2t") || exe_low.contains("cage-s2t") {
            return false;
        }

        if self.target_names_lower.iter().any(|t| name_low == *t) {
            return true;
        }
        if self.target_exes_lower.iter().any(|t| exe_low == *t) {
            return true;
        }
        // Match Claude Cage bundle IDs such as `*.cage`, `*.claude-cage`, etc.
        if !bundle_low.is_empty()
            && (bundle_low.ends_with(".cage")
                || bundle_low.ends_with(".claude-cage")
                || bundle_low.contains("claude-cage")
                || bundle_low.contains("claudecage"))
        {
            return true;
        }
        false
    }
}

/// Activates a target running application by PID (e.g. returning focus to Cage after CaptureBar flushes).
pub fn activate_app_by_pid(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    with_autorelease_pool(|| unsafe {
        let app = msg_id1::<i32>(
            class("NSRunningApplication"),
            sel("runningApplicationWithProcessIdentifier:"),
            pid,
        );
        if app.is_null() {
            return false;
        }
        msg_bool1::<NSUInteger>(
            app,
            sel("activateWithOptions:"),
            NSApplicationActivateIgnoringOtherApps,
        )
    })
}

/// Returns PID of the current frontmost macOS application.
pub fn frontmost_pid() -> i32 {
    with_autorelease_pool(|| unsafe {
        let ws = msg_id0(class("NSWorkspace"), sel("sharedWorkspace"));
        if ws.is_null() {
            return 0;
        }
        let app = msg_id0(ws, sel("frontmostApplication"));
        if app.is_null() {
            return 0;
        }
        msg_i32_0(app, sel("processIdentifier"))
    })
}
