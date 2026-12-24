#Requires -Version 5.1
$ErrorActionPreference = "Stop"

$ToolRoot = Split-Path -Parent $PSScriptRoot
$Desktop = [Environment]::GetFolderPath("Desktop")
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

# Write UTF-8 without BOM so cmd.exe never trips on BOM characters before @echo off.
[System.IO.File]::WriteAllText($BatPath, $batContent, (New-Object System.Text.UTF8Encoding($false)))
Write-Host "Created desktop launcher: $BatPath" -ForegroundColor Green
