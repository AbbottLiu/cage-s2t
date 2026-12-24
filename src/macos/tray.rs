use std::ffi::{c_void, CString};

use crate::config::{AppConfig, TargetVariant, TypingMode};

use super::autostart::is_autostart_enabled;
use super::objc::{
    check_accessibility_permission, class, class_addMethod, msg_id0, msg_id1, msg_id3, msg_isize0,
    msg_void0, msg_void1, nsstring, objc_allocateClassPair, objc_registerClassPair, sel,
    with_autorelease_pool, BOOL, CGFloat, Id, NSControlStateValueOff, NSControlStateValueOn,
    NSInteger, NSVariableStatusItemLength, Sel, NIL, NO,
};

pub const CMD_TOGGLE_ENABLED: NSInteger = 1001;
pub const CMD_MODE_CAPTURE: NSInteger = 1010;
pub const CMD_MODE_IME_HOTKEY: NSInteger = 1011;
pub const CMD_IME_RESYNC: NSInteger = 1012;
pub const CMD_VARIANT_TW: NSInteger = 1020;
pub const CMD_VARIANT_HANT: NSInteger = 1021;
pub const CMD_VARIANT_HK: NSInteger = 1022;
pub const CMD_TOGGLE_CLIPBOARD: NSInteger = 1030;
pub const CMD_TOGGLE_RESTORE_CLIP: NSInteger = 1031;
pub const CMD_TOGGLE_AUTO_FLUSH: NSInteger = 1032;
pub const CMD_TOGGLE_ENTER_NEWLINE: NSInteger = 1033;
pub const CMD_OPEN_CAPTURE_BAR: NSInteger = 1040;
pub const CMD_TOGGLE_AUTOSTART: NSInteger = 1041;
pub const CMD_OPEN_CONFIG: NSInteger = 1042;
pub const CMD_OPEN_LOG: NSInteger = 1043;
pub const CMD_OPEN_ACCESSIBILITY: NSInteger = 1044;
pub const CMD_EXIT: NSInteger = 1099;

pub struct MenuSnapshot {
    pub cfg: AppConfig,
    pub cage_active: bool,
    pub ime_switched_trad: bool,
    pub clip_count: u64,
    pub type_count: u64,
    pub event_tap_ready: bool,
}

static mut MENU_ACTION_HANDLER: Option<fn(NSInteger)> = None;
static mut MENU_SNAPSHOT_PROVIDER: Option<fn() -> MenuSnapshot> = None;

pub struct MenuBarController {
    status_item: Id,
    menu: Id,
    target: Id,
}

impl MenuBarController {
    pub fn new(
        snapshot_provider: fn() -> MenuSnapshot,
        action_handler: fn(NSInteger),
    ) -> Self {
        unsafe {
            MENU_SNAPSHOT_PROVIDER = Some(snapshot_provider);
            MENU_ACTION_HANDLER = Some(action_handler);
            register_menu_target_class();
        }

        with_autorelease_pool(|| unsafe {
            let status_bar = msg_id0(class("NSStatusBar"), sel("systemStatusBar"));
            let status_item = msg_id1::<CGFloat>(
                status_bar,
                sel("statusItemWithLength:"),
                NSVariableStatusItemLength,
            );
            let _ = msg_id0(status_item, sel("retain"));

            let target = msg_id0(
                msg_id0(class("CageS2TMenuTarget"), sel("alloc")),
                sel("init"),
            );

            let menu = msg_id1::<Id>(
                msg_id0(class("NSMenu"), sel("alloc")),
                sel("initWithTitle:"),
                nsstring("Cage 簡轉繁"),
            );
            msg_void1::<BOOL>(menu, sel("setAutoenablesItems:"), NO);
            msg_void1::<Id>(menu, sel("setDelegate:"), target);
            msg_void1::<Id>(status_item, sel("setMenu:"), menu);

            let ctrl = Self {
                status_item,
                menu,
                target,
            };
            ctrl.update(&AppConfig::default(), false, 0);
            ctrl
        })
    }

    pub fn update(&self, cfg: &AppConfig, cage_active: bool, total_count: u64) {
        with_autorelease_pool(|| unsafe {
            let button = msg_id0(self.status_item, sel("button"));
            if button.is_null() {
                return;
            }
            let title = if !cfg.enabled {
                "暫"
            } else if cage_active {
                "繁●"
            } else {
                "繁"
            };
            msg_void1::<Id>(button, sel("setTitle:"), nsstring(title));

            let status = if !cfg.enabled {
                "已暫停"
            } else if cage_active {
                "Cage 激活中"
            } else {
                "運行中"
            };
            let tip = format!(
                "Cage 簡轉繁 [{}] | {} | {} | 已轉 {}",
                status,
                cfg.variant.short_label(),
                cfg.typing_mode.short_label(),
                total_count
            );
            msg_void1::<Id>(button, sel("setToolTip:"), nsstring(&tip));
        });
    }

    pub fn remove(&mut self) {
        if self.status_item.is_null() {
            return;
        }
        with_autorelease_pool(|| unsafe {
            let status_bar = msg_id0(class("NSStatusBar"), sel("systemStatusBar"));
            msg_void1::<Id>(status_bar, sel("removeStatusItem:"), self.status_item);
            msg_void0(self.status_item, sel("release"));
            self.status_item = NIL;
            if !self.menu.is_null() {
                msg_void0(self.menu, sel("release"));
                self.menu = NIL;
            }
            if !self.target.is_null() {
                msg_void0(self.target, sel("release"));
                self.target = NIL;
            }
        });
    }

    fn rebuild_menu(menu: Id, target: Id, snap: &MenuSnapshot) {
        unsafe {
            msg_void0(menu, sel("removeAllItems"));
            let cfg = &snap.cfg;

            let status_line = format!(
                "Cage 簡轉繁 · {} ({}) | 粘貼:{} 輸入:{}",
                if cfg.enabled {
                    if snap.cage_active { "已鎖定 Cage" } else { "待機中" }
                } else {
                    "已暫停"
                },
                cfg.variant.short_label(),
                snap.clip_count,
                snap.type_count
            );
            add_disabled_item(menu, &status_line);

            if !snap.event_tap_ready && !check_accessibility_permission(false) {
                add_action_item(
                    menu,
                    target,
                    "⚠ 尚未授予輔助功能權限（點擊打開系統設置）",
                    CMD_OPEN_ACCESSIBILITY,
                    false,
                );
            }

            add_action_item(
                menu,
                target,
                "啟用簡轉繁  (Ctrl+Opt+T)",
                CMD_TOGGLE_ENABLED,
                cfg.enabled,
            );
            add_separator(menu);

            // Typing mode
            add_action_item(
                menu,
                target,
                "打字模式：捕獲條強轉（推薦，不挑輸入法）",
                CMD_MODE_CAPTURE,
                cfg.typing_mode == TypingMode::CaptureBar,
            );
            add_action_item(
                menu,
                target,
                &format!(
                    "打字模式：自動切換輸入法繁體（系統 TIS / {}）",
                    cfg.ime_toggle_hotkey
                ),
                CMD_MODE_IME_HOTKEY,
                cfg.typing_mode == TypingMode::ImeHotkey,
            );
            if cfg.typing_mode == TypingMode::ImeHotkey {
                let label = if snap.ime_switched_trad {
                    "  └ 手動校正輸入法繁簡狀態（當前標記：繁體）"
                } else {
                    "  └ 手動校正輸入法繁簡狀態（當前標記：簡體）"
                };
                add_action_item(menu, target, label, CMD_IME_RESYNC, false);
            }
            add_separator(menu);

            // Variant
            add_action_item(
                menu,
                target,
                TargetVariant::ZhTw.display_name(),
                CMD_VARIANT_TW,
                cfg.variant == TargetVariant::ZhTw,
            );
            add_action_item(
                menu,
                target,
                TargetVariant::ZhHant.display_name(),
                CMD_VARIANT_HANT,
                cfg.variant == TargetVariant::ZhHant,
            );
            add_action_item(
                menu,
                target,
                TargetVariant::ZhHk.display_name(),
                CMD_VARIANT_HK,
                cfg.variant == TargetVariant::ZhHk,
            );
            add_separator(menu);

            // Feature toggles
            add_action_item(
                menu,
                target,
                "進入 Cage 自動轉換剪貼簿（支持所有粘貼方式）",
                CMD_TOGGLE_CLIPBOARD,
                cfg.convert_clipboard,
            );
            add_action_item(
                menu,
                target,
                "離開 Cage 自動恢復原剪貼簿",
                CMD_TOGGLE_RESTORE_CLIP,
                cfg.restore_clipboard_on_leave,
            );
            add_action_item(
                menu,
                target,
                "捕獲條選詞後自動上屏（停頓 0.55 秒）",
                CMD_TOGGLE_AUTO_FLUSH,
                cfg.auto_flush_idle_ms > 0,
            );
            add_action_item(
                menu,
                target,
                "捕獲條按 Enter 送出並換行",
                CMD_TOGGLE_ENTER_NEWLINE,
                cfg.enter_submits_newline,
            );
            add_separator(menu);

            add_action_item(
                menu,
                target,
                "手動打開繁體捕獲條  (Ctrl+Opt+I)",
                CMD_OPEN_CAPTURE_BAR,
                false,
            );
            add_action_item(
                menu,
                target,
                "開機自動啟動 (LaunchAgent)",
                CMD_TOGGLE_AUTOSTART,
                is_autostart_enabled(),
            );
            add_action_item(menu, target, "打開配置文件 (config.json)", CMD_OPEN_CONFIG, false);
            add_action_item(menu, target, "查看運行日誌 (cage-s2t.log)", CMD_OPEN_LOG, false);
            add_separator(menu);
            add_action_item(menu, target, "退出 Cage 簡轉繁", CMD_EXIT, false);
        }
    }
}

unsafe fn add_disabled_item(menu: Id, title: &str) {
    let item = msg_id3::<Id, Sel, Id>(
        msg_id0(class("NSMenuItem"), sel("alloc")),
        sel("initWithTitle:action:keyEquivalent:"),
        nsstring(title),
        NIL,
        nsstring(""),
    );
    msg_void1::<BOOL>(item, sel("setEnabled:"), NO);
    msg_void1::<Id>(menu, sel("addItem:"), item);
    msg_void0(item, sel("release"));
}

unsafe fn add_action_item(menu: Id, target: Id, title: &str, tag: NSInteger, checked: bool) {
    let item = msg_id3::<Id, Sel, Id>(
        msg_id0(class("NSMenuItem"), sel("alloc")),
        sel("initWithTitle:action:keyEquivalent:"),
        nsstring(title),
        sel("menuItemClicked:"),
        nsstring(""),
    );
    msg_void1::<Id>(item, sel("setTarget:"), target);
    msg_void1::<NSInteger>(item, sel("setTag:"), tag);
    msg_void1::<NSInteger>(
        item,
        sel("setState:"),
        if checked {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        },
    );
    msg_void1::<Id>(menu, sel("addItem:"), item);
    msg_void0(item, sel("release"));
}

unsafe fn add_separator(menu: Id) {
    let sep = msg_id0(class("NSMenuItem"), sel("separatorItem"));
    msg_void1::<Id>(menu, sel("addItem:"), sep);
}

unsafe fn register_menu_target_class() {
    if !class("CageS2TMenuTarget").is_null() {
        return;
    }
    let name = CString::new("CageS2TMenuTarget").unwrap();
    let cls = objc_allocateClassPair(class("NSObject"), name.as_ptr(), 0);
    let types = CString::new("v@:@").unwrap();
    class_addMethod(
        cls,
        sel("menuItemClicked:"),
        menu_item_clicked as *const c_void,
        types.as_ptr(),
    );
    class_addMethod(
        cls,
        sel("menuNeedsUpdate:"),
        menu_needs_update as *const c_void,
        types.as_ptr(),
    );
    objc_registerClassPair(cls);
}

unsafe extern "C" fn menu_needs_update(this: Id, _cmd: Sel, menu: Id) {
    if let Some(provider) = MENU_SNAPSHOT_PROVIDER {
        let snap = provider();
        MenuBarController::rebuild_menu(menu, this, &snap);
    }
}

unsafe extern "C" fn menu_item_clicked(_this: Id, _cmd: Sel, sender: Id) {
    let tag = msg_isize0(sender, sel("tag"));
    if let Some(handler) = MENU_ACTION_HANDLER {
        handler(tag);
    }
}
