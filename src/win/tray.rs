use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{COLORREF, HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen, CreateSolidBrush,
    DeleteDC, DeleteObject, DrawTextW, ReleaseDC, RoundRect, SelectObject, SetBkMode, SetTextColor,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, FW_BOLD, GetDC, OUT_DEFAULT_PRECIS,
    PS_SOLID, TRANSPARENT,
};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, NOTIFYICONDATAW_0,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    SetForegroundWindow, TrackPopupMenu, HICON, ICONINFO, MF_CHECKED, MF_GRAYED, MF_SEPARATOR,
    MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, WM_APP,
};

use crate::config::{AppConfig, TargetVariant, TypingMode};

use super::win_util::{is_autostart_enabled, to_wide_null};

pub const WM_TRAY_ICON: u32 = WM_APP + 1;
const TRAY_ICON_ID: u32 = 1;

// Context menu command IDs
pub const CMD_TOGGLE_ENABLED: u32 = 1001;
pub const CMD_MODE_CAPTURE: u32 = 1010;
pub const CMD_MODE_IME_HOTKEY: u32 = 1011;
pub const CMD_IME_RESYNC: u32 = 1012;
pub const CMD_VARIANT_TW: u32 = 1020;
pub const CMD_VARIANT_HANT: u32 = 1021;
pub const CMD_VARIANT_HK: u32 = 1022;
pub const CMD_TOGGLE_CLIPBOARD: u32 = 1030;
pub const CMD_TOGGLE_RESTORE_CLIP: u32 = 1031;
pub const CMD_TOGGLE_AUTO_FLUSH: u32 = 1032;
pub const CMD_TOGGLE_ENTER_NEWLINE: u32 = 1033;
pub const CMD_OPEN_CAPTURE_BAR: u32 = 1040;
pub const CMD_TOGGLE_AUTOSTART: u32 = 1041;
pub const CMD_OPEN_CONFIG: u32 = 1042;
pub const CMD_OPEN_LOG: u32 = 1043;
pub const CMD_EXIT: u32 = 1099;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayVisualState {
    Standby,
    CageActive,
    Paused,
}

pub struct TrayController {
    hwnd: HWND,
    icon_standby: HICON,
    icon_active: HICON,
    icon_paused: HICON,
    added: bool,
    last_state: TrayVisualState,
}

impl TrayController {
    pub fn new(hwnd: HWND) -> Self {
        let icon_standby = create_badge_icon("繁", 0x00EB_6325, 0x00FF_FFFF); // Blue #2563EB
        let icon_active = create_badge_icon("繁", 0x0069_9605, 0x00FF_FFFF); // Emerald #059669
        let icon_paused = create_badge_icon("暫", 0x0078_6858, 0x00E5_E7EB); // Slate gray
        Self {
            hwnd,
            icon_standby,
            icon_active,
            icon_paused,
            added: false,
            last_state: TrayVisualState::Standby,
        }
    }

    pub fn add(&mut self, cfg: &AppConfig, cage_active: bool, total_count: u64) {
        let state = visual_state(cfg.enabled, cage_active);
        let tip = build_tooltip(cfg, cage_active, total_count);
        let nid = self.build_nid(state, &tip, None);
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
                self.added = true;
                self.last_state = state;
            }
        }
    }

    pub fn update(&mut self, cfg: &AppConfig, cage_active: bool, total_count: u64) {
        if !self.added {
            self.add(cfg, cage_active, total_count);
            return;
        }
        let state = visual_state(cfg.enabled, cage_active);
        let tip = build_tooltip(cfg, cage_active, total_count);
        let nid = self.build_nid(state, &tip, None);
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
        self.last_state = state;
    }

    pub fn notify_balloon(&self, cfg: &AppConfig, cage_active: bool, title: &str, body: &str) {
        if !self.added || !cfg.show_notifications {
            return;
        }
        let state = visual_state(cfg.enabled, cage_active);
        let tip = build_tooltip(cfg, cage_active, 0);
        let nid = self.build_nid(state, &tip, Some((title, body)));
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn remove(&mut self) {
        if !self.added {
            return;
        }
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = TRAY_ICON_ID;
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &nid);
        }
        self.added = false;
    }

    pub fn show_context_menu(
        hwnd: HWND,
        cfg: &AppConfig,
        cage_active: bool,
        ime_switched_trad: bool,
        clip_count: u64,
        type_count: u64,
    ) {
        unsafe {
            let hmenu = CreatePopupMenu();
            if hmenu.is_null() {
                return;
            }

            let status_line = format!(
                "Cage 簡轉繁 · {} ({}) | 粘貼:{} 輸入:{}",
                if cfg.enabled {
                    if cage_active { "已鎖定 Cage" } else { "待機中" }
                } else {
                    "已暫停"
                },
                cfg.variant.short_label(),
                clip_count,
                type_count
            );
            append_item(hmenu, MF_STRING | MF_GRAYED, 0, &status_line);
            append_item(
                hmenu,
                MF_STRING | if cfg.enabled { MF_CHECKED } else { MF_UNCHECKED },
                CMD_TOGGLE_ENABLED,
                "啟用簡轉繁  (Ctrl+Alt+T)",
            );
            AppendMenuW(hmenu, MF_SEPARATOR, 0, null());

            // Typing mode radio group
            append_item(
                hmenu,
                MF_STRING
                    | if cfg.typing_mode == TypingMode::CaptureBar {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    },
                CMD_MODE_CAPTURE,
                "打字模式：捕獲條強轉（推薦，不挑輸入法）",
            );
            append_item(
                hmenu,
                MF_STRING
                    | if cfg.typing_mode == TypingMode::ImeHotkey {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    },
                CMD_MODE_IME_HOTKEY,
                &format!("打字模式：自動切換輸入法繁體 ({})", cfg.ime_toggle_hotkey),
            );
            if cfg.typing_mode == TypingMode::ImeHotkey {
                let sync_label = if ime_switched_trad {
                    "  └ 手動校正輸入法繁簡狀態（當前標記：繁體）"
                } else {
                    "  └ 手動校正輸入法繁簡狀態（當前標記：簡體）"
                };
                append_item(hmenu, MF_STRING, CMD_IME_RESYNC, sync_label);
            }
            AppendMenuW(hmenu, MF_SEPARATOR, 0, null());

            // Variant radio group
            append_item(
                hmenu,
                MF_STRING
                    | if cfg.variant == TargetVariant::ZhTw {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    },
                CMD_VARIANT_TW,
                TargetVariant::ZhTw.display_name(),
            );
            append_item(
                hmenu,
                MF_STRING
                    | if cfg.variant == TargetVariant::ZhHant {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    },
                CMD_VARIANT_HANT,
                TargetVariant::ZhHant.display_name(),
            );
            append_item(
                hmenu,
                MF_STRING
                    | if cfg.variant == TargetVariant::ZhHk {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    },
                CMD_VARIANT_HK,
                TargetVariant::ZhHk.display_name(),
            );
            AppendMenuW(hmenu, MF_SEPARATOR, 0, null());

            // Feature toggles
            append_item(
                hmenu,
                MF_STRING
                    | if cfg.convert_clipboard {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    },
                CMD_TOGGLE_CLIPBOARD,
                "進入 Cage 自動轉換剪貼板（支持所有粘貼方式）",
            );
            append_item(
                hmenu,
                MF_STRING
                    | if cfg.restore_clipboard_on_leave {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    },
                CMD_TOGGLE_RESTORE_CLIP,
                "離開 Cage 自動恢復原剪貼板",
            );
            append_item(
                hmenu,
                MF_STRING
                    | if cfg.auto_flush_idle_ms > 0 {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    },
                CMD_TOGGLE_AUTO_FLUSH,
                "捕獲條選詞後自動上屏（停頓 0.55 秒）",
            );
            append_item(
                hmenu,
                MF_STRING
                    | if cfg.enter_submits_newline {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    },
                CMD_TOGGLE_ENTER_NEWLINE,
                "捕獲條按 Enter 送出並換行",
            );
            AppendMenuW(hmenu, MF_SEPARATOR, 0, null());

            append_item(
                hmenu,
                MF_STRING,
                CMD_OPEN_CAPTURE_BAR,
                "手動打開繁體捕獲條  (Ctrl+Alt+I)",
            );
            append_item(
                hmenu,
                MF_STRING
                    | if is_autostart_enabled() {
                        MF_CHECKED
                    } else {
                        MF_UNCHECKED
                    },
                CMD_TOGGLE_AUTOSTART,
                "開機自動啟動",
            );
            append_item(hmenu, MF_STRING, CMD_OPEN_CONFIG, "打開配置文件 (config.json)");
            append_item(hmenu, MF_STRING, CMD_OPEN_LOG, "查看運行日誌 (cage-s2t.log)");
            AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
            append_item(hmenu, MF_STRING, CMD_EXIT, "退出 Cage 簡轉繁");

            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            SetForegroundWindow(hwnd);
            TrackPopupMenu(
                hmenu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                hwnd,
                null(),
            );
            DestroyMenu(hmenu);
        }
    }

    fn build_nid(
        &self,
        state: TrayVisualState,
        tip: &str,
        balloon: Option<(&str, &str)>,
    ) -> NOTIFYICONDATAW {
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = TRAY_ICON_ID;
        nid.uCallbackMessage = WM_TRAY_ICON;
        nid.hIcon = match state {
            TrayVisualState::Standby => self.icon_standby,
            TrayVisualState::CageActive => self.icon_active,
            TrayVisualState::Paused => self.icon_paused,
        };
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;

        write_wide_buf(&mut nid.szTip, tip);
        if let Some((title, body)) = balloon {
            nid.uFlags |= NIF_INFO;
            nid.dwInfoFlags = NIIF_INFO;
            nid.Anonymous = NOTIFYICONDATAW_0 { uTimeout: 2500 };
            write_wide_buf(&mut nid.szInfoTitle, title);
            write_wide_buf(&mut nid.szInfo, body);
        }
        nid
    }
}

impl Drop for TrayController {
    fn drop(&mut self) {
        self.remove();
        unsafe {
            if !self.icon_standby.is_null() {
                DestroyIcon(self.icon_standby);
            }
            if !self.icon_active.is_null() {
                DestroyIcon(self.icon_active);
            }
            if !self.icon_paused.is_null() {
                DestroyIcon(self.icon_paused);
            }
        }
    }
}

fn visual_state(enabled: bool, cage_active: bool) -> TrayVisualState {
    if !enabled {
        TrayVisualState::Paused
    } else if cage_active {
        TrayVisualState::CageActive
    } else {
        TrayVisualState::Standby
    }
}

fn build_tooltip(cfg: &AppConfig, cage_active: bool, total_count: u64) -> String {
    let status = if !cfg.enabled {
        "已暫停"
    } else if cage_active {
        "Cage 激活中"
    } else {
        "運行中"
    };
    format!(
        "Cage 簡轉繁 [{}] | {} | {} | 已轉 {}",
        status,
        cfg.variant.short_label(),
        cfg.typing_mode.short_label(),
        total_count
    )
}

fn write_wide_buf(dst: &mut [u16], text: &str) {
    dst.fill(0);
    let max_chars = dst.len().saturating_sub(1);
    for (i, u) in text.encode_utf16().take(max_chars).enumerate() {
        dst[i] = u;
    }
}

unsafe fn append_item(hmenu: windows_sys::Win32::UI::WindowsAndMessaging::HMENU, flags: u32, id: u32, label: &str) {
    let w = to_wide_null(label);
    AppendMenuW(hmenu, flags, id as usize, w.as_ptr());
}

/// Renders a crisp 32x32 32-bit ARGB badge icon directly via GDI without external `.ico` files.
fn create_badge_icon(glyph: &str, bg: COLORREF, fg: COLORREF) -> HICON {
    const SIZE: i32 = 32;
    unsafe {
        let screen_dc = GetDC(null_mut());
        let mem_dc = CreateCompatibleDC(screen_dc);

        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE, // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };

        let mut bits: *mut core::ffi::c_void = null_mut();
        let color_bmp = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let old_bmp = SelectObject(mem_dc, color_bmp as _);

        // Draw rounded badge rectangle.
        let brush = CreateSolidBrush(bg);
        let pen = CreatePen(PS_SOLID, 1, bg);
        let old_brush = SelectObject(mem_dc, brush as _);
        let old_pen = SelectObject(mem_dc, pen as _);
        RoundRect(mem_dc, 1, 1, SIZE - 1, SIZE - 1, 8, 8);
        SelectObject(mem_dc, old_pen);
        SelectObject(mem_dc, old_brush);
        DeleteObject(pen as _);
        DeleteObject(brush as _);

        // Draw bold glyph centered in badge.
        let face = to_wide_null("Microsoft YaHei UI");
        let font = CreateFontW(
            -21,
            0,
            0,
            0,
            FW_BOLD as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            0,
            face.as_ptr(),
        );
        let old_font = SelectObject(mem_dc, font as _);
        SetBkMode(mem_dc, TRANSPARENT as i32);
        SetTextColor(mem_dc, fg);
        let mut glyph_w = to_wide_null(glyph);
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: SIZE,
            bottom: SIZE,
        };
        DrawTextW(
            mem_dc,
            glyph_w.as_mut_ptr(),
            -1,
            &mut rc,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(mem_dc, old_font);
        DeleteObject(font as _);

        // Force full alpha (0xFF) on non-black painted pixels so icon renders sharply on taskbar.
        if !bits.is_null() {
            let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (SIZE * SIZE) as usize);
            for p in pixels.iter_mut() {
                if (*p & 0x00FF_FFFF) != 0 {
                    *p |= 0xFF00_0000;
                }
            }
        }

        SelectObject(mem_dc, old_bmp);
        DeleteDC(mem_dc);
        ReleaseDC(null_mut(), screen_dc);

        let mask_bmp = CreateBitmap(SIZE, SIZE, 1, 1, null());
        let ii = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let hicon = CreateIconIndirect(&ii);
        DeleteObject(color_bmp as _);
        DeleteObject(mask_bmp as _);
        hicon
    }
}
