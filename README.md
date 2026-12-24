# Cage 簡轉繁 (`cage-s2t`) — Rust 跨平台 (Windows / macOS) 托盤工具

专为 **Claude Cage** 打造的纯 Rust 轻量级系统托盘 / 菜单栏工具（支持 **Windows 10/11** 与 **macOS Apple Silicon / Intel**）：启动后常驻后台，只要进入 **Cage 窗口**，无论是**打字输入中文**还是**粘贴简体中文**，都会自动转换为**繁体中文**（默认**台湾正体含词汇转换 `zh-TW`**），离开 Cage 后自动恢复原剪贴板，不影响微信、飞书、IDEA 等其他软件。

---

## 跨平台能力对照

| 能力 | Windows 版 | macOS 版（Apple Silicon & Intel） |
|---|---|---|
| 常驻形态 | 右下角系统托盘（绿 `繁` / 蓝 `繁` / 灰 `暫`） | 顶部菜单栏 `NSStatusBar`（`繁●` / `繁` / `暫`，无 Dock 图标） |
| Cage 识别 | `Cage.exe`、WebView2 控制台及衍生 ConPTY 窗口 | `NSWorkspace` 实时监听 `Cage` / `Claude Cage` 应用名、Bundle ID 与进程名 |
| 粘贴简转繁 | Win32 剪贴板监听 + `Ctrl+V`/`Shift+Insert` 预检，离开自动还原 | `NSPasteboard` `changeCount` 监听 + `Cmd+V` 预检，离开自动还原 |
| 打字模式 1（默认） | 原生 Win32 极简悬浮捕获条 + `KEYEVENTF_UNICODE` 注入 | 原生 Cocoa `NSPanel` 悬浮捕获条 + `hasMarkedText` + `CGEventKeyboardSetUnicodeString` 注入 |
| 打字模式 2（可选） | 进出 Cage 自动发送输入法简繁快捷键（默认 `Ctrl+Shift+F`） | 优先通过 `TISSelectInputSource` 精确切换系统「拼音 - 繁體」，未安装时回退快捷键 |
| 全局快捷键 | `Ctrl+Alt+T` 暂停/恢复 · `Ctrl+Alt+I` 打开捕获条 | `Ctrl+Option+T` 暂停/恢复 · `Ctrl+Option+I` 打开捕获条 |
| 开机自启 | `HKCU\...\Run` 注册表项（无需管理员） | `~/Library/LaunchAgents/com.cages2t.app.plist`（无需 `sudo`） |
| 配置与日志目录 | `%APPDATA%\cage-s2t\` | `~/Library/Application Support/cage-s2t/` |

---

## 核心特性

1. **粘贴全方式自动简转繁（零感无弹窗）**
   - 覆盖快捷键粘贴、右键粘贴、菜单粘贴、中键粘贴等所有方式；纯英文代码、截图与文件保持原样。
   - 离开 Cage（切回 IDEA / 微信 / 飞书等）自动还原原始简体剪贴板（保留富文本 HTML）。

2. **双模式打字简转繁（托盘 / 菜单栏随时切换）**
   - **默认 · 捕获条强转模式**：在 Cage 且处于中文输入态时自动承接拼音输入，经 `zhconv` + 台湾正体词汇表实时转换并注入 Cage；英文输入态与所有快捷键 100% 直通。支持停顿 0.55 秒自动上屏、`Enter` 送出并换行、`Shift+Enter` / `Tab` 仅上屏、`Esc` 取消。
   - **可选 · 自动切换输入法繁体模式**：进出 Cage 自动切换输入法繁体态并在离开时恢复。

3. **繁体标准随时切换**
   - `zh-TW`（默认）：台湾正体含词汇转换（`软件→軟體`、`默认→預設`、`项目→專案`、`内存→記憶體`、`数据库→資料庫`、`接口→介面`、`代码→程式碼`，并正确保留 `後面/頁面/裡面/頭髮/皇后/麵條`）
   - `zh-Hant`：通用繁体仅字形转换（`软件→軟件`、`默认→默認`、`项目→項目`）
   - `zh-HK`：香港繁体

---

## 一、Windows 快速构建与打包

### 1. 编译、单元测试并打包带图标应用
```powershell
cd scripts
.\build.ps1 -CopyToDist -PackageZip
```
产物位于：
- `dist\Cage繁體轉換.exe`（已通过 `build.rs` 嵌入高清 `assets\app.ico` 图标与 Win32 版本元数据）
- `dist\Cage繁體轉換-Windows-x64.zip`（便携分发包，含自启脚本）

### 2. 启动托盘工具 / 生成桌面带图标快捷方式
```powershell
cd scripts
.\create_desktop_launcher.ps1      # 在桌面生成带图标的 Cage繁體轉換.lnk（及批处理脚本）
.\start.ps1                        # 后台托盘启动
.\start.ps1 -Console               # 控制台实时输出日志
.\install_autostart.ps1 -State on  # 开启开机自启（off 关闭）
```

---

## 二、macOS 快速构建与打包

详见 [macos/README_MACOS.md](macos/README_MACOS.md)：

```bash
# 1. 原生编译、嵌入 AppIcon.icns、签名生成桌面 .app 并打包 .dmg 安装镜像（支持 Apple Silicon & Intel）
bash macos/build_and_package.sh

# 2. 启动菜单栏应用（或直接双击桌面 Cage繁體轉換.app / 拖入 Applications）
bash macos/start.sh

# 3. 开启/关闭开机自启 (LaunchAgent)
bash macos/install_autostart.sh on
```

> 产物包含 `dist/Cage繁體轉換.app`、`~/Desktop/Cage繁體轉換.app` 与 `dist/Cage繁體轉換-macOS-<arch>.dmg`。首次在 macOS 上启用打字捕获需在 **系统设置 → 隐私與安全性 → 輔助功能** 中勾选 `Cage繁體轉換`（剪贴板简转繁无需该权限，启动即生效）。

---

## 三、命令行验证转换效果

```bash
# Windows / macOS 通用
cage-s2t --test "请帮我检查这个项目的软件默认配置，优化内存与数据库接口，把后面的代码也一起修复"
cage-s2t --status
```

---

## 配置文件 (`config.json`)

```json
{
  "enabled": true,
  "variant": "zh-tw",
  "typing_mode": "capture-bar",
  "convert_clipboard": true,
  "restore_clipboard_on_leave": true,
  "auto_flush_idle_ms": 550,
  "enter_submits_newline": true,
  "ime_toggle_hotkey": "Ctrl+Shift+F",
  "target_process_names": ["cage.exe", "cage"],
  "macos_target_apps": ["Cage", "Claude Cage"],
  "show_notifications": true,
  "enable_logging": true
}
```
