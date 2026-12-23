#requires -Version 7.1
<#
.SYNOPSIS
    打 Windows 便携 zip：freehand-desktop.exe（Electron + TypeScript 壳）+ freehand-rs.exe（统一运行时）+ web/ + README/LICENSE，解压即用，无需安装与管理员权限。

.DESCRIPTION
    与 NSIS 安装包不同，便携包不写注册表/开始菜单，不解压到 Program Files；数据仍在 `%LOCALAPPDATA%\FreeHand-rs`。
    复用已构建的 release 运行时（`$env:CARGO_TARGET_DIR\release` 或仓库 `target\release`）与 Electron 解包产物
    （`desktop\dist-app\win-unpacked`）。

.EXAMPLE
    pwsh -File tools\package-portable.ps1 -Version 0.1.5.32
#>
param(
    [string]$Version = '',
    [string]$Output = ''
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$root = Split-Path $PSScriptRoot -Parent
. (Join-Path $root 'env.ps1') -Quiet
if (-not $Version) {
    $lib = Join-Path $root 'crates\freehand-core\src\lib.rs'
    $match = [regex]::Match((Get-Content -LiteralPath $lib -Raw), 'pub const APP_VERSION: &str = "([^"]+)"')
    if (-not $match.Success) { throw 'cannot read APP_VERSION from freehand-core/src/lib.rs' }
    $Version = $match.Groups[1].Value
}
$targetRoot = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$release = Join-Path $targetRoot 'release'
$exes = @('freehand-rs.exe', 'freehand-copilot-bridge.exe')
foreach ($name in $exes) {
    if (-not (Test-Path -LiteralPath (Join-Path $release $name))) {
        throw "缺少 $release\$name；先 `cargo build --release -p freehand-extras --bins`（经 build.ps1）"
    }
}
$web = Join-Path $root 'crates\freehand-server\web'
$electron = Join-Path $root 'desktop\dist-app\win-unpacked'
if (-not (Test-Path -LiteralPath (Join-Path $electron 'freehand-desktop.exe'))) {
    throw "缺少 Electron 解包产物：$electron\freehand-desktop.exe；先 `pwsh -File desktop\scripts\build-desktop.ps1`"
}
$stageRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("freehand-portable-" + [guid]::NewGuid().ToString('N'))
$folder = "freehand-rs-$Version-win-x64"
$stage = Join-Path $stageRoot $folder
New-Item -ItemType Directory -Path $stage -Force | Out-Null
try {
    Copy-Item -Path (Join-Path $electron '*') -Destination $stage -Recurse -Force
    foreach ($name in $exes) { Copy-Item -LiteralPath (Join-Path $release $name) -Destination (Join-Path $stage $name) -Force }
    Copy-Item -LiteralPath $web -Destination (Join-Path $stage 'web') -Recurse -Force
    Copy-Item -LiteralPath (Join-Path $root 'README.md') -Destination $stage -Force
    Copy-Item -LiteralPath (Join-Path $root 'LICENSE') -Destination $stage -Force
    if (-not $Output) { $Output = Join-Path $root "dist\freehand-rs-portable-$Version-win-x64.zip" }
    New-Item -ItemType Directory -Path (Split-Path $Output -Parent) -Force | Out-Null
    if (Test-Path -LiteralPath $Output) { Remove-Item -LiteralPath $Output -Force }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::CreateFromDirectory($stage, $Output, [System.IO.Compression.CompressionLevel]::Optimal, $true)
    $sha = (Get-FileHash -LiteralPath $Output -Algorithm SHA256).Hash.ToLowerInvariant()
    $size = (Get-Item -LiteralPath $Output).Length
    Write-Host ("portable zip: {0} ({1:N1} KB, sha256 {2})" -f $Output, ($size / 1KB), $sha)
    Set-Content -LiteralPath "$Output.sha256" -Value "$sha  $(Split-Path $Output -Leaf)" -Encoding ascii
} finally {
    Remove-Item -LiteralPath $stageRoot -Recurse -Force -ErrorAction SilentlyContinue
}
