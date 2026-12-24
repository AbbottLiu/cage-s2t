use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::config::TargetVariant;
use crate::converter::convert_to_traditional;
use crate::logging::log_info;

use super::cage_detect::{activate_app_by_pid, frontmost_pid};
use super::injector::{focus_pid_and_wait, send_keycode_tap, send_unicode_text, KVK_RETURN};
use super::objc::{
    class, class_addMethod, invalidate_timer, msg_bool0, msg_id0, msg_id1, msg_id4, msg_rect0,
    msg_usize0, msg_void1, msg_void2, nscolor_rgba, nsstring, nsstring_to_rust,
    objc_allocateClassPair, objc_registerClassPair, schedule_timer, sel, with_autorelease_pool,
    BOOL, CGFloat, CGKeyCode, Id, NSBackingStoreBuffered, NSFloatingWindowLevel, NSInteger, NSRect,
    NSUInteger, NSWindowCollectionBehaviorCanJoinAllSpaces,
    NSWindowCollectionBehaviorFullScreenAuxiliary, NSWindowStyleMaskBorderless, Sel, NIL, NO, YES,
};

const PANEL_WIDTH: f64 = 600.0;
const PANEL_HEIGHT: f64 = 96.0;

static INJECTED_COUNT: AtomicU64 = AtomicU64::new(0);
static PANEL_VISIBLE: AtomicBool = AtomicBool::new(false);

struct CaptureBarState {
    panel: Id,
    text_field: Id,
    preview_label: Id,
    hint_label: Id,
    delegate: Id,
    idle_timer: Id,
    target_cage_pid: i32,
    variant: TargetVariant,
    auto_flush_idle_ms: u32,
    enter_submits_newline: bool,
    flushing: bool,
    on_flushed: Option<fn()>,
}

thread_local! {
    static BAR_STATE: RefCell<Option<CaptureBarState>> = const { RefCell::new(None) };
}

pub struct CaptureBar;

impl CaptureBar {
    pub fn init(
        variant: TargetVariant,
        auto_flush_idle_ms: u32,
        enter_submits_newline: bool,
        on_flushed: fn(),
    ) {
        with_autorelease_pool(|| unsafe {
            register_objc_classes();

            let rect = NSRect::new(200.0, 200.0, PANEL_WIDTH, PANEL_HEIGHT);
            let panel = msg_id4::<NSRect, NSUInteger, NSUInteger, BOOL>(
                msg_id0(class("CageS2TCapturePanel"), sel("alloc")),
                sel("initWithContentRect:styleMask:backing:defer:"),
                rect,
                NSWindowStyleMaskBorderless,
                NSBackingStoreBuffered,
                NO,
            );
            msg_void1::<NSInteger>(panel, sel("setLevel:"), NSFloatingWindowLevel);
            msg_void1::<BOOL>(panel, sel("setOpaque:"), NO);
            msg_void1::<Id>(
                panel,
                sel("setBackgroundColor:"),
                msg_id0(class("NSColor"), sel("clearColor")),
            );
            msg_void1::<BOOL>(panel, sel("setHasShadow:"), YES);
            msg_void1::<BOOL>(panel, sel("setHidesOnDeactivate:"), NO);
            msg_void1::<NSUInteger>(
                panel,
                sel("setCollectionBehavior:"),
                NSWindowCollectionBehaviorCanJoinAllSpaces
                    | NSWindowCollectionBehaviorFullScreenAuxiliary,
            );

            // Content view with dark rounded card and crisp blue border.
            let content_view = msg_id0(panel, sel("contentView"));
            msg_void1::<BOOL>(content_view, sel("setWantsLayer:"), YES);
            let layer = msg_id0(content_view, sel("layer"));
            if !layer.is_null() {
                let bg_cg = msg_id0(nscolor_rgba(0.10, 0.12, 0.14, 0.96), sel("CGColor"));
                let border_cg = msg_id0(nscolor_rgba(0.23, 0.51, 0.96, 1.0), sel("CGColor"));
                msg_void1::<Id>(layer, sel("setBackgroundColor:"), bg_cg);
                msg_void1::<Id>(layer, sel("setBorderColor:"), border_cg);
                msg_void1::<CGFloat>(layer, sel("setBorderWidth:"), 1.8);
                msg_void1::<CGFloat>(layer, sel("setCornerRadius:"), 10.0);
                msg_void1::<BOOL>(layer, sel("setMasksToBounds:"), YES);
            }

            // Input NSTextField (top row)
            let field_rect = NSRect::new(14.0, 52.0, PANEL_WIDTH - 28.0, 30.0);
            let text_field = msg_id1::<NSRect>(
                msg_id0(class("NSTextField"), sel("alloc")),
                sel("initWithFrame:"),
                field_rect,
            );
            msg_void1::<BOOL>(text_field, sel("setEditable:"), YES);
            msg_void1::<BOOL>(text_field, sel("setSelectable:"), YES);
            msg_void1::<BOOL>(text_field, sel("setBezeled:"), YES);
            msg_void1::<BOOL>(text_field, sel("setDrawsBackground:"), YES);
            msg_void1::<Id>(
                text_field,
                sel("setBackgroundColor:"),
                nscolor_rgba(0.14, 0.16, 0.20, 1.0),
            );
            msg_void1::<Id>(
                text_field,
                sel("setTextColor:"),
                nscolor_rgba(0.94, 0.96, 0.98, 1.0),
            );
            let input_font =
                msg_id1::<CGFloat>(class("NSFont"), sel("systemFontOfSize:"), 15.0);
            msg_void1::<Id>(text_field, sel("setFont:"), input_font);
            msg_void1::<Id>(
                text_field,
                sel("setPlaceholderString:"),
                nsstring("輸入中文將自動轉為繁體並注入 Cage..."),
            );
            msg_void1::<Id>(content_view, sel("addSubview:"), text_field);

            // Live Traditional preview label (middle row)
            let preview_rect = NSRect::new(14.0, 26.0, PANEL_WIDTH - 28.0, 20.0);
            let preview_label = create_static_label(
                preview_rect,
                &default_preview_placeholder(variant),
                13.0,
                nscolor_rgba(0.66, 0.89, 0.54, 1.0),
            );
            msg_void1::<Id>(content_view, sel("addSubview:"), preview_label);

            // Footer hint label (bottom row)
            let hint_rect = NSRect::new(14.0, 6.0, PANEL_WIDTH - 28.0, 16.0);
            let hint_label = create_static_label(
                hint_rect,
                hint_text(auto_flush_idle_ms),
                11.0,
                nscolor_rgba(0.55, 0.58, 0.62, 1.0),
            );
            msg_void1::<Id>(content_view, sel("addSubview:"), hint_label);

            // Delegate handles controlTextDidChange:, doCommandBySelector:, windowDidResignKey:, idleTimerFired:.
            let delegate = msg_id0(
                msg_id0(class("CageS2TCaptureDelegate"), sel("alloc")),
                sel("init"),
            );
            msg_void1::<Id>(text_field, sel("setDelegate:"), delegate);
            msg_void1::<Id>(panel, sel("setDelegate:"), delegate);

            BAR_STATE.with(|slot| {
                *slot.borrow_mut() = Some(CaptureBarState {
                    panel,
                    text_field,
                    preview_label,
                    hint_label,
                    delegate,
                    idle_timer: NIL,
                    target_cage_pid: 0,
                    variant,
                    auto_flush_idle_ms,
                    enter_submits_newline,
                    flushing: false,
                    on_flushed: Some(on_flushed),
                });
            });
        });
    }

    pub fn is_visible() -> bool {
        PANEL_VISIBLE.load(Ordering::Acquire)
    }

    pub fn injected_count() -> u64 {
        INJECTED_COUNT.load(Ordering::Relaxed)
    }

    pub fn update_settings(
        variant: TargetVariant,
        auto_flush_idle_ms: u32,
        enter_submits_newline: bool,
    ) {
        let handles = BAR_STATE.with(|slot| {
            let mut g = slot.borrow_mut();
            let s = g.as_mut()?;
            s.variant = variant;
            s.auto_flush_idle_ms = auto_flush_idle_ms;
            s.enter_submits_newline = enter_submits_newline;
            Some((s.text_field, s.preview_label, s.hint_label))
        });
        if let Some((text_field, preview_label, hint_label)) = handles {
            with_autorelease_pool(|| unsafe {
                msg_void1::<Id>(
                    hint_label,
                    sel("setStringValue:"),
                    nsstring(hint_text(auto_flush_idle_ms)),
                );
                let raw = nsstring_to_rust(msg_id0(text_field, sel("stringValue")));
                let preview = if raw.is_empty() {
                    default_preview_placeholder(variant)
                } else {
                    format!("繁體 [{}]：{}", variant.short_label(), convert_to_traditional(&raw, variant))
                };
                msg_void1::<Id>(preview_label, sel("setStringValue:"), nsstring(&preview));
            });
        }
    }

    /// Shows and focuses the capture bar near the bottom-center of the active screen,
    /// then replays any buffered initial keycodes so fast typing never loses characters.
    pub fn activate(cage_pid: i32, initial_keycodes: &[CGKeyCode]) {
        let handles = BAR_STATE.with(|slot| {
            let mut g = slot.borrow_mut();
            let s = g.as_mut()?;
            s.target_cage_pid = cage_pid;
            s.flushing = false;
            unsafe {
                invalidate_timer(&mut s.idle_timer);
            }
            Some((s.panel, s.text_field, s.preview_label, s.variant))
        });
        let Some((panel, text_field, preview_label, variant)) = handles else {
            return;
        };

        with_autorelease_pool(|| unsafe {
            position_panel_on_main_screen(panel);
            msg_void1::<Id>(text_field, sel("setStringValue:"), nsstring(""));
            msg_void1::<Id>(
                preview_label,
                sel("setStringValue:"),
                nsstring(&default_preview_placeholder(variant)),
            );

            PANEL_VISIBLE.store(true, Ordering::Release);
            let app = msg_id0(class("NSApplication"), sel("sharedApplication"));
            msg_void1::<BOOL>(app, sel("activateIgnoringOtherApps:"), YES);
            msg_void1::<Id>(panel, sel("makeKeyAndOrderFront:"), NIL);
            msg_void1::<Id>(panel, sel("makeFirstResponder:"), text_field);
        });

        for &kc in initial_keycodes {
            send_keycode_tap(kc, 0);
        }
    }

    pub fn cancel_and_hide(restore_focus: bool) {
        let handles = BAR_STATE.with(|slot| {
            let mut g = slot.borrow_mut();
            let s = g.as_mut()?;
            s.flushing = true;
            unsafe {
                invalidate_timer(&mut s.idle_timer);
            }
            Some((s.panel, s.text_field, s.target_cage_pid))
        });
        let Some((panel, text_field, target_pid)) = handles else {
            return;
        };

        PANEL_VISIBLE.store(false, Ordering::Release);
        with_autorelease_pool(|| unsafe {
            msg_void1::<Id>(text_field, sel("setStringValue:"), nsstring(""));
            msg_void1::<Id>(panel, sel("orderOut:"), NIL);
        });
        if restore_focus && target_pid > 0 {
            let _ = activate_app_by_pid(target_pid);
        }

        BAR_STATE.with(|slot| {
            if let Some(s) = slot.borrow_mut().as_mut() {
                s.flushing = false;
            }
        });
    }
}

fn flush_to_cage(send_enter_after: bool) {
    let handles = BAR_STATE.with(|slot| {
        let mut g = slot.borrow_mut();
        let s = g.as_mut()?;
        if s.flushing {
            return None;
        }
        s.flushing = true;
        unsafe {
            invalidate_timer(&mut s.idle_timer);
        }
        Some((
            s.panel,
            s.text_field,
            s.target_cage_pid,
            s.variant,
            s.on_flushed,
        ))
    });
    let Some((panel, text_field, target_pid, variant, on_flushed)) = handles else {
        return;
    };

    let raw = with_autorelease_pool(|| unsafe {
        let s = nsstring_to_rust(msg_id0(text_field, sel("stringValue")));
        msg_void1::<Id>(text_field, sel("setStringValue:"), nsstring(""));
        msg_void1::<Id>(panel, sel("orderOut:"), NIL);
        s
    });
    PANEL_VISIBLE.store(false, Ordering::Release);

    let converted = convert_to_traditional(&raw, variant);
    let focused = focus_pid_and_wait(target_pid);
    if focused {
        if !converted.is_empty() {
            send_unicode_text(&converted);
            INJECTED_COUNT.fetch_add(1, Ordering::Relaxed);
            log_info(&format!(
                "捕獲條已注入 {} 文本（{} 字符）",
                variant.short_label(),
                converted.chars().count()
            ));
        }
        if send_enter_after {
            send_keycode_tap(KVK_RETURN, 0);
        }
    }

    BAR_STATE.with(|slot| {
        if let Some(s) = slot.borrow_mut().as_mut() {
            s.flushing = false;
        }
    });

    if let Some(cb) = on_flushed {
        cb();
    }
}

fn is_field_editor_composing(panel: Id) -> bool {
    if panel.is_null() {
        return false;
    }
    unsafe {
        let responder = msg_id0(panel, sel("firstResponder"));
        if responder.is_null() {
            return false;
        }
        let has_sel = msg_bool0(responder, sel("hasMarkedText"));
        has_sel
    }
}

fn reschedule_idle_timer() {
    let info = BAR_STATE.with(|slot| {
        let mut g = slot.borrow_mut();
        let s = g.as_mut()?;
        unsafe {
            invalidate_timer(&mut s.idle_timer);
        }
        Some((
            s.panel,
            s.text_field,
            s.delegate,
            s.flushing,
            s.auto_flush_idle_ms,
        ))
    });
    let Some((panel, text_field, delegate, flushing, idle_ms)) = info else {
        return;
    };
    if flushing || idle_ms == 0 || !PANEL_VISIBLE.load(Ordering::Acquire) {
        return;
    }
    let has_text = with_autorelease_pool(|| unsafe {
        !is_field_editor_composing(panel)
            && !nsstring_to_rust(msg_id0(text_field, sel("stringValue"))).is_empty()
    });
    if !has_text {
        return;
    }
    let timer = unsafe {
        schedule_timer(
            idle_ms as f64 / 1000.0,
            delegate,
            sel("idleTimerFired:"),
            false,
        )
    };
    BAR_STATE.with(|slot| {
        if let Some(s) = slot.borrow_mut().as_mut() {
            s.idle_timer = timer;
        }
    });
}

unsafe fn position_panel_on_main_screen(panel: Id) {
    let screen = msg_id0(class("NSScreen"), sel("mainScreen"));
    let frame = if !screen.is_null() {
        msg_rect0(screen, sel("visibleFrame"))
    } else {
        NSRect::new(0.0, 0.0, 1440.0, 900.0)
    };
    let x = frame.origin.x + (frame.size.width - PANEL_WIDTH) / 2.0;
    let y = frame.origin.y + 44.0;
    let target = NSRect::new(x, y, PANEL_WIDTH, PANEL_HEIGHT);
    msg_void2::<NSRect, BOOL>(panel, sel("setFrame:display:"), target, YES);
}

unsafe fn create_static_label(rect: NSRect, text: &str, font_size: f64, color: Id) -> Id {
    let lbl = msg_id1::<NSRect>(
        msg_id0(class("NSTextField"), sel("alloc")),
        sel("initWithFrame:"),
        rect,
    );
    msg_void1::<BOOL>(lbl, sel("setBezeled:"), NO);
    msg_void1::<BOOL>(lbl, sel("setDrawsBackground:"), NO);
    msg_void1::<BOOL>(lbl, sel("setEditable:"), NO);
    msg_void1::<BOOL>(lbl, sel("setSelectable:"), NO);
    msg_void1::<Id>(lbl, sel("setTextColor:"), color);
    let font = msg_id1::<CGFloat>(class("NSFont"), sel("systemFontOfSize:"), font_size);
    msg_void1::<Id>(lbl, sel("setFont:"), font);
    msg_void1::<Id>(lbl, sel("setStringValue:"), nsstring(text));
    lbl
}

fn default_preview_placeholder(variant: TargetVariant) -> String {
    format!("繁體預覽 [{}]：輸入中文將自動轉換並注入 Cage", variant.short_label())
}

fn hint_text(idle_ms: u32) -> &'static str {
    if idle_ms > 0 {
        "Enter 送出並換行  ·  Shift+Enter / Tab 僅上屏  ·  選詞停頓自動上屏  ·  Esc 取消"
    } else {
        "Enter 送出並換行  ·  Shift+Enter / Tab 僅上屏  ·  Esc 取消"
    }
}

// ---- Dynamic Objective-C subclass & delegate registration ----

unsafe fn register_objc_classes() {
    if class("CageS2TCapturePanel").is_null() {
        let name = CString::new("CageS2TCapturePanel").unwrap();
        let cls = objc_allocateClassPair(class("NSPanel"), name.as_ptr(), 0);
        let types_bool = CString::new("c@:").unwrap();
        class_addMethod(
            cls,
            sel("canBecomeKeyWindow"),
            panel_can_become_key as *const c_void,
            types_bool.as_ptr(),
        );
        class_addMethod(
            cls,
            sel("canBecomeMainWindow"),
            panel_can_become_key as *const c_void,
            types_bool.as_ptr(),
        );
        objc_registerClassPair(cls);
    }

    if class("CageS2TCaptureDelegate").is_null() {
        let name = CString::new("CageS2TCaptureDelegate").unwrap();
        let cls = objc_allocateClassPair(class("NSObject"), name.as_ptr(), 0);
        let types_void1 = CString::new("v@:@").unwrap();
        let types_cmd = CString::new("c@:@@:").unwrap();
        class_addMethod(
            cls,
            sel("controlTextDidChange:"),
            delegate_text_did_change as *const c_void,
            types_void1.as_ptr(),
        );
        class_addMethod(
            cls,
            sel("control:textView:doCommandBySelector:"),
            delegate_do_command as *const c_void,
            types_cmd.as_ptr(),
        );
        class_addMethod(
            cls,
            sel("windowDidResignKey:"),
            delegate_did_resign_key as *const c_void,
            types_void1.as_ptr(),
        );
        class_addMethod(
            cls,
            sel("idleTimerFired:"),
            delegate_idle_timer_fired as *const c_void,
            types_void1.as_ptr(),
        );
        objc_registerClassPair(cls);
    }
}

unsafe extern "C" fn panel_can_become_key(_this: Id, _cmd: Sel) -> BOOL {
    YES
}

unsafe extern "C" fn delegate_text_did_change(_this: Id, _cmd: Sel, _notif: Id) {
    let handles = BAR_STATE.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|s| (s.text_field, s.preview_label, s.variant, s.flushing))
    });
    let Some((text_field, preview_label, variant, flushing)) = handles else {
        return;
    };
    if flushing {
        return;
    }
    let raw = nsstring_to_rust(msg_id0(text_field, sel("stringValue")));
    let preview = if raw.is_empty() {
        default_preview_placeholder(variant)
    } else {
        format!(
            "繁體 [{}]：{}",
            variant.short_label(),
            convert_to_traditional(&raw, variant)
        )
    };
    msg_void1::<Id>(preview_label, sel("setStringValue:"), nsstring(&preview));
    reschedule_idle_timer();
}

unsafe extern "C" fn delegate_do_command(
    _this: Id,
    _cmd: Sel,
    _control: Id,
    text_view: Id,
    command_sel: Sel,
) -> BOOL {
    if !text_view.is_null() && msg_bool0(text_view, sel("hasMarkedText")) {
        return NO;
    }
    let name_ptr = sel_getName(command_sel);
    if name_ptr.is_null() {
        return NO;
    }
    let cmd_name = CStr::from_ptr(name_ptr).to_string_lossy();

    let (enter_submits, text_field) = BAR_STATE.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|s| (s.enter_submits_newline, s.text_field))
            .unwrap_or((true, NIL))
    });

    match cmd_name.as_ref() {
        "insertNewline:" => {
            let app = msg_id0(class("NSApplication"), sel("sharedApplication"));
            let ev = msg_id0(app, sel("currentEvent"));
            let mods: NSUInteger = if !ev.is_null() {
                msg_usize0(ev, sel("modifierFlags"))
            } else {
                0
            };
            // NSEventModifierFlagShift (1<<17) | NSEventModifierFlagControl (1<<18) | Option (1<<19)
            let no_enter = (mods & ((1 << 17) | (1 << 18) | (1 << 19))) != 0;
            flush_to_cage(!no_enter && enter_submits);
            YES
        }
        "insertTab:" => {
            flush_to_cage(false);
            YES
        }
        "cancelOperation:" => {
            CaptureBar::cancel_and_hide(true);
            YES
        }
        "deleteBackward:" => {
            if !text_field.is_null()
                && nsstring_to_rust(msg_id0(text_field, sel("stringValue"))).is_empty()
            {
                CaptureBar::cancel_and_hide(true);
                return YES;
            }
            reschedule_idle_timer();
            NO
        }
        _ => NO,
    }
}

unsafe extern "C" fn delegate_did_resign_key(_this: Id, _cmd: Sel, _notif: Id) {
    let info = BAR_STATE.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|s| (s.panel, s.text_field, s.target_cage_pid, s.flushing))
    });
    let Some((panel, text_field, target_pid, flushing)) = info else {
        return;
    };
    if flushing || !PANEL_VISIBLE.load(Ordering::Acquire) {
        return;
    }
    if is_field_editor_composing(panel) {
        return;
    }
    let has_text = !nsstring_to_rust(msg_id0(text_field, sel("stringValue"))).is_empty();
    let cur_front = frontmost_pid();
    if has_text && cur_front == target_pid {
        flush_to_cage(false);
    } else {
        CaptureBar::cancel_and_hide(false);
    }
}

unsafe extern "C" fn delegate_idle_timer_fired(_this: Id, _cmd: Sel, _timer: Id) {
    let info = BAR_STATE.with(|slot| {
        let mut g = slot.borrow_mut();
        let s = g.as_mut()?;
        s.idle_timer = NIL;
        Some((s.panel, s.text_field, s.flushing))
    });
    let Some((panel, text_field, flushing)) = info else {
        return;
    };
    if flushing || !PANEL_VISIBLE.load(Ordering::Acquire) {
        return;
    }
    if is_field_editor_composing(panel) {
        reschedule_idle_timer();
        return;
    }
    let has_text = !nsstring_to_rust(msg_id0(text_field, sel("stringValue"))).is_empty();
    if has_text {
        flush_to_cage(false);
    }
}

#[link(name = "objc")]
extern "C" {
    fn sel_getName(sel: Sel) -> *const c_char;
}
