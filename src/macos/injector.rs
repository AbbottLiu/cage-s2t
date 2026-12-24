use std::ptr::null_mut;
use std::thread;
use std::time::{Duration, Instant};

use super::cage_detect::{activate_app_by_pid, frontmost_pid};
use super::objc::{
    kCGEventFlagMaskAlternate, kCGEventFlagMaskCommand, kCGEventFlagMaskControl,
    kCGEventFlagMaskShift, kCGEventSourceStateCombinedSessionState, kCGEventSourceUserData,
    kCGHIDEventTap, CFRelease, CFTypeRef, CGEventCreateKeyboardEvent,
    CGEventKeyboardSetUnicodeString, CGEventPost, CGEventSetFlags, CGEventSetIntegerValueField,
    CGEventSourceCreate, CGEventFlags, CGKeyCode, INJECTED_USER_DATA,
};

pub const KVK_RETURN: CGKeyCode = 36;
pub const KVK_SPACE: CGKeyCode = 49;

/// Sends a single virtual keycode tap (down + up) tagged with `INJECTED_USER_DATA`.
pub fn send_keycode_tap(keycode: CGKeyCode, flags: CGEventFlags) {
    unsafe {
        let src = CGEventSourceCreate(kCGEventSourceStateCombinedSessionState);
        let down = CGEventCreateKeyboardEvent(src, keycode, true);
        let up = CGEventCreateKeyboardEvent(src, keycode, false);
        if !down.is_null() {
            if flags != 0 {
                CGEventSetFlags(down, flags);
            }
            CGEventSetIntegerValueField(down, kCGEventSourceUserData, INJECTED_USER_DATA);
            CGEventPost(kCGHIDEventTap, down);
            CFRelease(down as CFTypeRef);
        }
        if !up.is_null() {
            if flags != 0 {
                CGEventSetFlags(up, flags);
            }
            CGEventSetIntegerValueField(up, kCGEventSourceUserData, INJECTED_USER_DATA);
            CGEventPost(kCGHIDEventTap, up);
            CFRelease(up as CFTypeRef);
        }
        if !src.is_null() {
            CFRelease(src as CFTypeRef);
        }
    }
}

/// Injects arbitrary UTF-8 Traditional Chinese text directly into the frontmost macOS window
/// using `CGEventKeyboardSetUnicodeString` in safe 16-unit UTF-16 batches, completely bypassing IME.
pub fn send_unicode_text(text: &str) {
    if text.is_empty() {
        return;
    }
    const CHUNK_UNITS: usize = 16; // macOS CGEventKeyboardSetUnicodeString supports up to 20 UTF-16 units per event.

    let lines: Vec<&str> = text.split('\n').collect();
    for (idx, line) in lines.iter().enumerate() {
        let cleaned = line.trim_end_matches('\r');
        if !cleaned.is_empty() {
            let units: Vec<u16> = cleaned.encode_utf16().collect();
            for chunk in units.chunks(CHUNK_UNITS) {
                post_unicode_chunk(chunk);
                if units.len() > CHUNK_UNITS {
                    thread::sleep(Duration::from_millis(2));
                }
            }
        }
        if idx + 1 < lines.len() {
            send_keycode_tap(KVK_RETURN, 0);
            thread::sleep(Duration::from_millis(3));
        }
    }
}

fn post_unicode_chunk(units: &[u16]) {
    if units.is_empty() {
        return;
    }
    unsafe {
        let src = CGEventSourceCreate(kCGEventSourceStateCombinedSessionState);
        let down = CGEventCreateKeyboardEvent(src, 0, true);
        let up = CGEventCreateKeyboardEvent(src, 0, false);
        if !down.is_null() {
            CGEventKeyboardSetUnicodeString(down, units.len(), units.as_ptr());
            CGEventSetIntegerValueField(down, kCGEventSourceUserData, INJECTED_USER_DATA);
            CGEventPost(kCGHIDEventTap, down);
            CFRelease(down as CFTypeRef);
        }
        if !up.is_null() {
            CGEventKeyboardSetUnicodeString(up, units.len(), units.as_ptr());
            CGEventSetIntegerValueField(up, kCGEventSourceUserData, INJECTED_USER_DATA);
            CGEventPost(kCGHIDEventTap, up);
            CFRelease(up as CFTypeRef);
        }
        if !src.is_null() {
            CFRelease(src as CFTypeRef);
        }
    }
}

/// Returns focus cleanly to `target_pid` (Cage) and waits briefly until macOS finishes activating it.
pub fn focus_pid_and_wait(target_pid: i32) -> bool {
    if target_pid <= 0 {
        return false;
    }
    if !activate_app_by_pid(target_pid) {
        return false;
    }
    let deadline = Instant::now() + Duration::from_millis(180);
    while Instant::now() < deadline {
        if frontmost_pid() == target_pid {
            thread::sleep(Duration::from_millis(18));
            return true;
        }
        thread::sleep(Duration::from_millis(6));
    }
    frontmost_pid() == target_pid
}

/// Maps macOS ANSI QWERTY `CGKeyCode` for plain letters a-z to `true`.
pub fn is_letter_keycode(kc: CGKeyCode) -> bool {
    matches!(
        kc,
        0  // a
        | 1  // s
        | 2  // d
        | 3  // f
        | 4  // h
        | 5  // g
        | 6  // z
        | 7  // x
        | 8  // c
        | 9  // v
        | 11 // b
        | 12 // q
        | 13 // w
        | 14 // e
        | 15 // r
        | 16 // y
        | 17 // t
        | 31 // o
        | 32 // u
        | 34 // i
        | 35 // p
        | 37 // l
        | 38 // j
        | 40 // k
        | 45 // n
        | 46 // m
    )
}

/// Maps macOS ANSI QWERTY `CGKeyCode` for digits 0-9.
pub fn is_digit_keycode(kc: CGKeyCode) -> bool {
    matches!(kc, 18 | 19 | 20 | 21 | 22 | 23 | 25 | 26 | 28 | 29)
}

/// Parses hotkey specification (e.g. `"Ctrl+Shift+F"`, `"Cmd+Shift+F"`) into `(CGEventFlags, CGKeyCode)`.
pub fn parse_macos_hotkey(spec: &str) -> (CGEventFlags, CGKeyCode) {
    let mut flags: CGEventFlags = 0;
    let mut keycode: Option<CGKeyCode> = None;

    for raw in spec.split('+') {
        let part = raw.trim().to_ascii_uppercase();
        match part.as_str() {
            "CTRL" | "CONTROL" => flags |= kCGEventFlagMaskControl,
            "SHIFT" => flags |= kCGEventFlagMaskShift,
            "ALT" | "OPT" | "OPTION" => flags |= kCGEventFlagMaskAlternate,
            "CMD" | "COMMAND" | "WIN" | "SUPER" => flags |= kCGEventFlagMaskCommand,
            "A" => keycode = Some(0),
            "S" => keycode = Some(1),
            "D" => keycode = Some(2),
            "F" => keycode = Some(3),
            "H" => keycode = Some(4),
            "G" => keycode = Some(5),
            "Z" => keycode = Some(6),
            "X" => keycode = Some(7),
            "C" => keycode = Some(8),
            "V" => keycode = Some(9),
            "B" => keycode = Some(11),
            "Q" => keycode = Some(12),
            "W" => keycode = Some(13),
            "E" => keycode = Some(14),
            "R" => keycode = Some(15),
            "Y" => keycode = Some(16),
            "T" => keycode = Some(17),
            "O" => keycode = Some(31),
            "U" => keycode = Some(32),
            "I" => keycode = Some(34),
            "P" => keycode = Some(35),
            "L" => keycode = Some(37),
            "J" => keycode = Some(38),
            "K" => keycode = Some(40),
            "N" => keycode = Some(45),
            "M" => keycode = Some(46),
            "F1" => keycode = Some(122),
            "F2" => keycode = Some(120),
            "F3" => keycode = Some(99),
            "F4" => keycode = Some(118),
            "F5" => keycode = Some(96),
            "F6" => keycode = Some(97),
            "F7" => keycode = Some(98),
            "F8" => keycode = Some(100),
            "F9" => keycode = Some(101),
            "F10" => keycode = Some(109),
            "F11" => keycode = Some(103),
            "F12" => keycode = Some(111),
            _ => {}
        }
    }

    let _ = null_mut::<u8>();
    match keycode {
        Some(kc) => (flags, kc),
        None => (kCGEventFlagMaskControl | kCGEventFlagMaskShift, 3), // Ctrl+Shift+F
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ctrl_shift_f_macos() {
        let (flags, kc) = parse_macos_hotkey("Ctrl+Shift+F");
        assert_eq!(flags, kCGEventFlagMaskControl | kCGEventFlagMaskShift);
        assert_eq!(kc, 3);
    }

    #[test]
    fn parses_cmd_opt_f9_macos() {
        let (flags, kc) = parse_macos_hotkey("Cmd+Opt+F9");
        assert_eq!(flags, kCGEventFlagMaskCommand | kCGEventFlagMaskAlternate);
        assert_eq!(kc, 101);
    }

    #[test]
    fn recognizes_letter_keycodes() {
        assert!(is_letter_keycode(0)); // a
        assert!(is_letter_keycode(45)); // n
        assert!(!is_letter_keycode(KVK_RETURN));
        assert!(!is_letter_keycode(KVK_SPACE));
    }
}
