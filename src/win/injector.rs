use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, VK_RETURN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, IsWindow, SetForegroundWindow,
};

use super::win_util::INJECTED_EXTRA_INFO;

fn make_vk_input(vk: u16, key_up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: if key_up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: INJECTED_EXTRA_INFO,
            },
        },
    }
}

fn make_unicode_input(code_unit: u16, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: 0,
                wScan: code_unit,
                dwFlags: KEYEVENTF_UNICODE | if key_up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: INJECTED_EXTRA_INFO,
            },
        },
    }
}

/// Sends a single virtual key tap (key down + key up) tagged with `INJECTED_EXTRA_INFO`.
pub fn send_vk_tap(vk: u16) {
    let inputs = [make_vk_input(vk, false), make_vk_input(vk, true)];
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

/// Sends a chord hotkey such as Ctrl+Shift+F tagged with `INJECTED_EXTRA_INFO`.
pub fn send_hotkey(modifiers: &[u16], vk: u16) {
    let mut inputs = Vec::with_capacity(modifiers.len() * 2 + 2);
    for &m in modifiers {
        inputs.push(make_vk_input(m, false));
    }
    inputs.push(make_vk_input(vk, false));
    inputs.push(make_vk_input(vk, true));
    for &m in modifiers.iter().rev() {
        inputs.push(make_vk_input(m, true));
    }
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

/// Sends arbitrary UTF-8 text directly to the focused window via `KEYEVENTF_UNICODE`,
/// completely bypassing IME so Traditional Chinese characters arrive verbatim in WebView2/xterm.js.
/// Uses small batches to prevent Chromium input-queue overflow on long sentences.
pub fn send_unicode_text(text: &str) {
    if text.is_empty() {
        return;
    }
    const BATCH_UNITS: usize = 16;
    let mut batch: Vec<INPUT> = Vec::with_capacity(BATCH_UNITS * 2);

    let flush_batch = |batch: &mut Vec<INPUT>| {
        if batch.is_empty() {
            return;
        }
        unsafe {
            SendInput(
                batch.len() as u32,
                batch.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            );
        }
        batch.clear();
    };

    for ch in text.chars() {
        if ch == '\r' {
            continue;
        }
        if ch == '\n' {
            flush_batch(&mut batch);
            send_vk_tap(VK_RETURN);
            thread::sleep(Duration::from_millis(3));
            continue;
        }
        let mut utf16 = [0u16; 2];
        for unit in ch.encode_utf16(&mut utf16).iter().copied() {
            batch.push(make_unicode_input(unit, false));
            batch.push(make_unicode_input(unit, true));
            if batch.len() >= BATCH_UNITS * 2 {
                flush_batch(&mut batch);
                thread::sleep(Duration::from_millis(2));
            }
        }
    }
    flush_batch(&mut batch);
}

/// Brings `target_hwnd` back to the foreground and waits briefly until Windows finishes switching
/// focus so subsequent `SendInput` events are guaranteed to land inside Cage.
pub fn focus_window_and_wait(target_hwnd: HWND) -> bool {
    if target_hwnd.is_null() {
        return false;
    }
    unsafe {
        if IsWindow(target_hwnd) == 0 {
            return false;
        }
        SetForegroundWindow(target_hwnd);
    }
    let deadline = Instant::now() + Duration::from_millis(160);
    while Instant::now() < deadline {
        let fg = unsafe { GetForegroundWindow() };
        if fg == target_hwnd {
            // Brief settle time for WebView2 / Chromium message loop focus handoff.
            thread::sleep(Duration::from_millis(12));
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    unsafe { GetForegroundWindow() == target_hwnd }
}
