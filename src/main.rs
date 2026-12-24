#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod config;
mod converter;
mod logging;

#[cfg(windows)]
mod win;

#[cfg(target_os = "macos")]
mod macos;

use crate::config::{AppConfig, TargetVariant};
use crate::converter::convert_to_traditional;

fn platform_is_autostart_enabled() -> bool {
    #[cfg(windows)]
    {
        win::win_util::is_autostart_enabled()
    }
    #[cfg(target_os = "macos")]
    {
        macos::autostart::is_autostart_enabled()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        false
    }
}

fn platform_set_autostart_enabled(enable: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::win_util::set_autostart_enabled(enable)
    }
    #[cfg(target_os = "macos")]
    {
        macos::autostart::set_autostart_enabled(enable)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = enable;
        Err("unsupported platform".to_string())
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has_cli = !args.is_empty();
    let console_mode = args.iter().any(|a| a == "--console" || a == "-c");

    #[cfg(windows)]
    if has_cli {
        win::win_util::attach_parent_console_if_available();
    }
    #[cfg(not(windows))]
    let _ = has_cli;

    if let Some(code) = handle_one_shot_cli(&args) {
        std::process::exit(code);
    }

    #[cfg(windows)]
    {
        win::run(console_mode);
    }

    #[cfg(target_os = "macos")]
    {
        macos::run(console_mode);
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = console_mode;
        eprintln!("cage-s2t currently supports Windows and macOS.");
        std::process::exit(1);
    }
}

fn handle_one_shot_cli(args: &[String]) -> Option<i32> {
    if args.is_empty() {
        return None;
    }
    match args[0].as_str() {
        "--help" | "-h" => {
            println!("Cage 簡轉繁 (cage-s2t) — Rust 跨平台 (Windows / macOS) 系統托盤/菜單欄工具");
            println!();
            println!("用法:");
            println!("  cage-s2t                     啟動托盤 / 菜單欄守護程序");
            println!("  cage-s2t --console           啟動並於控制台實時輸出日誌");
            println!("  cage-s2t --test [文本]       測試簡轉繁效果（zh-TW / zh-Hant / zh-HK）");
            println!("  cage-s2t --autostart on|off  設置或取消開機自動啟動");
            println!("  cage-s2t --status            輸出當前配置與狀態");
            Some(0)
        }
        "--test" | "--test-convert" => {
            let sample = if args.len() > 1 {
                args[1..].join(" ")
            } else {
                "请帮我检查这个项目的软件默认配置，并优化内存占用与数据库接口".to_string()
            };
            println!("原文     : {sample}");
            println!(
                "zh-TW    : {}",
                convert_to_traditional(&sample, TargetVariant::ZhTw)
            );
            println!(
                "zh-Hant  : {}",
                convert_to_traditional(&sample, TargetVariant::ZhHant)
            );
            println!(
                "zh-HK    : {}",
                convert_to_traditional(&sample, TargetVariant::ZhHk)
            );
            Some(0)
        }
        "--autostart" => {
            let enable = match args.get(1).map(|s| s.to_ascii_lowercase()).as_deref() {
                Some("on") | Some("1") | Some("true") | Some("enable") => true,
                Some("off") | Some("0") | Some("false") | Some("disable") => false,
                _ => {
                    eprintln!("用法: cage-s2t --autostart on|off");
                    return Some(2);
                }
            };
            match platform_set_autostart_enabled(enable) {
                Ok(()) => {
                    println!("開機自啟已設為: {}", if enable { "開啟" } else { "關閉" });
                    Some(0)
                }
                Err(e) => {
                    eprintln!("設置開機自啟失敗: {e}");
                    Some(1)
                }
            }
        }
        "--status" => {
            let cfg = AppConfig::load();
            println!("配置文件  : {}", AppConfig::config_path().display());
            println!("日誌文件  : {}", AppConfig::log_path().display());
            println!("啟用狀態  : {}", cfg.enabled);
            println!("繁體標準  : {}", cfg.variant.display_name());
            println!("打字模式  : {}", cfg.typing_mode.display_name());
            println!("剪貼板轉換: {}", cfg.convert_clipboard);
            println!("離開恢復  : {}", cfg.restore_clipboard_on_leave);
            println!("開機自啟  : {}", platform_is_autostart_enabled());
            Some(0)
        }
        "--console" | "-c" => None,
        other => {
            eprintln!("未知參數: {other}（使用 --help 查看幫助）");
            Some(2)
        }
    }
}
