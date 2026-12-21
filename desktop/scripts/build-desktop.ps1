#requires -Version 7.1
<#
.SYNOPSIS
    本地打包 FreeHand 桌面端（Windows 优先，其它平台用同一套参数）。

.DESCRIPTION
    两段式：先编译（cargo build），再加 -Bundle 才真正产出安装包。
    编译与打包都走 VsDevCmd 注入的 MSVC 环境，并把 CARGO_HOME 固定到 E:\Agent\.cargo-home
    （用户级 cargo config 把 crates-io 换成 rsproxy.cn，会 502/504；独立 CARGO_HOME 才走得通）。

    sidecar：Tauri 的 externalBin 是 src-tauri/tauri.conf.json 里的 "binaries/freehand"。
    Tauri 会按“目标三元组”补后缀，因此打包前必须存在：
        src-tauri/binaries/freehand-x86_64-pc-windows-msvc.exe
        src-tauri/binaries/freehand-aarch64-apple-darwin
        src-tauri/binaries/freehand-x86_64-apple-darwin
        src-tauri/binaries/freehand-x86_64-unknown-linux-gnu
    打包后 Tauri 会去掉三元组后缀；安装目录里由 installer.nsi 安装的是统一运行时 freehand-rs.exe，
    与 src-tauri/src/main.rs 的 freehand_bin() 首选名一致（externalBin 名仍为 binaries/freehand，只作打包输入）。

    发布态（-Release）会合并 src-tauri/tauri.release.conf.json：打开 createUpdaterArtifacts，
    产出 .sig，并要求 TAURI_SIGNING_PRIVATE_KEY 存在（私钥只应来自 CI secrets 或本机安全位置，
    绝不写进仓库）。没有私钥时加 -AllowUnsigned 只做本地打包验证，产物不能用于更新。

.EXAMPLE
    pwsh -File scripts/build-desktop.ps1
    只编译，验证配置改动没破坏构建。

.EXAMPLE
    pwsh -File scripts/build-desktop.ps1 -Bundle -Bundles nsis
    本机出 NSIS 安装包。

.EXAMPLE
    pwsh -File scripts/build-desktop.ps1 -Bundle -Release -Bundles nsis,msi
    发布态打包，需要 TAURI_SIGNING_PRIVATE_KEY。
#>
[CmdletBinding()]
param(
    # 只打包，不写 false；默认只编译。
    [switch]$Bundle,

    # 使用 tauri.release.conf.json（createUpdaterArtifacts=true，需要签名私钥）。
    [switch]$Release,

    # 目标三元组；省略时取 rustc -vV 的 host。
    [string]$Target = '',

    # 只出指定产物；省略时由 tauri.conf.json 的 targets="all" 按平台展开。
    [ValidateSet('nsis', 'msi', 'app', 'dmg', 'deb', 'appimage', 'rpm')]
    [string[]]$Bundles = @(),

    # 允许没有 sidecar 也能编译（打包仍会失败，仅供局部排查）。
    [switch]$SkipSidecarCheck,

    # -Release 但本机没有签名私钥时，显式承认产物不可用于更新。
    [switch]$AllowUnsigned,

    # 跳过编译，直接 bundle（已手工 cargo build 过时用）。
    [switch]$NoBuild
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

$Root = Split-Path -Parent $PSScriptRoot
$VsDevCmd = 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\Tools\VsDevCmd.bat'

# The repo-level environment discovery (cargo home, rustup home, PATH, TMP, NSIS, Python). It respects values already
# set in the environment, so a caller that set its own still wins.
$repoEnv = Join-Path (Split-Path -Parent $Root) 'env.ps1'
if (Test-Path -LiteralPath $repoEnv) { . $repoEnv -Quiet }
$CargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { 'E:\Agent\.cargo-home' }

function Write-Step([string]$Text) {
    Write-Host ''
    Write-Host "==> $Text" -ForegroundColor Cyan
}

function Stop-Build([string]$Text, [int]$Code = 1) {
    Write-Host ''
    Write-Host "[失败] $Text" -ForegroundColor Red
    exit $Code
}

if (-not (Test-Path -LiteralPath $VsDevCmd)) {
    Stop-Build "找不到 VsDevCmd.bat：$VsDevCmd" 2
}

# MSVC 环境只能通过 VsDevCmd 取得，且它必须在同一个 cmd 会话里与 cargo 一起执行。CARGO_HOME/RUSTUP_HOME 由
# `env.ps1` 设进本进程，cmd 继承；这里仍显式 set 一次，让捕获输出的分支也拿到同一组值。
function Get-DevCommandLine([string]$Arch, [string]$Command) {
    $line = 'call "{0}" -arch={1} -no_logo >nul 2>nul && set "CARGO_HOME={2}"' -f $VsDevCmd, $Arch, $CargoHome
    if ($env:RUSTUP_HOME) { $line += ' && set "RUSTUP_HOME={0}"' -f $env:RUSTUP_HOME }
    $line + ' && ' + $Command
}

function Invoke-DevShell([string]$Arch, [string]$Command, [switch]$Capture) {
    $line = Get-DevCommandLine $Arch $Command
    if ($Capture) {
        $output = @(cmd /c $line 2>&1)
        return [pscustomobject]@{ ExitCode = $LASTEXITCODE; Output = $output }
    }
    Write-Host "  > $Command" -ForegroundColor DarkGray
    cmd /c $line
    if ($LASTEXITCODE -ne 0) {
        Stop-Build "命令失败（exit $LASTEXITCODE）：$Command"
    }
}

# 目标三元组决定 VsDevCmd 的 -arch（Windows 上 arm64 与 x64 环境不同）。
function Select-Arch([string]$Triple) {
    if ($Triple -like 'aarch64*') { return 'arm64' }
    if ($Triple -like 'i686*') { return 'x86' }
    return 'x64'
}

# 1. 解析目标三元组。
Write-Step '解析目标平台'
$hostProbe = Invoke-DevShell 'x64' 'rustc -vV' -Capture
if ($hostProbe.ExitCode -ne 0) {
    Stop-Build ("rustc -vV 失败：`n" + ($hostProbe.Output -join "`n")) 2
}
$hostTriple = ($hostProbe.Output | Select-String -Pattern '^host:' | Select-Object -First 1)
if (-not $hostTriple) {
    Stop-Build 'rustc -vV 输出里没有 host 行，无法确定目标三元组。' 2
}
$hostTriple = ($hostTriple -replace '^host:\s*', '').Trim()

if (-not $Target) { $Target = $hostTriple }
$arch = Select-Arch $Target
Write-Host "  目标：$Target（host：$hostTriple，MSVC -arch：$arch）"

# 2. 检查 sidecar 是否按三元组命名放好。
$isWindowsTarget = $Target -match 'windows'
$sidecarName = 'freehand-{0}{1}' -f $Target, $(if ($isWindowsTarget) { '.exe' } else { '' })
$sidecar = Join-Path $Root ('src-tauri/binaries/' + $sidecarName)

Write-Step '检查 sidecar'
if (Test-Path -LiteralPath $sidecar) {
    $size = (Get-Item -LiteralPath $sidecar).Length
    if ($size -eq 0) { Stop-Build "sidecar 是空文件：$sidecar" 2 }
    Write-Host "  找到：src-tauri/binaries/$sidecarName（$size 字节）" -ForegroundColor Green
} elseif ($SkipSidecarCheck) {
    Write-Host "  [警告] 缺少 sidecar：src-tauri/binaries/$sidecarName；-SkipSidecarCheck 只允许编译，打包会失败。" -ForegroundColor Yellow
} else {
    Stop-Build ("缺少 sidecar：src-tauri/binaries/$sidecarName`n" +
        "  Tauri 的 externalBin 按目标三元组补后缀，文件名必须完全一致。`n" +
        "  把 freehand 可执行文件放成这个名字再重试（或用 -SkipSidecarCheck 只验证编译）。") 2
}

# 3. 编译。
if (-not $NoBuild) {
    Write-Step '编译（cargo build）'
    $cargoArgs = @('build', '--manifest-path', 'src-tauri\Cargo.toml')
    if ($Release) { $cargoArgs += '--release' }
    if ($Target -ne $hostTriple) { $cargoArgs += @('--target', $Target) }
    Invoke-DevShell $arch ('cargo ' + ($cargoArgs -join ' '))
    Write-Host '  编译通过。' -ForegroundColor Green
}

if (-not $Bundle) {
    Write-Host ''
    Write-Host '完成（仅编译）。要出安装包请加 -Bundle。' -ForegroundColor Green
    exit 0
}

# 4. 打包配置：externalBin、createUpdaterArtifacts 都在 tauri.release.conf.json。
#    tauri-build 会在编译期强制校验 externalBin 指向的文件存在，把这些放进主配置会让
#    没有 sidecar 的机器连 cargo build 都过不去，所以打包时才合并。
$configFiles = [System.Collections.Generic.List[string]]::new()
$configFiles.Add('tauri.release.conf.json')
$hasSigningKey = -not [string]::IsNullOrWhiteSpace($env:TAURI_SIGNING_PRIVATE_KEY)
if ($hasSigningKey) {
    Write-Host '  已检测到 TAURI_SIGNING_PRIVATE_KEY（不会打印内容）。' -ForegroundColor Green
} elseif ($Release -and -not $AllowUnsigned) {
    Stop-Build ("发布态打包需要签名私钥：环境变量 TAURI_SIGNING_PRIVATE_KEY（+ 可选 " +
        "TAURI_SIGNING_PRIVATE_KEY_PASSWORD）。`n" +
        "  私钥只能来自 CI secrets 或本机安全位置，不要写进仓库。`n" +
        "  只做本地打包验证请加 -AllowUnsigned（产物不能用于更新）。") 2
} else {
    Write-Host '  [警告] 未提供签名私钥：本次产物没有 .sig，不能用于自动更新。' -ForegroundColor Yellow
    $unsignedOverlay = Join-Path ([System.IO.Path]::GetTempPath()) 'freehand-unsigned.conf.json'
    '{"bundle":{"createUpdaterArtifacts":false}}' | Set-Content -LiteralPath $unsignedOverlay -Encoding utf8
    $configFiles.Add($unsignedOverlay)
}

# 5. 打包：需要 tauri CLI（cargo-tauri）。
Write-Step '检查 tauri CLI'
$tauriProbe = Invoke-DevShell $arch 'cargo tauri --version' -Capture
if ($tauriProbe.ExitCode -ne 0) {
    Stop-Build ("找不到 tauri CLI。安装：`n" +
        "  cargo install tauri-cli --version '^2' --locked`n" +
        "（在已注入 MSVC 环境、CARGO_HOME=$CargoHome 的终端里执行一次即可）") 2
}
Write-Host ("  " + ($tauriProbe.Output -join ' ')) -ForegroundColor DarkGray

Write-Step '打包（cargo tauri build）'
$bundleArgs = [System.Collections.Generic.List[string]]::new()
$bundleArgs.Add('cargo')
$bundleArgs.Add('tauri')
$bundleArgs.Add('build')
if ($Target -ne $hostTriple) { $bundleArgs.Add('--target'); $bundleArgs.Add($Target) }
foreach ($config in $configFiles) { $bundleArgs.Add('--config'); $bundleArgs.Add($config) }
if ($Bundles.Count -gt 0) { $bundleArgs.Add('--bundles'); $bundleArgs.Add(($Bundles -join ',')) }

Push-Location (Join-Path $Root 'src-tauri')
try {
    Invoke-DevShell $arch ($bundleArgs -join ' ')
} finally {
    Pop-Location
}

# 6. 报告产物位置。`env.ps1` 会把 CARGO_TARGET_DIR 指到 Medium 树（工作区的 Low 完整性标签会让产物继承 Low IL，
# 于是所有真跑 bash 的测试都失败），所以先看它，再回落到仓库内/desktop 内的默认位置。
$targetRoots = @(
    $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR }),
    (Join-Path $Root 'src-tauri/target')
) | Where-Object { $_ }
$bundleDir = $targetRoots | ForEach-Object {
    if ($Target -ne $hostTriple) { Join-Path $_ "$Target/release/bundle" } else { Join-Path $_ 'release/bundle' }
} | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (-not $bundleDir) {
    $bundleDir = if ($Target -ne $hostTriple) {
        Join-Path $Root "src-tauri/target/$Target/release/bundle"
    } else {
        Join-Path $Root 'src-tauri/target/release/bundle'
    }
}

Write-Step '产物'
if (Test-Path -LiteralPath $bundleDir) {
    Get-ChildItem -LiteralPath $bundleDir -Recurse -File |
        Where-Object { $_.Extension -in '.exe', '.msi', '.dmg', '.deb', '.AppImage', '.rpm', '.sig' } |
        Select-Object @{ n = '文件'; e = { $_.FullName.Substring($bundleDir.Length + 1) } },
                      @{ n = '大小(MB)'; e = { [math]::Round($_.Length / 1MB, 2) } } |
        Format-Table -AutoSize
    Write-Host "  目录：$bundleDir" -ForegroundColor Green
} else {
    Write-Host "  [警告] 没找到 bundle 目录：$bundleDir" -ForegroundColor Yellow
}

Write-Host ''
if ($Release -and -not $env:TAURI_SIGNING_PRIVATE_KEY) {
    Write-Host '完成（unsigned 本地包，无 .sig，不可用于更新）。' -ForegroundColor Yellow
} else {
    Write-Host '完成。' -ForegroundColor Green
}
