use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint,
    FillRect, GetMonitorInfoW, InvalidateRect, MonitorFromWindow, Rectangle, SelectObject,
    SetBkColor, SetBkMode, SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FW_NORMAL, FW_SEMIBOLD,
    HBRUSH, HFONT, MONITORINFO, MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS, PAINTSTRUCT,
    PS_SOLID, TRANSPARENT,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::Ime::{
    ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext, GCS_COMPSTR,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_BACK, VK_CONTROL, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_TAB,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowTextW,
    IsWindow, IsWindowVisible, KillTimer, LoadIconW, MoveWindow, PostMessageW, RegisterClassExW,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    CS_DROPSHADOW, CS_HREDRAW, CS_VREDRAW, EN_CHANGE, ES_AUTOHSCROLL, GWLP_WNDPROC, HWND_TOPMOST,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOW, WA_INACTIVE, WM_ACTIVATE, WM_APP,
    WM_CHAR, WM_COMMAND, WM_CTLCOLOREDIT, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION,
    WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_PAINT, WM_SETFONT, WM_TIMER, WNDCLASSEXW, WS_CHILD,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use crate::config::TargetVariant;
use crate::converter::convert_to_traditional;
use crate::logging::log_info;

use super::injector::{focus_window_and_wait, send_unicode_text, send_vk_tap};
use super::win_util::{force_window_ime_chinese, get_window_class, get_window_rect, to_wide_null};

const CAPTURE_CLASS_NAME: &str = "CageS2TCaptureBarClass";
const EDIT_CTRL_ID: usize = 1001;
const TIMER_IDLE_FLUSH: usize = 2001;

/// Custom message posted to our main message window when CaptureBar completes a flush.
pub const WM_APP_CAPTURE_FLUSHED: u32 = WM_APP + 20;

const BG_COLOR: COLORREF = 0x0024_1E1A; // #1A1E24 (dark slate)
const EDIT_BG_COLOR: COLORREF = 0x0030_2822; // #222830 (input box)
const BORDER_COLOR: COLORREF = 0x00F6_823B; // #3B82F6 (blue accent)
const TEXT_COLOR: COLORREF = 0x00F4_EFEA; // #EAEFF4
const PREVIEW_COLOR: COLORREF = 0x008A_E4A8; // #A8E48A
const HINT_COLOR: COLORREF = 0x009E_948B; // #8B949E

/// Stored atomically outside `CAPTURE_STATE` so `edit_subclass_proc` NEVER needs to borrow
/// `CAPTURE_STATE` when delegating `WM_GETTEXT` / `WM_SETTEXT` / etc.
static ORIG_EDIT_PROC: AtomicUsize = AtomicUsize::new(0);

struct CaptureState {
    hwnd: HWND,
    edit_hwnd: HWND,
    notify_hwnd: HWND,
    target_cage_hwnd: HWND,
    variant: TargetVariant,
    auto_flush_idle_ms: u32,
    enter_submits_newline: bool,
    composing: bool,
    flushing: bool,
    preview_text: String,
    bg_brush: HBRUSH,
    edit_bg_brush: HBRUSH,
    edit_font: HFONT,
    preview_font: HFONT,
    hint_font: HFONT,
    pub injected_count: u64,
}

thread_local! {
    static CAPTURE_STATE: RefCell<Option<CaptureState>> = const { RefCell::new(None) };
}

/// Manages the built-in minimalist floating IME capture bar.
/// Invariant: NEVER hold a `CAPTURE_STATE` `RefCell` borrow across ANY Win32 API call that
/// can send or pump window messages (`GetWindowTextW`, `SetWindowTextW`, `ShowWindow`,
/// `SetForegroundWindow`, `DestroyWindow`, `SendInput`, etc.).
pub struct CaptureBar;

impl CaptureBar {
    pub fn init(
        hinstance: HINSTANCE,
        notify_hwnd: HWND,
        variant: TargetVariant,
        auto_flush_idle_ms: u32,
        enter_submits_newline: bool,
    ) -> Result<HWND, String> {
        let class_name = to_wide_null(CAPTURE_CLASS_NAME);
        let bg_brush = unsafe { CreateSolidBrush(BG_COLOR) };
        let edit_bg_brush = unsafe { CreateSolidBrush(EDIT_BG_COLOR) };

        let app_icon = unsafe { LoadIconW(hinstance, 1 as *const u16) };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
            lpfnWndProc: Some(capture_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: app_icon,
            hCursor: null_mut(),
            hbrBackground: bg_brush,
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: app_icon,
        };

        unsafe {
            if RegisterClassExW(&wc) == 0 {
                return Err("RegisterClassExW for CaptureBar failed".to_string());
            }
        }

        let title = to_wide_null("Cage 繁體捕獲條");
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                560,
                84,
                null_mut(),
                null_mut(),
                hinstance,
                null_mut(),
            )
        };
        if hwnd.is_null() {
            return Err("CreateWindowExW for CaptureBar failed".to_string());
        }

        let edit_class = to_wide_null("EDIT");
        let empty = to_wide_null("");
        let edit_hwnd = unsafe {
            CreateWindowExW(
                0,
                edit_class.as_ptr(),
                empty.as_ptr(),
                WS_CHILD | WS_VISIBLE | (ES_AUTOHSCROLL as u32),
                12,
                10,
                536,
                28,
                hwnd,
                EDIT_CTRL_ID as _,
                hinstance,
                null_mut(),
            )
        };
        if edit_hwnd.is_null() {
            unsafe {
                DestroyWindow(hwnd);
            }
            return Err("CreateWindowExW for CaptureBar EDIT failed".to_string());
        }

        let edit_font = create_ui_font(19, FW_NORMAL as i32);
        let preview_font = create_ui_font(15, FW_SEMIBOLD as i32);
        let hint_font = create_ui_font(13, FW_NORMAL as i32);

        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW(
                edit_hwnd,
                WM_SETFONT,
                edit_font as WPARAM,
                1,
            );
        }

        // Subclass the EDIT control so we intercept IME start/end & Enter/Esc/Tab cleanly.
        let prev_proc_ptr = unsafe {
            SetWindowLongPtrW(
                edit_hwnd,
                GWLP_WNDPROC,
                edit_subclass_proc as *const () as isize,
            )
        };
        ORIG_EDIT_PROC.store(prev_proc_ptr as usize, Ordering::Release);

        CAPTURE_STATE.with(|slot| {
            *slot.borrow_mut() = Some(CaptureState {
                hwnd,
                edit_hwnd,
                notify_hwnd,
                target_cage_hwnd: null_mut(),
                variant,
                auto_flush_idle_ms,
                enter_submits_newline,
                composing: false,
                flushing: false,
                preview_text: String::new(),
                bg_brush,
                edit_bg_brush,
                edit_font,
                preview_font,
                hint_font,
                injected_count: 0,
            });
        });

        Ok(hwnd)
    }

    pub fn hwnd() -> HWND {
        CAPTURE_STATE.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|s| s.hwnd)
                .unwrap_or(null_mut())
        })
    }

    pub fn is_own_window(hwnd: HWND) -> bool {
        if hwnd.is_null() {
            return false;
        }
        CAPTURE_STATE.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|s| hwnd == s.hwnd || hwnd == s.edit_hwnd)
                .unwrap_or(false)
        })
    }

    pub fn is_visible() -> bool {
        let hwnd = Self::hwnd();
        !hwnd.is_null() && unsafe { IsWindowVisible(hwnd) != 0 }
    }

    pub fn injected_count() -> u64 {
        CAPTURE_STATE.with(|slot| slot.borrow().as_ref().map(|s| s.injected_count).unwrap_or(0))
    }

    pub fn update_settings(
        variant: TargetVariant,
        auto_flush_idle_ms: u32,
        enter_submits_newline: bool,
    ) {
        let maybe_handles = CAPTURE_STATE.with(|slot| {
            if let Some(s) = slot.borrow_mut().as_mut() {
                s.variant = variant;
                s.auto_flush_idle_ms = auto_flush_idle_ms;
                s.enter_submits_newline = enter_submits_newline;
                Some((s.hwnd, s.edit_hwnd))
            } else {
                None
            }
        });
        if let Some((hwnd, edit_hwnd)) = maybe_handles {
            if unsafe { IsWindowVisible(hwnd) != 0 } {
                let raw = read_edit_text(edit_hwnd);
                let converted = convert_to_traditional(&raw, variant);
                CAPTURE_STATE.with(|slot| {
                    if let Some(s) = slot.borrow_mut().as_mut() {
                        s.preview_text = converted;
                    }
                });
                unsafe {
                    InvalidateRect(hwnd, null(), 1);
                }
            }
        }
    }

    /// Activates the capture bar anchored cleanly at the bottom of `cage_hwnd`, switches the
    /// internal EDIT control to Chinese IME mode, and replays any initial buffered keystrokes.
    pub fn activate(cage_hwnd: HWND, initial_vks: &[u16]) {
        let (hwnd, edit_hwnd) = CAPTURE_STATE.with(|slot| {
            let mut guard = slot.borrow_mut();
            let Some(s) = guard.as_mut() else {
                return (null_mut(), null_mut());
            };
            s.target_cage_hwnd = cage_hwnd;
            s.composing = false;
            s.flushing = false;
            s.preview_text.clear();
            (s.hwnd, s.edit_hwnd)
        });
        if hwnd.is_null() || edit_hwnd.is_null() {
            return;
        }

        unsafe {
            KillTimer(hwnd, TIMER_IDLE_FLUSH);
            let empty = to_wide_null("");
            SetWindowTextW(edit_hwnd, empty.as_ptr());
        }

        position_over_cage(hwnd, edit_hwnd, cage_hwnd);

        unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            SetFocus(edit_hwnd);
        }

        force_window_ime_chinese(edit_hwnd);

        for &vk in initial_vks {
            send_vk_tap(vk);
        }

        unsafe {
            InvalidateRect(hwnd, null(), 1);
        }
    }

    /// Cancels capture without injecting anything and returns focus to Cage (if still valid).
    pub fn cancel_and_hide(restore_focus: bool) {
        let (hwnd, edit_hwnd, target) = CAPTURE_STATE.with(|slot| {
            let mut guard = slot.borrow_mut();
            let Some(s) = guard.as_mut() else {
                return (null_mut(), null_mut(), null_mut());
            };
            s.flushing = true;
            s.composing = false;
            s.preview_text.clear();
            (s.hwnd, s.edit_hwnd, s.target_cage_hwnd)
        });
        if hwnd.is_null() {
            return;
        }
        unsafe {
            KillTimer(hwnd, TIMER_IDLE_FLUSH);
            let empty = to_wide_null("");
            SetWindowTextW(edit_hwnd, empty.as_ptr());
            if restore_focus && !target.is_null() && IsWindow(target) != 0 {
                SetForegroundWindow(target);
            }
            ShowWindow(hwnd, SW_HIDE);
        }
        CAPTURE_STATE.with(|slot| {
            if let Some(s) = slot.borrow_mut().as_mut() {
                s.flushing = false;
            }
        });
    }

    pub fn cleanup() {
        let taken = CAPTURE_STATE.with(|slot| slot.borrow_mut().take());
        if let Some(s) = taken {
            unsafe {
                if !s.edit_hwnd.is_null() {
                    let orig = ORIG_EDIT_PROC.load(Ordering::Acquire);
                    if orig != 0 {
                        SetWindowLongPtrW(s.edit_hwnd, GWLP_WNDPROC, orig as isize);
                    }
                }
                if !s.hwnd.is_null() {
                    KillTimer(s.hwnd, TIMER_IDLE_FLUSH);
                    DestroyWindow(s.hwnd);
                }
                if !s.bg_brush.is_null() {
                    DeleteObject(s.bg_brush as _);
                }
                if !s.edit_bg_brush.is_null() {
                    DeleteObject(s.edit_bg_brush as _);
                }
                if !s.edit_font.is_null() {
                    DeleteObject(s.edit_font as _);
                }
                if !s.preview_font.is_null() {
                    DeleteObject(s.preview_font as _);
                }
                if !s.hint_font.is_null() {
                    DeleteObject(s.hint_font as _);
                }
            }
        }
    }
}

/// Converts whatever text is in the capture EDIT control to Traditional Chinese,
/// returns focus to Cage, hides the capture bar, and injects the Traditional text.
fn flush_to_cage(send_enter_after: bool) {
    // 1. Mark flushing & snapshot handles WITHOUT calling any Win32 API while borrowed!
    let params = CAPTURE_STATE.with(|slot| {
        let mut guard = slot.borrow_mut();
        let Some(s) = guard.as_mut() else {
            return None;
        };
        if s.flushing {
            return None;
        }
        s.flushing = true;
        s.composing = false;
        s.preview_text.clear();
        Some((s.hwnd, s.edit_hwnd, s.target_cage_hwnd, s.notify_hwnd, s.variant))
    });

    let Some((hwnd, edit_hwnd, target_cage, notify_hwnd, variant)) = params else {
        return;
    };

    // 2. Read & convert text with ZERO RefCell borrows held.
    let raw = read_edit_text(edit_hwnd);
    let converted = convert_to_traditional(&raw, variant);

    unsafe {
        KillTimer(hwnd, TIMER_IDLE_FLUSH);
        let empty = to_wide_null("");
        SetWindowTextW(edit_hwnd, empty.as_ptr());
    }

    // 3. Transfer foreground back to Cage BEFORE hiding our popup to avoid focus flash.
    let focused = focus_window_and_wait(target_cage);
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
    }

    if focused {
        if !converted.is_empty() {
            send_unicode_text(&converted);
            CAPTURE_STATE.with(|slot| {
                if let Some(s) = slot.borrow_mut().as_mut() {
                    s.injected_count = s.injected_count.saturating_add(1);
                }
            });
            log_info(&format!(
                "捕獲條已注入 {} 文本（{} 字符）",
                variant.short_label(),
                converted.chars().count()
            ));
        }
        if send_enter_after {
            send_vk_tap(VK_RETURN);
        }
    }

    CAPTURE_STATE.with(|slot| {
        if let Some(s) = slot.borrow_mut().as_mut() {
            s.flushing = false;
        }
    });

    if !notify_hwnd.is_null() {
        unsafe {
            PostMessageW(notify_hwnd, WM_APP_CAPTURE_FLUSHED, 0, 0);
        }
    }
}

fn read_edit_text(edit_hwnd: HWND) -> String {
    if edit_hwnd.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 4096];
    let len = unsafe { GetWindowTextW(edit_hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

fn has_active_ime_composition(edit_hwnd: HWND) -> bool {
    if edit_hwnd.is_null() {
        return false;
    }
    unsafe {
        let himc = ImmGetContext(edit_hwnd);
        if himc.is_null() {
            return false;
        }
        let bytes = ImmGetCompositionStringW(himc, GCS_COMPSTR, null_mut(), 0);
        ImmReleaseContext(edit_hwnd, himc);
        bytes > 0
    }
}

fn schedule_idle_timer_if_needed() {
    let info = CAPTURE_STATE.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|s| (s.hwnd, s.edit_hwnd, s.flushing, s.composing, s.auto_flush_idle_ms))
    });
    let Some((hwnd, edit_hwnd, flushing, composing, idle_ms)) = info else {
        return;
    };
    if flushing || composing || idle_ms == 0 {
        unsafe {
            KillTimer(hwnd, TIMER_IDLE_FLUSH);
        }
        return;
    }
    let raw = read_edit_text(edit_hwnd);
    unsafe {
        if raw.is_empty() {
            KillTimer(hwnd, TIMER_IDLE_FLUSH);
        } else {
            SetTimer(hwnd, TIMER_IDLE_FLUSH, idle_ms, None);
        }
    }
}

fn position_over_cage(hwnd: HWND, edit_hwnd: HWND, cage_hwnd: HWND) {
    let dpi = unsafe {
        let d = GetDpiForWindow(if !cage_hwnd.is_null() { cage_hwnd } else { hwnd });
        if d == 0 { 96 } else { d }
    };
    let scale = |px: i32| (px * dpi as i32 + 48) / 96;

    let bar_w = scale(580);
    let bar_h = scale(88);
    let pad_x = scale(12);
    let pad_y = scale(10);
    let edit_h = scale(28);

    let mut work = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };
    unsafe {
        let hmon = MonitorFromWindow(
            if !cage_hwnd.is_null() { cage_hwnd } else { hwnd },
            MONITOR_DEFAULTTONEAREST,
        );
        if !hmon.is_null() {
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(hmon, &mut mi) != 0 {
                work = mi.rcWork;
            }
        }
    }

    let (mut x, mut y) = if let Some(rc) = get_window_rect(cage_hwnd) {
        let cw = rc.right - rc.left;
        let x = rc.left + (cw - bar_w) / 2;
        let y = rc.bottom - bar_h - scale(36);
        (x, y)
    } else {
        (
            work.left + (work.right - work.left - bar_w) / 2,
            work.bottom - bar_h - scale(64),
        )
    };

    if x < work.left + 8 {
        x = work.left + 8;
    }
    if x + bar_w > work.right - 8 {
        x = work.right - bar_w - 8;
    }
    if y < work.top + 8 {
        y = work.top + 8;
    }
    if y + bar_h > work.bottom - 8 {
        y = work.bottom - bar_h - 8;
    }

    unsafe {
        MoveWindow(hwnd, x, y, bar_w, bar_h, 0);
        MoveWindow(edit_hwnd, pad_x, pad_y, bar_w - pad_x * 2, edit_h, 1);
    }
}

fn create_ui_font(height: i32, weight: i32) -> HFONT {
    let face = to_wide_null("Microsoft YaHei UI");
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            0,
            face.as_ptr(),
        )
    }
}

fn is_vk_down(vk: u16) -> bool {
    unsafe { (GetKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

unsafe extern "system" fn edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_IME_STARTCOMPOSITION => {
            let parent = CAPTURE_STATE.with(|slot| {
                if let Some(s) = slot.borrow_mut().as_mut() {
                    s.composing = true;
                    Some(s.hwnd)
                } else {
                    None
                }
            });
            if let Some(p) = parent {
                KillTimer(p, TIMER_IDLE_FLUSH);
            }
        }
        WM_IME_COMPOSITION => {
            if (lparam as u32 & GCS_COMPSTR) != 0 {
                let parent = CAPTURE_STATE.with(|slot| {
                    if let Some(s) = slot.borrow_mut().as_mut() {
                        s.composing = true;
                        Some(s.hwnd)
                    } else {
                        None
                    }
                });
                if let Some(p) = parent {
                    KillTimer(p, TIMER_IDLE_FLUSH);
                }
            }
        }
        WM_IME_ENDCOMPOSITION => {
            CAPTURE_STATE.with(|slot| {
                if let Some(s) = slot.borrow_mut().as_mut() {
                    s.composing = false;
                }
            });
            schedule_idle_timer_if_needed();
        }
        WM_KEYDOWN => {
            let vk = wparam as u16;
            let (composing, enter_submits) = CAPTURE_STATE.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .map(|s| (s.composing, s.enter_submits_newline))
                    .unwrap_or((false, true))
            });
            let actively_composing = composing || has_active_ime_composition(hwnd);
            if !actively_composing {
                match vk {
                    VK_RETURN => {
                        let no_enter = is_vk_down(VK_SHIFT) || is_vk_down(VK_CONTROL);
                        flush_to_cage(!no_enter && enter_submits);
                        return 0;
                    }
                    VK_TAB => {
                        flush_to_cage(false);
                        return 0;
                    }
                    VK_ESCAPE => {
                        CaptureBar::cancel_and_hide(true);
                        return 0;
                    }
                    VK_BACK => {
                        if read_edit_text(hwnd).is_empty() {
                            CaptureBar::cancel_and_hide(true);
                            return 0;
                        }
                        schedule_idle_timer_if_needed();
                    }
                    _ => {
                        schedule_idle_timer_if_needed();
                    }
                }
            }
        }
        WM_CHAR => {
            if wparam == 0x0D || wparam == 0x1B || wparam == 0x09 {
                let composing = CAPTURE_STATE.with(|slot| {
                    slot.borrow().as_ref().map(|s| s.composing).unwrap_or(false)
                });
                if !composing && !has_active_ime_composition(hwnd) {
                    return 0;
                }
            }
        }
        _ => {}
    }

    let orig_ptr = ORIG_EDIT_PROC.load(Ordering::Acquire);
    if orig_ptr != 0 {
        let proc_fn: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
            std::mem::transmute(orig_ptr);
        CallWindowProcW(Some(proc_fn), hwnd, msg, wparam, lparam)
    } else {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

unsafe extern "system" fn capture_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let ctrl_id = (wparam & 0xFFFF) as usize;
            let notif = ((wparam >> 16) & 0xFFFF) as u32;
            if ctrl_id == EDIT_CTRL_ID && notif == EN_CHANGE {
                // Step 1: snapshot handles & flags, then DROP borrow before GetWindowTextW!
                let meta = CAPTURE_STATE.with(|slot| {
                    slot.borrow()
                        .as_ref()
                        .map(|s| (s.hwnd, s.edit_hwnd, s.variant, s.flushing))
                });
                if let Some((bar_hwnd, edit_hwnd, variant, flushing)) = meta {
                    if !flushing {
                        let raw = read_edit_text(edit_hwnd);
                        let converted = convert_to_traditional(&raw, variant);
                        CAPTURE_STATE.with(|slot| {
                            if let Some(s) = slot.borrow_mut().as_mut() {
                                s.preview_text = converted;
                            }
                        });
                        InvalidateRect(bar_hwnd, null(), 1);
                    }
                }
                schedule_idle_timer_if_needed();
                return 0;
            }
        }
        WM_TIMER => {
            if wparam == TIMER_IDLE_FLUSH {
                KillTimer(hwnd, TIMER_IDLE_FLUSH);
                let meta = CAPTURE_STATE.with(|slot| {
                    slot.borrow()
                        .as_ref()
                        .map(|s| (s.edit_hwnd, s.flushing, s.composing))
                });
                let should_flush = if let Some((edit_hwnd, flushing, composing)) = meta {
                    !flushing
                        && !composing
                        && !has_active_ime_composition(edit_hwnd)
                        && !read_edit_text(edit_hwnd).is_empty()
                } else {
                    false
                };
                if should_flush {
                    flush_to_cage(false);
                } else {
                    schedule_idle_timer_if_needed();
                }
                return 0;
            }
        }
        WM_ACTIVATE => {
            let active_state = (wparam & 0xFFFF) as u32;
            if active_state == WA_INACTIVE {
                let new_active = lparam as HWND;
                let meta = CAPTURE_STATE.with(|slot| {
                    slot.borrow()
                        .as_ref()
                        .map(|s| (s.edit_hwnd, s.target_cage_hwnd, s.flushing))
                });
                if let Some((edit_hwnd, target_cage_hwnd, flushing)) = meta {
                    if !flushing && !has_active_ime_composition(edit_hwnd) {
                        let is_ime_popup = if !new_active.is_null() {
                            let cls_low = get_window_class(new_active).to_ascii_lowercase();
                            cls_low.contains("sopy")
                                || cls_low.contains("sogou")
                                || cls_low.contains("ime")
                                || cls_low.contains("msctf")
                        } else {
                            false
                        };
                        if !is_ime_popup {
                            let has_text = !read_edit_text(edit_hwnd).is_empty();
                            if has_text && !new_active.is_null() && new_active == target_cage_hwnd {
                                flush_to_cage(false);
                            } else {
                                CaptureBar::cancel_and_hide(false);
                            }
                        }
                    }
                }
            }
            return 0;
        }
        WM_CTLCOLOREDIT => {
            let hdc = wparam as _;
            SetTextColor(hdc, TEXT_COLOR);
            SetBkColor(hdc, EDIT_BG_COLOR);
            let brush = CAPTURE_STATE.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .map(|s| s.edit_bg_brush)
                    .unwrap_or(null_mut())
            });
            return brush as LRESULT;
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);

            // Snapshot paint data and release RefCell borrow BEFORE GDI calls.
            let paint_data = CAPTURE_STATE.with(|slot| {
                slot.borrow().as_ref().map(|s| {
                    (
                        s.bg_brush,
                        s.preview_font,
                        s.hint_font,
                        s.preview_text.clone(),
                        s.variant,
                        s.auto_flush_idle_ms,
                    )
                })
            });

            if let Some((bg_brush, preview_font, hint_font, preview_text, variant, idle_ms)) =
                paint_data
            {
                FillRect(hdc, &rc, bg_brush);

                let pen = CreatePen(PS_SOLID, 2, BORDER_COLOR);
                let old_pen = SelectObject(hdc, pen as _);
                let null_brush = windows_sys::Win32::Graphics::Gdi::GetStockObject(
                    windows_sys::Win32::Graphics::Gdi::NULL_BRUSH,
                );
                let old_brush = SelectObject(hdc, null_brush);
                Rectangle(hdc, 1, 1, rc.right - 1, rc.bottom - 1);
                SelectObject(hdc, old_brush);
                SelectObject(hdc, old_pen);
                DeleteObject(pen as _);

                SetBkMode(hdc, TRANSPARENT as i32);

                let dpi = {
                    let d = GetDpiForWindow(hwnd);
                    if d == 0 { 96 } else { d }
                };
                let scale = |px: i32| (px * dpi as i32 + 48) / 96;

                let preview_label = if preview_text.is_empty() {
                    format!(
                        "繁體預覽 [{}]：輸入中文將自動轉換並注入 Cage",
                        variant.short_label()
                    )
                } else {
                    format!("繁體 [{}]：{}", variant.short_label(), preview_text)
                };
                let mut preview_w = to_wide_null(&preview_label);
                let mut preview_rc = RECT {
                    left: scale(12),
                    top: scale(42),
                    right: rc.right - scale(12),
                    bottom: scale(64),
                };
                let old_font = SelectObject(hdc, preview_font as _);
                SetTextColor(
                    hdc,
                    if preview_text.is_empty() {
                        HINT_COLOR
                    } else {
                        PREVIEW_COLOR
                    },
                );
                DrawTextW(
                    hdc,
                    preview_w.as_mut_ptr(),
                    -1,
                    &mut preview_rc,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );

                let hint = if idle_ms > 0 {
                    "Enter 送出並換行  ·  Shift+Enter / Tab 僅上屏  ·  選詞停頓自動上屏  ·  Esc 取消"
                } else {
                    "Enter 送出並換行  ·  Shift+Enter / Tab 僅上屏  ·  Esc 取消"
                };
                let mut hint_w = to_wide_null(hint);
                let mut hint_rc = RECT {
                    left: scale(12),
                    top: scale(64),
                    right: rc.right - scale(12),
                    bottom: rc.bottom - scale(4),
                };
                SelectObject(hdc, hint_font as _);
                SetTextColor(hdc, HINT_COLOR);
                DrawTextW(
                    hdc,
                    hint_w.as_mut_ptr(),
                    -1,
                    &mut hint_rc,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                SelectObject(hdc, old_font);
            }

            EndPaint(hwnd, &ps);
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
