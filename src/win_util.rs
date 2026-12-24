use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, RECT};
use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::Ime::{
    ImmGetContext, ImmGetDefaultIMEWnd, ImmReleaseContext, ImmSetConversionStatus,
    ImmSetOpenStatus, IME_CMODE_NATIVE, IME_CMODE_SYMBOL,
};

const IMC_GETCONVERSIONMODE: usize = 0x0001;
const IMC_GETOPENSTATUS: usize = 0x0005;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetClassNameW, GetGUIThreadInfo, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, SendMessageTimeoutW, GUITHREADINFO,
    SMTO_ABORTIFHUNG, SMTO_BLOCK, WM_IME_CONTROL,
};

use crate::config::AppConfig;

/// Unique extra-info tag placed on all synthetic `SendInput` events produced by `cage-s2t`
/// so our low-level keyboard hook never re-intercepts its own injected keystrokes.
pub const INJECTED_EXTRA_INFO: usize = 0x4341_4745_5332_5400usize; // "CAGES2T\0"

const RUN_REG_PATH: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const AUTOSTART_VALUE_NAME: &str = "CageS2T";

static LOG_ENABLED: AtomicBool = AtomicBool::new(true);
static CONSOLE_ECHO: AtomicBool = AtomicBool::new(false);
static LOG_LOCK: Mutex<()> = Mutex::new(());

pub fn init_logging(enabled: bool, console_echo: bool) {
    LOG_ENABLED.store(enabled, Ordering::Relaxed);
    CONSOLE_ECHO.store(console_echo, Ordering::Relaxed);
}

pub fn log_info(msg: &str) {
    write_log("INFO", msg);
}

pub fn log_warn(msg: &str) {
    write_log("WARN", msg);
}

fn write_log(level: &str, msg: &str) {
    let echo = CONSOLE_ECHO.load(Ordering::Relaxed);
    let file_on = LOG_ENABLED.load(Ordering::Relaxed);
    if !echo && !file_on {
        return;
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format!("[{ts}] [{level}] {msg}\n");
    if echo {
        let _ = std::io::stdout().write_all(line.as_bytes());
        let _ = std::io::stdout().flush();
    }
    if file_on {
        let _guard = LOG_LOCK.lock().ok();
        let path = AppConfig::log_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(meta) = std::fs::metadata(&path) {
            if meta.len() > 2 * 1024 * 1024 {
                let _ = std::fs::remove_file(&path);
            }
        }
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

pub fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn from_wide_slice(slice: &[u16]) -> String {
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..end])
}

pub fn enable_per_monitor_dpi() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn attach_parent_console_if_available() -> bool {
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) != 0 }
}

pub fn get_window_class(hwnd: HWND) -> String {
    if hwnd.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

pub fn get_window_title(hwnd: HWND) -> String {
    if hwnd.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 512];
    let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

pub fn get_window_pid(hwnd: HWND) -> u32 {
    if hwnd.is_null() {
        return 0;
    }
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    pid
}

pub fn get_window_rect(hwnd: HWND) -> Option<RECT> {
    if hwnd.is_null() {
        return None;
    }
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let ok = unsafe { GetWindowRect(hwnd, &mut rect) };
    if ok != 0 {
        Some(rect)
    } else {
        None
    }
}

/// Returns the lowercase executable filename (e.g. "cage.exe") for a given PID.
pub fn get_process_exe_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut size);
        CloseHandle(handle);
        if ok == 0 || size == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..size as usize]);
        let name = full
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(&full)
            .to_ascii_lowercase();
        Some(name)
    }
}

/// Returns parent PID for a given process using a Toolhelp32 snapshot.
pub fn get_parent_pid(target_pid: u32) -> Option<u32> {
    if target_pid == 0 {
        return None;
    }
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE || snap.is_null() {
            return None;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut result = None;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                if entry.th32ProcessID == target_pid {
                    result = Some(entry.th32ParentProcessID);
                    break;
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        result
    }
}

/// Finds the actual input-receiving child HWND for a foreground window.
/// For Cage (WinForms hosting out-of-process WebView2), `GetForegroundWindow()` returns the outer
/// `WindowsForms10` frame, while the real IME thread belongs to `Chrome_RenderWidgetHostHWND`
/// or `Chrome_WidgetWin_1`.
pub fn resolve_input_target_hwnd(top_hwnd: HWND) -> HWND {
    if top_hwnd.is_null() {
        return null_mut();
    }
    unsafe {
        let mut gti: GUITHREADINFO = std::mem::zeroed();
        gti.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        if GetGUIThreadInfo(0, &mut gti) != 0
            && !gti.hwndFocus.is_null()
            && gti.hwndFocus != top_hwnd
            && IsWindow(gti.hwndFocus) != 0
        {
            return gti.hwndFocus;
        }

        // Search visible child windows for Chromium/WebView2 render host first.
        struct SearchCtx {
            render_host: HWND,
            widget_win: HWND,
        }
        let mut ctx = SearchCtx {
            render_host: null_mut(),
            widget_win: null_mut(),
        };

        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let ctx = &mut *(lparam as *mut SearchCtx);
            let cls = get_window_class(hwnd);
            if cls == "Chrome_RenderWidgetHostHWND" {
                ctx.render_host = hwnd;
                return 0; // Found the exact render host.
            }
            if cls == "Chrome_WidgetWin_1" && ctx.widget_win.is_null() {
                ctx.widget_win = hwnd;
            }
            1
        }

        EnumChildWindows(top_hwnd, Some(enum_proc), (&mut ctx as *mut SearchCtx) as LPARAM);
        if !ctx.render_host.is_null() {
            return ctx.render_host;
        }
        if !ctx.widget_win.is_null() {
            return ctx.widget_win;
        }
        top_hwnd
    }
}

/// Queries whether the active input window currently has a Chinese IME in Chinese (native) mode.
/// Uses `SendMessageTimeoutW` with a short timeout so it can never hang on an unresponsive window.
pub fn is_chinese_ime_active_for_window(top_hwnd: HWND) -> bool {
    let target = resolve_input_target_hwnd(top_hwnd);
    if target.is_null() {
        return false;
    }
    unsafe {
        let tid = GetWindowThreadProcessId(target, null_mut());
        if tid == 0 {
            return false;
        }
        let hkl = GetKeyboardLayout(tid);
        let lang_id = (hkl as usize) & 0xFFFF;
        // Primary language ID 0x04 = LANG_CHINESE (0x0804 zh-CN, 0x0404 zh-TW, 0x0C04 zh-HK, 0x1004 zh-SG).
        if (lang_id & 0x03FF) != 0x0004 {
            return false;
        }

        let ime_wnd = ImmGetDefaultIMEWnd(target);
        if ime_wnd.is_null() {
            return false;
        }

        let mut open_status: usize = 0;
        let ok_open = SendMessageTimeoutW(
            ime_wnd,
            WM_IME_CONTROL,
            IMC_GETOPENSTATUS as usize,
            0,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            40,
            &mut open_status,
        );
        if ok_open == 0 || open_status == 0 {
            return false;
        }

        let mut conv_mode: usize = 0;
        let ok_conv = SendMessageTimeoutW(
            ime_wnd,
            WM_IME_CONTROL,
            IMC_GETCONVERSIONMODE as usize,
            0,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            40,
            &mut conv_mode,
        );
        if ok_conv == 0 {
            return false;
        }

        (conv_mode as u32 & IME_CMODE_NATIVE) != 0
    }
}

/// Ensures our own capture edit window is opened in Chinese native IME mode.
pub fn force_window_ime_chinese(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        let himc = ImmGetContext(hwnd);
        if !himc.is_null() {
            let _ = ImmSetOpenStatus(himc, 1);
            let _ = ImmSetConversionStatus(himc, IME_CMODE_NATIVE | IME_CMODE_SYMBOL, 0);
            let _ = ImmReleaseContext(hwnd, himc);
        }
    }
}

/// Checks if `cage-s2t` is registered in HKCU Run autostart.
pub fn is_autostart_enabled() -> bool {
    let subkey = to_wide_null(RUN_REG_PATH);
    let val_name = to_wide_null(AUTOSTART_VALUE_NAME);
    unsafe {
        let mut hkey: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return false;
        }
        let mut val_type: u32 = 0;
        let mut size: u32 = 0;
        let status = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            null_mut(),
            &mut val_type,
            null_mut(),
            &mut size,
        );
        RegCloseKey(hkey);
        status == 0 && size > 0
    }
}

/// Enables or disables HKCU Run autostart pointing to the current executable.
pub fn set_autostart_enabled(enable: bool) -> Result<(), String> {
    let subkey = to_wide_null(RUN_REG_PATH);
    let val_name = to_wide_null(AUTOSTART_VALUE_NAME);
    unsafe {
        let mut hkey: HKEY = null_mut();
        let status = RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_WRITE, &mut hkey);
        if status != 0 {
            return Err(format!("RegOpenKeyExW failed with code {status}"));
        }
        let res = if enable {
            let exe = std::env::current_exe()
                .map_err(|e| format!("current_exe failed: {e}"))?;
            let cmd = format!("\"{}\"", exe.display());
            let data = to_wide_null(&cmd);
            let st = RegSetValueExW(
                hkey,
                val_name.as_ptr(),
                0,
                REG_SZ,
                data.as_ptr() as *const u8,
                (data.len() * 2) as u32,
            );
            if st == 0 {
                Ok(())
            } else {
                Err(format!("RegSetValueExW failed with code {st}"))
            }
        } else {
            let st = RegDeleteValueW(hkey, val_name.as_ptr());
            if st == 0 || st == 2 {
                // 2 = ERROR_FILE_NOT_FOUND
                Ok(())
            } else {
                Err(format!("RegDeleteValueW failed with code {st}"))
            }
        };
        RegCloseKey(hkey);
        let _ = null::<u16>();
        res
    }
}
