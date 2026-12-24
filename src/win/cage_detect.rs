use std::collections::HashMap;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, IsWindow, GA_ROOT};

use super::win_util::{get_parent_pid, get_process_exe_name, get_window_pid, get_window_title};

const PID_CACHE_TTL: Duration = Duration::from_secs(15);

#[derive(Debug, Clone)]
struct CachedPid {
    is_cage: bool,
    checked_at: Instant,
}

/// Identifies whether any given HWND belongs to Claude Cage (the main `Cage.exe` WinForms/WebView2
/// window, `msedgewebview2.exe` child hosted inside `Cage.exe`, or ConPTY/OpenConsole windows
/// spawned under the `cage.exe` process tree).
pub struct CageDetector {
    target_exes: Vec<String>,
    pid_cache: HashMap<u32, CachedPid>,
}

impl CageDetector {
    pub fn new(target_process_names: &[String]) -> Self {
        let mut target_exes: Vec<String> = target_process_names
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        if target_exes.is_empty() {
            target_exes.push("cage.exe".to_string());
        }
        Self {
            target_exes,
            pid_cache: HashMap::new(),
        }
    }

    /// Returns true if `hwnd` belongs to a Cage window (any page/tab or spawned terminal).
    pub fn is_cage_window(&mut self, hwnd: HWND) -> bool {
        if hwnd.is_null() {
            return false;
        }
        unsafe {
            if IsWindow(hwnd) == 0 {
                return false;
            }
        }
        let root = unsafe {
            let r = GetAncestor(hwnd, GA_ROOT);
            if r.is_null() {
                hwnd
            } else {
                r
            }
        };

        let root_pid = get_window_pid(root);
        if self.is_cage_pid(root_pid) {
            return true;
        }

        let hwnd_pid = get_window_pid(hwnd);
        if hwnd_pid != root_pid && self.is_cage_pid(hwnd_pid) {
            return true;
        }

        // Fallback: check console windows with explicit " · Cage" title suffix in case a detached
        // console host reparented to WindowsTerminal.
        if let Some(exe) = get_process_exe_name(root_pid) {
            if matches!(
                exe.as_str(),
                "openconsole.exe" | "conhost.exe" | "windowsterminal.exe"
            ) {
                let title = get_window_title(root);
                if title.ends_with(" · Cage") || title == "Cage" {
                    return true;
                }
            }
        }

        false
    }

    fn is_cage_pid(&mut self, pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        let now = Instant::now();
        if let Some(entry) = self.pid_cache.get(&pid) {
            if now.duration_since(entry.checked_at) < PID_CACHE_TTL {
                return entry.is_cage;
            }
        }

        let result = self.compute_is_cage_pid(pid);
        // Prevent unbounded cache growth over long uptimes.
        if self.pid_cache.len() > 256 {
            self.pid_cache
                .retain(|_, v| now.duration_since(v.checked_at) < PID_CACHE_TTL);
        }
        self.pid_cache.insert(
            pid,
            CachedPid {
                is_cage: result,
                checked_at: now,
            },
        );
        result
    }

    fn compute_is_cage_pid(&self, pid: u32) -> bool {
        let Some(exe) = get_process_exe_name(pid) else {
            return false;
        };
        if self.target_exes.iter().any(|t| t == &exe) {
            return true;
        }
        // Only walk process ancestry for known host/console wrapper executables to keep lookup fast
        // and avoid false positives on unrelated child apps launched from a Cage shell.
        let is_wrapper = matches!(
            exe.as_str(),
            "msedgewebview2.exe" | "openconsole.exe" | "conhost.exe"
        );
        if !is_wrapper {
            return false;
        }

        let mut cur = pid;
        for _ in 0..4 {
            let Some(parent) = get_parent_pid(cur) else {
                break;
            };
            if parent == 0 || parent == cur {
                break;
            }
            if let Some(parent_exe) = get_process_exe_name(parent) {
                if self.target_exes.iter().any(|t| t == &parent_exe) {
                    return true;
                }
            }
            cur = parent;
        }
        false
    }
}
