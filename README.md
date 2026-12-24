# Cage 簡轉繁 (`cage-s2t`) — Rust 原生 Windows 托盤工具

专为 **Claude Cage**（`Cage.exe` 及内置 WebView2 / 衍生控制台）打造的纯 Rust 轻量级 Windows 系统托盘工具：启动后常驻右下角托盘，只要进入 **Cage 窗口**，无论是**打字输入中文**还是**粘贴简体中文**，都会自动转换为**繁体中文**（默认**台湾正体含词汇转换 `zh-TW`**），离开 Cage 后自动恢复原剪贴板，不影响微信、飞书、IDEA 等其他软件。

---

## 核心特性

1. **粘贴全方式自动简转繁（零感无弹窗）**
   - 覆盖 `Ctrl+V`、`Ctrl+Shift+V`、`Shift+Insert`、鼠标右键粘贴、中键粘贴等**所有粘贴方式**。
   - 进入 Cage 时自动将剪贴板中的简体中文转为繁体中文；纯英文代码/截图/文件完全不触碰。
   - 离开 Cage（切回 IDEA/微信/飞书等）自动恢复原始简体剪贴板（保留 HTML 富文本格式）。

2. **双模式打字简转繁（托盘随时切换）**
   - **模式一（默认，推荐）：内置极简捕获条强转模式**
     - 仅在 **Cage 窗口处于中文输入态** 且按下无修饰字母键（`a-z`）时自动接管拼音输入，经内置 `zhconv`（OpenCC + MediaWiki 词库）实时转换为繁体中文后，通过 `KEYEVENTF_UNICODE` 注入 Cage。
     - 英文输入态、大写锁定、命令符号、方向键及 `Ctrl+C`/`Ctrl+R` 等所有快捷键 **100% 直通 Cage，零干扰**。
     - 不挑输入法（搜狗拼音、微软拼音、微信输入法、小狼毫等均可），且严格支持台湾正体词汇转换（如 `软件→軟體`、`默认→預設`、`项目→專案`、`内存→記憶體`）。
     - 支持**选词停顿 0.55 秒自动上屏**、`Enter` 送出并换行、`Shift+Enter` / `Tab` 仅上屏不换行、`Esc` 取消。
   - **模式二（可选）：自动切换输入法繁体模式**
     - 进出 Cage 时自动发送配置好的输入法简繁切换快捷键（默认 `Ctrl+Shift+F`，可在 `config.json` 中自定义以避开 IDE 冲突）。
     - 托盘提供「手动校正输入法繁简状态」入口，防止手动按快捷键导致状态错位。

3. **繁体标准随时切换**
   - `zh-TW`（默认）：台湾正体含词汇转换（`软件→軟體`、`默认→預設`、`项目→專案`、`内存→記憶體`）
   - `zh-Hant`：通用繁体仅字形转换（`软件→軟件`、`默认→默認`、`项目→項目`）
   - `zh-HK`：香港繁体

4. **托盘状态与快捷键**
   - 托盘图标实时指示状态：
     - **绿色「繁」**：已锁定 Cage 窗口，转换激活中
     - **蓝色「繁」**：后台运行待机中
     - **灰色「暫」**：已暂停
   - 全局快捷键：
     - `Ctrl+Alt+T`：一键暂停 / 恢复简转繁（也可双击托盘图标）
     - `Ctrl+Alt+I`：手动唤出繁体捕获条

---

## 快速构建与启动

### 1. 编译与单元测试
```powershell
cd E:\platform_workspace\tools\cage-s2t\scripts
.\build.ps1 -CopyToDist
```
产物位于：
- `E:\platform_workspace\tools\cage-s2t\target\release\cage-s2t.exe`
- `E:\platform_workspace\tools\cage-s2t\dist\Cage繁體轉換.exe`

### 2. 启动托盘工具
可直接双击桌面启动脚本 `C:\Users\EDY\Desktop\启动Cage简转繁.bat`（或运行 `.\create_desktop_launcher.ps1` 重新生成），也可命令行运行：
```powershell
cd E:\platform_workspace\tools\cage-s2t\scripts
.\start.ps1
```
如需在命令行查看实时转换日志：
```powershell
.\start.ps1 -Console
```

### 3. 开启/关闭开机自启（无需管理员权限）
```powershell
.\install_autostart.ps1 -State on
# 关闭：.\install_autostart.ps1 -State off
```
也可直接在右下角托盘右键菜单勾选「開機自動啟動」。

### 4. 命令行验证转换效果
```powershell
E:\platform_workspace\tools\cage-s2t\target\release\cage-s2t.exe --test "请帮我检查这个项目的软件默认配置与内存占用"
```

---

## 配置文件说明

首次启动会自动生成 `%APPDATA%\cage-s2t\config.json`（或在 exe 同目录存在 `config.json` 时优先使用同目录配置），也可通过托盘右键「打開配置文件」编辑：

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
  "target_process_names": ["cage.exe"],
  "show_notifications": true,
  "enable_logging": true
}
```
