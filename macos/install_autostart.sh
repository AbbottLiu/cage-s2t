#!/usr/bin/env bash
set -euo pipefail

STATE="${1:-on}"
if [ "${STATE}" != "on" ] && [ "${STATE}" != "off" ]; then
    echo "Usage: bash install_autostart.sh [on|off]" >&2
    exit 2
fi

SCRIPT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
ROOT_DIR="$(CDPATH= cd -- "${SCRIPT_DIR}/.." && pwd)"
APP_BIN="${ROOT_DIR}/dist/Cage繁體轉換.app/Contents/MacOS/cage-s2t"

if [ ! -x "${APP_BIN}" ]; then
    bash "${SCRIPT_DIR}/build_and_package.sh"
fi

"${APP_BIN}" --autostart "${STATE}"
