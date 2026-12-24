pub mod autostart;
mod cage_detect;
mod capture_bar;
mod clipboard;
mod ime_switch;
mod injector;
mod objc;
mod tray;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::{c_void, CString};
use std::fs::{self, File, OpenOptions};
use std::os::unix::io::AsRawFd;
use std::process::Command;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering};

use crate::config::{AppConfig, TargetVariant, TypingMode};
use crate::converter::warmup;
use crate::logging::{init_logging, log_info, log_warn};

use self::autostart::{is_autostart_enabled, set_autostart_enabled};
use self::cage_detect::{CageDetector, FrontAppInfo};
use self::capture_bar::CaptureBar;
use self::clipboard::ClipboardGuard;
use self::ime_switch::{is_chinese_input_source_active, ImeModeSwitcher};
use self::injector::{is_digit_keycode, is_letter_keycode, KVK_SPACE};
use self::objc::{
    check_accessibility_permission, class, class_addMethod, flock, invalidate_timer,
    kCFAllocatorDefault, kCFRunLoopCommonModes, kCGEventFlagMaskAlphaShift,
    kCGEventFlagMaskAlternate, kCGEventFlagMaskCommand, kCGEventFlagMaskControl,
    kCGEventFlagMaskShift, kCGEventKeyDown, kCGEventKeyUp, kCGEventSourceUserData,
    kCGEventTapDisabledByTimeout, kCGEventTapDisabledByUserInput, kCGEventTapOptionDefault,
    kCGHeadInsertEventTap, kCGKeyboardEventKeycode, kCGSessionEventTap, msg_bool0, msg_id0,
    msg_id1, msg_void0, msg_void1, msg_void4, nsstring, objc_allocateClassPair,
    objc_registerClassPair, schedule_timer, sel, with_autorelease_pool, CFMachPortCreateRunLoopSource,
    CFMachPortInvalidate, CFMachPortRef, CFRelease, CFRunLoopAddSource, CFRunLoopGetCurrent,
    CFRunLoopRemoveSource, CFRunLoopSourceInvalidate, CFRunLoopSourceRef, CFTypeRef,
    CGEventGetFlags, CGEventGetIntegerValueField, CGEventRef, CGEventTapCreate, CGEventTapEnable,
    CGEventTapProxy, CGEventType, CGKeyCode, Id, NSApplicationActivationPolicyAccessory, NSInteger,
    NSWorkspaceApplicationKey, NSWorkspaceDidActivateApplicationNotification, Sel,
    INJECTED_USER_DATA, LOCK_EX, LOCK_NB, NIL,
};
use self::tray::{
    MenuBarController, MenuSnapshot, CMD_EXIT, CMD_IME_RESYNC, CMD_MODE_CAPTURE,
    CMD_MODE_IME_HOTKEY, CMD_OPEN_ACCESSIBILITY, CMD_OPEN_CAPTURE_BAR, CMD_OPEN_CONFIG,
    CMD_OPEN_LOG, CMD_TOGGLE_AUTOSTART, CMD_TOGGLE_AUTO_FLUSH, CMD_TOGGLE_CLIPBOARD,
    CMD_TOGGLE_ENABLED, CMD_TOGGLE_ENTER_NEWLINE, CMD_TOGGLE_RESTORE_CLIP, CMD_VARIANT_HANT,
    CMD_VARIANT_HK, CMD_VARIANT_TW,
};

// Fast atomic mirror read by CGEventTap callback without borrowing RefCells unnecessarily.
static HOOK_ENABLED: AtomicBool = AtomicBool::new(true);
static HOOK_CLIPBOARD_ENABLED: AtomicBool = AtomicBool::new(true);
static HOOK_TYPING_MODE: AtomicU8 = AtomicU8::new(0); // 0 = CaptureBar, 1 = ImeHotkey
static HOOK_CAGE_ACTIVE: AtomicBool = AtomicBool::new(false);
static HOOK_ACTIVATING_CAPTURE: AtomicBool = AtomicBool::new(false);
static LAST_CAGE_PID: AtomicI32 = AtomicI32::new(0);
static EVENT_TAP_READY: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusZone {
    Outside,
    Cage(i32),
    CaptureBar,
}

struct AppState {
    cfg: AppConfig,
    zone: FocusZone,
    last_cage_pid: i32,
    pending_keycodes: VecDeque<CGKeyCode>,
    swallow_keyup_codes: Vec<CGKeyCode>,
    tap_port: CFMachPortRef,
    tap_source: CFRunLoopSourceRef,
    poll_timer: Id,
    ax_retry_timer: Id,
    observer_obj: Id,
    _lock_file: File,
}

thread_local! {
    static APP_STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
    static DETECTOR: RefCell<Option<CageDetector>> = const { RefCell::new(None) };
    static CLIPBOARD: RefCell<Option<ClipboardGuard>> = const { RefCell::new(None) };
    static IME_SWITCHER: RefCell<Option<ImeModeSwitcher>> = const { RefCell::new(None) };
    static MENU_BAR: RefCell<Option<MenuBarController>> = const { RefCell::new(None) };
}

fn sync_atomics(cfg: &AppConfig, zone: FocusZone, last_cage_pid: i32) {
    HOOK_ENABLED.store(cfg.enabled, Ordering::Relaxed);
    HOOK_CLIPBOARD_ENABLED.store(cfg.convert_clipboard, Ordering::Relaxed);
    HOOK_TYPING_MODE.store(
        match cfg.typing_mode {
            TypingMode::CaptureBar => 0,
            TypingMode::ImeHotkey => 1,
        },
        Ordering::Relaxed,
    );
    HOOK_CAGE_ACTIVE.store(matches!(zone, FocusZone::Cage(_)), Ordering::Relaxed);
    LAST_CAGE_PID.store(last_cage_pid, Ordering::Relaxed);
}

fn acquire_single_instance_lock() -> Option<File> {
    let dir = AppConfig::default_config_dir();
    let _ = fs::create_dir_all(&dir);
    let lock_path = dir.join("cage-s2t.lock");
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .open(&lock_path)
        .ok()?;
    let rc = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) };
    if rc != 0 {
        return None;
    }
    Some(file)
}

pub fn run(console_mode: bool) {
    let cfg = AppConfig::load();
    init_logging(cfg.enable_logging, console_mode);

    std::panic::set_hook(Box::new(|info| {
        log_warn(&format!("PANIC: {info}"));
    }));

    let Some(lock_file) = acquire_single_instance_lock() else {
        log_warn("Cage 簡轉繁已經在菜單欄中運行，跳過重複啟動");
        eprintln!("Cage 簡轉繁已經在菜單欄中運行。");
        return;
    };

    warmup(cfg.variant);
    log_info(&format!(
        "Cage 簡轉繁 (macOS) 啟動 | 變體={} | 模式={} | 配置={}",
        cfg.variant.short_label(),
        cfg.typing_mode.short_label(),
        AppConfig::config_path().display()
    ));

    with_autorelease_pool(|| unsafe {
        register_observer_class();

        let ns_app = msg_id0(class("NSApplication"), sel("sharedApplication"));
        msg_void1::<NSInteger>(
            ns_app,
            sel("setActivationPolicy:"),
            NSApplicationActivationPolicyAccessory,
        );

        let observer_obj = msg_id0(
            msg_id0(class("CageS2TObserver"), sel("alloc")),
            sel("init"),
        );
        msg_void1::<Id>(ns_app, sel("setDelegate:"), observer_obj);

        DETECTOR.with(|s| *s.borrow_mut() = Some(CageDetector::new(&cfg)));
        CLIPBOARD.with(|s| *s.borrow_mut() = Some(ClipboardGuard::new()));
        IME_SWITCHER.with(|s| *s.borrow_mut() = Some(ImeModeSwitcher::new(&cfg.ime_toggle_hotkey)));

        CaptureBar::init(
            cfg.variant,
            cfg.auto_flush_idle_ms,
            cfg.enter_submits_newline,
            update_menu_bar,
        );

        let menu_bar = MenuBarController::new(build_menu_snapshot, handle_menu_command);
        MENU_BAR.with(|s| *s.borrow_mut() = Some(menu_bar));

        // Prompt macOS Accessibility permission once if not granted yet (needed for CGEventTap).
        let trusted = check_accessibility_permission(true);
        if !trusted {
            log_warn("尚未授予 macOS 輔助功能權限：剪貼簿自動轉換已就緒，授權後將自動啟用打字捕獲");
        }

        let poll_timer = schedule_timer(0.15, observer_obj, sel("pollTimerFired:"), true);
        let ax_retry_timer = if !trusted {
            schedule_timer(2.0, observer_obj, sel("axRetryTimerFired:"), true)
        } else {
            NIL
        };

        APP_STATE.with(|slot| {
            *slot.borrow_mut() = Some(AppState {
                cfg: cfg.clone(),
                zone: FocusZone::Outside,
                last_cage_pid: 0,
                pending_keycodes: VecDeque::new(),
                swallow_keyup_codes: Vec::new(),
                tap_port: null_mut(),
                tap_source: null_mut(),
                poll_timer,
                ax_retry_timer,
                observer_obj,
                _lock_file: lock_file,
            });
        });
        sync_atomics(&cfg, FocusZone::Outside, 0);

        if trusted {
            let _ = try_install_event_tap();
        }

        // Subscribe to NSWorkspace active-application changes for instant Cage detection.
        let ws = msg_id0(class("NSWorkspace"), sel("sharedWorkspace"));
        let nc = msg_id0(ws, sel("notificationCenter"));
        msg_void4::<Id, Sel, Id, Id>(
            nc,
            sel("addObserver:selector:name:object:"),
            observer_obj,
            sel("workspaceAppActivated:"),
            NSWorkspaceDidActivateApplicationNotification,
            NIL,
        );

        // Evaluate initial frontmost application in case Cage is already focused on launch.
        let initial = DETECTOR.with(|s| {
            s.borrow()
                .as_ref()
                .and_then(|d| d.frontmost_app())
        });
        if let Some(info) = initial {
            handle_front_app_changed(info);
        }

        // Run main Cocoa event loop until terminated.
        msg_void0(ns_app, sel("run"));
    });
}

fn try_install_event_tap() -> bool {
    if EVENT_TAP_READY.load(Ordering::Acquire) {
        return true;
    }
    unsafe {
        let mask: u64 = (1u64 << kCGEventKeyDown) | (1u64 << kCGEventKeyUp);
        let port = CGEventTapCreate(
            kCGSessionEventTap,
            kCGHeadInsertEventTap,
            kCGEventTapOptionDefault,
            mask,
            event_tap_callback,
            null_mut(),
        );
        if port.is_null() {
            return false;
        }
        let source = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, port, 0);
        if source.is_null() {
            CFMachPortInvalidate(port);
            CFRelease(port as CFTypeRef);
            return false;
        }
        let rl = CFRunLoopGetCurrent();
        CFRunLoopAddSource(rl, source, kCFRunLoopCommonModes);
        CGEventTapEnable(port, true);

        APP_STATE.with(|slot| {
            if let Some(st) = slot.borrow_mut().as_mut() {
                st.tap_port = port;
                st.tap_source = source;
                invalidate_timer(&mut st.ax_retry_timer);
            }
        });
        EVENT_TAP_READY.store(true, Ordering::Release);
        log_info("macOS CGEventTap 鍵盤攔截與全局快捷鍵已就緒");
        update_menu_bar();
        true
    }
}

fn cleanup_on_exit() {
    let taken = APP_STATE.with(|slot| slot.borrow_mut().take());
    let restore_clip = taken
        .as_ref()
        .map(|st| st.cfg.restore_clipboard_on_leave)
        .unwrap_or(true);

    if let Some(mut clip) = CLIPBOARD.with(|s| s.borrow_mut().take()) {
        clip.restore_on_leave(restore_clip);
    }
    if let Some(mut sw) = IME_SWITCHER.with(|s| s.borrow_mut().take()) {
        sw.on_leave_cage();
    }
    if let Some(mut mb) = MENU_BAR.with(|s| s.borrow_mut().take()) {
        mb.remove();
    }
    let _ = DETECTOR.with(|s| s.borrow_mut().take());

    if let Some(mut st) = taken {
        unsafe {
            invalidate_timer(&mut st.poll_timer);
            invalidate_timer(&mut st.ax_retry_timer);
            if !st.tap_source.is_null() {
                CFRunLoopRemoveSource(CFRunLoopGetCurrent(), st.tap_source, kCFRunLoopCommonModes);
                CFRunLoopSourceInvalidate(st.tap_source);
                CFRelease(st.tap_source as CFTypeRef);
            }
            if !st.tap_port.is_null() {
                CFMachPortInvalidate(st.tap_port);
                CFRelease(st.tap_port as CFTypeRef);
            }
        }
    }
    EVENT_TAP_READY.store(false, Ordering::Release);
    log_info("Cage 簡轉繁 (macOS) 已安全退出");
}

fn handle_front_app_changed(info: FrontAppInfo) {
    let new_zone = if info.is_self && CaptureBar::is_visible() {
        FocusZone::CaptureBar
    } else if info.is_cage {
        FocusZone::Cage(info.pid)
    } else {
        FocusZone::Outside
    };

    let transition = APP_STATE.with(|slot| {
        let mut g = slot.borrow_mut();
        let st = g.as_mut()?;
        let prev_zone = st.zone;
        if let FocusZone::Cage(pid) = new_zone {
            st.last_cage_pid = pid;
        }
        st.zone = new_zone;
        sync_atomics(&st.cfg, st.zone, st.last_cage_pid);

        let was_in = matches!(prev_zone, FocusZone::Cage(_) | FocusZone::CaptureBar);
        let now_in = matches!(new_zone, FocusZone::Cage(_) | FocusZone::CaptureBar);
        if !now_in && was_in {
            HOOK_ACTIVATING_CAPTURE.store(false, Ordering::Relaxed);
            st.pending_keycodes.clear();
            st.swallow_keyup_codes.clear();
        }
        Some((st.cfg.clone(), was_in, now_in))
    });

    let Some((cfg, was_in, now_in)) = transition else {
        return;
    };

    if now_in && !was_in {
        log_info(&format!(
            "焦點進入 Cage 應用 (name={}, bundle={}, exe={}, pid={})",
            info.name, info.bundle_id, info.exe_name, info.pid
        ));
        if cfg.enabled && cfg.convert_clipboard {
            CLIPBOARD.with(|slot| {
                if let Ok(mut g) = slot.try_borrow_mut() {
                    if let Some(c) = g.as_mut() {
                        c.ensure_converted_for_cage(cfg.variant, cfg.enabled);
                    }
                }
            });
        }
        if cfg.enabled && cfg.typing_mode == TypingMode::ImeHotkey {
            IME_SWITCHER.with(|slot| {
                if let Ok(mut g) = slot.try_borrow_mut() {
                    if let Some(sw) = g.as_mut() {
                        sw.on_enter_cage();
                    }
                }
            });
        }
    } else if !now_in && was_in {
        log_info("焦點離開 Cage 應用");
        if CaptureBar::is_visible() {
            CaptureBar::cancel_and_hide(false);
        }
        CLIPBOARD.with(|slot| {
            if let Ok(mut g) = slot.try_borrow_mut() {
                if let Some(c) = g.as_mut() {
                    c.restore_on_leave(cfg.restore_clipboard_on_leave);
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
    } else if matches!(new_zone, FocusZone::Cage(_)) && cfg.enabled && cfg.convert_clipboard {
        CLIPBOARD.with(|slot| {
            if let Ok(mut g) = slot.try_borrow_mut() {
                if let Some(c) = g.as_mut() {
                    c.ensure_converted_for_cage(cfg.variant, cfg.enabled);
                }
            }
        });
    }

    update_menu_bar();
}

fn clipboard_converted_count() -> u64 {
    CLIPBOARD.with(|slot| {
        slot.try_borrow()
            .ok()
            .and_then(|g| g.as_ref().map(|c| c.converted_count))
            .unwrap_or(0)
    })
}

fn build_menu_snapshot() -> MenuSnapshot {
    let (cfg, cage_active) = APP_STATE.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|st| {
                (
                    st.cfg.clone(),
                    matches!(st.zone, FocusZone::Cage(_) | FocusZone::CaptureBar),
                )
            })
            .unwrap_or_else(|| (AppConfig::default(), false))
    });
    let ime_switched_trad = IME_SWITCHER.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|sw| sw.is_switched_to_traditional())
            .unwrap_or(false)
    });
    MenuSnapshot {
        cfg,
        cage_active,
        ime_switched_trad,
        clip_count: clipboard_converted_count(),
        type_count: CaptureBar::injected_count(),
        event_tap_ready: EVENT_TAP_READY.load(Ordering::Acquire),
    }
}

fn update_menu_bar() {
    let snap = build_menu_snapshot();
    let total = snap.clip_count + snap.type_count;
    MENU_BAR.with(|slot| {
        if let Ok(g) = slot.try_borrow() {
            if let Some(mb) = g.as_ref() {
                mb.update(&snap.cfg, snap.cage_active, total);
            }
        }
    });
}

fn save_and_apply_cfg(cfg: &AppConfig) {
    let _ = cfg.save();
    APP_STATE.with(|slot| {
        if let Some(st) = slot.borrow_mut().as_mut() {
            st.cfg = cfg.clone();
            sync_atomics(&st.cfg, st.zone, st.last_cage_pid);
        }
    });
}

fn handle_menu_command(cmd_id: NSInteger) {
    let snap = APP_STATE.with(|slot| {
        slot.borrow().as_ref().map(|st| {
            (
                st.cfg.clone(),
                matches!(st.zone, FocusZone::Cage(_) | FocusZone::CaptureBar),
                st.last_cage_pid,
            )
        })
    });
    let Some((mut cfg, cage_active, last_cage_pid)) = snap else {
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
                if cfg.typing_mode == TypingMode::ImeHotkey {
                    IME_SWITCHER.with(|slot| {
                        if let Ok(mut g) = slot.try_borrow_mut() {
                            if let Some(sw) = g.as_mut() {
                                sw.on_enter_cage();
                            }
                        }
                    });
                }
            }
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
            let pid = if last_cage_pid > 0 {
                last_cage_pid
            } else {
                self::cage_detect::frontmost_pid()
            };
            if pid > 0 {
                CaptureBar::activate(pid, &[]);
            }
        }
        CMD_TOGGLE_AUTOSTART => {
            let next = !is_autostart_enabled();
            if let Err(e) = set_autostart_enabled(next) {
                log_warn(&format!("設置開機自啟失敗: {e}"));
            }
        }
        CMD_OPEN_CONFIG => {
            let _ = cfg.save();
            let _ = Command::new("/usr/bin/open")
                .arg("-t")
                .arg(AppConfig::config_path())
                .spawn();
        }
        CMD_OPEN_LOG => {
            let _ = Command::new("/usr/bin/open")
                .arg("-t")
                .arg(AppConfig::log_path())
                .spawn();
        }
        CMD_OPEN_ACCESSIBILITY => {
            let _ = Command::new("/usr/bin/open")
                .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
                .spawn();
        }
        CMD_EXIT => unsafe {
            let app = msg_id0(class("NSApplication"), sel("sharedApplication"));
            msg_void1::<Id>(app, sel("terminate:"), NIL);
            return;
        },
        _ => {}
    }

    update_menu_bar();
}

unsafe extern "C" fn event_tap_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: CGEventRef,
    _user_info: *mut c_void,
) -> CGEventRef {
    if event_type == kCGEventTapDisabledByTimeout || event_type == kCGEventTapDisabledByUserInput {
        let port = APP_STATE.with(|s| {
            s.try_borrow()
                .ok()
                .and_then(|g| g.as_ref().map(|st| st.tap_port))
                .unwrap_or(null_mut())
        });
        if !port.is_null() {
            CGEventTapEnable(port, true);
        }
        return event;
    }

    if event.is_null() {
        return event;
    }

    // Never re-intercept synthetic CGEvents posted by cage-s2t itself.
    if CGEventGetIntegerValueField(event, kCGEventSourceUserData) == INJECTED_USER_DATA {
        return event;
    }

    let kc = CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode) as CGKeyCode;
    let flags = CGEventGetFlags(event);
    let ctrl = (flags & kCGEventFlagMaskControl) != 0;
    let opt = (flags & kCGEventFlagMaskAlternate) != 0;
    let cmd = (flags & kCGEventFlagMaskCommand) != 0;
    let shift = (flags & kCGEventFlagMaskShift) != 0;
    let caps = (flags & kCGEventFlagMaskAlphaShift) != 0;

    // Global hotkeys: Ctrl+Opt+T (toggle) and Ctrl+Opt+I (manual CaptureBar).
    if event_type == kCGEventKeyDown && ctrl && opt && !cmd && !shift {
        if kc == 17 {
            // T
            handle_menu_command(CMD_TOGGLE_ENABLED);
            return null_mut();
        }
        if kc == 34 {
            // I
            handle_menu_command(CMD_OPEN_CAPTURE_BAR);
            return null_mut();
        }
    }

    if !HOOK_ENABLED.load(Ordering::Relaxed) || !HOOK_CAGE_ACTIVE.load(Ordering::Relaxed) {
        return event;
    }

    if event_type == kCGEventKeyUp {
        let swallowed = APP_STATE.with(|slot| {
            if let Ok(mut g) = slot.try_borrow_mut() {
                if let Some(st) = g.as_mut() {
                    if let Some(pos) = st.swallow_keyup_codes.iter().position(|&v| v == kc) {
                        st.swallow_keyup_codes.swap_remove(pos);
                        return true;
                    }
                }
            }
            false
        });
        if swallowed {
            return null_mut();
        }
        return event;
    }

    if event_type != kCGEventKeyDown {
        return event;
    }

    // 1. Pre-paste synchronous guard for Cmd+V / Cmd+Shift+V inside Cage.
    if kc == 9 && cmd && !ctrl && !opt && HOOK_CLIPBOARD_ENABLED.load(Ordering::Relaxed) {
        let variant = APP_STATE.with(|slot| {
            slot.try_borrow()
                .ok()
                .and_then(|g| g.as_ref().map(|st| st.cfg.variant))
        });
        if let Some(v) = variant {
            CLIPBOARD.with(|slot| {
                if let Ok(mut g) = slot.try_borrow_mut() {
                    if let Some(c) = g.as_mut() {
                        c.ensure_converted_for_cage(v, true);
                    }
                }
            });
        }
        return event;
    }

    // 2. CaptureBar typing interception (Mode 1 only).
    if HOOK_TYPING_MODE.load(Ordering::Relaxed) != 0 || CaptureBar::is_visible() {
        return event;
    }

    if HOOK_ACTIVATING_CAPTURE.load(Ordering::Relaxed) {
        let queueable =
            !cmd && !ctrl && !opt && (is_letter_keycode(kc) || is_digit_keycode(kc) || kc == KVK_SPACE);
        if queueable {
            let queued = APP_STATE.with(|slot| {
                if let Ok(mut g) = slot.try_borrow_mut() {
                    if let Some(st) = g.as_mut() {
                        st.pending_keycodes.push_back(kc);
                        st.swallow_keyup_codes.push(kc);
                        return true;
                    }
                }
                false
            });
            if queued {
                return null_mut();
            }
        }
        return event;
    }

    // Only intercept unmodified a-z with CapsLock OFF while a Chinese input source is active.
    if !is_letter_keycode(kc) || cmd || ctrl || opt || shift || caps {
        return event;
    }
    if !is_chinese_input_source_active() {
        return event;
    }

    let observer = APP_STATE.with(|slot| {
        if let Ok(mut g) = slot.try_borrow_mut() {
            if let Some(st) = g.as_mut() {
                st.pending_keycodes.clear();
                st.pending_keycodes.push_back(kc);
                st.swallow_keyup_codes.push(kc);
                HOOK_ACTIVATING_CAPTURE.store(true, Ordering::Relaxed);
                return Some(st.observer_obj);
            }
        }
        None
    });

    if let Some(obs) = observer {
        // Dispatch CaptureBar activation asynchronously on the next runloop tick so we return
        // from CGEventTap immediately without blocking the HID event stream.
        let _ = schedule_timer(0.0, obs, sel("activateCaptureBar:"), false);
        return null_mut();
    }

    event
}

// ---- Dynamic Objective-C observer & application delegate ----

unsafe fn register_observer_class() {
    if !class("CageS2TObserver").is_null() {
        return;
    }
    let name = CString::new("CageS2TObserver").unwrap();
    let cls = objc_allocateClassPair(class("NSObject"), name.as_ptr(), 0);
    let types_void1 = CString::new("v@:@").unwrap();
    class_addMethod(
        cls,
        sel("workspaceAppActivated:"),
        obs_workspace_app_activated as *const c_void,
        types_void1.as_ptr(),
    );
    class_addMethod(
        cls,
        sel("pollTimerFired:"),
        obs_poll_timer_fired as *const c_void,
        types_void1.as_ptr(),
    );
    class_addMethod(
        cls,
        sel("axRetryTimerFired:"),
        obs_ax_retry_fired as *const c_void,
        types_void1.as_ptr(),
    );
    class_addMethod(
        cls,
        sel("activateCaptureBar:"),
        obs_activate_capture_bar as *const c_void,
        types_void1.as_ptr(),
    );
    class_addMethod(
        cls,
        sel("applicationWillTerminate:"),
        obs_app_will_terminate as *const c_void,
        types_void1.as_ptr(),
    );
    objc_registerClassPair(cls);
}

unsafe extern "C" fn obs_workspace_app_activated(_this: Id, _cmd: Sel, notif: Id) {
    let user_info = msg_id0(notif, sel("userInfo"));
    let running_app = if !user_info.is_null() {
        msg_id1::<Id>(user_info, sel("objectForKey:"), NSWorkspaceApplicationKey)
    } else {
        NIL
    };
    let info = DETECTOR.with(|s| {
        s.borrow().as_ref().and_then(|d| {
            if !running_app.is_null() {
                d.inspect_running_app(running_app)
            } else {
                d.frontmost_app()
            }
        })
    });
    if let Some(app_info) = info {
        handle_front_app_changed(app_info);
    }
}

unsafe extern "C" fn obs_poll_timer_fired(_this: Id, _cmd: Sel, _timer: Id) {
    let snap = APP_STATE.with(|slot| {
        slot.try_borrow().ok().and_then(|g| {
            g.as_ref().map(|st| {
                (
                    matches!(st.zone, FocusZone::Cage(_) | FocusZone::CaptureBar),
                    st.cfg.variant,
                    st.cfg.enabled && st.cfg.convert_clipboard,
                )
            })
        })
    });
    let Some((cage_active, variant, active)) = snap else {
        return;
    };
    let changed = CLIPBOARD.with(|slot| {
        slot.try_borrow_mut()
            .ok()
            .and_then(|mut g| g.as_mut().map(|c| c.poll_update(cage_active, variant, active)))
            .unwrap_or(false)
    });
    if changed {
        update_menu_bar();
    }
}

unsafe extern "C" fn obs_ax_retry_fired(_this: Id, _cmd: Sel, _timer: Id) {
    if check_accessibility_permission(false) {
        let _ = try_install_event_tap();
    }
}

unsafe extern "C" fn obs_activate_capture_bar(_this: Id, _cmd: Sel, _timer: Id) {
    let (cage_pid, keycodes) = APP_STATE.with(|slot| {
        let mut g = slot.borrow_mut();
        let Some(st) = g.as_mut() else {
            return (0, Vec::new());
        };
        let kcs: Vec<CGKeyCode> = st.pending_keycodes.drain(..).collect();
        (st.last_cage_pid, kcs)
    });
    if cage_pid > 0 && !keycodes.is_empty() {
        CaptureBar::activate(cage_pid, &keycodes);
        let extra: Vec<CGKeyCode> = APP_STATE.with(|slot| {
            slot.borrow_mut()
                .as_mut()
                .map(|st| st.pending_keycodes.drain(..).collect())
                .unwrap_or_default()
        });
        for kc in extra {
            self::injector::send_keycode_tap(kc, 0);
        }
    }
    HOOK_ACTIVATING_CAPTURE.store(false, Ordering::Relaxed);
    let _ = msg_bool0;
    let _ = nsstring;
}

unsafe extern "C" fn obs_app_will_terminate(_this: Id, _cmd: Sel, _notif: Id) {
    cleanup_on_exit();
}
