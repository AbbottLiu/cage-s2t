#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cage_detect;
mod capture_bar;
mod clipboard;
mod config;
mod converter;
mod ime_switch;
mod injector;
mod tray;
mod win_util;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, Ordering};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
    WPARAM,
};
use windows_sys::Win32::System::DataExchange::{
    AddClipboardFormatListener, RemoveClipboardFormatListener,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL,
    MOD_NOREPEAT, VK_CAPITAL, VK_CONTROL, VK_INSERT, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RSHIFT,
    VK_RWIN, VK_SHIFT, VK_SPACE, VK_V,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetForegroundWindow, GetMessageW, IsWindow, KillTimer, MessageBoxW, PostMessageW,
    PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SetTimer, SetWindowsHookExW,
    TranslateMessage, UnhookWindowsHookEx, EVENT_SYSTEM_FOREGROUND, HHOOK, KBDLLHOOKSTRUCT,
    LLKHF_INJECTED, MB_ICONINFORMATION, MB_OK, MSG, WH_KEYBOARD_LL, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_APP, WM_CLIPBOARDUPDATE, WM_CLOSE, WM_COMMAND, WM_DESTROY,
    WM_ENDSESSION, WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_RBUTTONUP,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER, WNDCLASSEXW,
};

use crate::cage_detect::CageDetector;
use crate::capture_bar::{CaptureBar, WM_APP_CAPTURE_FLUSHED};
use crate::clipboard::ClipboardGuard;
use crate::config::{AppConfig, TargetVariant, TypingMode};
use crate::converter::{convert_to_traditional, warmup};
use crate::ime_switch::ImeModeSwitcher;
use crate::tray::{
    TrayController, CMD_EXIT, CMD_IME_RESYNC, CMD_MODE_CAPTURE, CMD_MODE_IME_HOTKEY,
    CMD_OPEN_CAPTURE_BAR, CMD_OPEN_CONFIG, CMD_OPEN_LOG, CMD_TOGGLE_AUTOSTART,
    CMD_TOGGLE_AUTO_FLUSH, CMD_TOGGLE_CLIPBOARD, CMD_TOGGLE_ENABLED, CMD_TOGGLE_ENTER_NEWLINE,
    CMD_TOGGLE_RESTORE_CLIP, CMD_VARIANT_HANT, CMD_VARIANT_HK, CMD_VARIANT_TW, WM_TRAY_ICON,
};
use crate::win_util::{
    attach_parent_console_if_available, enable_per_monitor_dpi, init_logging, is_autostart_enabled,
    is_chinese_ime_active_for_window, log_info, log_warn, set_autostart_enabled, to_wide_null,
    INJECTED_EXTRA_INFO,
};

const MAIN_CLASS_NAME: &str = "CageS2TMainWindowClass";
const SINGLE_INSTANCE_MUTEX: &str = "Local\\CageS2T_SingleInstance_Mutex_v1";

const HOTKEY_TOGGLE_ENABLE: i32 = 1;
const HOTKEY_OPEN_CAPTURE: i32 = 2;

const WM_APP_START_CAPTURE: u32 = WM_APP + 10;
const WM_APP_REFRESH_IME: u32 = WM_APP + 11;
const WM_APP_FOREGROUND_CHANGED: u32 = WM_APP + 12;

const TIMER_IME_POLL: usize = 3001;
const TIMER_IME_RECHECK: usize = 3002;
const TIMER_IME_SWITCH_SETTLE: usize = 3003;

// Fast lock-free state shared with WH_KEYBOARD_LL (zero syscalls on hot path).
static MAIN_HWND_ATOMIC: AtomicIsize = AtomicIsize::new(0);
static ACTIVE_CAGE_HWND: AtomicIsize = AtomicIsize::new(0);
static HOOK_ENABLED: AtomicBool = AtomicBool::new(true);
static HOOK_CLIPBOARD_ENABLED: AtomicBool = AtomicBool::new(true);
static HOOK_TYPING_MODE: AtomicU8 = AtomicU8::new(0); // 0 = CaptureBar, 1 = ImeHotkey
static HOOK_CAGE_ACTIVE: AtomicBool = AtomicBool::new(false);
static HOOK_CHINESE_IME: AtomicBool = AtomicBool::new(false);
static HOOK_IME_STALE: AtomicBool = AtomicBool::new(false);
static HOOK_ACTIVATING_CAPTURE: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusZone {
    Outside,
    Cage(isize),
    CaptureBar,
}

/// Pure lightweight in-memory state. Invariant: NEVER hold an `APP_STATE` borrow across any
/// Win32 API that can pump or send messages (`Shell_NotifyIconW`, `TrackPopupMenu`,
/// `SendMessageTimeoutW`, `OpenClipboard`, `ShowWindow`, `SetForegroundWindow`, `SendInput`).
struct AppState {
    main_hwnd: HWND,
    taskbar_created_msg: u32,
    cfg: AppConfig,
    zone: FocusZone,
    last_cage_hwnd: HWND,
    pending_vks: VecDeque<u16>,
    swallow_keyup_vks: Vec<u16>,
}

thread_local! {
    static APP_STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
    static DETECTOR: RefCell<Option<CageDetector>> = const { RefCell::new(None) };
    static CLIPBOARD: RefCell<Option<ClipboardGuard>> = const { RefCell::new(None) };
    static IME_SWITCHER: RefCell<Option<ImeModeSwitcher>> = const { RefCell::new(None) };
    static TRAY: RefCell<Option<TrayController>> = const { RefCell::new(None) };
    static KB_HOOK: RefCell<HHOOK> = const { RefCell::new(null_mut()) };
}

fn sync_atomics(cfg: &AppConfig, zone: FocusZone, last_cage_hwnd: HWND) {
    HOOK_ENABLED.store(cfg.enabled, Ordering::Relaxed);
    HOOK_CLIPBOARD_ENABLED.store(cfg.convert_clipboard, Ordering::Relaxed);
    HOOK_TYPING_MODE.store(
        match cfg.typing_mode {
            TypingMode::CaptureBar => 0,
            TypingMode::ImeHotkey => 1,
        },
        Ordering::Relaxed,
    );
    let cage_direct = matches!(zone, FocusZone::Cage(_));
    HOOK_CAGE_ACTIVE.store(cage_direct, Ordering::Relaxed);
    ACTIVE_CAGE_HWND.store(last_cage_hwnd as isize, Ordering::Relaxed);
}

fn clipboard_converted_count() -> u64 {
    CLIPBOARD.with(|slot| {
        slot.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().map(|c| c.converted_count))
            .unwrap_or(0)
    })
}

fn update_tray_icon() {
    let snap = APP_STATE.with(|slot| {
        slot.borrow().as_ref().map(|st| {
            let cage_active = matches!(st.zone, FocusZone::Cage(_) | FocusZone::CaptureBar);
            (st.cfg.clone(), cage_active)
        })
    });
    let Some((cfg, cage_active)) = snap else {
        return;
    };
    let total = clipboard_converted_count() + CaptureBar::injected_count();
    TRAY.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some(tray) = guard.as_mut() {
                tray.update(&cfg, cage_active, total);
            }
        }
    });
}

fn notify_tray_balloon(title: &str, body: &str) {
    let snap = APP_STATE.with(|slot| {
        slot.borrow().as_ref().map(|st| {
            let cage_active = matches!(st.zone, FocusZone::Cage(_) | FocusZone::CaptureBar);
            (st.cfg.clone(), cage_active)
        })
    });
    let Some((cfg, cage_active)) = snap else {
        return;
    };
    TRAY.with(|slot| {
        if let Ok(guard) = slot.try_borrow() {
            if let Some(tray) = guard.as_ref() {
                tray.notify_balloon(&cfg, cage_active, title, body);
            }
        }
    });
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has_cli = !args.is_empty();
    let console_mode = args.iter().any(|a| a == "--console" || a == "-c");

    if has_cli {
        attach_parent_console_if_available();
    }

    if let Some(code) = handle_one_shot_cli(&args) {
        std::process::exit(code);
    }

    enable_per_monitor_dpi();

    let cfg = AppConfig::load();
    init_logging(cfg.enable_logging, console_mode);

    // Log any unexpected panic into cage-s2t.log for instant diagnostics.
    std::panic::set_hook(Box::new(|info| {
        log_warn(&format!("PANIC: {info}"));
    }));

    // Enforce single running instance.
    let mutex_handle = acquire_single_instance_mutex();
    if mutex_handle.is_null() {
        let title = to_wide_null("Cage 簡轉繁");
        let body = to_wide_null("Cage 簡轉繁工具已經在系統托盤中運行，請查看右下角托盤圖標。");
        unsafe {
            MessageBoxW(
                null_mut(),
                body.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONINFORMATION,
            );
        }
        return;
    }

    warmup(cfg.variant);
    log_info(&format!(
        "Cage 簡轉繁啟動 | 變體={} | 模式={} | 配置={}",
        cfg.variant.short_label(),
        cfg.typing_mode.short_label(),
        AppConfig::config_path().display()
    ));

    let hinstance: HINSTANCE = unsafe { GetModuleHandleW(null()) };
    let main_hwnd = match create_main_window(hinstance) {
        Ok(h) => h,
        Err(e) => {
            log_warn(&format!("创建主消息窗口失败: {e}"));
            unsafe { CloseHandle(mutex_handle) };
            return;
        }
    };
    MAIN_HWND_ATOMIC.store(main_hwnd as isize, Ordering::Relaxed);

    if let Err(e) = CaptureBar::init(
        hinstance,
        main_hwnd,
        cfg.variant,
        cfg.auto_flush_idle_ms,
        cfg.enter_submits_newline,
    ) {
        log_warn(&format!("初始化捕获条失败: {e}"));
    }

    let taskbar_created_msg = unsafe {
        let msg_name = to_wide_null("TaskbarCreated");
        RegisterWindowMessageW(msg_name.as_ptr())
    };

    DETECTOR.with(|s| *s.borrow_mut() = Some(CageDetector::new(&cfg.target_process_names)));
    CLIPBOARD.with(|s| *s.borrow_mut() = Some(ClipboardGuard::new(main_hwnd)));
    IME_SWITCHER.with(|s| *s.borrow_mut() = Some(ImeModeSwitcher::new(&cfg.ime_toggle_hotkey)));

    let mut tray = TrayController::new(main_hwnd);
    tray.add(&cfg, false, 0);
    TRAY.with(|s| *s.borrow_mut() = Some(tray));

    APP_STATE.with(|slot| {
        *slot.borrow_mut() = Some(AppState {
            main_hwnd,
            taskbar_created_msg,
            cfg: cfg.clone(),
            zone: FocusZone::Outside,
            last_cage_hwnd: null_mut(),
            pending_vks: VecDeque::new(),
            swallow_keyup_vks: Vec::new(),
        });
    });
    sync_atomics(&cfg, FocusZone::Outside, null_mut());

    // Register clipboard listener, global hotkeys, foreground event hook, and keyboard hook.
    unsafe {
        AddClipboardFormatListener(main_hwnd);
        RegisterHotKey(
            main_hwnd,
            HOTKEY_TOGGLE_ENABLE,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            b'T' as u32,
        );
        RegisterHotKey(
            main_hwnd,
            HOTKEY_OPEN_CAPTURE,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            b'I' as u32,
        );
    }

    let event_hook: HWINEVENTHOOK = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            null_mut(),
            Some(win_event_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    };

    let kb_hook: HHOOK = unsafe {
        SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard_proc), hinstance, 0)
    };
    KB_HOOK.with(|h| *h.borrow_mut() = kb_hook);
    if kb_hook.is_null() {
        log_warn("安裝低級鍵盤鉤子失敗，打字捕獲可能不可用");
    }

    // Evaluate initial foreground window in case Cage is already focused on launch.
    let fg = unsafe { GetForegroundWindow() };
    handle_foreground_change(fg);

    notify_tray_balloon(
        "Cage 簡轉繁已啟動",
        &format!(
            "目標標準：{} | 模式：{}\n進入 Cage 打字與粘貼將自動轉為繁體中文",
            cfg.variant.short_label(),
            cfg.typing_mode.short_label()
        ),
    );

    // Standard Win32 message loop.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // Clean teardown: restore clipboard & IME state before exiting!
    let restore_clip = APP_STATE.with(|slot| {
        slot.borrow_mut()
            .take()
            .map(|st| st.cfg.restore_clipboard_on_leave)
            .unwrap_or(true)
    });
    if let Some(mut clip) = CLIPBOARD.with(|s| s.borrow_mut().take()) {
        clip.restore_on_leave(restore_clip);
    }
    if let Some(mut sw) = IME_SWITCHER.with(|s| s.borrow_mut().take()) {
        sw.on_leave_cage();
    }
    if let Some(mut tr) = TRAY.with(|s| s.borrow_mut().take()) {
        tr.remove();
    }
    let _ = DETECTOR.with(|s| s.borrow_mut().take());
    CaptureBar::cleanup();

    unsafe {
        if !kb_hook.is_null() {
            UnhookWindowsHookEx(kb_hook);
        }
        if !event_hook.is_null() {
            UnhookWinEvent(event_hook);
        }
        UnregisterHotKey(main_hwnd, HOTKEY_TOGGLE_ENABLE);
        UnregisterHotKey(main_hwnd, HOTKEY_OPEN_CAPTURE);
        RemoveClipboardFormatListener(main_hwnd);
        DestroyWindow(main_hwnd);
        CloseHandle(mutex_handle);
    }
    log_info("Cage 簡轉繁已安全退出");
}

fn handle_one_shot_cli(args: &[String]) -> Option<i32> {
    if args.is_empty() {
        return None;
    }
    match args[0].as_str() {
        "--help" | "-h" => {
            println!("Cage 簡轉繁 (cage-s2t) — Rust Windows 系統托盤工具");
            println!();
            println!("用法:");
            println!("  cage-s2t.exe                     啟動托盤守護程序（無黑窗）");
            println!("  cage-s2t.exe --console           啟動托盤並於控制台實時輸出日誌");
            println!("  cage-s2t.exe --test [文本]       測試簡轉繁效果（zh-TW / zh-Hant / zh-HK）");
            println!("  cage-s2t.exe --autostart on|off  設置或取消開機自動啟動");
            println!("  cage-s2t.exe --status            輸出當前配置與狀態");
            Some(0)
        }
        "--test" | "--test-convert" => {
            let sample = if args.len() > 1 {
                args[1..].join(" ")
            } else {
                "请帮我检查这个项目的软件默认配置，并优化内存占用与数据库接口".to_string()
            };
            println!("原文     : {sample}");
            println!(
                "zh-TW    : {}",
                convert_to_traditional(&sample, TargetVariant::ZhTw)
            );
            println!(
                "zh-Hant  : {}",
                convert_to_traditional(&sample, TargetVariant::ZhHant)
            );
            println!(
                "zh-HK    : {}",
                convert_to_traditional(&sample, TargetVariant::ZhHk)
            );
            Some(0)
        }
        "--autostart" => {
            let enable = match args.get(1).map(|s| s.to_ascii_lowercase()).as_deref() {
                Some("on") | Some("1") | Some("true") | Some("enable") => true,
                Some("off") | Some("0") | Some("false") | Some("disable") => false,
                _ => {
                    eprintln!("用法: cage-s2t.exe --autostart on|off");
                    return Some(2);
                }
            };
            match set_autostart_enabled(enable) {
                Ok(()) => {
                    println!("開機自啟已設為: {}", if enable { "開啟" } else { "關閉" });
                    Some(0)
                }
                Err(e) => {
                    eprintln!("設置開機自啟失敗: {e}");
                    Some(1)
                }
            }
        }
        "--status" => {
            let cfg = AppConfig::load();
            println!("配置文件  : {}", AppConfig::config_path().display());
            println!("日誌文件  : {}", AppConfig::log_path().display());
            println!("啟用狀態  : {}", cfg.enabled);
            println!("繁體標準  : {}", cfg.variant.display_name());
            println!("打字模式  : {}", cfg.typing_mode.display_name());
            println!("剪貼板轉換: {}", cfg.convert_clipboard);
            println!("離開恢復  : {}", cfg.restore_clipboard_on_leave);
            println!("開機自啟  : {}", is_autostart_enabled());
            Some(0)
        }
        "--console" | "-c" => None,
        other => {
            eprintln!("未知參數: {other}（使用 --help 查看幫助）");
            Some(2)
        }
    }
}

fn acquire_single_instance_mutex() -> HANDLE {
    let name = to_wide_null(SINGLE_INSTANCE_MUTEX);
    unsafe {
        let handle = CreateMutexW(null(), 0, name.as_ptr());
        if handle.is_null() {
            return null_mut();
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(handle);
            return null_mut();
        }
        handle
    }
}

fn create_main_window(hinstance: HINSTANCE) -> Result<HWND, String> {
    let class_name = to_wide_null(MAIN_CLASS_NAME);
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(main_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: null_mut(),
        hCursor: null_mut(),
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: null_mut(),
    };
    unsafe {
        if RegisterClassExW(&wc) == 0 {
            return Err("RegisterClassExW failed".to_string());
        }
        let title = to_wide_null("CageS2T");
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinstance,
            null_mut(),
        );
        if hwnd.is_null() {
            return Err("CreateWindowExW failed".to_string());
        }
        Ok(hwnd)
    }
}

fn handle_foreground_change(hwnd: HWND) {
    // 1. Classify window with ZERO APP_STATE borrow held.
    let new_zone = if CaptureBar::is_own_window(hwnd) {
        FocusZone::CaptureBar
    } else {
        let is_cage = DETECTOR.with(|slot| {
            slot.try_borrow_mut()
                .ok()
                .and_then(|mut g| g.as_mut().map(|d| d.is_cage_window(hwnd)))
                .unwrap_or(false)
        });
        if is_cage {
            FocusZone::Cage(hwnd as isize)
        } else {
            FocusZone::Outside
        }
    };

    // 2. Update pure in-memory APP_STATE and immediately release borrow.
    let transition = APP_STATE.with(|slot| {
        let mut guard = slot.borrow_mut();
        let st = guard.as_mut()?;
        let prev_zone = st.zone;
        if let FocusZone::Cage(h) = new_zone {
            st.last_cage_hwnd = h as HWND;
        }
        st.zone = new_zone;
        sync_atomics(&st.cfg, st.zone, st.last_cage_hwnd);

        let was_in = matches!(prev_zone, FocusZone::Cage(_) | FocusZone::CaptureBar);
        let now_in = matches!(new_zone, FocusZone::Cage(_) | FocusZone::CaptureBar);
        if !now_in && was_in {
            HOOK_ACTIVATING_CAPTURE.store(false, Ordering::Relaxed);
            st.pending_vks.clear();
            st.swallow_keyup_vks.clear();
        }
        Some((st.main_hwnd, st.cfg.clone(), was_in, now_in))
    });

    let Some((main_hwnd, cfg, was_in_cage_family, now_in_cage_family)) = transition else {
        return;
    };

    // 3. Perform all Win32 / clipboard / IME / tray work with ZERO APP_STATE borrow held.
    if now_in_cage_family && !was_in_cage_family {
        if let FocusZone::Cage(h) = new_zone {
            let cage_hwnd = h as HWND;
            log_info("焦點進入 Cage 窗口");
            if cfg.enabled && cfg.convert_clipboard {
                CLIPBOARD.with(|slot| {
                    if let Ok(mut g) = slot.try_borrow_mut() {
                        if let Some(clip) = g.as_mut() {
                            clip.ensure_converted_for_cage(cfg.variant, cfg.enabled);
                        }
                    }
                });
            }
            let chinese = is_chinese_ime_active_for_window(cage_hwnd);
            HOOK_CHINESE_IME.store(chinese, Ordering::Relaxed);
            HOOK_IME_STALE.store(false, Ordering::Relaxed);

            unsafe {
                SetTimer(main_hwnd, TIMER_IME_POLL, 120, None);
                if cfg.enabled && cfg.typing_mode == TypingMode::ImeHotkey {
                    SetTimer(main_hwnd, TIMER_IME_SWITCH_SETTLE, 45, None);
                }
            }
        }
    } else if !now_in_cage_family && was_in_cage_family {
        log_info("焦點離開 Cage 窗口");
        unsafe {
            KillTimer(main_hwnd, TIMER_IME_POLL);
            KillTimer(main_hwnd, TIMER_IME_RECHECK);
            KillTimer(main_hwnd, TIMER_IME_SWITCH_SETTLE);
        }
        if CaptureBar::is_visible() {
            CaptureBar::cancel_and_hide(false);
        }
        CLIPBOARD.with(|slot| {
            if let Ok(mut g) = slot.try_borrow_mut() {
                if let Some(clip) = g.as_mut() {
                    clip.restore_on_leave(cfg.restore_clipboard_on_leave);
                }
            }
        });
        if cfg.typing_mode == TypingMode::ImeHotkey {
            IME_SWITCHER.with(|slot| {
                if let Ok(mut g) = slot.try_borrow_mut() {
                    if let Some(sw) = g.as_mut() {
                        sw.on_leave_cage();
                    }
                }
            });
        }
    } else if let FocusZone::Cage(h) = new_zone {
        let cage_hwnd = h as HWND;
        let chinese = is_chinese_ime_active_for_window(cage_hwnd);
        HOOK_CHINESE_IME.store(chinese, Ordering::Relaxed);
        HOOK_IME_STALE.store(false, Ordering::Relaxed);
        if cfg.enabled && cfg.convert_clipboard {
            CLIPBOARD.with(|slot| {
                if let Ok(mut g) = slot.try_borrow_mut() {
                    if let Some(clip) = g.as_mut() {
                        clip.ensure_converted_for_cage(cfg.variant, cfg.enabled);
                    }
                }
            });
        }
    }

    update_tray_icon();
}

fn refresh_ime_state_now() {
    let cage_hwnd = ACTIVE_CAGE_HWND.load(Ordering::Relaxed) as HWND;
    if !cage_hwnd.is_null() && HOOK_CAGE_ACTIVE.load(Ordering::Relaxed) {
        let chinese = is_chinese_ime_active_for_window(cage_hwnd);
        HOOK_CHINESE_IME.store(chinese, Ordering::Relaxed);
        HOOK_IME_STALE.store(false, Ordering::Relaxed);
    }
}

fn handle_menu_command(cmd_id: u32) {
    // Snapshot current state without holding borrow across side effects.
    let snap = APP_STATE.with(|slot| {
        slot.borrow().as_ref().map(|st| {
            let cage_active = matches!(st.zone, FocusZone::Cage(_) | FocusZone::CaptureBar);
            (st.cfg.clone(), cage_active, st.last_cage_hwnd)
        })
    });
    let Some((mut cfg, cage_active, last_cage_hwnd)) = snap else {
        return;
    };

    match cmd_id {
        CMD_TOGGLE_ENABLED => {
            cfg.enabled = !cfg.enabled;
            save_and_apply_cfg(&cfg);
            if !cfg.enabled {
                if CaptureBar::is_visible() {
                    CaptureBar::cancel_and_hide(true);
                }
                CLIPBOARD.with(|slot| {
                    if let Ok(mut g) = slot.try_borrow_mut() {
                        if let Some(c) = g.as_mut() {
                            c.restore_on_leave(cfg.restore_clipboard_on_leave);
                        }
                    }
                });
                IME_SWITCHER.with(|slot| {
                    if let Ok(mut g) = slot.try_borrow_mut() {
                        if let Some(sw) = g.as_mut() {
                            sw.on_leave_cage();
                        }
                    }
                });
            } else if cage_active {
                if cfg.convert_clipboard {
                    CLIPBOARD.with(|slot| {
                        if let Ok(mut g) = slot.try_borrow_mut() {
                            if let Some(c) = g.as_mut() {
                                c.ensure_converted_for_cage(cfg.variant, cfg.enabled);
                            }
                        }
                    });
                }
                if cfg.typing_mode == TypingMode::ImeHotkey && !last_cage_hwnd.is_null() {
                    IME_SWITCHER.with(|slot| {
                        if let Ok(mut g) = slot.try_borrow_mut() {
                            if let Some(sw) = g.as_mut() {
                                sw.on_enter_cage(last_cage_hwnd);
                            }
                        }
                    });
                }
            }
            notify_tray_balloon(
                "Cage 簡轉繁",
                if cfg.enabled {
                    "已啟用簡轉繁轉換"
                } else {
                    "已暫停簡轉繁轉換（剪貼板已恢復）"
                },
            );
        }
        CMD_MODE_CAPTURE => {
            if cfg.typing_mode != TypingMode::CaptureBar {
                IME_SWITCHER.with(|slot| {
                    if let Ok(mut g) = slot.try_borrow_mut() {
                        if let Some(sw) = g.as_mut() {
                            sw.on_leave_cage();
                        }
                    }
                });
                cfg.typing_mode = TypingMode::CaptureBar;
                save_and_apply_cfg(&cfg);
                notify_tray_balloon(
                    "已切換為捕獲條強轉模式",
                    "進入 Cage 打中文將自動彈出極簡捕獲條並經詞庫轉繁後注入",
                );
            }
        }
        CMD_MODE_IME_HOTKEY => {
            if cfg.typing_mode != TypingMode::ImeHotkey {
                if CaptureBar::is_visible() {
                    CaptureBar::cancel_and_hide(true);
                }
                cfg.typing_mode = TypingMode::ImeHotkey;
                IME_SWITCHER.with(|slot| {
                    if let Ok(mut g) = slot.try_borrow_mut() {
                        if let Some(sw) = g.as_mut() {
                            sw.update_hotkey(&cfg.ime_toggle_hotkey);
                        }
                    }
                });
                save_and_apply_cfg(&cfg);
                notify_tray_balloon(
                    "已切換為自動輸入法繁體模式",
                    &format!(
                        "進出 Cage 時將自動發送 {}（請確保輸入法已啟用該快捷鍵）",
                        cfg.ime_toggle_hotkey
                    ),
                );
            }
        }
        CMD_IME_RESYNC => {
            IME_SWITCHER.with(|slot| {
                if let Ok(mut g) = slot.try_borrow_mut() {
                    if let Some(sw) = g.as_mut() {
                        sw.manual_invert_tracking();
                    }
                }
            });
        }
        CMD_VARIANT_TW | CMD_VARIANT_HANT | CMD_VARIANT_HK => {
            let next = match cmd_id {
                CMD_VARIANT_TW => TargetVariant::ZhTw,
                CMD_VARIANT_HANT => TargetVariant::ZhHant,
                _ => TargetVariant::ZhHk,
            };
            cfg.variant = next;
            warmup(next);
            save_and_apply_cfg(&cfg);
            CaptureBar::update_settings(
                cfg.variant,
                cfg.auto_flush_idle_ms,
                cfg.enter_submits_newline,
            );
            CLIPBOARD.with(|slot| {
                if let Ok(mut g) = slot.try_borrow_mut() {
                    if let Some(c) = g.as_mut() {
                        c.on_variant_changed(
                            cage_active,
                            cfg.variant,
                            cfg.enabled && cfg.convert_clipboard,
                        );
                    }
                }
            });
            notify_tray_balloon("繁體標準已切換", next.display_name());
        }
        CMD_TOGGLE_CLIPBOARD => {
            cfg.convert_clipboard = !cfg.convert_clipboard;
            save_and_apply_cfg(&cfg);
            if !cfg.convert_clipboard {
                CLIPBOARD.with(|slot| {
                    if let Ok(mut g) = slot.try_borrow_mut() {
                        if let Some(c) = g.as_mut() {
                            c.restore_on_leave(cfg.restore_clipboard_on_leave);
                        }
                    }
                });
            } else if cage_active && cfg.enabled {
                CLIPBOARD.with(|slot| {
                    if let Ok(mut g) = slot.try_borrow_mut() {
                        if let Some(c) = g.as_mut() {
                            c.ensure_converted_for_cage(cfg.variant, cfg.enabled);
                        }
                    }
                });
            }
        }
        CMD_TOGGLE_RESTORE_CLIP => {
            cfg.restore_clipboard_on_leave = !cfg.restore_clipboard_on_leave;
            save_and_apply_cfg(&cfg);
        }
        CMD_TOGGLE_AUTO_FLUSH => {
            cfg.auto_flush_idle_ms = if cfg.auto_flush_idle_ms > 0 { 0 } else { 550 };
            save_and_apply_cfg(&cfg);
            CaptureBar::update_settings(
                cfg.variant,
                cfg.auto_flush_idle_ms,
                cfg.enter_submits_newline,
            );
        }
        CMD_TOGGLE_ENTER_NEWLINE => {
            cfg.enter_submits_newline = !cfg.enter_submits_newline;
            save_and_apply_cfg(&cfg);
            CaptureBar::update_settings(
                cfg.variant,
                cfg.auto_flush_idle_ms,
                cfg.enter_submits_newline,
            );
        }
        CMD_OPEN_CAPTURE_BAR => {
            let target =
                if !last_cage_hwnd.is_null() && unsafe { IsWindow(last_cage_hwnd) != 0 } {
                    last_cage_hwnd
                } else {
                    unsafe { GetForegroundWindow() }
                };
            if !target.is_null() {
                CaptureBar::activate(target, &[]);
            }
        }
        CMD_TOGGLE_AUTOSTART => {
            let next = !is_autostart_enabled();
            match set_autostart_enabled(next) {
                Ok(()) => {
                    notify_tray_balloon(
                        "開機自動啟動",
                        if next {
                            "已開啟開機自啟"
                        } else {
                            "已關閉開機自啟"
                        },
                    );
                }
                Err(e) => {
                    log_warn(&format!("設置開機自啟失敗: {e}"));
                }
            }
        }
        CMD_OPEN_CONFIG => {
            let _ = cfg.save();
            let path = AppConfig::config_path();
            let _ = Command::new("notepad.exe").arg(path).spawn();
        }
        CMD_OPEN_LOG => {
            let path = AppConfig::log_path();
            let _ = Command::new("notepad.exe").arg(path).spawn();
        }
        CMD_EXIT => {
            CLIPBOARD.with(|slot| {
                if let Ok(mut g) = slot.try_borrow_mut() {
                    if let Some(c) = g.as_mut() {
                        c.restore_on_leave(cfg.restore_clipboard_on_leave);
                    }
                }
            });
            IME_SWITCHER.with(|slot| {
                if let Ok(mut g) = slot.try_borrow_mut() {
                    if let Some(sw) = g.as_mut() {
                        sw.on_leave_cage();
                    }
                }
            });
            TRAY.with(|slot| {
                if let Ok(mut g) = slot.try_borrow_mut() {
                    if let Some(tr) = g.as_mut() {
                        tr.remove();
                    }
                }
            });
            unsafe {
                PostQuitMessage(0);
            }
            return;
        }
        _ => {}
    }

    update_tray_icon();
}

fn save_and_apply_cfg(cfg: &AppConfig) {
    let _ = cfg.save();
    APP_STATE.with(|slot| {
        if let Some(st) = slot.borrow_mut().as_mut() {
            st.cfg = cfg.clone();
            sync_atomics(&st.cfg, st.zone, st.last_cage_hwnd);
        }
    });
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if event == EVENT_SYSTEM_FOREGROUND {
        let main_hwnd = MAIN_HWND_ATOMIC.load(Ordering::Relaxed) as HWND;
        if !main_hwnd.is_null() {
            PostMessageW(main_hwnd, WM_APP_FOREGROUND_CHANGED, hwnd as WPARAM, 0);
        }
    }
}

fn is_async_down(vk: u16) -> bool {
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let next = || KB_HOOK.with(|h| CallNextHookEx(*h.borrow(), code, wparam, lparam));

    if code < 0 || !HOOK_ENABLED.load(Ordering::Relaxed) {
        return next();
    }

    let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
    // Never re-intercept synthetic inputs injected by ourselves or other SendInput tools.
    if (kb.flags & LLKHF_INJECTED) != 0 || kb.dwExtraInfo == INJECTED_EXTRA_INFO {
        return next();
    }

    let msg = wparam as u32;
    let is_keydown = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let is_keyup = msg == WM_KEYUP || msg == WM_SYSKEYUP;
    let vk = kb.vkCode as u16;

    // Fast-path exit outside Cage (2 atomic loads total).
    if !HOOK_CAGE_ACTIVE.load(Ordering::Relaxed) {
        return next();
    }

    // Swallow matching key-ups for any key-downs we already redirected into CaptureBar activation.
    if is_keyup {
        let swallowed = APP_STATE.with(|slot| {
            if let Ok(mut guard) = slot.try_borrow_mut() {
                if let Some(st) = guard.as_mut() {
                    if let Some(pos) = st.swallow_keyup_vks.iter().position(|&v| v == vk) {
                        st.swallow_keyup_vks.swap_remove(pos);
                        return true;
                    }
                }
            }
            false
        });
        if swallowed {
            return 1;
        }

        // Shift / Space / CapsLock release may have toggled Chinese <-> English mode.
        if matches!(
            vk,
            VK_SHIFT | VK_LSHIFT | VK_RSHIFT | VK_SPACE | VK_CAPITAL
        ) {
            HOOK_IME_STALE.store(true, Ordering::Relaxed);
            let main_hwnd = MAIN_HWND_ATOMIC.load(Ordering::Relaxed) as HWND;
            if !main_hwnd.is_null() {
                PostMessageW(main_hwnd, WM_APP_REFRESH_IME, 0, 0);
            }
        }
        return next();
    }

    if !is_keydown {
        return next();
    }

    let ctrl_down = is_async_down(VK_CONTROL);
    let alt_down = is_async_down(VK_MENU);
    let shift_down = is_async_down(VK_SHIFT);
    let win_down = is_async_down(VK_LWIN) || is_async_down(VK_RWIN);

    // 1. Pre-paste synchronous race guard for Ctrl+V / Ctrl+Shift+V / Shift+Insert inside Cage.
    let is_paste_chord = (vk == VK_V && ctrl_down && !alt_down && !win_down)
        || (vk == VK_INSERT && shift_down && !ctrl_down && !alt_down && !win_down);
    if is_paste_chord && HOOK_CLIPBOARD_ENABLED.load(Ordering::Relaxed) {
        let variant = APP_STATE.with(|slot| {
            slot.try_borrow()
                .ok()
                .and_then(|g| g.as_ref().map(|st| st.cfg.variant))
        });
        if let Some(v) = variant {
            CLIPBOARD.with(|slot| {
                if let Ok(mut g) = slot.try_borrow_mut() {
                    if let Some(clip) = g.as_mut() {
                        clip.ensure_converted_for_cage(v, true);
                    }
                }
            });
        }
        return next();
    }

    // 2. CaptureBar typing interception (only in CaptureBar mode).
    if HOOK_TYPING_MODE.load(Ordering::Relaxed) != 0 {
        return next();
    }

    // Buffer ultra-fast follow-up keys during the 5-15ms CaptureBar activation window.
    if HOOK_ACTIVATING_CAPTURE.load(Ordering::Relaxed) {
        let queueable = (!ctrl_down && !alt_down && !win_down)
            && ((b'A' as u16..=b'Z' as u16).contains(&vk)
                || (b'0' as u16..=b'9' as u16).contains(&vk)
                || vk == VK_SPACE);
        if queueable {
            let queued = APP_STATE.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        st.pending_vks.push_back(vk);
                        st.swallow_keyup_vks.push(vk);
                        return true;
                    }
                }
                false
            });
            if queued {
                return 1;
            }
        }
        return next();
    }

    // Only intercept unmodified A..=Z with CapsLock OFF when Chinese IME is active.
    let is_plain_letter = (b'A' as u16..=b'Z' as u16).contains(&vk)
        && !ctrl_down
        && !alt_down
        && !shift_down
        && !win_down;
    if !is_plain_letter {
        return next();
    }

    let caps_on = (GetKeyState(VK_CAPITAL as i32) & 1) != 0;
    if caps_on {
        return next();
    }

    if HOOK_IME_STALE.swap(false, Ordering::Relaxed) {
        refresh_ime_state_now();
    }

    if !HOOK_CHINESE_IME.load(Ordering::Relaxed) {
        return next();
    }

    let started = APP_STATE.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some(st) = guard.as_mut() {
                st.pending_vks.clear();
                st.pending_vks.push_back(vk);
                st.swallow_keyup_vks.push(vk);
                HOOK_ACTIVATING_CAPTURE.store(true, Ordering::Relaxed);
                return true;
            }
        }
        false
    });

    if started {
        let main_hwnd = MAIN_HWND_ATOMIC.load(Ordering::Relaxed) as HWND;
        if !main_hwnd.is_null() {
            PostMessageW(main_hwnd, WM_APP_START_CAPTURE, 0, 0);
        }
        return 1;
    }

    next()
}

unsafe extern "system" fn main_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let is_taskbar_recreated = APP_STATE.with(|slot| {
        slot.try_borrow()
            .ok()
            .and_then(|g| {
                g.as_ref()
                    .map(|st| st.taskbar_created_msg != 0 && msg == st.taskbar_created_msg)
            })
            .unwrap_or(false)
    });
    if is_taskbar_recreated {
        let snap = APP_STATE.with(|slot| {
            slot.borrow().as_ref().map(|st| {
                let cage_active = matches!(st.zone, FocusZone::Cage(_) | FocusZone::CaptureBar);
                (st.cfg.clone(), cage_active)
            })
        });
        if let Some((cfg, cage_active)) = snap {
            let total = clipboard_converted_count() + CaptureBar::injected_count();
            TRAY.with(|slot| {
                if let Ok(mut g) = slot.try_borrow_mut() {
                    if let Some(tr) = g.as_mut() {
                        tr.add(&cfg, cage_active, total);
                    }
                }
            });
        }
        return 0;
    }

    match msg {
        WM_APP_FOREGROUND_CHANGED => {
            handle_foreground_change(wparam as HWND);
            return 0;
        }
        WM_APP_START_CAPTURE => {
            let (cage_hwnd, vks) = APP_STATE.with(|slot| {
                let mut guard = slot.borrow_mut();
                let Some(st) = guard.as_mut() else {
                    return (null_mut(), Vec::new());
                };
                let vks: Vec<u16> = st.pending_vks.drain(..).collect();
                (st.last_cage_hwnd, vks)
            });
            if !cage_hwnd.is_null() && !vks.is_empty() {
                CaptureBar::activate(cage_hwnd, &vks);
                let extra: Vec<u16> = APP_STATE.with(|slot| {
                    slot.borrow_mut()
                        .as_mut()
                        .map(|st| st.pending_vks.drain(..).collect())
                        .unwrap_or_default()
                });
                for vk in extra {
                    crate::injector::send_vk_tap(vk);
                }
            }
            HOOK_ACTIVATING_CAPTURE.store(false, Ordering::Relaxed);
            return 0;
        }
        WM_APP_REFRESH_IME => {
            refresh_ime_state_now();
            SetTimer(hwnd, TIMER_IME_RECHECK, 50, None);
            return 0;
        }
        WM_APP_CAPTURE_FLUSHED => {
            update_tray_icon();
            return 0;
        }
        WM_CLIPBOARDUPDATE => {
            let snap = APP_STATE.with(|slot| {
                slot.try_borrow().ok().and_then(|g| {
                    g.as_ref().map(|st| {
                        let cage_active =
                            matches!(st.zone, FocusZone::Cage(_) | FocusZone::CaptureBar);
                        (cage_active, st.cfg.variant, st.cfg.enabled && st.cfg.convert_clipboard)
                    })
                })
            });
            if let Some((cage_active, variant, active)) = snap {
                CLIPBOARD.with(|slot| {
                    if let Ok(mut g) = slot.try_borrow_mut() {
                        if let Some(clip) = g.as_mut() {
                            clip.on_clipboard_update(cage_active, variant, active);
                        }
                    }
                });
                update_tray_icon();
            }
            return 0;
        }
        WM_TIMER => {
            match wparam {
                TIMER_IME_POLL => {
                    let fg = GetForegroundWindow();
                    let need_sync = APP_STATE.with(|slot| {
                        slot.borrow()
                            .as_ref()
                            .map(|st| match st.zone {
                                FocusZone::Cage(h) => (h as HWND) != fg,
                                FocusZone::CaptureBar => !CaptureBar::is_own_window(fg),
                                FocusZone::Outside => false,
                            })
                            .unwrap_or(false)
                    });
                    if need_sync {
                        handle_foreground_change(fg);
                    } else {
                        refresh_ime_state_now();
                    }
                }
                TIMER_IME_RECHECK => {
                    KillTimer(hwnd, TIMER_IME_RECHECK);
                    refresh_ime_state_now();
                }
                TIMER_IME_SWITCH_SETTLE => {
                    KillTimer(hwnd, TIMER_IME_SWITCH_SETTLE);
                    let target = APP_STATE.with(|slot| {
                        slot.borrow().as_ref().and_then(|st| {
                            if st.cfg.enabled
                                && st.cfg.typing_mode == TypingMode::ImeHotkey
                                && matches!(st.zone, FocusZone::Cage(_))
                                && !st.last_cage_hwnd.is_null()
                            {
                                Some(st.last_cage_hwnd)
                            } else {
                                None
                            }
                        })
                    });
                    if let Some(cage_hwnd) = target {
                        IME_SWITCHER.with(|slot| {
                            if let Ok(mut g) = slot.try_borrow_mut() {
                                if let Some(sw) = g.as_mut() {
                                    sw.on_enter_cage(cage_hwnd);
                                }
                            }
                        });
                    }
                }
                _ => {}
            }
            return 0;
        }
        WM_HOTKEY => {
            match wparam as i32 {
                HOTKEY_TOGGLE_ENABLE => handle_menu_command(CMD_TOGGLE_ENABLED),
                HOTKEY_OPEN_CAPTURE => handle_menu_command(CMD_OPEN_CAPTURE_BAR),
                _ => {}
            }
            return 0;
        }
        WM_TRAY_ICON => {
            let mouse_msg = (lparam & 0xFFFF) as u32;
            match mouse_msg {
                WM_RBUTTONUP => {
                    // Snapshot EVERYTHING and drop all borrows BEFORE TrackPopupMenu!
                    let snap = APP_STATE.with(|slot| {
                        slot.borrow().as_ref().map(|st| {
                            let cage_active =
                                matches!(st.zone, FocusZone::Cage(_) | FocusZone::CaptureBar);
                            (st.main_hwnd, st.cfg.clone(), cage_active)
                        })
                    });
                    if let Some((menu_hwnd, cfg, cage_active)) = snap {
                        let ime_trad = IME_SWITCHER.with(|s| {
                            s.borrow()
                                .as_ref()
                                .map(|sw| sw.is_switched_to_traditional())
                                .unwrap_or(false)
                        });
                        let clip_cnt = clipboard_converted_count();
                        let type_cnt = CaptureBar::injected_count();
                        TrayController::show_context_menu(
                            menu_hwnd,
                            &cfg,
                            cage_active,
                            ime_trad,
                            clip_cnt,
                            type_cnt,
                        );
                    }
                }
                WM_LBUTTONDBLCLK => {
                    handle_menu_command(CMD_TOGGLE_ENABLED);
                }
                _ => {}
            }
            return 0;
        }
        WM_COMMAND => {
            let cmd_id = (wparam & 0xFFFF) as u32;
            handle_menu_command(cmd_id);
            return 0;
        }
        WM_CLOSE => {
            handle_menu_command(CMD_EXIT);
            return 0;
        }
        WM_ENDSESSION => {
            if wparam != 0 {
                let restore_clip = APP_STATE.with(|slot| {
                    slot.borrow()
                        .as_ref()
                        .map(|st| st.cfg.restore_clipboard_on_leave)
                        .unwrap_or(true)
                });
                CLIPBOARD.with(|slot| {
                    if let Ok(mut g) = slot.try_borrow_mut() {
                        if let Some(c) = g.as_mut() {
                            c.restore_on_leave(restore_clip);
                        }
                    }
                });
                IME_SWITCHER.with(|slot| {
                    if let Ok(mut g) = slot.try_borrow_mut() {
                        if let Some(sw) = g.as_mut() {
                            sw.on_leave_cage();
                        }
                    }
                });
                TRAY.with(|slot| {
                    if let Ok(mut g) = slot.try_borrow_mut() {
                        if let Some(tr) = g.as_mut() {
                            tr.remove();
                        }
                    }
                });
            }
            return 0;
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            return 0;
        }
        _ => {}
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}
