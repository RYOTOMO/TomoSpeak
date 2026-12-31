# Tomospeak - Windows build script (one-shot: core + UI + deploy)
#
# Prerequisites (one-time install):
#   1. Rust (MSVC toolchain): https://rustup.rs
#   2. Visual Studio Build Tools 2022 ("Desktop development with C++" workload)
#   3. CMake on PATH
#   4. Qt 6.x with the "MSVC 2022 64-bit" component
#
# Usage (regular PowerShell, no vcvars needed):
#   powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1
#   Optional:
#     -QtBin    Qt bin dir, e.g. C:\Qt\6.8.1\msvc2022_64\bin (auto-detected otherwise)
#     -OutDir   output dir, default dist\tomospeak
#     -BuildDir build dir, default build-windows
param(
    [string]$QtBin = "",
    [string]$OutDir = "dist\tomospeak",
    [string]$BuildDir = "build-windows"
)
$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $RepoRoot

# Opus bundled in audiopus_sys is old: allow building with CMake >= 4
# (removed compatibility with cmake_minimum_required < 3.5)
$env:CMAKE_POLICY_VERSION_MINIMUM = "3.5"

# ---- Check required commands (report ALL missing ones at once) ----
$missing = @()
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    $missing += "cargo  -> install Rust MSVC toolchain: https://rustup.rs"
}
if (-not (Get-Command cmake -ErrorAction SilentlyContinue)) {
    $missing += "cmake  -> install CMake: winget install Kitware.CMake"
}
if ($missing.Count -gt 0) {
    Write-Host ""
    Write-Host "Missing required tools:"
    $missing | ForEach-Object { Write-Host "  $_" }
    Write-Host ""
    Write-Host "NOTE: after installing, CLOSE and REOPEN this PowerShell window"
    Write-Host "so the updated PATH takes effect, then run this script again."
    exit 1
}

# ---- Detect Qt (MSVC kit) ----
if (-not $QtBin) {
    $qtVersions = Get-ChildItem "C:\Qt" -Directory -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match '^\d+(\.\d+)*$' } |
        Sort-Object { [version]$_.Name } -Descending
    foreach ($ver in $qtVersions) {
        foreach ($kit in @("msvc2022_64", "msvc2019_64")) {
            $p = Join-Path $ver.FullName (Join-Path $kit "bin")
            if (Test-Path (Join-Path $p "windeployqt.exe")) { $QtBin = $p; break }
        }
        if ($QtBin) { break }
    }
    if (-not $QtBin) {
        Write-Host ""
        Write-Host "Qt6 (MSVC) was not found automatically."
        Write-Host "Pass it explicitly, e.g.:  -QtBin C:\Qt\6.8.1\msvc2022_64\bin"
        exit 1
    }
}
$QtKitRoot = (Resolve-Path (Join-Path $QtBin "..")).Path
Write-Host "Qt: $QtKitRoot"

# ---- 1) Rust core (Opus is built statically from bundled sources) ----
# Use a separate cargo target dir so Windows builds never invalidate the
# WSL/Linux build cache of this (drive-mounted) checkout.
$env:CARGO_TARGET_DIR = Join-Path $RepoRoot "core\target-windows"
Write-Host "==> cargo build --release (core -> $env:CARGO_TARGET_DIR)"
cargo build --release --manifest-path (Join-Path $RepoRoot "core\Cargo.toml")
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

# ---- 2) CMake build (VS generator when no vcvars env, Ninja otherwise) ----
$haveCl = (Get-Command cl -ErrorAction SilentlyContinue) -and $env:VCINSTALLDIR
if ($haveCl -and (Get-Command ninja -ErrorAction SilentlyContinue)) {
    $gen = "Ninja"
} else {
    $gen = "Visual Studio 17 2022"
}
Write-Host "==> cmake -G $gen"
cmake -B $BuildDir -G $gen "-DCMAKE_PREFIX_PATH=$QtKitRoot"
if ($LASTEXITCODE -ne 0) { throw "cmake configure failed" }
cmake --build $BuildDir --config Release
if ($LASTEXITCODE -ne 0) { throw "cmake build failed" }

# ---- 3) Deploy: exe + windeployqt + styles/assets ----
$exe = if ($gen -eq "Ninja") { Join-Path $BuildDir "tomospeak.exe" }
       else { Join-Path $BuildDir "Release\tomospeak.exe" }
if (-not (Test-Path $exe)) { throw "build output not found: $exe" }

# Rebuild the output dir from scratch: windeployqt deploys style plugins into
# a "styles\" subfolder which would otherwise collide with our theme folder.
if (Test-Path $OutDir) { Remove-Item -Recurse -Force $OutDir }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
Copy-Item $exe (Join-Path $OutDir "Tomospeak.exe") -Force
& (Join-Path $QtBin "windeployqt.exe") "--no-translations" (Join-Path $OutDir "Tomospeak.exe")
if ($LASTEXITCODE -ne 0) { throw "windeployqt failed" }
# Copy the CONTENTS of styles/assets into the top level (styles\ already
# exists at this point, holding windeployqt's style plugin dll)
New-Item -ItemType Directory -Force -Path (Join-Path $OutDir "styles") | Out-Null
Copy-Item -Recurse -Force (Join-Path $RepoRoot "styles\*") (Join-Path $OutDir "styles")
New-Item -ItemType Directory -Force -Path (Join-Path $OutDir "assets") | Out-Null
Copy-Item -Recurse -Force (Join-Path $RepoRoot "assets\*") (Join-Path $OutDir "assets")

Write-Host ""
Write-Host "Build OK: $OutDir\Tomospeak.exe"
Write-Host "Audio uses Windows WASAPI; notification sounds can point to your"
Write-Host "TeamSpeak soundpack (...)\TeamSpeak 3 Client\sound\default in Settings."
