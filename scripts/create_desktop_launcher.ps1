#Requires -Version 5.1
$ErrorActionPreference = "Stop"

$ToolRoot = Split-Path -Parent $PSScriptRoot
$DistExe = Join-Path $ToolRoot "dist\Cage繁體轉換.exe"
$ReleaseExe = Join-Path $ToolRoot "target\release\cage-s2t.exe"

if (-not (Test-Path $DistExe)) {
    if (Test-Path $ReleaseExe) {
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $DistExe) | Out-Null
        Copy-Item -Force $ReleaseExe $DistExe
    } else {
        & (Join-Path $PSScriptRoot "build.ps1") -CopyToDist
    }
}

$Desktop = [Environment]::GetFolderPath("Desktop")

# 1. Native Windows Desktop Application Shortcut (.lnk) with embedded custom icon
$LnkPath = Join-Path $Desktop "Cage繁體轉換.lnk"
$wsh = New-Object -ComObject WScript.Shell
$sc = $wsh.CreateShortcut($LnkPath)
$sc.TargetPath = $DistExe
$sc.WorkingDirectory = (Split-Path -Parent $DistExe)
$sc.IconLocation = "$DistExe,0"
$sc.Description = "Cage 簡轉繁 — 自動將 Cage 輸入與剪貼簿簡體中文轉為繁體中文"
$sc.Save()
Write-Host "Created desktop app shortcut (with icon): $LnkPath" -ForegroundColor Green

# 2. Keep batch launch script updated to point to packaged release binary
$BatPath = Join-Path $Desktop "启动Cage简转繁.bat"
$batContent = @"
@echo off
setlocal
chcp 65001 >nul

set "TOOL_DIR=$ToolRoot"
set "EXE=%TOOL_DIR%\target\release\cage-s2t.exe"

if not exist "%EXE%" (
    echo [Cage S2T] Release binary not found, building...
    powershell -NoProfile -ExecutionPolicy Bypass -File "%TOOL_DIR%\scripts\build.ps1" -CopyToDist
    if errorlevel 1 (
        echo [Cage S2T] Build failed.
        pause
        exit /b 1
    )
)

start "" "%EXE%"
endlocal
exit /b 0
"@
[System.IO.File]::WriteAllText($BatPath, $batContent, (New-Object System.Text.UTF8Encoding($false)))
Write-Host "Updated desktop batch launcher          : $BatPath" -ForegroundColor Green
