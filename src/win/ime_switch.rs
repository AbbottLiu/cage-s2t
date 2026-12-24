use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_CONTROL, VK_F, VK_F1, VK_LWIN, VK_MENU, VK_SHIFT,
};

use crate::logging::log_info;

use super::injector::send_hotkey;
use super::win_util::is_chinese_ime_active_for_window;

/// Manages Mode 2 ("Auto-switch IME Traditional mode"):
/// Sends the user's configured IME Simplified/Traditional toggle hotkey (default `Ctrl+Shift+F`)
/// when entering Cage and reverses it when leaving Cage.
pub struct ImeModeSwitcher {
    switched_to_traditional: bool,
    hotkey_spec: String,
    modifiers: Vec<u16>,
    vk: u16,
}

impl ImeModeSwitcher {
    pub fn new(hotkey_spec: &str) -> Self {
        let (modifiers, vk) = parse_hotkey(hotkey_spec);
        Self {
            switched_to_traditional: false,
            hotkey_spec: hotkey_spec.to_string(),
            modifiers,
            vk,
        }
    }

    pub fn update_hotkey(&mut self, hotkey_spec: &str) {
        if self.hotkey_spec != hotkey_spec {
            let (modifiers, vk) = parse_hotkey(hotkey_spec);
            self.hotkey_spec = hotkey_spec.to_string();
            self.modifiers = modifiers;
            self.vk = vk;
        }
    }

    pub fn is_switched_to_traditional(&self) -> bool {
        self.switched_to_traditional
    }

    /// Called when Cage becomes the active window in `ImeHotkey` mode.
    pub fn on_enter_cage(&mut self, cage_hwnd: HWND) {
        if self.switched_to_traditional {
            return;
        }
        // Only toggle if the foreground Cage window has a Chinese IME loaded; otherwise skip to avoid
        // accidentally triggering an app shortcut.
        if !is_chinese_ime_active_for_window(cage_hwnd) {
            log_info("输入法切换模式：当前 Cage 非中文输入态，跳过自动切换");
            return;
        }
        send_hotkey(&self.modifiers, self.vk);
        self.switched_to_traditional = true;
        log_info(&format!(
            "输入法切换模式：进入 Cage，已发送 {} 切换至繁体",
            self.hotkey_spec
        ));
    }

    /// Called when focus leaves Cage or when switching away from `ImeHotkey` mode / exiting.
    pub fn on_leave_cage(&mut self) {
        if !self.switched_to_traditional {
            return;
        }
        send_hotkey(&self.modifiers, self.vk);
        self.switched_to_traditional = false;
        log_info(&format!(
            "输入法切换模式：离开 Cage，已发送 {} 恢复简体",
            self.hotkey_spec
        ));
    }

    /// Flips internal tracking flag without sending a hotkey, in case the user manually pressed
    /// `Ctrl+Shift+F` and wants to re-sync state.
    pub fn manual_invert_tracking(&mut self) {
        self.switched_to_traditional = !self.switched_to_traditional;
        log_info(&format!(
            "输入法切换模式：已手动校正繁简状态标记 -> switched_to_traditional={}",
            self.switched_to_traditional
        ));
    }
}

/// Parses hotkey specifications like `"Ctrl+Shift+F"`, `"Ctrl+Alt+F12"`, `"Shift+Alt+T"`.
/// Falls back to `Ctrl+Shift+F` if unparseable.
pub fn parse_hotkey(spec: &str) -> (Vec<u16>, u16) {
    let mut mods = Vec::new();
    let mut main_vk: Option<u16> = None;

    for raw_part in spec.split('+') {
        let part = raw_part.trim().to_ascii_uppercase();
        match part.as_str() {
            "CTRL" | "CONTROL" => {
                if !mods.contains(&VK_CONTROL) {
                    mods.push(VK_CONTROL);
                }
            }
            "SHIFT" => {
                if !mods.contains(&VK_SHIFT) {
                    mods.push(VK_SHIFT);
                }
            }
            "ALT" => {
                if !mods.contains(&VK_MENU) {
                    mods.push(VK_MENU);
                }
            }
            "WIN" | "SUPER" => {
                if !mods.contains(&VK_LWIN) {
                    mods.push(VK_LWIN);
                }
            }
            s if s.len() == 1 => {
                let b = s.as_bytes()[0];
                if b.is_ascii_uppercase() || b.is_ascii_digit() {
                    main_vk = Some(b as u16);
                }
            }
            s if s.starts_with('F') => {
                if let Ok(n) = s[1..].parse::<u16>() {
                    if (1..=12).contains(&n) {
                        main_vk = Some(VK_F1 + (n - 1));
                    }
                }
            }
            _ => {}
        }
    }

    match main_vk {
        Some(vk) => (mods, vk),
        None => (vec![VK_CONTROL, VK_SHIFT], VK_F),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_ctrl_shift_f() {
        let (mods, vk) = parse_hotkey("Ctrl+Shift+F");
        assert_eq!(mods, vec![VK_CONTROL, VK_SHIFT]);
        assert_eq!(vk, VK_F);
    }

    #[test]
    fn parses_custom_function_key() {
        let (mods, vk) = parse_hotkey("Ctrl+Alt+F9");
        assert_eq!(mods, vec![VK_CONTROL, VK_MENU]);
        assert_eq!(vk, VK_F1 + 8);
    }
}
