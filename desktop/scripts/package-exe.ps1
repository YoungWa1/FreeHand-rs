#requires -Version 7.1
<#
.SYNOPSIS
    打包 Windows exe 安装包（Electron 壳 + Rust 统一运行时）。

.DESCRIPTION
    两段式：cargo 编译统一运行时 `freehand-rs.exe`，electron-builder 产出解包后的 Electron 应用，
    再把两者与 `crates\freehand-server\web` 页面临时拼成 `stage\electron\`，最后由本机 NSIS
    (`desktop\installer.nsi`) 产出 `dist\installer\FreeHand_<ProductVersion>_x64-setup.exe` 与 `version.json`。

    版本号：
      * `desktop\package.json` 的 `version` 是 semver（Electron/electron-builder 用，x.y.z）；
      * `freehandProductVersion` 是四段产品版本（0.1.6.11）；`-ProductVersion` 写入它并同步
        `crates\freehand-core\src\lib.rs` 的 APP_VERSION（运行时 `--version` 与更新比较都用这个值）。

.EXAMPLE
    pwsh -File desktop\scripts\package-exe.ps1 -ProductVersion 0.1.6.12
    pwsh -File desktop\scripts\package-exe.ps1 -ProductVersion 0.1.6.12 -SignPfx C:\certs\release.pfx -TimestampUrl http://timestamp.digicert.com
    pwsh -File desktop\scripts\package-exe.ps1 -ProductVersion 0.1.6.12 -SignCertThumbprint <40位sha1> -RequireSigning
#>
[CmdletBinding()]
param(
    [ValidateSet('nsis', 'msi')]
    [string]$Bundle = 'nsis',

    [switch]$Bump,
    [switch]$DryRun,
    [string]$ProductVersion = '',
    [string]$OutputDir = '',
    # 发布用更新验签公钥（ed25519，32 字节 hex）：写入 desktop\src\updates.ts 的 RELEASE_UPDATE_PUBKEY_HEX。
    [string]$UpdatePubkey = '',
    # 可选 Authenticode 代码签名：-SignPfx <pfx 路径> 或 -SignCertThumbprint <证书 SHA1 指纹> 二选一。
    # PFX 密码可用 -SignPfxPassword 或 $env:FREEHAND_SIGN_PFX_PASSWORD；未提供证书时保持无签名打包并打印警告；
    # -RequireSigning 时无证书/无 signtool 直接失败。
    [string]$SignPfx = '',
    [string]$SignPfxPassword = '',
    [string]$SignCertThumbprint = '',
    [string]$TimestampUrl = 'http://timestamp.digicert.com',
    [switch]$RequireSigning,
    [switch]$SkipGates,
    [switch]$SkipBackendBuild,
    [switch]$SkipBuild,
    [switch]$SkipNpmInstall
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

$Desktop = Split-Path -Parent $PSScriptRoot
$Root = Split-Path -Parent $Desktop
$AgentRoot = Split-Path -Parent $Root
$repoEnv = Join-Path $Root 'env.ps1'
if (Test-Path -LiteralPath $repoEnv) { . $repoEnv -Quiet }
if (-not $OutputDir) { $OutputDir = Join-Path $Root 'dist\installer' }
$OutputDir = [System.IO.Path]::GetFullPath($OutputDir)
$PackageJson = Join-Path $Desktop 'package.json'
$InstallerNsi = Join-Path $Desktop 'installer.nsi'
$BuildScript = Join-Path $PSScriptRoot 'build-desktop.ps1'

function Write-Step([string]$Text) {
    Write-Host ''
    Write-Host "==> $Text" -ForegroundColor Cyan
}
function Stop-Package([string]$Text, [int]$Code = 1) {
    Write-Host ''
    Write-Host "[失败] $Text" -ForegroundColor Red
    exit $Code
}
function Invoke-Checked([string]$What, [scriptblock]$Block) {
    Write-Host "  > $What" -ForegroundColor DarkGray
    & $Block
    if ($LASTEXITCODE -ne 0) { Stop-Package "$What 失败（exit $LASTEXITCODE）" 3 }
}

function Resolve-SignTool {
    # 优先 $env:SIGNTOOL（signtool.exe 文件或其所在目录），其次 PATH，最后 Windows SDK 10（取最高版本 x64）。
    if ($env:SIGNTOOL) {
        $override = $env:SIGNTOOL
        if (Test-Path -LiteralPath $override -PathType Leaf) { return (Resolve-Path -LiteralPath $override).Path }
        $fromDir = Join-Path $override 'signtool.exe'
        if (Test-Path -LiteralPath $fromDir -PathType Leaf) { return $fromDir }
        return $null
    }
    $onPath = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($onPath) { return $onPath.Source }
    $sdkRoots = @(
        $(if (${env:ProgramFiles(x86)}) { Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin' }),
        $(if ($env:ProgramFiles) { Join-Path $env:ProgramFiles 'Windows Kits\10\bin' })
    ) | Where-Object { $_ -and (Test-Path -LiteralPath $_) }
    foreach ($sdkRoot in $sdkRoots) {
        $candidate = Get-ChildItem -LiteralPath $sdkRoot -Directory -ErrorAction SilentlyContinue |
            Sort-Object Name -Descending |
            ForEach-Object { Join-Path $_.FullName 'x64\signtool.exe' } |
            Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
            Select-Object -First 1
        if ($candidate) { return $candidate }
    }
    return $null
}

function Invoke-AuthenticodeSign([string]$Path) {
    if (-not $script:SigningRequested) { return }
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { Stop-Package "签名目标不存在：$Path" 6 }
    $signArgs = @('sign', '/fd', 'sha256', '/tr', $script:TimestampUrl, '/td', 'sha256')
    if ($script:SignPfxPath) {
        $signArgs += @('/f', $script:SignPfxPath)
        if ($script:SignPfxSecret) { $signArgs += @('/p', $script:SignPfxSecret) }
    } else {
        $signArgs += @('/sha1', $script:SignThumbprint)
    }
    $signArgs += $Path
    Write-Host "  签名：$(Split-Path $Path -Leaf)（SHA256 + RFC3161 $($script:TimestampUrl)）" -ForegroundColor DarkGray
    & $script:SignTool @signArgs
    if ($LASTEXITCODE -ne 0) { Stop-Package "signtool 签名失败：$Path（exit $LASTEXITCODE）" 7 }
}

if (-not (Test-Path -LiteralPath $PackageJson)) { Stop-Package "缺少 $PackageJson" 2 }
if ($Bundle -ne 'nsis') { Stop-Package "Electron 打包当前只支持 -Bundle nsis（MSI 交给 electron-builder 另行配置）" 2 }

# ---- 1. 版本号 ------------------------------------------------------------------------------------------- //
Write-Step '读取版本'
$pkgText = [System.IO.File]::ReadAllText($PackageJson)
$versionMatch = [regex]::Match($pkgText, '"version"\s*:\s*"(?<v>\d+\.\d+\.\d+)"')
if (-not $versionMatch.Success) { Stop-Package 'package.json 里找不到三段 semver "version"' 2 }
$current = $versionMatch.Groups['v'].Value
$productMatch = [regex]::Match($pkgText, '"freehandProductVersion"\s*:\s*"(?<v>\d+\.\d+\.\d+(?:\.\d+)?)"')
$currentProduct = if ($productMatch.Success) { $productMatch.Groups['v'].Value } else { $current }

function Get-NextVersion([string]$Version) {
    $parts = $Version.Split('.')
    if ($parts.Count -ne 3) { throw "版本号不是三段式：$Version" }
    $major = [int]$parts[0]; $minor = [int]$parts[1]; $patch = [int]$parts[2]
    if ($major -ne 0) { throw "版本号已越过 0.x 区间（$Version）" }
    if ($minor -lt 0 -or $minor -gt 999 -or $patch -lt 0 -or $patch -gt 999) { throw "版本号超出 0.0.0–0.999.999：$Version" }
    if ($minor -eq 999 -and $patch -eq 999) { throw '已达序列上限 0.999.999' }
    $patch++
    if ($patch -gt 999) { $patch = 0; $minor++ }
    return '{0}.{1}.{2}' -f $major, $minor, $patch
}

$next = $current
if ($Bump) {
    try { $next = Get-NextVersion $current } catch { Stop-Package $_.Exception.Message 3 }
}
$product = if ($ProductVersion) { $ProductVersion } elseif ($Bump) { $next } else { $currentProduct }
if ($product -notmatch '^\d+\.\d+\.\d+(\.\d+)?$') {
    Stop-Package "产品版本必须是三段或四段数字：$product（package.json version=$current）" 3
}
Write-Host "  代码版本：$current -> $next；产品版本：$currentProduct -> $product" -ForegroundColor Green
# ---- 1b. 更新验签公钥门禁（总是执行，不受 -SkipGates 影响）--------------------------------------------- //
$UpdatesTs = Join-Path $Desktop 'src\updates.ts'
if (-not (Test-Path -LiteralPath $UpdatesTs)) { Stop-Package "缺少 $UpdatesTs" 2 }
$updatesText = [System.IO.File]::ReadAllText($UpdatesTs)
$devMatch = [regex]::Match($updatesText, 'export const DEVELOPMENT_PUBKEY_HEX = "(?<k>[0-9a-fA-F]{64})";')
$relMatch = [regex]::Match($updatesText, 'export const RELEASE_UPDATE_PUBKEY_HEX = "(?<k>[0-9a-fA-F]*)";')
if (-not $relMatch.Success) { Stop-Package 'desktop\src\updates.ts 里找不到 RELEASE_UPDATE_PUBKEY_HEX 常量' 4 }
$devKey = if ($devMatch.Success) { $devMatch.Groups['k'].Value.ToLowerInvariant() } else { '' }
$releaseKey = $relMatch.Groups['k'].Value.ToLowerInvariant()
if ($UpdatePubkey) {
    $normalized = $UpdatePubkey.Trim().ToLowerInvariant()
    if ($normalized -notmatch '^[0-9a-f]{64}$') { Stop-Package '-UpdatePubkey 必须是 64 位十六进制的 ed25519 公钥（32 字节）' 4 }
    $updatesText = [regex]::Replace($updatesText, '(export const RELEASE_UPDATE_PUBKEY_HEX = ")[0-9a-fA-F]*(";)', '${1}' + $normalized + '${2}', 1)
    [System.IO.File]::WriteAllText($UpdatesTs, $updatesText, (New-Object System.Text.UTF8Encoding $false))
    $releaseKey = $normalized
}
if (-not $releaseKey -or $releaseKey -notmatch '^[0-9a-f]{64}$') {
    Stop-Package '打包态更新公钥 RELEASE_UPDATE_PUBKEY_HEX 为空或不是 32 字节 hex：用 -UpdatePubkey <hex> 写入，或直接改 desktop\src\updates.ts；打包态不允许退回开发占位公钥' 4
}
if ($devKey -and $releaseKey -eq $devKey) {
    Stop-Package '打包态更新公钥不能等于开发占位公钥 DEVELOPMENT_PUBKEY_HEX：请使用独立的发布更新签名密钥对' 4
}
Write-Host '  更新验签公钥：已配置独立发布公钥（≠ 开发占位公钥）' -ForegroundColor Green

# ---- 1c. 可选 Authenticode 代码签名配置（未提供证书时保持无签名，-RequireSigning 强制要求）-------------- //
$script:SigningRequested = $false
$script:SignPfxPath = ''
$script:SignPfxSecret = ''
$script:SignThumbprint = ''
$script:SignTool = ''
$script:TimestampUrl = if ($TimestampUrl) { $TimestampUrl } else { 'http://timestamp.digicert.com' }
if ($SignPfx -and $SignCertThumbprint) {
    Stop-Package '-SignPfx 与 -SignCertThumbprint 只能二选一' 4
}
if ($SignPfx) {
    if (-not (Test-Path -LiteralPath $SignPfx -PathType Leaf)) { Stop-Package "签名证书文件不存在：$SignPfx" 4 }
    $script:SignPfxPath = (Resolve-Path -LiteralPath $SignPfx).Path
    $script:SignPfxSecret = if ($SignPfxPassword) { $SignPfxPassword } elseif ($env:FREEHAND_SIGN_PFX_PASSWORD) { $env:FREEHAND_SIGN_PFX_PASSWORD } else { '' }
    if ($SignPfxPassword) {
        Write-Host '  [警告] -SignPfxPassword 的密码会出现在命令行/进程列表中（并传给 signtool /p）；建议改用环境变量 FREEHAND_SIGN_PFX_PASSWORD 传 PFX 密码' -ForegroundColor Yellow
    }
    $script:SigningRequested = $true
}
if ($SignCertThumbprint) {
    $normalizedThumb = ($SignCertThumbprint -replace '\s', '').ToUpperInvariant()
    if ($normalizedThumb -notmatch '^[0-9A-F]{40}$') { Stop-Package '-SignCertThumbprint 必须是 40 位十六进制 SHA1 证书指纹' 4 }
    $script:SignThumbprint = $normalizedThumb
    $script:SigningRequested = $true
}
if ($RequireSigning -and -not $script:SigningRequested) {
    Stop-Package '-RequireSigning 需要提供 -SignPfx 或 -SignCertThumbprint 代码签名证书' 4
}
if ($script:SigningRequested) {
    if ($script:TimestampUrl -notmatch '^https?://') { Stop-Package "-TimestampUrl 必须是 http(s) URL：$($script:TimestampUrl)" 4 }
    $script:SignTool = Resolve-SignTool
    if (-not $script:SignTool) {
        $hint = if ($env:SIGNTOOL) { "环境变量 SIGNTOOL=$($env:SIGNTOOL) 无效" } else { 'PATH / Windows SDK 10 中未找到 signtool.exe' }
        Stop-Package "已请求 Authenticode 签名但找不到 signtool.exe：$hint（可设置 SIGNTOOL 指向 signtool.exe）" 4
    }
    $target = if ($script:SignPfxPath) { "PFX=$($script:SignPfxPath)" } else { "证书指纹=$($script:SignThumbprint)" }
    Write-Host "  Authenticode 签名：启用（$target，RFC3161 时间戳 $($script:TimestampUrl)，signtool=$($script:SignTool)）" -ForegroundColor Green
} else {
    Write-Host '  [警告] 未提供 Authenticode 代码签名证书（-SignPfx / -SignCertThumbprint）：freehand-rs.exe、freehand-copilot-bridge.exe、freehand-desktop.exe 与安装包保持未签名（SmartScreen 会提示）；启用签名请传入证书，强制签名用 -RequireSigning' -ForegroundColor Yellow
}

if ($DryRun) { exit 0 }

if ($next -ne $current) {
    $pkgText = [regex]::Replace($pkgText, '"version"\s*:\s*"' + [regex]::Escape($current) + '"',
        '"version": "' + $next + '"', 1)
}
if ($product -ne $currentProduct) {
    if ($productMatch.Success) {
        $pkgText = [regex]::Replace($pkgText, '"freehandProductVersion"\s*:\s*"' + [regex]::Escape($currentProduct) + '"',
            '"freehandProductVersion": "' + $product + '"', 1)
    } else {
        $pkgText = [regex]::Replace($pkgText, '("version"\s*:\s*"[^"]+")', '$1' + ",\n  `"freehandProductVersion`": `"" + $product + '`"', 1)
    }
}
if ($pkgText -ne [System.IO.File]::ReadAllText($PackageJson)) {
    [System.IO.File]::WriteAllText($PackageJson, $pkgText, (New-Object System.Text.UTF8Encoding $false))
}
# The runtime's --version and update comparison use APP_VERSION.
$coreLib = Join-Path $Root 'crates\freehand-core\src\lib.rs'
if (Test-Path -LiteralPath $coreLib) {
    $coreText = [System.IO.File]::ReadAllText($coreLib)
    $newCore = [regex]::Replace($coreText, '(?m)^pub const APP_VERSION: &str = "[^"]*";(?=\r?$)',
        'pub const APP_VERSION: &str = "' + $product + '";', 1)
    if ($newCore -ne $coreText) {
        [System.IO.File]::WriteAllText($coreLib, $newCore, (New-Object System.Text.UTF8Encoding $false))
    }
}

# ---- 2. 发布门禁 ----------------------------------------------------------------------------------------- //
if (-not $SkipGates) {
    Write-Step '发布门禁（fmt / clippy / 全量测试 / 前端测试）'
    $buildPs1 = Join-Path $Root 'build.ps1'
    Invoke-Checked 'cargo fmt --all --check' { pwsh -NoProfile -File $buildPs1 fmt --all -- --check }
    Invoke-Checked 'cargo clippy -D warnings' { pwsh -NoProfile -File $buildPs1 clippy --workspace --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks }
    Invoke-Checked 'cargo test workspace' { pwsh -NoProfile -File $buildPs1 test --workspace --no-fail-fast }
    if (Test-Path -LiteralPath (Join-Path $Root 'tools\web-tests\dom.test.mjs')) {
        Invoke-Checked 'web tests' { $webTests = @(Get-ChildItem -LiteralPath (Join-Path $Root 'tools\web-tests') -Filter '*.test.mjs' | Sort-Object Name | ForEach-Object { $_.FullName }); node --test @webTests }
    }
    if (-not $SkipBuild) {
        Invoke-Checked 'desktop tests' { pwsh -NoProfile -File $BuildScript -TestOnly }
    }
}

# ---- 3. 编译统一运行时 ----------------------------------------------------------------------------------- //
if (-not $SkipBackendBuild) {
    Write-Step '编译统一运行时（cargo build --release --locked -p freehand-extras）'
    $vsDevCmd = 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\Tools\VsDevCmd.bat'
    if (-not $vsDevCmd -or -not (Test-Path -LiteralPath $vsDevCmd)) { Stop-Package "找不到 VsDevCmd.bat：$vsDevCmd" 2 }
    $mediumHome = Join-Path $env:LOCALAPPDATA 'rust-env\cargo-home'
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } elseif (Test-Path -LiteralPath (Join-Path $mediumHome 'bin\cargo.exe')) { $mediumHome } else { Join-Path $AgentRoot '.cargo-home' }
    $line = 'call "{0}" -arch=x64 -no_logo >nul 2>nul && set "CARGO_HOME={1}" && cd /d "{2}" && cargo build --release --locked -p freehand-extras' -f $vsDevCmd, $cargoHome, $Root
    cmd /c $line
    if ($LASTEXITCODE -ne 0) { Stop-Package "统一运行时编译失败（exit $LASTEXITCODE）" 2 }
}

$targetRoot = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Root 'target' }
$releaseDir = Join-Path $targetRoot 'release'
foreach ($file in @('freehand-rs.exe', 'freehand-copilot-bridge.exe')) {
    if (-not (Test-Path -LiteralPath (Join-Path $releaseDir $file))) {
        Stop-Package "缺少打包输入：$releaseDir\$file（先 cargo build --release --locked -p freehand-extras）" 6
    }
}

# ---- 4. 构建 Electron 应用 ------------------------------------------------------------------------------- //
$unpacked = Join-Path $Desktop 'dist-app\win-unpacked'
if (-not $SkipBuild) {
    Write-Step '构建 Electron 应用（TypeScript + electron-builder --win dir）'
    $npm = if (Get-Command npm.cmd -ErrorAction SilentlyContinue) { 'npm.cmd' } else { 'npm' }
    if (-not $SkipNpmInstall -and -not (Test-Path -LiteralPath (Join-Path $Desktop 'node_modules'))) {
        Push-Location $Desktop
        try { & $npm ci --no-audit --no-fund } finally { Pop-Location }
        if ($LASTEXITCODE -ne 0) { Stop-Package 'npm ci 失败' 3 }
    }
    Push-Location $Desktop
    try {
        & $npm run build
        if ($LASTEXITCODE -ne 0) { Stop-Package 'npm run build 失败（TypeScript 编译）' 3 }
        $builder = Join-Path $Desktop 'node_modules\.bin\electron-builder.cmd'
        $builderArgs = @('--win', 'dir', '--x64')
        # 优先使用本机缓存的官方 Electron zip（网络受限时不必再访问 github.com）。
        $electronVersion = (Get-Content -LiteralPath (Join-Path $Desktop 'node_modules\electron\package.json') -Raw | ConvertFrom-Json).version
        $electronZip = Get-ChildItem -Path (Join-Path $env:LOCALAPPDATA "electron\Cache\*\electron-v$electronVersion-win32-x64.zip") -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($electronZip) { $builderArgs += "-c.electronDist=$($electronZip.FullName)"; Write-Host "  Electron 缓存：$($electronZip.FullName)" -ForegroundColor DarkGray }
        if (Test-Path -LiteralPath $builder) { & $builder @builderArgs } else { & $npm exec -- electron-builder @builderArgs }
        if ($LASTEXITCODE -ne 0) { Stop-Package 'electron-builder 失败' 3 }
    } finally { Pop-Location }
}
$mediumApp = Join-Path $targetRoot 'electron-app\win-unpacked'
$distApp = Join-Path $Desktop 'dist-app\win-unpacked'
$webSource = Join-Path $Root 'crates\freehand-server\web'
if (Test-Path -LiteralPath (Join-Path $distApp 'freehand-desktop.exe')) {
    # Keep the unpacked app runnable on its own too (runtime + page beside the shell), matching the installer layout.
    foreach ($name in @('freehand-rs.exe', 'freehand-copilot-bridge.exe')) {
        Copy-Item -LiteralPath (Join-Path $releaseDir $name) -Destination (Join-Path $distApp $name) -Force
    }
    $distWeb = Join-Path $distApp 'web'
    if (Test-Path -LiteralPath $distWeb) { Remove-Item -LiteralPath $distWeb -Recurse -Force }
    Copy-Item -LiteralPath $webSource -Destination $distWeb -Recurse -Force
    if (Test-Path -LiteralPath $mediumApp) { Remove-Item -LiteralPath $mediumApp -Recurse -Force }
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $mediumApp) | Out-Null
    Copy-Item -Path $distApp -Destination $mediumApp -Recurse -Force
}
$unpacked = if (Test-Path -LiteralPath (Join-Path $mediumApp 'freehand-desktop.exe')) { $mediumApp } else { $distApp }

# ---- 5. 暂存：Electron app + Rust runtime + web 页面 ------------------------------------------------------ //
Write-Step '暂存打包目录（stage/electron）'
$stage = Join-Path $Desktop 'dist-app\stage'
if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
$electronStage = Join-Path $stage 'electron'
New-Item -ItemType Directory -Force -Path $electronStage | Out-Null
if (-not (Test-Path -LiteralPath (Join-Path $unpacked 'freehand-desktop.exe'))) {
    Stop-Package "缺少 Electron 产物：$unpacked\freehand-desktop.exe（先完成 electron-builder --win dir）" 6
}
Copy-Item -Path (Join-Path $unpacked '*') -Destination $electronStage -Recurse -Force
Copy-Item -LiteralPath (Join-Path $releaseDir 'freehand-rs.exe') -Destination (Join-Path $electronStage 'freehand-rs.exe') -Force
Copy-Item -LiteralPath (Join-Path $releaseDir 'freehand-copilot-bridge.exe') -Destination (Join-Path $electronStage 'freehand-copilot-bridge.exe') -Force
$webTarget = Join-Path $electronStage 'web'
if (-not (Test-Path -LiteralPath (Join-Path $webSource 'index.html'))) { Stop-Package "缺少页面目录：$webSource" 6 }
Copy-Item -LiteralPath $webSource -Destination $webTarget -Recurse -Force

# ---- 5b. 可选 Authenticode 签名（暂存的可执行文件，必须在 NSIS 打包前）-------------------------------- //
if ($script:SigningRequested) {
    Write-Step 'Authenticode 签名暂存的可执行文件'
    foreach ($signedName in @('freehand-rs.exe', 'freehand-copilot-bridge.exe', 'freehand-desktop.exe')) {
        Invoke-AuthenticodeSign (Join-Path $electronStage $signedName)
    }
}

# ---- 6. NSIS 编译 ---------------------------------------------------------------------------------------- //
Write-Step "打包（makensis，$Bundle）"
function Resolve-Makensis {
    foreach ($candidate in @(
            $(if ($env:NSIS_PATH) { Join-Path $env:NSIS_PATH 'makensis.exe' }),
            (Join-Path $AgentRoot '.tmp-build\nsis\nsis-3.13\makensis.exe'),
            (Join-Path $env:LOCALAPPDATA 'runtime-medium\nsis-3.13\makensis.exe'),
            (Join-Path $env:LOCALAPPDATA 'tauri\NSIS-3.13\makensis.exe'),
            (Join-Path $env:LOCALAPPDATA 'tauri\NSIS\makensis.exe'))) {
        if ($candidate -and (Test-Path -LiteralPath $candidate)) { return $candidate }
    }
    $onPath = Get-Command makensis.exe -ErrorAction SilentlyContinue
    if ($onPath) { return $onPath.Source }
    return $null
}
$makensis = Resolve-Makensis
if (-not $makensis) { Stop-Package '找不到 makensis.exe（set NSIS_PATH 指向 NSIS 3.x 目录）' 2 }
if (-not (Test-Path -LiteralPath $InstallerNsi)) { Stop-Package "缺少安装器脚本：$InstallerNsi" 2 }
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$outName = "FreeHand_${product}_x64-setup.exe"
$outFile = Join-Path $OutputDir $outName
$icon = Join-Path $Desktop 'build\icon.ico'
$vier = if ($product.Split('.').Count -eq 3) { "$product.0" } else { $product }
& $makensis '-INPUTCHARSET' 'UTF8' "/Dsrcdir=$stage" "/Doutfile=$outFile" "/Dversion=$product" "/Dvier=$vier" "/Dicon=$icon" $InstallerNsi
if ($LASTEXITCODE -ne 0) { Stop-Package "makensis 失败（exit $LASTEXITCODE）" $LASTEXITCODE }
if (-not (Test-Path -LiteralPath $outFile)) { Stop-Package "makensis 报成功但没有产物：$outFile" 5 }
if ((Get-Item -LiteralPath $outFile).Length -gt 200MB) {
    Write-Host ("  [警告] 安装包 {0:N1} MB 超过 200 MB 体积预算（docs/28 §1.1.1）；请在发布说明写明原因" -f ((Get-Item -LiteralPath $outFile).Length / 1MB)) -ForegroundColor Yellow
}
# 安装包签名必须在计算 SHA256 / 写 version.json 之前，version.json 记录的是签名后产物的摘要。
if ($script:SigningRequested) {
    Write-Step 'Authenticode 签名 NSIS 安装包'
    Invoke-AuthenticodeSign $outFile
}

# ---- 7. 记录 version.json -------------------------------------------------------------------------------- //
$sha = (Get-FileHash -LiteralPath $outFile -Algorithm SHA256).Hash.ToLowerInvariant()
$record = [ordered]@{
    version      = $product
    code_version = $next
    product      = 'FreeHand'
    bundle       = $Bundle
    file         = $outName
    bytes        = (Get-Item -LiteralPath $outFile).Length
    sha256       = $sha
    built_at     = (Get-Date).ToString('yyyy-MM-ddTHH:mm:sszzz')
    source       = $outFile
}
$record | ConvertTo-Json -Depth 3 | Set-Content -LiteralPath (Join-Path $OutputDir 'version.json') -Encoding utf8

Write-Host ''
Write-Host "安装包：$outFile" -ForegroundColor Green
Write-Host "版本  ：$product（代码 semver $next）" -ForegroundColor Green
Write-Host "大小  ：$([math]::Round($record.bytes / 1MB, 2)) MB   SHA256：$sha" -ForegroundColor Green
exit 0
