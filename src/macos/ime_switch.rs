use std::ffi::c_void;
use std::ptr::null;

use crate::logging::log_info;

use super::injector::{parse_macos_hotkey, send_keycode_tap};
use super::objc::{
    cfstring_new, cfstring_to_rust, kCFAllocatorDefault, kCFBooleanTrue,
    kCFTypeDictionaryKeyCallBacks, kCFTypeDictionaryValueCallBacks, kTISCategoryKeyboardInputSource,
    kTISPropertyInputSourceCategory, kTISPropertyInputSourceID,
    kTISPropertyInputSourceIsSelectCapable, kTISPropertyInputSourceLanguages, CFArrayGetCount,
    CFArrayGetValueAtIndex, CFDictionaryCreate, CFRelease, CFTypeRef, CGEventFlags, CGKeyCode,
    TISCopyCurrentKeyboardInputSource, TISCreateInputSourceList, TISGetInputSourceProperty,
    TISInputSourceRef, TISSelectInputSource,
};

/// Returns the current macOS keyboard Input Source ID (e.g. `com.apple.inputmethod.SCIM.ITABC`
/// or `com.apple.keylayout.ABC`).
pub fn current_input_source_id() -> Option<String> {
    unsafe {
        let src = TISCopyCurrentKeyboardInputSource();
        if src.is_null() {
            return None;
        }
        let prop = TISGetInputSourceProperty(src, kTISPropertyInputSourceID);
        let id = cfstring_to_rust(prop);
        CFRelease(src as CFTypeRef);
        id
    }
}

/// Returns true if the current macOS keyboard input source is a Chinese IME (Apple Pinyin/SCIM,
/// Sogou macOS, WeType, Squirrel/Rime, Baidu/QQ Pinyin, etc.) rather than a pure ASCII layout.
pub fn is_chinese_input_source_active() -> bool {
    unsafe {
        let src = TISCopyCurrentKeyboardInputSource();
        if src.is_null() {
            return false;
        }

        let id = cfstring_to_rust(TISGetInputSourceProperty(src, kTISPropertyInputSourceID))
            .unwrap_or_default()
            .to_ascii_lowercase();

        // Explicit fast-path reject for standard Latin keyboard layouts.
        if id.starts_with("com.apple.keylayout.") {
            CFRelease(src as CFTypeRef);
            return false;
        }

        let mut is_zh = id.contains("scim")
            || id.contains("tcim")
            || id.contains("sogou")
            || id.contains("wetype")
            || id.contains("squirrel")
            || id.contains("rime")
            || id.contains("pinyin")
            || id.contains("baidu.inputmethod")
            || id.contains("qqinputmethod")
            || id.contains("chinese");

        if !is_zh {
            let langs = TISGetInputSourceProperty(src, kTISPropertyInputSourceLanguages);
            if !langs.is_null() {
                let count = CFArrayGetCount(langs);
                for i in 0..count {
                    let item = CFArrayGetValueAtIndex(langs, i);
                    if let Some(lang) = cfstring_to_rust(item) {
                        let low = lang.to_ascii_lowercase();
                        if low == "zh" || low.starts_with("zh-") || low.starts_with("zh_") {
                            is_zh = true;
                            break;
                        }
                    }
                }
            }
        }

        CFRelease(src as CFTypeRef);
        is_zh
    }
}

/// Searches macOS enabled keyboard input sources for a Traditional Chinese input source
/// (preferring Apple's `com.apple.inputmethod.TCIM.Pinyin` so Pinyin users keep Pinyin).
fn find_traditional_input_source_id() -> Option<String> {
    unsafe {
        let keys = [
            kTISPropertyInputSourceCategory as *const c_void,
            kTISPropertyInputSourceIsSelectCapable as *const c_void,
        ];
        let vals = [
            kTISCategoryKeyboardInputSource as *const c_void,
            kCFBooleanTrue,
        ];
        let filter = CFDictionaryCreate(
            kCFAllocatorDefault,
            keys.as_ptr(),
            vals.as_ptr(),
            2,
            &kCFTypeDictionaryKeyCallBacks as *const c_void,
            &kCFTypeDictionaryValueCallBacks as *const c_void,
        );
        let list = TISCreateInputSourceList(filter, 0);
        if !filter.is_null() {
            CFRelease(filter as CFTypeRef);
        }
        if list.is_null() {
            return None;
        }

        let mut preferred: Option<String> = None;
        let mut fallback: Option<String> = None;

        let count = CFArrayGetCount(list);
        for i in 0..count {
            let src = CFArrayGetValueAtIndex(list, i) as TISInputSourceRef;
            if src.is_null() {
                continue;
            }
            let Some(id) =
                cfstring_to_rust(TISGetInputSourceProperty(src, kTISPropertyInputSourceID))
            else {
                continue;
            };
            let low = id.to_ascii_lowercase();
            if low.contains("tcim.pinyin") {
                preferred = Some(id);
                break;
            }
            if low.contains("tcim") && fallback.is_none() {
                fallback = Some(id);
            }
        }

        CFRelease(list as CFTypeRef);
        preferred.or(fallback)
    }
}

fn select_input_source_by_id(target_id: &str) -> bool {
    unsafe {
        let cf_id = cfstring_new(target_id);
        if cf_id.is_null() {
            return false;
        }
        let keys = [kTISPropertyInputSourceID as *const c_void];
        let vals = [cf_id as *const c_void];
        let filter = CFDictionaryCreate(
            kCFAllocatorDefault,
            keys.as_ptr(),
            vals.as_ptr(),
            1,
            &kCFTypeDictionaryKeyCallBacks as *const c_void,
            &kCFTypeDictionaryValueCallBacks as *const c_void,
        );
        let list = TISCreateInputSourceList(filter, 0);
        if !filter.is_null() {
            CFRelease(filter as CFTypeRef);
        }
        CFRelease(cf_id as CFTypeRef);

        if list.is_null() {
            return false;
        }
        let ok = if CFArrayGetCount(list) > 0 {
            let src = CFArrayGetValueAtIndex(list, 0) as TISInputSourceRef;
            !src.is_null() && TISSelectInputSource(src) == 0
        } else {
            false
        };
        CFRelease(list as CFTypeRef);
        let _ = null::<c_void>();
        ok
    }
}

#[derive(Debug, Clone)]
enum SwitchState {
    Idle,
    /// Deterministically switched via `TISSelectInputSource`; stores previous input source ID to restore.
    SwitchedTis { prev_source_id: String },
    /// Toggled via hotkey fallback (e.g. Sogou macOS Ctrl+Shift+F).
    ToggledHotkey,
}

/// Manages Mode 2 ("Auto-switch IME Traditional mode") on macOS:
/// 1. Prefers deterministic `TISSelectInputSource` if a Traditional Chinese source (e.g. 拼音 - 繁體)
///    is enabled in macOS Keyboard Input Sources.
/// 2. Falls back to sending `ime_toggle_hotkey` (default `Ctrl+Shift+F`) for third-party IMEs.
pub struct ImeModeSwitcher {
    state: SwitchState,
    hotkey_spec: String,
    hotkey_flags: CGEventFlags,
    hotkey_code: CGKeyCode,
}

impl ImeModeSwitcher {
    pub fn new(hotkey_spec: &str) -> Self {
        let (hotkey_flags, hotkey_code) = parse_macos_hotkey(hotkey_spec);
        Self {
            state: SwitchState::Idle,
            hotkey_spec: hotkey_spec.to_string(),
            hotkey_flags,
            hotkey_code,
        }
    }

    pub fn update_hotkey(&mut self, hotkey_spec: &str) {
        if self.hotkey_spec != hotkey_spec {
            let (flags, code) = parse_macos_hotkey(hotkey_spec);
            self.hotkey_spec = hotkey_spec.to_string();
            self.hotkey_flags = flags;
            self.hotkey_code = code;
        }
    }

    pub fn is_switched_to_traditional(&self) -> bool {
        !matches!(self.state, SwitchState::Idle)
    }

    pub fn on_enter_cage(&mut self) {
        if self.is_switched_to_traditional() {
            return;
        }
        if !is_chinese_input_source_active() {
            log_info("輸入法切換模式：當前非中文輸入法，跳過自動切換");
            return;
        }

        // Strategy 1: Deterministic macOS TIS Traditional input source switch if installed.
        if let (Some(cur_id), Some(trad_id)) =
            (current_input_source_id(), find_traditional_input_source_id())
        {
            if cur_id.eq_ignore_ascii_case(&trad_id) {
                return;
            }
            if select_input_source_by_id(&trad_id) {
                log_info(&format!(
                    "輸入法切換模式：已通過系統 TIS 精確切換至繁體輸入法 ({trad_id})"
                ));
                self.state = SwitchState::SwitchedTis {
                    prev_source_id: cur_id,
                };
                return;
            }
        }

        // Strategy 2: Hotkey toggle fallback (e.g. Sogou macOS Ctrl+Shift+F).
        send_keycode_tap(self.hotkey_code, self.hotkey_flags);
        self.state = SwitchState::ToggledHotkey;
        log_info(&format!(
            "輸入法切換模式：未檢測到系統繁體拼音，已發送 {} 切換繁體",
            self.hotkey_spec
        ));
    }

    pub fn on_leave_cage(&mut self) {
        let prev = std::mem::replace(&mut self.state, SwitchState::Idle);
        match prev {
            SwitchState::Idle => {}
            SwitchState::SwitchedTis { prev_source_id } => {
                if select_input_source_by_id(&prev_source_id) {
                    log_info(&format!(
                        "輸入法切換模式：離開 Cage，已恢復原輸入法 ({prev_source_id})"
                    ));
                }
            }
            SwitchState::ToggledHotkey => {
                send_keycode_tap(self.hotkey_code, self.hotkey_flags);
                log_info(&format!(
                    "輸入法切換模式：離開 Cage，已發送 {} 恢復簡體",
                    self.hotkey_spec
                ));
            }
        }
    }

    pub fn manual_invert_tracking(&mut self) {
        self.state = match self.state {
            SwitchState::Idle => SwitchState::ToggledHotkey,
            _ => SwitchState::Idle,
        };
        log_info(&format!(
            "輸入法切換模式：已手動校正繁簡狀態 -> switched={}",
            self.is_switched_to_traditional()
        ));
    }
}
