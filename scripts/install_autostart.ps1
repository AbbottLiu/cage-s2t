#Requires -Version 5.1
param(
    [ValidateSet("on", "off")]
    [string]$State = "on"
)

$ErrorActionPreference = "Stop"
$ToolRoot = Split-Path -Parent $PSScriptRoot
$Exe = Join-Path $ToolRoot "target\release\cage-s2t.exe"

if (-not (Test-Path $Exe)) {
    & (Join-Path $PSScriptRoot "build.ps1")
}

& $Exe --autostart $State
if ($LASTEXITCODE -ne 0) { throw "autostart setup failed" }
