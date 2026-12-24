use std::ptr::copy_nonoverlapping;
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};

use crate::config::TargetVariant;
use crate::converter::convert_if_changed;
use crate::logging::{log_info, log_warn};

use super::win_util::{from_wide_slice, to_wide_null};

const CF_UNICODETEXT: u32 = 13;
const CF_DIB: u32 = 8;
const CF_HDROP: u32 = 15;

#[derive(Debug, Clone)]
struct ClipboardSnapshot {
    /// Original UTF-16 text (without trailing null, stored as Rust String).
    original_text: String,
    /// Optional raw HTML Format payload preserved so leaving Cage restores rich clipboard intact.
    original_html: Option<Vec<u8>>,
    /// Sequence number right after we wrote the converted Traditional Chinese text.
    converted_seq: u32,
}

/// Manages seamless clipboard Simplified -> Traditional conversion while Cage is active,
/// and transparently restores the original Simplified Chinese clipboard when leaving Cage.
pub struct ClipboardGuard {
    owner_hwnd: HWND,
    cf_html: u32,
    active_snapshot: Option<ClipboardSnapshot>,
    /// Last clipboard sequence number written by ourselves (either convert or restore)
    /// so we ignore the resulting `WM_CLIPBOARDUPDATE` callback.
    self_written_seq: Option<u32>,
    pub converted_count: u64,
}

impl ClipboardGuard {
    pub fn new(owner_hwnd: HWND) -> Self {
        let cf_html = unsafe {
            let name = to_wide_null("HTML Format");
            RegisterClipboardFormatW(name.as_ptr())
        };
        Self {
            owner_hwnd,
            cf_html,
            active_snapshot: None,
            self_written_seq: None,
            converted_count: 0,
        }
    }

    /// Called when Cage becomes the active window, or right before a paste shortcut in Cage.
    pub fn ensure_converted_for_cage(&mut self, variant: TargetVariant, enabled: bool) {
        if !enabled {
            return;
        }
        let seq = unsafe { GetClipboardSequenceNumber() };
        if let Some(ref snap) = self.active_snapshot {
            if snap.converted_seq == seq {
                // Already converted for this exact clipboard generation.
                return;
            }
        }
        self.convert_current_clipboard(variant);
    }

    /// Called on `WM_CLIPBOARDUPDATE`.
    pub fn on_clipboard_update(
        &mut self,
        cage_is_active: bool,
        variant: TargetVariant,
        enabled: bool,
    ) {
        let seq = unsafe { GetClipboardSequenceNumber() };
        if self.self_written_seq == Some(seq) {
            return;
        }
        if !cage_is_active || !enabled {
            // Clipboard changed outside Cage; discard any stale restoration snapshot.
            self.active_snapshot = None;
            return;
        }
        // User (or an app) updated clipboard while Cage is active: convert it immediately,
        // keeping its original text in `active_snapshot` so leaving Cage restores the original.
        self.convert_current_clipboard(variant);
    }

    /// Called when focus leaves Cage (and moves to a non-Cage, non-CaptureBar window)
    /// or when the app disables/exits.
    pub fn restore_on_leave(&mut self, should_restore: bool) {
        let Some(snap) = self.active_snapshot.take() else {
            return;
        };
        if !should_restore {
            return;
        }
        let cur_seq = unsafe { GetClipboardSequenceNumber() };
        if cur_seq != snap.converted_seq {
            // Something else already overwrote the clipboard; never clobber newer user data.
            return;
        }
        if let Ok(new_seq) =
            self.write_clipboard_text_and_html(&snap.original_text, snap.original_html.as_deref())
        {
            self.self_written_seq = Some(new_seq);
            log_info("离开 Cage，已恢复原剪贴板内容");
        }
    }

    /// Re-converts immediately if user switches Traditional variant while Cage is active.
    pub fn on_variant_changed(&mut self, cage_is_active: bool, variant: TargetVariant, enabled: bool) {
        if !cage_is_active || !enabled {
            return;
        }
        if let Some(snap) = self.active_snapshot.clone() {
            let cur_seq = unsafe { GetClipboardSequenceNumber() };
            if cur_seq == snap.converted_seq {
                let target_text = convert_if_changed(&snap.original_text, variant)
                    .unwrap_or_else(|| snap.original_text.clone());
                if let Ok(new_seq) = self.write_clipboard_text_and_html(&target_text, None) {
                    self.self_written_seq = Some(new_seq);
                    self.active_snapshot = Some(ClipboardSnapshot {
                        original_text: snap.original_text,
                        original_html: snap.original_html,
                        converted_seq: new_seq,
                    });
                }
                return;
            }
        }
        self.convert_current_clipboard(variant);
    }

    fn convert_current_clipboard(&mut self, variant: TargetVariant) {
        let Some((text, html)) = self.read_eligible_clipboard_text() else {
            return;
        };
        let Some(converted) = convert_if_changed(&text, variant) else {
            // Pure English / symbols / already Traditional: leave clipboard untouched!
            self.active_snapshot = None;
            return;
        };

        // Write ONLY plain Unicode text while Cage is active so WebView2 / xterm.js cannot
        // read stale Simplified HTML. Original HTML is kept in `active_snapshot` for restore.
        match self.write_clipboard_text_and_html(&converted, None) {
            Ok(new_seq) => {
                self.self_written_seq = Some(new_seq);
                self.converted_count = self.converted_count.saturating_add(1);
                self.active_snapshot = Some(ClipboardSnapshot {
                    original_text: text,
                    original_html: html,
                    converted_seq: new_seq,
                });
                log_info(&format!(
                    "剪贴板已转为 {}（累计 {} 次）",
                    variant.short_label(),
                    self.converted_count
                ));
            }
            Err(e) => {
                log_warn(&format!("写入转换后剪贴板失败: {e}"));
            }
        }
    }

    /// Reads `CF_UNICODETEXT` (and optional `HTML Format`) if the clipboard holds plain/rich text
    /// and NOT an image (`CF_DIB`) or file drop (`CF_HDROP`).
    fn read_eligible_clipboard_text(&self) -> Option<(String, Option<Vec<u8>>)> {
        unsafe {
            if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
                return None;
            }
            // Never disturb screenshots or copied files.
            if IsClipboardFormatAvailable(CF_HDROP) != 0 || IsClipboardFormatAvailable(CF_DIB) != 0
            {
                return None;
            }
            if !self.open_clipboard_with_retry(6) {
                return None;
            }

            let text = {
                let hdata = GetClipboardData(CF_UNICODETEXT);
                if hdata.is_null() {
                    None
                } else {
                    let size_bytes = GlobalSize(hdata);
                    let ptr = GlobalLock(hdata) as *const u16;
                    if ptr.is_null() || size_bytes < 2 {
                        None
                    } else {
                        let slice = std::slice::from_raw_parts(ptr, size_bytes / 2);
                        let s = from_wide_slice(slice);
                        GlobalUnlock(hdata);
                        Some(s)
                    }
                }
            };

            let html = if self.cf_html != 0 && IsClipboardFormatAvailable(self.cf_html) != 0 {
                let hdata = GetClipboardData(self.cf_html);
                if hdata.is_null() {
                    None
                } else {
                    let size_bytes = GlobalSize(hdata);
                    let ptr = GlobalLock(hdata) as *const u8;
                    if ptr.is_null() || size_bytes == 0 {
                        None
                    } else {
                        let bytes = std::slice::from_raw_parts(ptr, size_bytes).to_vec();
                        GlobalUnlock(hdata);
                        Some(bytes)
                    }
                }
            } else {
                None
            };

            CloseClipboard();
            text.map(|t| (t, html))
        }
    }

    fn write_clipboard_text_and_html(
        &self,
        text: &str,
        html: Option<&[u8]>,
    ) -> Result<u32, String> {
        unsafe {
            if !self.open_clipboard_with_retry(8) {
                return Err("OpenClipboard failed after retries".to_string());
            }
            if EmptyClipboard() == 0 {
                CloseClipboard();
                return Err("EmptyClipboard failed".to_string());
            }

            let wide = to_wide_null(text);
            let byte_len = wide.len() * 2;
            let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
            if hmem.is_null() {
                CloseClipboard();
                return Err("GlobalAlloc failed for CF_UNICODETEXT".to_string());
            }
            let dst = GlobalLock(hmem) as *mut u16;
            if dst.is_null() {
                CloseClipboard();
                return Err("GlobalLock failed for CF_UNICODETEXT".to_string());
            }
            copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
            GlobalUnlock(hmem);
            if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                CloseClipboard();
                return Err("SetClipboardData(CF_UNICODETEXT) failed".to_string());
            }

            if let Some(html_bytes) = html {
                if self.cf_html != 0 && !html_bytes.is_empty() {
                    let hhtml = GlobalAlloc(GMEM_MOVEABLE, html_bytes.len());
                    if !hhtml.is_null() {
                        let ptr = GlobalLock(hhtml) as *mut u8;
                        if !ptr.is_null() {
                            copy_nonoverlapping(html_bytes.as_ptr(), ptr, html_bytes.len());
                            GlobalUnlock(hhtml);
                            let _ = SetClipboardData(self.cf_html, hhtml);
                        }
                    }
                }
            }

            CloseClipboard();
            Ok(GetClipboardSequenceNumber())
        }
    }

    fn open_clipboard_with_retry(&self, retries: usize) -> bool {
        for i in 0..retries {
            if unsafe { OpenClipboard(self.owner_hwnd) } != 0 {
                return true;
            }
            if i + 1 < retries {
                thread::sleep(Duration::from_millis(6));
            }
        }
        false
    }
}
