# Cage 簡轉繁 (`cage-s2t`) — macOS 使用與構建指南

支持 **Apple Silicon（M1 / M2 / M3 / M4，`aarch64-apple-darwin`）** 與 **Intel Mac（`x86_64-apple-darwin`）**，純 Rust 原生調用 macOS `AppKit` / `CoreGraphics` / `Carbon HIToolbox TIS` / `NSPasteboard`，零外部 Obj-C 依賴。

---

## 一、在 Mac 上一鍵編譯並生成桌面 App

前置條件：已安裝 Rust（未安裝可執行 `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`）與 Xcode Command Line Tools（`xcode-select --install`）。

```bash
git clone https://github.com/AbbottLiu/cage-s2t.git
cd cage-s2t
bash macos/build_and_package.sh
```

腳本會自動完成：
1. 運行全部單元測試（`cargo test`）；
2. 針對本機架構（Apple Silicon `aarch64-apple-darwin` 或 Intel `x86_64-apple-darwin`）編譯 Release 單文件；
3. 生成帶高清 `AppIcon.icns` 圖標、無 Dock 圖標的菜單欄應用 `dist/Cage繁體轉換.app`，執行 `xattr -cr` 與 `codesign --force --deep --sign -` 簽名；
4. 自動拷貝到桌面 **`~/Desktop/Cage繁體轉換.app`**，並通過 `hdiutil` 生成可拖入 Applications 的安裝鏡像 **`dist/Cage繁體轉換-macOS-<arch>.dmg`**。

---

## 二、權限與啟動說明

1. **啟動**：雙擊桌面 `Cage繁體轉換.app`（或執行 `bash macos/start.sh`），頂部菜單欄會顯示 **`繁`**（進入 Cage 後變為 **`繁●`**，暫停時顯示 **`暫`**）。
2. **輔助功能權限（首次必填）**：
   - 剪貼簿自動簡轉繁在啟動後即可立即生效；
   - 打字捕獲與全局快捷鍵需要 macOS 輔助功能權限（`CGEventTap`）：請在 **系統設置 → 隱私與安全性 → 輔助功能** 中勾選 `Cage繁體轉換`（或從菜單欄點擊「⚠ 尚未授予輔助功能權限」直達設置頁），授權後程式會每 2 秒自動檢測並無縫啟用，無需重啟。
3. **快捷鍵**：
   - `Ctrl + Option + T`：一鍵暫停 / 恢復簡轉繁
   - `Ctrl + Option + I`：手動喚出繁體捕獲條

---

## 三、打字雙模式說明

可在頂部菜單欄隨時切換：
- **模式一（默認，推薦）：捕獲條強轉模式**
  - 進入 Cage 且當前處於中文輸入法（系統拼音、搜狗、微信輸入法、鼠鬚管等）時，按下字母鍵自動彈出深色極簡懸浮捕獲條，實時預覽 `zh-TW` 台灣正體轉換結果；停頓 0.55 秒自動上屏，或按 `Enter` 送出並換行、`Shift+Enter` / `Tab` 僅上屏、`Esc` 取消。
  - 切換回英文輸入法（`ABC` / `US`）或按下 `Cmd` / `Ctrl` / `Option` / `Shift` 快捷鍵時 100% 直通 Cage。
- **模式二：自動切換輸入法繁體模式**
  - 若在 macOS「系統設置 → 鍵盤 → 輸入法」中已添加系統自帶的 **「拼音 - 繁體」**（`TCIM.Pinyin`），進出 Cage 時會通過系統 `TISSelectInputSource` 精確切換並還原，零狀態漂移；
  - 若未添加系統繁體拼音，會自動回退發送配置的切換快捷鍵（默認 `Ctrl+Shift+F`，可在 `config.json` 修改）。

---

## 四、開機自啟與配置路徑

- 開啟/關閉開機自啟（註冊用戶級 `~/Library/LaunchAgents/com.cages2t.app.plist`，無需 `sudo`）：
  ```bash
  bash macos/install_autostart.sh on
  # 關閉：bash macos/install_autostart.sh off
  ```
  也可直接在頂部菜單欄勾選「開機自動啟動 (LaunchAgent)」。
- 配置文件：`~/Library/Application Support/cage-s2t/config.json`
- 運行日誌：`~/Library/Application Support/cage-s2t/cage-s2t.log`
- 調試前景日誌模式：`bash macos/start.sh --console`
