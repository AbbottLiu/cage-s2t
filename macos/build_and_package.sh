#!/usr/bin/env bash
# Build & package cage-s2t natively on macOS (Apple Silicon arm64 & Intel x86_64).
# Outputs:
#   1. dist/cage-s2t-macos                      (standalone ad-hoc signed Mach-O binary)
#   2. dist/Cage繁體轉換.app                     (double-click signed macOS menu-bar app with AppIcon.icns)
#   3. dist/Cage繁體轉換-macOS-<arch>.dmg        (drag-to-Applications installer disk image)
#   4. ~/Desktop/Cage繁體轉換.app                (copied directly to your Mac Desktop)

set -euo pipefail

SCRIPT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
ROOT_DIR="$(CDPATH= cd -- "${SCRIPT_DIR}/.." && pwd)"
ASSETS_DIR="${ROOT_DIR}/assets"
DIST_DIR="${ROOT_DIR}/dist"
APP_NAME="Cage繁體轉換.app"
APP_DIR="${DIST_DIR}/${APP_NAME}"
DESKTOP_APP="${HOME}/Desktop/${APP_NAME}"

echo "========================================================="
echo "  Cage 簡轉繁 (cage-s2t) macOS App & DMG Packager"
echo "========================================================="

if [ "$(uname -s)" != "Darwin" ]; then
    echo "[ERROR] Please run this script on macOS." >&2
    exit 1
fi

if ! command -v cargo >/dev/null 2>&1 && [ -f "${HOME}/.cargo/env" ]; then
    # shellcheck disable=SC1091
    . "${HOME}/.cargo/env"
fi

if ! command -v cargo >/dev/null 2>&1; then
    echo "[ERROR] Rust (cargo) not found on this Mac." >&2
    echo "        Install Rust: curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
    exit 1
fi

ARCH="$(uname -m)"
if [ "${ARCH}" = "arm64" ]; then
    TARGET="aarch64-apple-darwin"
    export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-12.0}"
else
    TARGET="x86_64-apple-darwin"
    export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-11.0}"
fi

echo "[INFO] Host arch : ${ARCH} -> target ${TARGET}"
echo "[INFO] Rustc     : $(rustc --version)"

if command -v rustup >/dev/null 2>&1; then
    rustup target add "${TARGET}" >/dev/null 2>&1 || true
fi

echo "[1/4] Running unit tests..."
(cd "${ROOT_DIR}" && cargo test)

echo "[2/4] Building release binary (${TARGET})..."
(cd "${ROOT_DIR}" && cargo build --release --target "${TARGET}")

BIN_SRC="${ROOT_DIR}/target/${TARGET}/release/cage-s2t"
mkdir -p "${DIST_DIR}"
cp "${BIN_SRC}" "${DIST_DIR}/cage-s2t-macos"
chmod 0755 "${DIST_DIR}/cage-s2t-macos"
codesign --force --sign - "${DIST_DIR}/cage-s2t-macos"

BIN_SIZE="$(du -h "${DIST_DIR}/cage-s2t-macos" | awk '{print $1}')"
echo "[OK]  Built binary: ${DIST_DIR}/cage-s2t-macos (${BIN_SIZE})"
file "${DIST_DIR}/cage-s2t-macos"

echo "[3/4] Packaging signed macOS .app bundle with AppIcon.icns..."
rm -rf "${APP_DIR}"
mkdir -p "${APP_DIR}/Contents/MacOS" "${APP_DIR}/Contents/Resources"

cp "${DIST_DIR}/cage-s2t-macos" "${APP_DIR}/Contents/MacOS/cage-s2t"
chmod 0755 "${APP_DIR}/Contents/MacOS/cage-s2t"

# Bundle custom macOS AppIcon.icns (with automatic iconutil fallback from icon-1024.png)
ICNS_SRC="${ASSETS_DIR}/AppIcon.icns"
PNG_SRC="${ASSETS_DIR}/icon-1024.png"
ICNS_DST="${APP_DIR}/Contents/Resources/AppIcon.icns"

if [ -f "${ICNS_SRC}" ]; then
    cp "${ICNS_SRC}" "${ICNS_DST}"
elif [ -f "${PNG_SRC}" ] && command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
    TMP_ICONSET="$(mktemp -d)/AppIcon.iconset"
    mkdir -p "${TMP_ICONSET}"
    for sz in 16 32 128 256 512; do
        sips -z "${sz}" "${sz}" "${PNG_SRC}" --out "${TMP_ICONSET}/icon_${sz}x${sz}.png" >/dev/null
        sz2=$((sz * 2))
        sips -z "${sz2}" "${sz2}" "${PNG_SRC}" --out "${TMP_ICONSET}/icon_${sz}x${sz}@2x.png" >/dev/null
    done
    iconutil -c icns "${TMP_ICONSET}" -o "${ICNS_DST}"
    rm -rf "$(dirname "${TMP_ICONSET}")"
fi

cat > "${APP_DIR}/Contents/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>zh_TW</string>
    <key>CFBundleExecutable</key>
    <string>cage-s2t</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIdentifier</key>
    <string>com.cages2t.app</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>Cage繁體轉換</string>
    <key>CFBundleDisplayName</key>
    <string>Cage繁體轉換</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>1.1.0</string>
    <key>CFBundleVersion</key>
    <string>1</string>
    <key>LSMinimumSystemVersion</key>
    <string>11.0</string>
    <key>LSUIElement</key>
    <true/>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
EOF

touch "${APP_DIR}"
xattr -cr "${APP_DIR}" 2>/dev/null || true
codesign --force --deep --sign - "${APP_DIR}"
echo "[OK]  Packaged signed app: ${APP_DIR}"

if [ -d "${HOME}/Desktop" ]; then
    rm -rf "${DESKTOP_APP}"
    cp -R "${APP_DIR}" "${DESKTOP_APP}"
    touch "${DESKTOP_APP}"
    xattr -cr "${DESKTOP_APP}" 2>/dev/null || true
    codesign --force --deep --sign - "${DESKTOP_APP}"
    echo "[OK]  Installed Desktop app: ${DESKTOP_APP}"
fi

# Package drag-to-Applications DMG installer image
DMG_PATH="${DIST_DIR}/Cage繁體轉換-macOS-${ARCH}.dmg"
if command -v hdiutil >/dev/null 2>&1; then
    echo "[4/4] Building macOS installer DMG: ${DMG_PATH}..."
    STAGING_DIR="$(mktemp -d)"
    cp -R "${APP_DIR}" "${STAGING_DIR}/${APP_NAME}"
    ln -s /Applications "${STAGING_DIR}/Applications"
    rm -f "${DMG_PATH}"
    hdiutil create \
        -volname "Cage繁體轉換" \
        -srcfolder "${STAGING_DIR}" \
        -ov \
        -format UDZO \
        "${DMG_PATH}" >/dev/null
    rm -rf "${STAGING_DIR}"
    DMG_SIZE="$(du -h "${DMG_PATH}" | awk '{print $1}')"
    echo "[OK]  Built installer DMG: ${DMG_PATH} (${DMG_SIZE})"
else
    echo "[4/4] Skipped DMG creation (hdiutil unavailable)."
fi

echo ""
echo "[DONE] macOS 應用打包完成！"
echo "       1. 雙擊桌面 '${APP_NAME}' 即可在頂部菜單欄啟動（自帶高清繁體圖標，無 Dock 圖標）。"
echo "       2. 也可打開 '${DMG_PATH}' 拖入「應用程式」文件夾安裝。"
echo "       3. 首次啟動若提示「輔助功能」權限，請在 系統設置 → 隱私與安全性 → 輔助功能 中勾選 Cage繁體轉換。"
