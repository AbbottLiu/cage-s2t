#Requires -Version 5.1
param(
    [switch]$CopyToDist,
    [switch]$PackageZip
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

    Write-Host "[2/2] Building release binary (with embedded Windows icon & version info)..." -ForegroundColor Cyan
    & cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed (exit $LASTEXITCODE)" }

    $exe = Join-Path $ToolRoot "target\release\cage-s2t.exe"
    $sizeKB = [Math]::Round((Get-Item $exe).Length / 1KB, 1)
    Write-Host "Build succeeded: $exe ($sizeKB KB)" -ForegroundColor Green

    if ($CopyToDist -or $PackageZip) {
        $distDir = Join-Path $ToolRoot "dist"
        New-Item -ItemType Directory -Force -Path $distDir | Out-Null
        $distExe = Join-Path $distDir "Cage繁體轉換.exe"
        Copy-Item -Force $exe $distExe
        Write-Host "Packaged standalone app: $distExe" -ForegroundColor Green

        if ($PackageZip) {
            $bundleDir = Join-Path $distDir "Cage繁體轉換-Windows-x64"
            $zipPath = Join-Path $distDir "Cage繁體轉換-Windows-x64.zip"
            if (Test-Path $bundleDir) { Remove-Item -Recurse -Force $bundleDir }
            if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
            New-Item -ItemType Directory -Force -Path $bundleDir | Out-Null

            Copy-Item -Force $distExe (Join-Path $bundleDir "Cage繁體轉換.exe")
            Copy-Item -Force (Join-Path $ToolRoot "README.md") (Join-Path $bundleDir "README.md")

            $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
            [System.IO.File]::WriteAllText(
                (Join-Path $bundleDir "開啟開機自啟.bat"),
                "@echo off`r`n`"%~dp0Cage繁體轉換.exe`" --autostart on`r`npause`r`n",
                $utf8NoBom
            )
            [System.IO.File]::WriteAllText(
                (Join-Path $bundleDir "關閉開機自啟.bat"),
                "@echo off`r`n`"%~dp0Cage繁體轉換.exe`" --autostart off`r`npause`r`n",
                $utf8NoBom
            )

            Compress-Archive -Path "$bundleDir\*" -DestinationPath $zipPath -Force
            $zipKB = [Math]::Round((Get-Item $zipPath).Length / 1KB, 1)
            Write-Host "Packaged portable zip : $zipPath ($zipKB KB)" -ForegroundColor Green
        }
    }
} finally {
    Pop-Location
}
