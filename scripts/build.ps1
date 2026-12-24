#Requires -Version 5.1
param(
    [switch]$CopyToDist
)

$ErrorActionPreference = "Continue"
$extraPaths = @(
    "$env:USERPROFILE\.cargo\bin",
    "D:\program\devtools\winlibs\mingw64\bin"
) | Where-Object { Test-Path $_ }
if ($extraPaths.Count -gt 0) {
    $env:PATH = ($extraPaths -join ";") + ";" + $env:PATH
}

$ToolRoot = Split-Path -Parent $PSScriptRoot
Push-Location $ToolRoot
try {
    Write-Host "[1/2] Running unit tests..." -ForegroundColor Cyan
    & cargo test -- --nocapture
    if ($LASTEXITCODE -ne 0) { throw "cargo test failed (exit $LASTEXITCODE)" }

    Write-Host "[2/2] Building release binary..." -ForegroundColor Cyan
    & cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed (exit $LASTEXITCODE)" }

    $exe = Join-Path $ToolRoot "target\release\cage-s2t.exe"
    if ($CopyToDist) {
        $distDir = Join-Path $ToolRoot "dist"
        New-Item -ItemType Directory -Force -Path $distDir | Out-Null
        Copy-Item -Force $exe (Join-Path $distDir "Cage繁體轉換.exe")
        Write-Host "Copied to: $(Join-Path $distDir 'Cage繁體轉換.exe')" -ForegroundColor Green
    }

    $sizeKB = [Math]::Round((Get-Item $exe).Length / 1KB, 1)
    Write-Host "Build succeeded: $exe ($sizeKB KB)" -ForegroundColor Green
} finally {
    Pop-Location
}
