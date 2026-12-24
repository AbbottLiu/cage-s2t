use crate::config::TargetVariant;
use crate::converter::convert_if_changed;
use crate::logging::{log_info, log_warn};

use super::objc::{
    class, msg_bool1, msg_bool2, msg_id0, msg_id1, msg_isize0, nsdata_from_bytes, nsdata_to_vec,
    nsstring, nsstring_to_rust, sel, with_autorelease_pool, Id, NSInteger, NSPasteboardTypeFileURL,
    NSPasteboardTypeHTML, NSPasteboardTypePNG, NSPasteboardTypeString, NSPasteboardTypeTIFF,
};

#[derive(Debug, Clone)]
struct PasteboardSnapshot {
    original_text: String,
    original_html: Option<Vec<u8>>,
    converted_change_count: NSInteger,
}

/// Manages seamless `NSPasteboard` Simplified -> Traditional conversion while Cage is active,
/// and automatically restores the original Simplified Chinese clipboard when leaving Cage.
pub struct ClipboardGuard {
    active_snapshot: Option<PasteboardSnapshot>,
    self_written_change_count: Option<NSInteger>,
    last_seen_change_count: NSInteger,
    pub converted_count: u64,
}

impl ClipboardGuard {
    pub fn new() -> Self {
        let initial = current_change_count();
        Self {
            active_snapshot: None,
            self_written_change_count: None,
            last_seen_change_count: initial,
            converted_count: 0,
        }
    }

    pub fn ensure_converted_for_cage(&mut self, variant: TargetVariant, enabled: bool) {
        if !enabled {
            return;
        }
        let cc = current_change_count();
        self.last_seen_change_count = cc;
        if let Some(ref snap) = self.active_snapshot {
            if snap.converted_change_count == cc {
                return;
            }
        }
        self.convert_current_pasteboard(variant);
    }

    /// Lightweight timer poll: checks `NSPasteboard.changeCount` (single integer read) and converts
    /// newly copied text immediately while Cage is active.
    pub fn poll_update(&mut self, cage_is_active: bool, variant: TargetVariant, enabled: bool) -> bool {
        let cc = current_change_count();
        if cc == self.last_seen_change_count {
            return false;
        }
        self.last_seen_change_count = cc;

        if self.self_written_change_count == Some(cc) {
            return false;
        }
        if !cage_is_active || !enabled {
            self.active_snapshot = None;
            return false;
        }
        self.convert_current_pasteboard(variant)
    }

    pub fn restore_on_leave(&mut self, should_restore: bool) {
        let Some(snap) = self.active_snapshot.take() else {
            return;
        };
        if !should_restore {
            return;
        }
        let cc = current_change_count();
        if cc != snap.converted_change_count {
            return;
        }
        if let Ok(new_cc) =
            write_pasteboard_text_and_html(&snap.original_text, snap.original_html.as_deref())
        {
            self.self_written_change_count = Some(new_cc);
            self.last_seen_change_count = new_cc;
            log_info("離開 Cage，已恢復原剪貼簿內容");
        }
    }

    pub fn on_variant_changed(
        &mut self,
        cage_is_active: bool,
        variant: TargetVariant,
        enabled: bool,
    ) {
        if !cage_is_active || !enabled {
            return;
        }
        if let Some(snap) = self.active_snapshot.clone() {
            let cc = current_change_count();
            if cc == snap.converted_change_count {
                let target_text = convert_if_changed(&snap.original_text, variant)
                    .unwrap_or_else(|| snap.original_text.clone());
                if let Ok(new_cc) = write_pasteboard_text_and_html(&target_text, None) {
                    self.self_written_change_count = Some(new_cc);
                    self.last_seen_change_count = new_cc;
                    self.active_snapshot = Some(PasteboardSnapshot {
                        original_text: snap.original_text,
                        original_html: snap.original_html,
                        converted_change_count: new_cc,
                    });
                }
                return;
            }
        }
        self.convert_current_pasteboard(variant);
    }

    fn convert_current_pasteboard(&mut self, variant: TargetVariant) -> bool {
        let Some((text, html)) = read_eligible_pasteboard_text() else {
            return false;
        };
        let Some(converted) = convert_if_changed(&text, variant) else {
            self.active_snapshot = None;
            return false;
        };

        // Write clean plain UTF-8 Traditional text while Cage is active so WebKit / xterm.js never
        // reads stale Simplified HTML; keep original HTML in snapshot for restoration on leave.
        match write_pasteboard_text_and_html(&converted, None) {
            Ok(new_cc) => {
                self.self_written_change_count = Some(new_cc);
                self.last_seen_change_count = new_cc;
                self.converted_count = self.converted_count.saturating_add(1);
                self.active_snapshot = Some(PasteboardSnapshot {
                    original_text: text,
                    original_html: html,
                    converted_change_count: new_cc,
                });
                log_info(&format!(
                    "剪貼簿已轉為 {}（累計 {} 次）",
                    variant.short_label(),
                    self.converted_count
                ));
                true
            }
            Err(e) => {
                log_warn(&format!("寫入轉換後剪貼簿失敗: {e}"));
                false
            }
        }
    }
}

fn current_change_count() -> NSInteger {
    with_autorelease_pool(|| unsafe {
        let pb = msg_id0(class("NSPasteboard"), sel("generalPasteboard"));
        if pb.is_null() {
            return 0;
        }
        msg_isize0(pb, sel("changeCount"))
    })
}

fn pasteboard_has_type(types_arr: Id, pboard_type: Id) -> bool {
    if types_arr.is_null() || pboard_type.is_null() {
        return false;
    }
    unsafe { msg_bool1::<Id>(types_arr, sel("containsObject:"), pboard_type) }
}

fn read_eligible_pasteboard_text() -> Option<(String, Option<Vec<u8>>)> {
    with_autorelease_pool(|| unsafe {
        let pb = msg_id0(class("NSPasteboard"), sel("generalPasteboard"));
        if pb.is_null() {
            return None;
        }
        let types = msg_id0(pb, sel("types"));
        if types.is_null() {
            return None;
        }
        if !pasteboard_has_type(types, NSPasteboardTypeString) {
            return None;
        }
        // Never touch screenshots or copied Finder files.
        if pasteboard_has_type(types, NSPasteboardTypeFileURL)
            || pasteboard_has_type(types, NSPasteboardTypePNG)
            || pasteboard_has_type(types, NSPasteboardTypeTIFF)
        {
            return None;
        }

        let ns_str = msg_id1::<Id>(pb, sel("stringForType:"), NSPasteboardTypeString);
        if ns_str.is_null() {
            return None;
        }
        let text = nsstring_to_rust(ns_str);
        let html = if pasteboard_has_type(types, NSPasteboardTypeHTML) {
            let data = msg_id1::<Id>(pb, sel("dataForType:"), NSPasteboardTypeHTML);
            nsdata_to_vec(data)
        } else {
            None
        };
        Some((text, html))
    })
}

fn write_pasteboard_text_and_html(text: &str, html: Option<&[u8]>) -> Result<NSInteger, String> {
    with_autorelease_pool(|| unsafe {
        let pb = msg_id0(class("NSPasteboard"), sel("generalPasteboard"));
        if pb.is_null() {
            return Err("generalPasteboard returned nil".to_string());
        }
        let _ = msg_isize0(pb, sel("clearContents"));
        let ns_text = nsstring(text);
        let ok = msg_bool2::<Id, Id>(pb, sel("setString:forType:"), ns_text, NSPasteboardTypeString);
        if !ok {
            return Err("setString:forType: failed".to_string());
        }
        if let Some(html_bytes) = html {
            if !html_bytes.is_empty() {
                let data = nsdata_from_bytes(html_bytes);
                let _ = msg_bool2::<Id, Id>(pb, sel("setData:forType:"), data, NSPasteboardTypeHTML);
            }
        }
        Ok(msg_isize0(pb, sel("changeCount")))
    })
}
