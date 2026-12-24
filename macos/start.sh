#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
ROOT_DIR="$(CDPATH= cd -- "${SCRIPT_DIR}/.." && pwd)"
APP_DIR="${ROOT_DIR}/dist/Cage繁體轉換.app"
BIN="${ROOT_DIR}/dist/cage-s2t-macos"

if [ "${1:-}" = "--console" ] || [ "${1:-}" = "-c" ]; then
    if [ ! -x "${BIN}" ]; then
        bash "${SCRIPT_DIR}/build_and_package.sh"
    fi
    exec "${BIN}" --console
fi

if [ ! -d "${APP_DIR}" ]; then
    bash "${SCRIPT_DIR}/build_and_package.sh"
fi

open "${APP_DIR}"
echo "Started Cage 簡轉繁 in macOS menu bar: ${APP_DIR}"
