#requires -Version 7.1
<#
.SYNOPSIS
    编译 FreeHand-rs 桌面端：Rust 统一运行时 + Electron（TypeScript）应用。

.DESCRIPTION
    只做编译，不产出安装包；安装包由 package-exe.ps1 打包（它会调用 Rust release 构建与 electron-builder）。
    产物：
      * Rust 运行时：<%CARGO_TARGET_DIR%>\release\freehand-rs.exe、freehand-copilot-bridge.exe
      * Electron 解包应用：desktop\dist-app\win-unpacked\freehand-desktop.exe 与 resources\app.asar
        （同时在 CARGO_TARGET_DIR\electron-app 放一份 Medium 副本，供本机 Low 树外的冒烟/运行）

.EXAMPLE
    pwsh -File desktop\scripts\build-desktop.ps1
    pwsh -File desktop\scripts\build-desktop.ps1 -TestOnly
#>
[CmdletBinding()]
param(
    [switch]$SkipBackendBuild,
    [switch]$SkipNpmInstall,
    [switch]$TestOnly
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$Desktop = Split-Path -Parent $PSScriptRoot
$Root = Split-Path -Parent $Desktop
$AgentRoot = Split-Path -Parent $Root
$repoEnv = Join-Path $Root 'env.ps1'
if (Test-Path -LiteralPath $repoEnv) { . $repoEnv -Quiet }

function Write-Step([string]$Text) {
    Write-Host ''
    Write-Host "==> $Text" -ForegroundColor Cyan
}
function Stop-Build([string]$Text, [int]$Code = 1) {
    Write-Host ''
    Write-Host "[失败] $Text" -ForegroundColor Red
    exit $Code
}

$npm = if (Get-Command npm.cmd -ErrorAction SilentlyContinue) { 'npm.cmd' } else { 'npm' }
if ($TestOnly) {
    Write-Step '桌面 TypeScript 编译与测试（npm test）'
    Push-Location $Desktop
    try { & $npm test } finally { Pop-Location }
    exit $LASTEXITCODE
}

if (-not $SkipBackendBuild) {
    Write-Step '编译 Rust 统一运行时（cargo build --release --locked -p freehand-extras）'
    $vsDevCmd = 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\Tools\VsDevCmd.bat'
    if (-not $vsDevCmd -or -not (Test-Path -LiteralPath $vsDevCmd)) { Stop-Build "找不到 VsDevCmd.bat：$vsDevCmd" 2 }
    $mediumHome = Join-Path $env:LOCALAPPDATA 'rust-env\cargo-home'
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } elseif (Test-Path -LiteralPath (Join-Path $mediumHome 'bin\cargo.exe')) { $mediumHome } else { Join-Path $AgentRoot '.cargo-home' }
    $line = 'call "{0}" -arch=x64 -no_logo >nul 2>nul && set "CARGO_HOME={1}" && cd /d "{2}" && cargo build --release --locked -p freehand-extras' -f $vsDevCmd, $cargoHome, $Root
    cmd /c $line
    if ($LASTEXITCODE -ne 0) { Stop-Build "统一运行时编译失败（exit $LASTEXITCODE）" 2 }
}

Write-Step '编译 Electron 应用（TypeScript + electron-builder --win dir）'
Push-Location $Desktop
try {
    if (-not $SkipNpmInstall -and -not (Test-Path -LiteralPath (Join-Path $Desktop 'node_modules'))) {
        & $npm ci --no-audit --no-fund
        if ($LASTEXITCODE -ne 0) { Stop-Build 'npm ci 失败' 3 }
    }
    & $npm run build
    if ($LASTEXITCODE -ne 0) { Stop-Build 'npm run build 失败' 3 }
    $builder = Join-Path $Desktop 'node_modules\.bin\electron-builder.cmd'
    $builderArgs = @('--win', 'dir', '--x64')
    # 优先使用本机缓存的官方 Electron zip（网络受限时不必再访问 github.com）。
    $electronVersion = (Get-Content -LiteralPath (Join-Path $Desktop 'node_modules\electron\package.json') -Raw | ConvertFrom-Json).version
    $electronZip = Get-ChildItem -Path (Join-Path $env:LOCALAPPDATA "electron\Cache\*\electron-v$electronVersion-win32-x64.zip") -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($electronZip) { $builderArgs += "-c.electronDist=$($electronZip.FullName)"; Write-Host "  Electron 缓存：$($electronZip.FullName)" -ForegroundColor DarkGray }
    if (Test-Path -LiteralPath $builder) { & $builder @builderArgs } else { & $npm exec -- electron-builder @builderArgs }
    if ($LASTEXITCODE -ne 0) { Stop-Build 'electron-builder 失败' 3 }
} finally { Pop-Location }

# The workspace on this machine is a Low-integrity tree: an Electron binary launched from it dies with 0x80000003.
# Keep a Medium copy beside the Rust target for the four-entry smoke test and local runs.
$targetRoot = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Root 'target' }
$releaseDir = Join-Path $targetRoot 'release'
$sourceApp = Join-Path $Desktop 'dist-app\win-unpacked'
$mediumApp = Join-Path $targetRoot 'electron-app\win-unpacked'
if (Test-Path -LiteralPath $sourceApp) {
    # Copy the runtime + page beside the unpacked Electron shell so `win-unpacked\freehand-desktop.exe` can start
    # on its own (the same layout the installer produces in Program Files).
    foreach ($name in @('freehand-rs.exe', 'freehand-copilot-bridge.exe')) {
        $src = Join-Path $releaseDir $name
        if (Test-Path -LiteralPath $src) {
            Copy-Item -LiteralPath $src -Destination (Join-Path $sourceApp $name) -Force
            Write-Host "  运行时 -> win-unpacked\\$name" -ForegroundColor DarkGray
        } elseif ($name -eq 'freehand-rs.exe' -and -not $SkipBackendBuild) {
            Stop-Build "缺少统一运行时：$src（cargo build --release --locked -p freehand-extras 失败？）" 6
        }
    }
    $webSource = Join-Path $Root 'crates\freehand-server\web'
    $webTarget = Join-Path $sourceApp 'web'
    if (Test-Path -LiteralPath (Join-Path $webSource 'index.html')) {
        if (Test-Path -LiteralPath $webTarget) { Remove-Item -LiteralPath $webTarget -Recurse -Force }
        Copy-Item -LiteralPath $webSource -Destination $webTarget -Recurse -Force
        Write-Host '  页面 -> win-unpacked\web' -ForegroundColor DarkGray
    }
    if (Test-Path -LiteralPath $mediumApp) { Remove-Item -LiteralPath $mediumApp -Recurse -Force }
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $mediumApp) | Out-Null
    Copy-Item -Path $sourceApp -Destination $mediumApp -Recurse -Force
    Write-Host "  Medium 副本：$mediumApp" -ForegroundColor DarkGray
}
Write-Host '完成：desktop\dist-app\win-unpacked（Medium 副本在 CARGO_TARGET_DIR\electron-app）' -ForegroundColor Green
exit 0
