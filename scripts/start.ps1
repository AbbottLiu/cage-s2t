#Requires -Version 5.1
param(
    [switch]$Console
)

$ErrorActionPreference = "Stop"
$ToolRoot = Split-Path -Parent $PSScriptRoot
$Exe = Join-Path $ToolRoot "target\release\cage-s2t.exe"

if (-not (Test-Path $Exe)) {
    Write-Host "Release binary not found, building first..." -ForegroundColor Yellow
    & (Join-Path $PSScriptRoot "build.ps1")
}

if ($Console) {
    & $Exe --console
} else {
    Start-Process -FilePath $Exe
    Write-Host "Started Cage 簡轉繁 in system tray: $Exe" -ForegroundColor Green
}
