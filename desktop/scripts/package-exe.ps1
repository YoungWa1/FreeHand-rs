#requires -Version 7.1
<#
.SYNOPSIS
    打包 Windows exe 安装包。**版本号默认跟随上游基准**（当前 0.1.3），不自动递增。

.DESCRIPTION
    版本号口径（与需求一致）：0.1.0 → 0.1.1 → … → 0.1.999 → 0.2.0 → … → 0.999.999。
    重构对齐期间版本号必须等于上游基准（UPSTREAM.lock / freehand-core::VERSION），因此默认沿用当前值；
    只有显式 `-Bump` 才递增，到 0.999.999 之后拒绝继续递增（这个脚本不会擅自进位到 1.0.0）。

    版本号有两个真源，必须一致，本脚本同时改：
      * src-tauri/tauri.conf.json 的 "version"（Tauri 打包与安装包文件名的来源）
      * src-tauri/Cargo.toml 的 [package] version（exe 文件属性；tauri-build 会校验）
    都不写死格式，只用正则替换那一行，其余字节原样保留（diff 只有一行）。

    打包走 scripts/build-desktop.ps1 -Bundle：MSVC 环境、CARGO_HOME、TEMP 重定向都由它处理，
    本脚本不重复那套环境逻辑。默认只出 NSIS（用户要的 <产品名>_<版本>_x64-setup.exe），
    不合并 tauri.release.conf.json，所以不需要签名私钥、不产出 .sig。

    产物：src-tauri/target/release/bundle/<bundle>/ 下的安装包，复制一份到 dist/installer/，
    并在同目录写 version.json（版本、文件名、SHA256、字节数、构建时间），便于交付与追溯。

.EXAMPLE
    pwsh -File scripts/package-exe.ps1
    用上游基准版本（当前 0.1.3）编译并产出 dist/installer/FreeHand_0.1.3_x64-setup.exe。

.EXAMPLE
    pwsh -File scripts/package-exe.ps1 -DryRun
    只打印“会变成哪个版本”，不改文件、不打包。

.EXAMPLE
    pwsh -File scripts/package-exe.ps1 -Bump
    显式递增小版本（例如 0.1.3 → 0.1.4）；只有脱离上游基准连续出包时才需要。

.EXAMPLE
    pwsh -File scripts/package-exe.ps1 -NoBump
    兼容旧调用：等同于默认的“沿用当前版本”。

.EXAMPLE
    pwsh -File scripts/package-exe.ps1 -Bundle msi
    MSI 需要 WiX；本机默认走 nsis。
#>
[CmdletBinding()]
param(
    # 安装包类型：nsis 产出 .exe setup（默认，用户要的“exe 安装包”）；msi 需要 WiX。
    [ValidateSet('nsis', 'msi')]
    [string]$Bundle = 'nsis',

    # 生成方式：auto 优先官方 tauri bundler（工具缓存齐全时），否则用本机 NSIS 编译器离线产出。
    [ValidateSet('auto', 'tauri', 'makensis')]
    [string]$Method = 'auto',

    # 递增小版本号。**默认不递增**：版本号跟随上游基准（当前 0.1.3），打包脚本不得自行偏离，
    # 否则产物版本与 UPSTREAM.lock / freehand-core::VERSION 对不上。需要连续出包时显式加 -Bump。
    [switch]$Bump,

    # 兼容旧用法：-NoBump 等同于默认行为（保留开关，避免既有调用方失败）。
    [switch]$NoBump,

    # 只计算下一个版本号并打印，不写文件、不打包。
    [switch]$DryRun,

    # 跳过编译，直接打 bundle（已手工 cargo build 过时用）。
    [switch]$SkipBuild,

    # 跳过 Rust 后端编译，直接用 target\release\freehand.exe（已手工构建过时用）。
    [switch]$SkipBackendBuild,

    # 跳过发布门禁（fmt / clippy -D warnings / 全量测试）。默认必须通过才允许打包。
    [switch]$SkipGates,

    # 用旧的 Python sidecar 当后端（M7 之前的做法）。默认不用；留这个开关只为对比两种后端。
    [switch]$LegacySidecar,

    # 安装包归档目录；默认 dist/installer。
    [string]$OutputDir = '',

    # 产品/安装包版本（可四段，如 0.1.4.1）。Cargo/Tauri 的 semver 仍保持三段，只覆盖产物命名、
    # NSIS DisplayVersion/文件版本和 version.json；为空时等于 semver 版本。
    [string]$ProductVersion = ''
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

# The repo-level environment discovery (cargo/rustup/PATH/TMP/NSIS/Python). Respects values already set, so a caller
# that exported its own still wins; without this the script only worked when the shell had been prepared by hand.
$repoEnv = Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) 'env.ps1'
if (Test-Path -LiteralPath $repoEnv) { . $repoEnv -Quiet }

$Desktop = Split-Path -Parent $PSScriptRoot          # desktop/
$TauriDir = Join-Path $Desktop 'src-tauri'
$TauriConf = Join-Path $TauriDir 'tauri.conf.json'
$CargoToml = Join-Path $TauriDir 'Cargo.toml'
$BuildScript = Join-Path $PSScriptRoot 'build-desktop.ps1'
if (-not $OutputDir) { $OutputDir = Join-Path $Desktop '..\dist\installer' }
$OutputDir = [System.IO.Path]::GetFullPath($OutputDir)

function Write-Step([string]$Text) {
    Write-Host ''
    Write-Host "==> $Text" -ForegroundColor Cyan
}

function Stop-Package([string]$Text, [int]$Code = 1) {
    Write-Host ''
    Write-Host "[失败] $Text" -ForegroundColor Red
    exit $Code
}

# --------------------------------------------------------------------------------------------------- #
# 0. 发布门禁（默认硬前置）：fmt / clippy -D warnings / 全量测试。任何一项失败即停止打包，避免把未收尾的
#    工作区（例如 0.1.5.42 的 fmt/clippy/test 三门齐红）打进安装包。已手工验证过时加 -SkipGates。
if (-not $SkipGates) {
    $gateVsDevCmd = 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\Tools\VsDevCmd.bat'
    if (-not (Test-Path -LiteralPath $gateVsDevCmd)) { Stop-Package "找不到 VsDevCmd.bat：$gateVsDevCmd" 2 }
    # Medium 树的工具链优先（与 env.ps1 同序）：Low IL 树（E:\Agent\.cargo-home）启动的测试进程会以 0xC0000022 失败。
    $gateMediumHome = Join-Path $env:LOCALAPPDATA 'rust-env\cargo-home'
    $gateCargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME }
        elseif (Test-Path -LiteralPath (Join-Path $gateMediumHome 'bin\cargo.exe')) { $gateMediumHome }
        else { 'E:\Agent\.cargo-home' }
    $gateRepoRoot = Split-Path -Parent $Desktop
    function Invoke-ReleaseGate([string]$Label, [string]$CargoArgs) {
        Write-Step "发布门禁：$Label（cargo $CargoArgs）"
        $gateLine = 'call "{0}" -arch=x64 -no_logo >nul 2>nul && set "CARGO_HOME={1}" && cd /d "{2}" && cargo {3}' -f $gateVsDevCmd, $gateCargoHome, $gateRepoRoot, $CargoArgs
        cmd /c $gateLine
        if ($LASTEXITCODE -ne 0) {
            Stop-Package "发布门禁失败：$Label（exit $LASTEXITCODE）。修复后重试；确已手工验证时加 -SkipGates。" 3
        }
    }
    Invoke-ReleaseGate '格式' 'fmt --all -- --check'
    Invoke-ReleaseGate 'clippy -D warnings' 'clippy --workspace --all-targets -- -D warnings'
    Invoke-ReleaseGate '全量测试' 'test --workspace --no-fail-fast'
}

# --------------------------------------------------------------------------------------------------- #
# 1. 读版本号（tauri.conf.json 为准，同时核对 Cargo.toml）
Write-Step '读取当前版本'
foreach ($file in @($TauriConf, $CargoToml)) {
    if (-not (Test-Path -LiteralPath $file)) { Stop-Package "缺少文件：$file" 2 }
}

$confText = [System.IO.File]::ReadAllText($TauriConf)
$cargoText = [System.IO.File]::ReadAllText($CargoToml)

$confMatch = [regex]::Match($confText, '"version"\s*:\s*"(?<v>\d+\.\d+\.\d+)"')
if (-not $confMatch.Success) { Stop-Package "tauri.conf.json 里找不到 \"version\": \"x.y.z\"" 2 }
$cargoMatch = [regex]::Match($cargoText, '(?m)^version\s*=\s*"(?<v>\d+\.\d+\.\d+)"\s*$')
if (-not $cargoMatch.Success) { Stop-Package "Cargo.toml 的 [package] 段里找不到 version = \"x.y.z\"" 2 }

$current = $confMatch.Groups['v'].Value
$cargoVersion = $cargoMatch.Groups['v'].Value
if ($current -ne $cargoVersion) {
    Write-Host "  [警告] 两个真源不一致：tauri.conf.json=$current，Cargo.toml=$cargoVersion" -ForegroundColor Yellow
    Write-Host "  以 tauri.conf.json 为准，本次会把 Cargo.toml 同步成同一个版本。" -ForegroundColor Yellow
} else {
    Write-Host "  当前版本：$current" -ForegroundColor Green
}

# --------------------------------------------------------------------------------------------------- #
# 2. 计算下一个版本号。口径：0.1.0 → 0.1.999 → 0.2.0 → … → 0.999.999 封顶。
function Get-NextVersion([string]$Version) {
    $parts = $Version.Split('.')
    if ($parts.Count -ne 3) { throw "版本号不是三段式：$Version" }
    $major = [int]$parts[0]
    $minor = [int]$parts[1]
    $patch = [int]$parts[2]

    if ($major -ne 0) { throw "版本号已越过 0.x 区间（$Version）；该序列上限是 0.999.999，需人工决定下一步。" }
    if ($minor -lt 0 -or $minor -gt 999 -or $patch -lt 0 -or $patch -gt 999) {
        throw "版本号超出 0.0.0–0.999.999：$Version"
    }
    if ($minor -eq 999 -and $patch -eq 999) {
        throw "已达序列上限 0.999.999；不能继续自动递增，请人工决定下一个版本号。"
    }

    $patch++
    if ($patch -gt 999) {
        $patch = 0
        $minor++
    }
    return '{0}.{1}.{2}' -f $major, $minor, $patch
}

$next = $current
if ($Bump -and -not $NoBump) {
    try {
        $next = Get-NextVersion $current
    } catch {
        Stop-Package $_.Exception.Message 3
    }
    Write-Step "递增版本：$current -> $next"
} else {
    Write-Step "不递增，沿用上游基准版本：$next"
}

$product = if ($ProductVersion) { $ProductVersion } else { $next }
if ($product -notmatch '^\d+\.\d+\.\d+(\.\d+)?$') {
    Stop-Package "产品版本必须是三段或四段数字：$product" 3
}
if ($product -ne $next) {
    Write-Step "产品版本：$product（Cargo/Tauri semver 仍为 $next）"
}

if ($DryRun) {
    Write-Host "  当前 $current，下次打包会是 $next（-DryRun：未写文件、未打包）。" -ForegroundColor Green
    exit 0
}

# --------------------------------------------------------------------------------------------------- #
# 3. 写回两个真源。只替换那一行，文件其余字节不动，保证 diff 能一眼看完。
function Set-JsonVersion([string]$Text, [string]$From, [string]$To) {
    [regex]::Replace($Text, '"version"\s*:\s*"' + [regex]::Escape($From) + '"', '"version": "' + $To + '"', 1)
}

function Set-CargoVersion([string]$Text, [string]$From, [string]$To) {
    [regex]::Replace($Text, '(?m)^version\s*=\s*"' + [regex]::Escape($From) + '"\s*$', 'version = "' + $To + '"', 1)
}

if ($next -ne $current) {
    Write-Step '写入版本号'
    $newConf = Set-JsonVersion $confText $current $next
    $newCargo = Set-CargoVersion $cargoText $current $next

    [System.IO.File]::WriteAllText($TauriConf, $newConf, (New-Object System.Text.UTF8Encoding $false))
    [System.IO.File]::WriteAllText($CargoToml, $newCargo, (New-Object System.Text.UTF8Encoding $false))

    # 回读校验：JSON 必须仍可解析，且两个文件里的版本都等于目标值。
    $check = Get-Content -LiteralPath $TauriConf -Raw | ConvertFrom-Json
    if ($check.version -ne $next) { Stop-Package "tauri.conf.json 回读版本是 $($check.version)，不是 $next" 4 }
    $cargoBack = [regex]::Match([System.IO.File]::ReadAllText($CargoToml),
        '(?m)^version\s*=\s*"(?<v>\d+\.\d+\.\d+)"\s*$').Groups['v'].Value
    if ($cargoBack -ne $next) { Stop-Package "Cargo.toml 回读版本是 $cargoBack，不是 $next" 4 }
    Write-Host "  tauri.conf.json / Cargo.toml -> $next" -ForegroundColor Green
}
# 3b. APP_VERSION in freehand-core is the release version the About panel shows ("Freehand 0.1.5.23") and what the
# desktop "Check for Updates" compares against. Keep it on the product version for every package.
$coreLib = Join-Path (Split-Path -Parent $Desktop) 'crates\freehand-core\src\lib.rs'
if (Test-Path -LiteralPath $coreLib) {
    $coreText = [System.IO.File]::ReadAllText($coreLib)
    $appPattern = '(?m)^pub const APP_VERSION: &str = "[^"]*";$'
    if (-not [regex]::IsMatch($coreText, $appPattern)) { Stop-Package "freehand-core/src/lib.rs 里找不到 APP_VERSION" 4 }
    $newCore = [regex]::Replace($coreText, $appPattern, 'pub const APP_VERSION: &str = "' + $product + '";', 1)
    if ($newCore -ne $coreText) {
        [System.IO.File]::WriteAllText($coreLib, $newCore, (New-Object System.Text.UTF8Encoding $false))
        Write-Host "  freehand-core APP_VERSION -> $product" -ForegroundColor Green
    }
}


# --------------------------------------------------------------------------------------------------- #
# 4. 打包。两条路：
#    * tauri：官方 bundler，产物最完整；但它会去 GitHub release 下载 nsis-3.13.zip 与
#      nsis_tauri_utils.zip —— 本机到 release 资产不通时直接失败。
#    * makensis：用本机 NSIS 编译器 + src-tauri/nsis/installer.nsi 离线产出同样的 setup.exe。
Write-Step "打包（$Bundle / $Method）"
if (-not (Test-Path -LiteralPath $BuildScript)) { Stop-Package "缺少打包脚本：$BuildScript" 2 }

$tauriTools = Join-Path $env:LOCALAPPDATA 'tauri'
$pluginTargets = @('x86-unicode', 'x86-ansi', 'amd64-unicode')

function Test-TauriBundlerCache {
    $nsisExe = Join-Path $tauriTools 'NSIS-3.13\makensis.exe'
    if (-not (Test-Path -LiteralPath $nsisExe)) { return $false }
    foreach ($t in $pluginTargets) {
        $dll = Join-Path $tauriTools ("NSIS-plugins\nsis_tauri_utils-0.6.1\Plugins\$t\nsis_tauri_utils.dll")
        if (-not (Test-Path -LiteralPath $dll)) { return $false }
    }
    if (-not (Test-Path -LiteralPath (Join-Path $tauriTools 'MicrosoftEdgeWebview2Setup.exe'))) { return $false }
    return $true
}

function Resolve-Makensis {
    # `env.ps1` already points NSIS_PATH at whatever this machine has; these candidates are the fallback for a caller
    # that skipped it, so packaging no longer needs a hand-exported NSIS_PATH.
    foreach ($candidate in @(
            $(if ($env:NSIS_PATH) { Join-Path $env:NSIS_PATH 'makensis.exe' }),
            'E:\Agent\.tmp-build\nsis\nsis-3.13\makensis.exe',
            (Join-Path $tauriTools 'NSIS\makensis.exe'),
            (Join-Path $tauriTools 'NSIS-3.13\makensis.exe'))) {
        if ($candidate -and (Test-Path -LiteralPath $candidate)) { return $candidate }
    }
    $onPath = Get-Command makensis.exe -ErrorAction SilentlyContinue
    if ($onPath) { return $onPath.Source }
    return $null
}

$effective = $Method
if ($effective -eq 'auto') {
    $effective = if (Test-TauriBundlerCache) { 'tauri' } else { 'makensis' }
    Write-Host "  自动选择：$effective" -ForegroundColor DarkGray
}

$repoRoot = Split-Path -Parent $Desktop
# 这是 cargo workspace，target 目录在仓库根（除非单独设了 target-dir）；`env.ps1` 把 CARGO_TARGET_DIR 指到 Medium
# 树（工作区的 Low 完整性标签会让产物继承 Low IL）。三个候选都认，按时间取最新。
$releaseCandidates = @(
    $(if ($env:CARGO_TARGET_DIR) { Join-Path $env:CARGO_TARGET_DIR 'release' }),
    (Join-Path $repoRoot 'target\release'),
    (Join-Path $TauriDir 'target\release')
) | Where-Object { $_ }
$releaseDir = $releaseCandidates |
    Where-Object { Test-Path -LiteralPath (Join-Path $_ 'freehand-desktop.exe') } |
    Sort-Object { (Get-Item -LiteralPath (Join-Path $_ 'freehand-desktop.exe')).LastWriteTime } -Descending |
    Select-Object -First 1
if (-not $releaseDir) { $releaseDir = $releaseCandidates[0] }
# The installer ships the backend that the shell looks for beside itself: `freehand.exe` next to the shell.
#
# Until M7 that file was the PyInstaller-frozen Python sidecar, which meant every backend change needed a refreeze
# before packaging. It is now the Rust command line built from this workspace, so packaging and the backend come
# from the same commit. The old sidecar path is kept only as an explicit opt-out (`-LegacySidecar`) for
# comparing the two, and it says loudly that it did so.
# Build the backend from this commit. Shipping a `freehand.exe` built from some other checkout is the failure mode
# this project has already hit once with the frozen sidecar; building it here means packaging and backend agree.
if (-not $LegacySidecar -and -not $SkipBackendBuild) {
    $vsDevCmd = 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\Tools\VsDevCmd.bat'
    if (-not (Test-Path -LiteralPath $vsDevCmd)) { Stop-Package "找不到 VsDevCmd.bat：$vsDevCmd" 2 }
    $mediumHome = Join-Path $env:LOCALAPPDATA 'rust-env\cargo-home'
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME }
        elseif (Test-Path -LiteralPath (Join-Path $mediumHome 'bin\cargo.exe')) { $mediumHome }
        else { 'E:\Agent\.cargo-home' }
    Write-Step '编译 Rust 后端（cargo build --release -p freehand-cli -p freehand-extras）'
    $backendLine = 'call "{0}" -arch=x64 -no_logo >nul 2>nul && set "CARGO_HOME={1}" && cd /d "{2}" && cargo build --release -p freehand-cli -p freehand-extras' -f $vsDevCmd, $cargoHome, $repoRoot
    cmd /c $backendLine
    if ($LASTEXITCODE -ne 0) { Stop-Package "后端编译失败（exit $LASTEXITCODE）" 2 }
}

# `env.ps1` sends builds to CARGO_TARGET_DIR (the checkout is a Low-integrity tree on this machine). Take the backend
# from the directory the build just wrote to, not from a stale `target\release` left in the checkout: that mistake
# shipped a 14:28 backend inside a 17:35 installer once already (ledger 191).
$targetRoot = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repoRoot 'target' }
$rustBackend = Join-Path $targetRoot 'release\freehand.exe'
# Not $legacySidecar: PowerShell variable names are case-insensitive, so that would overwrite the switch above.
$oldSidecar = Get-ChildItem -LiteralPath (Join-Path $TauriDir 'binaries') -Filter 'freehand-*.exe' -File -ErrorAction SilentlyContinue |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1

if ($LegacySidecar) {
    if (-not $oldSidecar) { Stop-Package "指定了 -LegacySidecar，但 src-tauri\binaries 下没有 freehand-*.exe" 2 }
    Copy-Item -LiteralPath $oldSidecar.FullName -Destination (Join-Path $releaseDir 'freehand.exe') -Force
    Write-Host ("  backend: 旧 Python sidecar {0} ({1:N2} MB) —— 这是刻意选择，不是默认路径" -f $oldSidecar.Name, ($oldSidecar.Length / 1MB))
} elseif (Test-Path -LiteralPath $rustBackend) {
    # When packaging from this workspace the release directory *is* target\release, so the backend is already in
    # place; copying it onto itself fails and, worse, invites "fixing" it by deleting the source.
    $backendTarget = Join-Path $releaseDir 'freehand.exe'
    if ([System.IO.Path]::GetFullPath($backendTarget) -eq [System.IO.Path]::GetFullPath($rustBackend)) {
        Write-Step ("backend 已在位：Rust freehand.exe ({0:N2} MB)" -f ((Get-Item -LiteralPath $rustBackend).Length / 1MB))
    } else {
        Copy-Item -LiteralPath $rustBackend -Destination $backendTarget -Force
        Write-Step ("backend <- Rust freehand.exe ({0:N2} MB)" -f ((Get-Item -LiteralPath $rustBackend).Length / 1MB))
    }
} else {
    Stop-Package "缺少 Rust 后端：$rustBackend。先跑 cargo build --release -p freehand-cli，或用 -SkipBackendBuild 让脚本代跑" 2
}

# The optional productization layer (`freehand-rs`: --setup wizard, approval gate, routing pool). It wraps the
# core `freehand.exe` beside it; when absent the installer is still complete, but a packaged build must not ship
# half of it silently, so a missing binary stops the package.
$rustExtras = Join-Path $targetRoot 'release\freehand-rs.exe'
if ($SkipBuild -and -not (Test-Path -LiteralPath $rustExtras)) {
    if (-not (Test-Path -LiteralPath (Join-Path $releaseDir 'freehand-rs.exe'))) {
        Stop-Package "缺少可选层 freehand-rs.exe：$rustExtras（去掉 -SkipBackendBuild 让脚本代编）" 2
    }
} elseif (Test-Path -LiteralPath $rustExtras) {
    $extrasTarget = Join-Path $releaseDir 'freehand-rs.exe'
    if ([System.IO.Path]::GetFullPath($extrasTarget) -eq [System.IO.Path]::GetFullPath($rustExtras)) {
        Write-Step ("extras 已在位：Rust freehand-rs.exe ({0:N2} MB)" -f ((Get-Item -LiteralPath $rustExtras).Length / 1MB))
    } else {
        Copy-Item -LiteralPath $rustExtras -Destination $extrasTarget -Force
        Write-Step ("extras <- Rust freehand-rs.exe ({0:N2} MB)" -f ((Get-Item -LiteralPath $rustExtras).Length / 1MB))
    }
} else {
    Stop-Package "缺少可选层 freehand-rs.exe：$rustExtras（先 cargo build --release -p freehand-extras，或去掉 -SkipBackendBuild）" 2
}

# The page itself. `hub::default_web_dir()` and `cli::web::web_dir()` both look for `web` **beside the backend
# executable**, which is the only place that survives being installed on someone else's machine: the other
# candidate is `env!("CARGO_MANIFEST_DIR")/../freehand-server/web`, a path baked in at compile time that points at
# the machine that built the package. Shipping the backend without this directory is what made every 0.1.5 installer
# open a window whose only content was `GET_DENIED` ("Open Freehand with the address `freehand web` printed; this
# one carries no sign-in."): the server had no static files, so `/` fell through to the authorisation branch and
# answered 403 in plain text. Staged here, next to the backend, because the NSIS script copies `${srcdir}\web`.
$webSource = Join-Path $repoRoot 'crates\freehand-server\web'
if (-not (Test-Path -LiteralPath $webSource)) { Stop-Package "缺少页面目录：$webSource" 6 }
$webTarget = Join-Path $releaseDir 'web'
if ([System.IO.Path]::GetFullPath($webTarget) -eq [System.IO.Path]::GetFullPath($webSource)) {
    Write-Step ("页面已在位：web/ ({0} 个文件)" -f (Get-ChildItem -LiteralPath $webSource -Recurse -File).Count)
} else {
    if (Test-Path -LiteralPath $webTarget) { Remove-Item -LiteralPath $webTarget -Recurse -Force }
    Copy-Item -LiteralPath $webSource -Destination $webTarget -Recurse -Force
    Write-Step ("页面 <- crates\freehand-server\web ({0} 个文件，{1:N2} MB)" -f `
        (Get-ChildItem -LiteralPath $webTarget -Recurse -File).Count, `
        ((Get-ChildItem -LiteralPath $webTarget -Recurse -File | Measure-Object Length -Sum).Sum / 1MB))
}

$outBundleDir = Join-Path $releaseDir ('bundle\' + $(if ($Bundle -eq 'nsis') { 'nsis' } else { 'msi' }))

if ($effective -eq 'tauri') {
    $buildArgs = @{ Bundle = $true; Bundles = @($Bundle) }
    if ($SkipBuild) { $buildArgs['NoBuild'] = $true }
    & $BuildScript @buildArgs
    if ($LASTEXITCODE -ne 0) { Stop-Package "打包失败（build-desktop.ps1 退出码 $LASTEXITCODE）" $LASTEXITCODE }
} else {
    if ($Bundle -ne 'nsis') {
        Stop-Package "-Method makensis 只支持 -Bundle nsis（MSI 需要 WiX，离线不可用）" 2
    }
    $makensis = Resolve-Makensis
    if (-not $makensis) {
        Stop-Package ("找不到 makensis.exe。装 NSIS 3.x 后重试，或设 NSIS_PATH 指向 NSIS 安装目录。`n" +
            "  （官方 bundler 路径需要联网下载工具链，见 -Method tauri）") 2
    }
    $script = Join-Path $TauriDir 'nsis\installer.nsi'
    if (-not (Test-Path -LiteralPath $script)) { Stop-Package "缺少 NSIS 脚本：$script" 2 }

    if (-not $SkipBuild) {
        Write-Step '编译（cargo build --release）'
        # desktop/build.ps1 才带 Action 参数与 TEMP 重定向（链接器必须在工作区内的 TEMP 工作）。
        $cargoScript = Join-Path $Desktop 'build.ps1'
        if (-not (Test-Path -LiteralPath $cargoScript)) { Stop-Package "缺少编译脚本：$cargoScript" 2 }
        & $cargoScript build --release
        if ($LASTEXITCODE -ne 0) { Stop-Package "编译失败（build.ps1 退出码 $LASTEXITCODE）" $LASTEXITCODE }
    }
    foreach ($file in @('freehand-desktop.exe', 'freehand.exe', 'freehand-rs.exe')) {
        if (-not (Test-Path -LiteralPath (Join-Path $releaseDir $file))) {
            Stop-Package "缺少打包输入：$releaseDir\$file" 6
        }
    }
    # A missing page directory must fail the build, not produce an installer whose window can only show a 403.
    if (-not (Test-Path -LiteralPath (Join-Path $releaseDir 'web\index.html'))) {
        Stop-Package "缺少打包输入：$releaseDir\web\index.html（前端页面没暂存成功）" 6
    }
    New-Item -ItemType Directory -Force -Path $outBundleDir | Out-Null
    $outFile = Join-Path $outBundleDir ("FreeHand_{0}_x64-setup.exe" -f $product)
    $icon = Join-Path $TauriDir 'icons\icon.ico'

    Write-Step '打包（makensis）'
    $vier = if ($product.Split('.').Count -eq 3) { "$product.0" } else { $product }
    & $makensis '-INPUTCHARSET' 'UTF8' "/Dsrcdir=$releaseDir" "/Doutfile=$outFile" "/Dversion=$product" "/Dvier=$vier" "/Dicon=$icon" $script
    if ($LASTEXITCODE -ne 0) { Stop-Package "makensis 失败（退出码 $LASTEXITCODE）" $LASTEXITCODE }
    if (-not (Test-Path -LiteralPath $outFile)) { Stop-Package "makensis 报成功但没有产物：$outFile" 5 }
}

# --------------------------------------------------------------------------------------------------- #
# 5. 收集产物：安装包 + version.json 记录。
Write-Step '归档产物'
$bundleDir = $outBundleDir
if (-not (Test-Path -LiteralPath $bundleDir)) {
    Stop-Package "打包报告成功，但没找到安装包目录：$bundleDir" 5
}

$installer = Get-ChildItem -LiteralPath $bundleDir -File |
    Where-Object { $_.Extension -eq '.exe' -or $_.Extension -eq '.msi' } |
    Sort-Object LastWriteTime -Descending |
    Select-Object -First 1
if (-not $installer) { Stop-Package "安装包目录里没有 .exe/.msi：$bundleDir" 5 }

New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$target = Join-Path $OutputDir $installer.Name
Copy-Item -LiteralPath $installer.FullName -Destination $target -Force

$sha = (Get-FileHash -LiteralPath $target -Algorithm SHA256).Hash.ToLowerInvariant()
$record = [ordered]@{
    version    = $product
    code_version = $next
    product    = 'FreeHand'
    bundle     = $Bundle
    file       = $installer.Name
    bytes      = (Get-Item -LiteralPath $target).Length
    sha256     = $sha
    built_at   = (Get-Date).ToString('yyyy-MM-ddTHH:mm:sszzz')
    source     = $installer.FullName
}
$recordPath = Join-Path $OutputDir 'version.json'
$record | ConvertTo-Json -Depth 3 | Set-Content -LiteralPath $recordPath -Encoding utf8

Write-Host ''
Write-Host "安装包：$target" -ForegroundColor Green
Write-Host "版本  ：$next" -ForegroundColor Green
Write-Host "大小  ：$([math]::Round($record.bytes / 1MB, 2)) MB   SHA256：$sha" -ForegroundColor Green
Write-Host "记录  ：$recordPath" -ForegroundColor Green
Write-Host ''
if ($next -ne $current) {
    Write-Host "版本号已改为 $next；提交前记得把 tauri.conf.json 与 Cargo.toml 一起带上。" -ForegroundColor Yellow
} else {
    Write-Host "版本号保持上游基准 $next（未递增）。" -ForegroundColor Yellow
}
exit 0
