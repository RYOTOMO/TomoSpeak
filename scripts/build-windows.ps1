# Tomospeak — Windows 一键构建脚本
#
# 前置条件（一次性安装）：
#   1. Rust（MSVC 工具链）：https://rustup.rs ，选 "x86_64-pc-windows-msvc"
#   2. Visual Studio Build Tools 2022（勾选 “使用 C++ 的桌面开发” 工作负载）
#   3. CMake（或 VS 自带 CMake，需在 PATH）
#   4. Qt 6.x 在线安装器，勾选 MSVC 2022 64-bit 组件
#
# 用法（普通 PowerShell 即可，无需先跑 vcvars）：
#   powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1
#   可选参数：
#     -QtBin    Qt 的 bin 目录，如 C:\Qt\6.8.1\msvc2022_64\bin（不传则自动探测）
#     -OutDir   产物目录，默认 dist\tomospeak
#
# 产物：$OutDir\Tomospeak.exe（windeployqt 已拷齐 Qt DLL，styles/assets 已就位，
#       整个目录拷到别的机器也能跑）
param(
    [string]$QtBin = "",
    [string]$OutDir = "dist\tomospeak",
    [string]$BuildDir = "build-windows"
)
$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $RepoRoot

function Check-Cmd($name, $hint) {
    if (-not (Get-Command $name -ErrorAction SilentlyContinue)) {
        throw "未找到 $name。$hint"
    }
}
Check-Cmd "cargo" "请先安装 Rust MSVC 工具链：https://rustup.rs"
Check-Cmd "cmake" "请安装 CMake（VS 安装器勾选 '适用于 Windows 的 C++ CMake 工具' 后请将其 bin 加入 PATH）"

# ---- 探测 Qt（MSVC kit）----
if (-not $QtBin) {
    foreach ($ver in (Get-ChildItem "C:\Qt" -Directory -ErrorAction SilentlyContinue |
            Sort-Object { [version]($_.Name -replace '[^\d.]', '') } -Descending)) {
        foreach ($kit in @("msvc2022_64", "msvc2019_64")) {
            $p = Join-Path $ver.FullName (Join-Path $kit "bin")
            if (Test-Path (Join-Path $p "windeployqt.exe")) { $QtBin = $p; break }
        }
        if ($QtBin) { break }
    }
    if (-not $QtBin) {
        throw "未自动找到 Qt6 (MSVC)。请传 -QtBin，例如：-QtBin C:\Qt\6.8.1\msvc2022_64\bin"
    }
}
$QtKitRoot = (Resolve-Path (Join-Path $QtBin "..")).Path
Write-Host "Qt: $QtKitRoot"

# ---- 1) Rust core（Opus 由 audiopus_sys 自带源码静态编译，无需额外依赖）----
Write-Host "==> cargo build --release (core)"
cargo build --release --manifest-path (Join-Path $RepoRoot "core\Cargo.toml")
if ($LASTEXITCODE -ne 0) { throw "cargo build 失败" }

# ---- 2) CMake 构建（无 vcvars 环境时用 VS 生成器，CMake 自动定位 MSVC）----
$haveCl = (Get-Command cl -ErrorAction SilentlyContinue) -and $env:VCINSTALLDIR
if ($haveCl -and (Get-Command ninja -ErrorAction SilentlyContinue)) {
    $gen = "Ninja"
} else {
    $gen = "Visual Studio 17 2022"
}
Write-Host "==> cmake -G $gen"
cmake -B $BuildDir -G $gen "-DCMAKE_PREFIX_PATH=$QtKitRoot"
if ($LASTEXITCODE -ne 0) { throw "cmake configure 失败" }
cmake --build $BuildDir --config Release
if ($LASTEXITCODE -ne 0) { throw "cmake build 失败" }

# ---- 3) 部署：exe + windeployqt + styles/assets ----
$exe = if ($gen -eq "Ninja") { Join-Path $BuildDir "tomospeak.exe" }
       else { Join-Path $BuildDir "Release\tomospeak.exe" }
if (-not (Test-Path $exe)) { throw "构建产物不存在：$exe" }

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
Copy-Item $exe (Join-Path $OutDir "Tomospeak.exe") -Force
& (Join-Path $QtBin "windeployqt.exe") "--no-translations" (Join-Path $OutDir "Tomospeak.exe")
if ($LASTEXITCODE -ne 0) { throw "windeployqt 失败" }
Copy-Item -Recurse -Force (Join-Path $RepoRoot "styles") (Join-Path $OutDir "styles")
Copy-Item -Recurse -Force (Join-Path $RepoRoot "assets") (Join-Path $OutDir "assets")

Write-Host ""
Write-Host "构建完成：$OutDir\Tomospeak.exe"
Write-Host "音频走 Windows WASAPI；通知音效可在设置里指向 TeamSpeak 音效包目录（…\TeamSpeak 3 Client\sound\default）。"
