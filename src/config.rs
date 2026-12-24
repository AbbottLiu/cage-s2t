use std::fmt;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Traditional Chinese target variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TargetVariant {
    /// Taiwan Traditional with regional vocabulary (e.g. 软件->軟體, 默认->預設, 项目->專案).
    ZhTw,
    /// General Traditional Chinese characters only (OpenCC s2t style, e.g. 软件->軟件).
    ZhHant,
    /// Hong Kong Traditional Chinese.
    ZhHk,
}

impl Default for TargetVariant {
    fn default() -> Self {
        Self::ZhTw
    }
}

impl TargetVariant {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::ZhTw => "台灣正體（含詞彙，zh-TW）",
            Self::ZhHant => "通用繁體（僅字形，zh-Hant）",
            Self::ZhHk => "香港繁體（zh-HK）",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::ZhTw => "zh-TW",
            Self::ZhHant => "zh-Hant",
            Self::ZhHk => "zh-HK",
        }
    }
}

impl fmt::Display for TargetVariant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.short_label())
    }
}

/// Typing conversion strategy when inside Cage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TypingMode {
    /// Built-in minimalist capture bar intercepts Chinese IME input, converts via zhconv, and injects into Cage.
    CaptureBar,
    /// Automatically switches IME to Traditional mode on entering/leaving Cage (TIS on macOS / hotkey fallback).
    ImeHotkey,
}

impl Default for TypingMode {
    fn default() -> Self {
        Self::CaptureBar
    }
}

impl TypingMode {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::CaptureBar => "捕獲條強轉模式（不挑輸入法，100% 詞庫轉換）",
            Self::ImeHotkey => "自動切換輸入法繁體模式",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::CaptureBar => "捕獲條",
            Self::ImeHotkey => "輸入法切換",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// Master enable switch.
    pub enabled: bool,
    /// Target Traditional Chinese variant (default: zh-tw).
    pub variant: TargetVariant,
    /// Typing conversion mode (default: capture-bar).
    pub typing_mode: TypingMode,
    /// Convert clipboard text automatically when Cage is active.
    pub convert_clipboard: bool,
    /// Restore original Simplified Chinese clipboard when leaving Cage.
    pub restore_clipboard_on_leave: bool,
    /// In CaptureBar mode, automatically flush converted text to Cage after this many ms of idle after IME commit.
    /// Set to 0 to disable idle auto-flush (only flush on Enter / Shift+Enter / Tab / clicking Cage).
    pub auto_flush_idle_ms: u32,
    /// In CaptureBar mode, pressing Enter sends text AND presses Enter in Cage (true), or only injects text (false).
    pub enter_submits_newline: bool,
    /// Hotkey used by ImeHotkey mode fallback (default: "Ctrl+Shift+F").
    pub ime_toggle_hotkey: String,
    /// Extra process executable names (lowercase, without path) treated as Cage windows.
    pub target_process_names: Vec<String>,
    /// macOS app display names / bundle-ID substrings matched as Cage (case-insensitive).
    pub macos_target_apps: Vec<String>,
    /// Show tray / notification alerts on mode switches.
    pub show_notifications: bool,
    /// Log diagnostic events to cage-s2t.log beside config.
    pub enable_logging: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            variant: TargetVariant::ZhTw,
            typing_mode: TypingMode::CaptureBar,
            convert_clipboard: true,
            restore_clipboard_on_leave: true,
            auto_flush_idle_ms: 550,
            enter_submits_newline: true,
            ime_toggle_hotkey: "Ctrl+Shift+F".to_string(),
            target_process_names: vec!["cage.exe".to_string(), "cage".to_string()],
            macos_target_apps: vec!["Cage".to_string(), "Claude Cage".to_string()],
            show_notifications: true,
            enable_logging: true,
        }
    }
}

impl AppConfig {
    pub fn default_config_dir() -> PathBuf {
        // Prefer directory beside executable if config.json already exists there (portable mode).
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                if dir.join("config.json").exists() {
                    return dir.to_path_buf();
                }
            }
        }

        #[cfg(windows)]
        {
            if let Ok(appdata) = std::env::var("APPDATA") {
                return PathBuf::from(appdata).join("cage-s2t");
            }
        }

        #[cfg(target_os = "macos")]
        {
            if let Ok(home) = std::env::var("HOME") {
                return PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("cage-s2t");
            }
        }

        #[cfg(not(any(windows, target_os = "macos")))]
        {
            if let Ok(home) = std::env::var("HOME") {
                return PathBuf::from(home).join(".config").join("cage-s2t");
            }
        }

        PathBuf::from(".")
    }

    pub fn config_path() -> PathBuf {
        Self::default_config_dir().join("config.json")
    }

    pub fn log_path() -> PathBuf {
        Self::default_config_dir().join("cage-s2t.log")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<Self>(&text) {
                return cfg;
            }
        }
        let cfg = Self::default();
        let _ = cfg.save();
        cfg
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create config dir failed: {e}"))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("serialize config failed: {e}"))?;
        fs::write(&path, json).map_err(|e| format!("write config failed: {e}"))?;
        Ok(())
    }
}
