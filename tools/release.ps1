#requires -Version 7.1
<#
.SYNOPSIS
    一条命令出发布：安装包 + 提交/推送 + 源码 zip（取自发布提交）+ GitHub Release + 上传资产。

.DESCRIPTION
    对应 docs/28 §4 / §6 的“发布流程脚本化”。步骤：
      1. 静态门禁与测试（R7-06：正式发布默认必须执行；仅 -AllowSkipGate -Reason "..." 显式豁免，
         跳过原因会写入控制台日志、GITHUB_STEP_SUMMARY、Release body 与 dist/release-gate.json）
      2. desktop\scripts\package-exe.ps1 -ProductVersion <Version>（构建 NSIS 安装包，同步 APP_VERSION；
         可选透传 -SignPfx / -SignCertThumbprint / -TimestampUrl / -RequireSigning 做 Authenticode 签名）
      3. Assert-VersionConsistency（版本号单源一致校验）
      4. git add/commit（有变更时）、push main（重试；-NoPush/-SkipPush 跳过）
      5. tools\package-source.ps1 -Commit <HEAD>（源码 zip 取自已提交树，与发布提交一致）
      6. GitHub REST API 建 release（draft；tag v<Version>，target main；已存在则拒绝）
      7. 上传 .exe / .zip（及签名清单）资产，读回校验 size/digest，全部通过才 PATCH draft=false

    凭据：优先 $env:GITHUB_TOKEN；否则从 Git Credential Manager（`git credential fill`）读取。
    更新清单签名：$env:FREEHAND_UPDATE_SIGN_KEY 指向仓库外的 ed25519 PKCS#8 PEM 私钥时生成
    update-manifest.json + .sig（内嵌公钥 RELEASE_UPDATE_PUBKEY_HEX 不在本脚本中修改）；
    未设置时默认拒绝发布，确需无签名发布需显式 -AllowUnsigned。
    -ApiBase / -RepoRoot 主要用于本地 mock 测试（默认 https://api.github.com 与脚本上级目录）。
    Authenticode 决策（与 README/CHANGELOG 保持一致）：当前项目明确不做代码签名，未提供证书时
    package-exe.ps1 仅警告并保持未签名；只有显式传入 -SignPfx/-SignCertThumbprint（通常配 -RequireSigning）
    才做签名，私钥不入库（Assert-NoPrivateKeyInRepo 兜底）。

.EXAMPLE
    pwsh -File tools\release.ps1 -Version 0.1.5.26 -NotesFile notes.md
    pwsh -File tools\release.ps1 -Version 0.1.6.12 -SignPfx C:\certs\release.pfx -RequireSigning
    pwsh -File tools\release.ps1 -Version 0.2.1 -SkipBuild -SkipTests -NoPush -AllowUnsigned -ApiBase http://127.0.0.1:8787 -Repo owner/repo -RepoRoot <tmp>
#>
param(
    [Parameter(Mandatory)][string]$Version,
    [string]$NotesFile = '',
    [string]$CommitMessage = '',
    [switch]$SkipTests,
    [switch]$AllowUnsigned,
    [switch]$SkipBuild,
    [switch]$DryRun,
    [Alias('SkipPush')][switch]$NoPush,
    [string]$Repo = '',
    # 本地 mock 测试可覆盖（默认 GitHub 公共 API）；上传仍使用 create release 响应里的 upload_url。
    [string]$ApiBase = 'https://api.github.com',
    # 仓库根目录（默认本脚本上一级；测试可指向临时 git 仓库）。
    [string]$RepoRoot = '',
    # 透传给 desktop\scripts\package-exe.ps1 的 Authenticode 签名参数。
    [string]$SignPfx = '',
    [string]$SignPfxPassword = '',
    [string]$SignCertThumbprint = '',
    [string]$TimestampUrl = '',
    [switch]$RequireSigning,
    # R7-06：正式发布禁止静默跳过质量闸门；显式豁免必须同时给出非空原因。
    [switch]$AllowSkipGate,
    [string]$Reason = ''
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$scriptToolsDir = $PSScriptRoot
$root = if ($RepoRoot) { [System.IO.Path]::GetFullPath($RepoRoot) } else { Split-Path $PSScriptRoot -Parent }
Set-Location $root
if ($Version -notmatch '^\d+\.\d+\.\d+(\.\d+)?$') { throw "版本号必须是三段或四段数字：$Version" }
$repoEnv = Join-Path $root 'env.ps1'
if (Test-Path -LiteralPath $repoEnv) { . $repoEnv -Quiet }
if ($ApiBase -notmatch '^https?://') { throw "-ApiBase 必须是 http(s) URL：$ApiBase" }
$apiBase = $ApiBase.TrimEnd('/')

function Invoke-Checked([string]$what, [scriptblock]$block) {
    Write-Host "==> $what" -ForegroundColor Cyan
    & $block
    if ($LASTEXITCODE -ne 0) { throw "$what 失败（exit $LASTEXITCODE）" }
}

function Assert-NoPrivateKeyInRepo {
    # IT-3: 仓库工作树内不得存放更新签名私钥或其他私钥文件；发现即拒绝发布（私钥只保存在仓库外的受限目录）。
    $sep = [System.IO.Path]::DirectorySeparatorChar
    $skip = @('.git', 'target', 'dist', 'node_modules', 'vendor') | ForEach-Object { (Join-Path $root $_) + $sep }
    $found = @(Get-ChildItem -Path (Join-Path $root '*') -Recurse -File -Force -ErrorAction SilentlyContinue | Where-Object {
        $ext = $_.Extension.ToLowerInvariant()
        if ($ext -ne '.pem' -and $ext -ne '.key') { return $false }
        $full = $_.FullName
        -not ($skip | Where-Object { $full.StartsWith($_, [System.StringComparison]::OrdinalIgnoreCase) })
    })
    $keysDir = Join-Path $root '.keys'
    if (Test-Path -LiteralPath $keysDir) { $found += @(Get-Item -LiteralPath $keysDir) }
    if ($found.Count -gt 0) {
        throw ("仓库工作树内发现私钥文件/目录（禁止发布；请移出仓库并只保存在仓库外受限目录）：`n  " + (($found | ForEach-Object { $_.FullName }) -join "`n  "))
    }

}

function Assert-VersionConsistency {
    # IT-6: 发布前校验版本号单源一致（Cargo.toml 三段、APP_VERSION/package.json 四段、README 提及）。
    $major = ($Version -split '\.')[0..2] -join '.'
    $cargo = Get-Content -LiteralPath (Join-Path $root 'Cargo.toml') -Raw
    if ($cargo -match '(?m)^version\s*=\s*"([^"]+)"') { $cargoVersion = $Matches[1] } else { throw 'Cargo.toml 缺少 version' }
    if ($cargoVersion -ne $major) { throw "Cargo.toml version=$cargoVersion 与发布版本 $major 不一致" }
    $lib = Get-Content -LiteralPath (Join-Path $root 'crates\freehand-core\src\lib.rs') -Raw
    if ($lib -match 'APP_VERSION\s*:\s*&str\s*=\s*"([^"]+)"') { $appVersion = $Matches[1] } else { throw 'crates/freehand-core/src/lib.rs 缺少 APP_VERSION' }
    if ($appVersion -ne $Version) { throw "APP_VERSION=$appVersion 与发布版本 $Version 不一致" }
    $pkg = Get-Content -LiteralPath (Join-Path $root 'desktop\package.json') -Raw | ConvertFrom-Json
    if ($pkg.freehandProductVersion -ne $Version) { throw "desktop/package.json freehandProductVersion=$($pkg.freehandProductVersion) 与 $Version 不一致" }
    $readme = Get-Content -LiteralPath (Join-Path $root 'README.md') -Raw
    if ($readme -notmatch [regex]::Escape($Version)) { throw "README.md 未提及发布版本 $Version" }
    Write-Host "  version consistency ok ($Version)" -ForegroundColor Green
}

function Assert-StagedSafe {
    # IT-6: 提交前检查 staged diff 不含敏感路径（私钥/凭据/构建产物）。
    $staged = @(git diff --cached --name-only)
    if ($staged.Count -eq 0) { return }
    $bad = @($staged | Where-Object {
        $_ -notmatch '^(crates|desktop|docs|tools|scripts|tests|parity|patches|vendor|benchmarks|.github)/' -and
        $_ -notmatch '^(README.md|LICENSE|Cargo.toml|Cargo.lock|AGENTS.md|CONTRIBUTING.md|SECURITY.md|CHANGELOG.md|THIRD_PARTY_NOTICES.md|UPSTREAM.lock|deny.toml|clippy.toml|rustfmt.toml|rust-toolchain.toml|env.ps1|build.ps1|.gitignore|.gitattributes)$'
    })
    if ($bad.Count -gt 0) { throw ("staged diff contains forbidden paths: " + ($bad -join ', ')) }
    Write-Host ("  staged: " + ($staged -join ', ')) -ForegroundColor DarkGray
}

function Assert-SourceZipMatchesCommit {
    # 校验源码 zip 的文件清单与指定提交的树完全一致（-SkipBuild 复用旧 zip 时也强制校验）。
    param([string]$ZipPath, [string]$Commit)
    if (-not (Test-Path -LiteralPath $ZipPath -PathType Leaf)) { throw "缺少源码包：$ZipPath" }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [System.IO.Compression.ZipFile]::OpenRead($ZipPath)
    try {
        $entries = @($zip.Entries | ForEach-Object { $_.FullName.Replace('\', '/') } | Where-Object { $_ -and -not $_.EndsWith('/') } | Sort-Object -Unique)
    } finally {
        $zip.Dispose()
    }
    $previousEncoding = [Console]::OutputEncoding
    [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
    try {
        $treePaths = & git -C $root ls-tree -r -z --name-only $Commit
        if ($LASTEXITCODE -ne 0) { throw "git ls-tree 失败：$Commit" }
    } finally {
        [Console]::OutputEncoding = $previousEncoding
    }
    $expected = @((@($treePaths) -join "`0") -split "`0" | Where-Object { $_ -ne '' } | ForEach-Object { 'freehand-rs/' + $_ } | Sort-Object -Unique)
    $missing = @($expected | Where-Object { $entries -notcontains $_ })
    $extra = @($entries | Where-Object { $expected -notcontains $_ })
    $short = $Commit.Substring(0, [Math]::Min(12, $Commit.Length))
    if ($missing.Count -gt 0 -or $extra.Count -gt 0) {
        $msg = "源码包与提交 $short 的文件清单不一致"
        if ($missing.Count) { $msg += "；缺少: " + (($missing | Select-Object -First 10) -join ', ') }
        if ($extra.Count) { $msg += "；多出: " + (($extra | Select-Object -First 10) -join ', ') }
        throw "$msg（-SkipBuild 复用的 zip 必须与当前 HEAD 一致；请去掉 -SkipBuild 重新生成）"
    }
    Write-Host "  source zip matches commit $short ($($expected.Count) files)" -ForegroundColor DarkGray
}

function Get-UpdateSigningState {
    # 更新清单签名状态：unset / missing / file。私钥路径不得位于仓库工作树内。
    param([string]$RootPath)
    $raw = if ($env:FREEHAND_UPDATE_SIGN_KEY) { $env:FREEHAND_UPDATE_SIGN_KEY } else { '' }
    if (-not $raw) { return @{ Mode = 'unset'; Key = '' } }
    $full = try { [System.IO.Path]::GetFullPath($raw) } catch { $raw }
    $rootFull = [System.IO.Path]::GetFullPath($RootPath) + [System.IO.Path]::DirectorySeparatorChar
    if ($full.StartsWith($rootFull, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "FREEHAND_UPDATE_SIGN_KEY 指向仓库工作树内的私钥路径（禁止）：$full；请把私钥移到仓库外的受限目录。"
    }
    if (Test-Path -LiteralPath $full -PathType Leaf) { return @{ Mode = 'file'; Key = $full } }
    return @{ Mode = 'missing'; Key = $full }
}

Assert-NoPrivateKeyInRepo

# R7-06：正式发布的质量闸门。默认禁止跳过 -SkipTests/-SkipBuild；确需跳过必须显式 -AllowSkipGate 并给出
# 非空 -Reason，原因写入控制台日志、GITHUB_STEP_SUMMARY、Release body 与 dist/release-gate.json，保证可追溯。
$gateSkipFlags = @()
if ($SkipTests) { $gateSkipFlags += '-SkipTests' }
if ($SkipBuild) { $gateSkipFlags += '-SkipBuild' }
if ($AllowSkipGate -and -not $Reason.Trim()) {
    throw '-AllowSkipGate 需要同时提供非空 -Reason 说明跳过质量闸门的原因'
}
if ($gateSkipFlags.Count -gt 0 -and -not $AllowSkipGate -and -not $DryRun) {
    throw ("正式发布禁止跳过质量闸门（{0}）；请去掉跳过参数，或显式加 -AllowSkipGate -Reason `"...`"（原因会写入发布记录）。" -f ($gateSkipFlags -join ', '))
}

if ($DryRun) {
    Assert-VersionConsistency
    Write-Host '==> DRY RUN：不修改文件、不提交、不请求网络' -ForegroundColor Yellow
    if ($gateSkipFlags.Count -gt 0) {
        if ($AllowSkipGate) {
            Write-Host ("  质量闸门：将跳过 {0}（-AllowSkipGate；原因：{1}）" -f ($gateSkipFlags -join ', '), $Reason.Trim()) -ForegroundColor Yellow
        } else {
            Write-Host ("  质量闸门：{0} 在正式发布中将被拒绝（需显式 -AllowSkipGate -Reason）" -f ($gateSkipFlags -join ', ')) -ForegroundColor Yellow
        }
    } else {
        Write-Host '  质量闸门：正式发布将执行全部门禁（静态/验收/parity + fmt/clippy/workspace/desktop/web 测试）' -ForegroundColor Green
    }
    Write-Host '  将改写（如版本不同）：crates/freehand-core/src/lib.rs (APP_VERSION)、desktop/package.json (freehandProductVersion)'
    Write-Host '  git 工作区当前改动：'
    git status --short
    Write-Host '  已 staged 的 diff 摘要：'
    git diff --cached --stat
    $signState = Get-UpdateSigningState -RootPath $root
    if ($signState.Mode -eq 'file') {
        Write-Host "  更新清单签名：已启用（ed25519 PKCS#8 PEM：$($signState.Key)；将上传 update-manifest.json + update-manifest.json.sig；不改内嵌公钥 RELEASE_UPDATE_PUBKEY_HEX）" -ForegroundColor Green
    } elseif ($signState.Mode -eq 'missing') {
        if ($AllowUnsigned) {
            Write-Host "  更新清单签名：FREEHAND_UPDATE_SIGN_KEY 指向的文件不存在（$($signState.Key)）；按 -AllowUnsigned 将发布不带签名清单" -ForegroundColor Yellow
            $signState = @{ Mode = 'unset'; Key = '' }
        } else {
            Write-Host "  更新清单签名：FREEHAND_UPDATE_SIGN_KEY 指向的文件不存在（$($signState.Key)）；正式发布将失败（或显式 -AllowUnsigned 发布无签名清单）" -ForegroundColor Yellow
        }
    } else {
        if ($AllowUnsigned) {
            Write-Host '  更新清单签名：未设置 FREEHAND_UPDATE_SIGN_KEY；按 -AllowUnsigned 将发布不带签名清单（桌面壳回退 Release 资产 SHA-256；不改内嵌公钥）' -ForegroundColor Yellow
        } else {
            Write-Host '  更新清单签名：未设置 FREEHAND_UPDATE_SIGN_KEY；正式发布将拒绝（需设置仓库外的 ed25519 私钥 PEM，或显式加 -AllowUnsigned 发布无签名清单）' -ForegroundColor Yellow
        }
    }
    if ($SignPfx -or $SignCertThumbprint) {
        $which = if ($SignPfx) { "PFX=$SignPfx" } else { "证书指纹=$SignCertThumbprint" }
        Write-Host "  Authenticode 签名：已启用（$which，时间戳 $(if ($TimestampUrl) { $TimestampUrl } else { 'http://timestamp.digicert.com' })；将签名 freehand-rs.exe / freehand-copilot-bridge.exe / freehand-desktop.exe 与最终安装包）" -ForegroundColor Green
    } elseif ($RequireSigning) {
        Write-Host '  Authenticode 签名：已要求 -RequireSigning 但未提供 -SignPfx / -SignCertThumbprint；正式发布将失败' -ForegroundColor Yellow
    } else {
        Write-Host '  Authenticode 签名：未提供证书，安装包与二进制保持未签名（SmartScreen 会提示）' -ForegroundColor Yellow
    }
    Write-Host "  GitHub API：$apiBase（上传使用 create release 返回的 upload_url；仓库 $Repo）"
    Write-Host '  源码包：在 commit/push 之后由 tools\package-source.ps1 -Commit <HEAD> 生成'
    $plannedInstaller = Join-Path $root "dist\installer\FreeHand_${Version}_x64-setup.exe"
    $plannedZip = Join-Path $root "dist\freehand-rs-src-$Version.zip"
    $plannedAssets = @(@('installer', $plannedInstaller))
    $plannedAssets += @('source zip（commit 后由 HEAD 生成）', $plannedZip)
    if ($signState.Mode -eq 'file') {
        $plannedAssets += @('update-manifest.json（临时生成）', '')
        $plannedAssets += @('update-manifest.json.sig（ed25519 分离签名，临时生成）', '')
    }
    Write-Host '  将上传资产：'
    foreach ($pair in $plannedAssets) {
        $label, $path = $pair
        if (-not $path) { Write-Host "    $label"; continue }
        $size = if (Test-Path -LiteralPath $path) { "($((Get-Item -LiteralPath $path).Length) B)" } else { '(尚未生成)' }
        Write-Host "    $label  ->  $path  $size"
    }
    exit 0
}

# 1. 静态门禁（可随 -SkipTests 跳过）
if (-not $SkipTests) {
    Invoke-Checked 'cargo test -p freehand-gates --test gates repository_static_checks_pass' { pwsh -NoProfile -File (Join-Path $root 'build.ps1') test -p freehand-gates --test gates repository_static_checks_pass }
    Invoke-Checked 'cargo test -p freehand-gates --test gates acceptance_gate_passes' { pwsh -NoProfile -File (Join-Path $root 'build.ps1') test -p freehand-gates --test gates acceptance_gate_passes }
    Invoke-Checked 'cargo test -p freehand-gates --test gates parity_guard_passes' { pwsh -NoProfile -File (Join-Path $root 'build.ps1') test -p freehand-gates --test gates parity_guard_passes }
}

$installer = Join-Path $root "dist\installer\FreeHand_${Version}_x64-setup.exe"
$sourceZip = Join-Path $root "dist\freehand-rs-src-$Version.zip"
if ($SkipBuild) {
    # Resume a run whose push/API step failed: reuse the artifacts already produced for this version.
    foreach ($p in @($installer, $sourceZip)) { if (-not (Test-Path -LiteralPath $p)) { throw "缺少已有产物：$p（去掉 -SkipBuild 重新构建）" } }
    Write-Host '==> 跳过测试与打包，复用已有产物（随后会校验版本与源码 zip 一致性）' -ForegroundColor Yellow
} else {
    if (-not $SkipTests) {
        # The same gates CI runs (F108): formatting, clippy, the workspace suite, the Electron+TS desktop tests and frontend tests.
        Invoke-Checked 'cargo fmt --all --check' { pwsh -NoProfile -File (Join-Path $root 'build.ps1') fmt --all --check }
        Invoke-Checked 'cargo clippy（workspace）' { pwsh -NoProfile -File (Join-Path $root 'build.ps1') clippy --workspace --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks }
        Invoke-Checked 'cargo test（workspace）' { pwsh -NoProfile -File (Join-Path $root 'build.ps1') test --workspace --no-fail-fast }
        Invoke-Checked 'desktop Electron+TypeScript tests' { pwsh -NoProfile -File (Join-Path $root 'desktop\scripts\build-desktop.ps1') -TestOnly }
        Invoke-Checked 'web frontend tests' { $webTests = @(Get-ChildItem -LiteralPath (Join-Path $root 'tools\web-tests') -Filter '*.test.mjs' | Sort-Object Name | ForEach-Object { $_.FullName }); Write-Host ('web test files: ' + (($webTests | ForEach-Object { Split-Path $_ -Leaf }) -join ', ')); node --test @webTests }
    }
    # 2. 安装包（可选 Authenticode 签名透传给 package-exe.ps1）
    $packageArgs = @('-NoProfile', '-File', (Join-Path $root 'desktop\scripts\package-exe.ps1'), '-ProductVersion', $Version)
    # `-SkipTests` (only allowed with the explicit -AllowSkipGate -Reason record) must also skip package-exe's own
    # gate block; otherwise the installer step re-runs the full workspace tests the caller just waived.
    if ($SkipTests) { $packageArgs += '-SkipGates' }
    if ($SignPfx) { $packageArgs += @('-SignPfx', $SignPfx) }
    if ($SignPfxPassword) { $packageArgs += @('-SignPfxPassword', $SignPfxPassword) }
    if ($SignCertThumbprint) { $packageArgs += @('-SignCertThumbprint', $SignCertThumbprint) }
    if ($TimestampUrl) { $packageArgs += @('-TimestampUrl', $TimestampUrl) }
    if ($RequireSigning) { $packageArgs += '-RequireSigning' }
    Invoke-Checked "package-exe $Version" { & pwsh @packageArgs }
    if (-not (Test-Path -LiteralPath $installer)) { throw "安装包未生成：$installer" }
}

Assert-VersionConsistency

if ($gateSkipFlags.Count -gt 0) {
    # R7-06：显式豁免的质量闸门记录（控制台、Step Summary、dist/release-gate.json 与 Release body）。
    $gateReason = $Reason.Trim()
    Write-Host ("==> 质量闸门已按 -AllowSkipGate 跳过：{0}；原因：{1}" -f ($gateSkipFlags -join ', '), $gateReason) -ForegroundColor Yellow
    $gateCommit = ''
    $gateRev = & git -C $root rev-parse --short HEAD 2>$null
    if ($LASTEXITCODE -eq 0 -and $gateRev) { $gateCommit = ([string]($gateRev | Select-Object -First 1)).Trim() }
    $gateRecord = [ordered]@{
        version       = $Version
        skipped_flags = @($gateSkipFlags)
        allowed       = $true
        reason        = $gateReason
        recorded_at   = (Get-Date).ToUniversalTime().ToString('o')
        machine       = $env:COMPUTERNAME
        user          = $env:USERNAME
        commit        = $gateCommit
    }
    $gateDir = Join-Path $root 'dist'
    New-Item -ItemType Directory -Force -Path $gateDir | Out-Null
    $gatePath = Join-Path $gateDir 'release-gate.json'
    $gateUtf8 = New-Object System.Text.UTF8Encoding $false
    [System.IO.File]::WriteAllText($gatePath, (($gateRecord | ConvertTo-Json -Depth 4) + "`n"), $gateUtf8)
    Write-Host "  质量闸门记录：$gatePath" -ForegroundColor DarkGray
    if ($env:GITHUB_STEP_SUMMARY) {
        $summaryText = "### 发布质量闸门跳过（v$Version）`n- 跳过：$($gateSkipFlags -join ', ')`n- 原因：$gateReason`n- 记录：dist/release-gate.json`n"
        Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value $summaryText -Encoding utf8
    }
}

# 3. 提交与推送（-NoPush / -SkipPush 跳过）
if (-not $NoPush) {
    Invoke-Checked 'git add' { git add -A }
    Assert-StagedSafe
    $dirty = (git status --porcelain | Measure-Object -Line).Lines -gt 0
    if ($dirty) {
        $msg = if ($CommitMessage) { $CommitMessage } else { "release: v$Version" }
        Invoke-Checked "git commit" { git commit -q -m $msg }
    }
    $pushed = $false
    for ($i = 0; $i -lt 12 -and -not $pushed; $i++) {
        $null = & git push 2>&1
        if ($LASTEXITCODE -eq 0) { $pushed = $true } else { Start-Sleep -Seconds 8 }
    }
    if (-not $pushed) { throw 'git push 失败（GitHub 连接不稳定或凭据无效）' }
}

$releaseCommitRaw = & git -C $root rev-parse --verify HEAD 2>$null
$releaseCommitCode = $LASTEXITCODE
$releaseCommit = ''
if ($releaseCommitRaw) {
    $firstCommit = if ($releaseCommitRaw -is [array]) { $releaseCommitRaw[0] } else { $releaseCommitRaw }
    $releaseCommit = ([string]$firstCommit).Trim()
}
if ($releaseCommitCode -ne 0 -or -not $releaseCommit) { throw 'git rev-parse HEAD 失败' }

# 4. 源码 zip：取自已提交的 HEAD（-SkipBuild 复用已有 zip 时强制校验与 HEAD 一致）
if ($SkipBuild) {
    $dirty = @(git -C $root status --porcelain)
    if ($dirty.Count -gt 0) {
        Write-Host "  [警告] 工作树有未提交改动；-SkipBuild 复用的源码 zip 仍按 HEAD $($releaseCommit.Substring(0, 12)) 校验" -ForegroundColor Yellow
    }
    Assert-SourceZipMatchesCommit -ZipPath $sourceZip -Commit $releaseCommit
} else {
    if ($NoPush) {
        $dirty = @(git -C $root status --porcelain)
        if ($dirty.Count -gt 0) {
            Write-Host "  [警告] -NoPush/-SkipPush 未提交工作树改动：源码包取自当前 HEAD $($releaseCommit.Substring(0, 12))，不包含未提交改动" -ForegroundColor Yellow
        }
    }
    Invoke-Checked "package-source $Version（commit $($releaseCommit.Substring(0, 12))）" {
        pwsh -NoProfile -File (Join-Path $scriptToolsDir 'package-source.ps1') -Out $sourceZip -Commit $releaseCommit -RepoRoot $root
    }
    if (-not (Test-Path -LiteralPath $sourceZip)) { throw "源码包未生成：$sourceZip" }
    Assert-SourceZipMatchesCommit -ZipPath $sourceZip -Commit $releaseCommit
}

$shaOf = { param($p) (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash.ToLowerInvariant() }
$exeSha = & $shaOf $installer
$zipSha = & $shaOf $sourceZip
$exeName = Split-Path $installer -Leaf
$zipName = Split-Path $sourceZip -Leaf
Write-Host "  $exeName  $((Get-Item $installer).Length) B  $exeSha"
Write-Host "  $zipName  $((Get-Item $sourceZip).Length) B  $zipSha"

# 5. GitHub 凭据（env 优先，否则 GCM）
$token = $env:GITHUB_TOKEN
if (-not $token) {
    $lines = "protocol=https`nhost=github.com`n`n" | git credential fill 2>$null
    $hit = $lines | Where-Object { $_ -like 'password=*' } | Select-Object -First 1
    if ($hit) { $token = $hit.Substring(9) }
}
if (-not $token) { throw '没有 GitHub 凭据：设置 $env:GITHUB_TOKEN 或先通过 git 登录一次 GitHub' }
if (-not $Repo) {
    $origin = git -C $root remote get-url origin 2>$null
    $Repo = if ($origin -match 'github\.com[:/]([^/]+/[^/.]+)(\.git)?$') { $Matches[1] } else { 'YoungWa1/FreeHand-rs' }
}
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("freehand-release-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
$utf8 = New-Object System.Text.UTF8Encoding $false
# The token goes into a header file read by curl (X F17): an argument on the command line is visible to every
# process on the machine while curl runs.
$headerFile = Join-Path $tmp 'auth-header.txt'
[System.IO.File]::WriteAllText($headerFile, "Authorization: Bearer $token", $utf8)

# R2 (2026-12-18): the signed update manifest published beside the installer (`update-manifest.json` +
# `update-manifest.json.sig`: a detached ed25519 signature over the manifest bytes, hex). The desktop shell verifies
# the signature with its embedded public key before an automatic install. The private key never lives in the repo:
# set `FREEHAND_UPDATE_SIGN_KEY` to a PKCS#8 ed25519 PEM and the signature is produced with Node's crypto.
# The embedded public key (desktop\src\updates.ts RELEASE_UPDATE_PUBKEY_HEX) is intentionally not touched here.
$signState = Get-UpdateSigningState -RootPath $root
$manifestPath = Join-Path $tmp 'update-manifest.json'
$manifestSigPath = Join-Path $tmp 'update-manifest.json.sig'
$manifest = [ordered]@{ version = $Version; assets = @([ordered]@{ name = $exeName; sha256 = $exeSha }) }
[System.IO.File]::WriteAllText($manifestPath, ($manifest | ConvertTo-Json -Depth 5), $utf8)
$signed = $false
if ($signState.Mode -eq 'file') {
    # `node -e <script> <arg1> <arg2>` exposes the user arguments at argv[1]/argv[2] (argv[0] is the node binary;
    # there is no script filename). Reading argv[2]/argv[3] tried to parse the manifest as a private key and made
    # every signed release fail with ERR_OSSL_UNSUPPORTED before the GitHub API was called.
    $signKeyPath = $signState.Key
    $signScript = 'const c=require("crypto"),f=require("fs");const k=c.createPrivateKey(f.readFileSync(process.argv[1],"utf8"));const d=f.readFileSync(process.argv[2]);process.stdout.write(c.sign(null,d,k).toString("hex"));'
    $sigHex = (& node -e $signScript $signKeyPath $manifestPath | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or $sigHex.Length -ne 128) { throw "签名 update-manifest.json 失败（node exit $LASTEXITCODE, sig=$($sigHex.Length) hex）" }
    [System.IO.File]::WriteAllText($manifestSigPath, $sigHex, $utf8)
    $signed = $true
    Write-Host "  update-manifest.json signed (ed25519, $($sigHex.Length) hex; key $signKeyPath)" -ForegroundColor Green
} else {
    if (-not $AllowUnsigned) {
        if ($signState.Mode -eq 'missing') {
            throw "FREEHAND_UPDATE_SIGN_KEY 指向的私钥文件不存在：$($signState.Key)；确需无签名发布请显式加 -AllowUnsigned。"
        }
        throw '未设置 FREEHAND_UPDATE_SIGN_KEY（ed25519 私钥 PKCS#8 PEM）：默认拒绝发布无签名清单；确需发布请显式加 -AllowUnsigned。'
    }
    if ($signState.Mode -eq 'missing') {
        Write-Host "  [警告] FREEHAND_UPDATE_SIGN_KEY 指向的私钥文件不存在（$($signState.Key)）：按 -AllowUnsigned 发布不带签名清单：桌面壳不会自动下载/安装无签名更新，只在用户手动检查更新并确认“安装未签名更新”后，按 Release 资产 SHA-256 校验并安装（界面显著标注未签名）。" -ForegroundColor Yellow
    } else {
        Write-Host '  [警告] 未设置 FREEHAND_UPDATE_SIGN_KEY：按 -AllowUnsigned 发布不带签名清单：桌面壳不会自动下载/安装无签名更新，只在用户手动检查更新并确认“安装未签名更新”后，按 Release 资产 SHA-256 校验并安装（界面显著标注未签名）。' -ForegroundColor Yellow
    }
}

function Invoke-Api([string]$method, [string]$url, [string]$bodyFile = '', [string]$uploadFile = '', [switch]$AllowNotFound) {
    $args = @('-sS', '-X', $method, '-H', "@$headerFile", '-H', 'Accept: application/vnd.github+json', '-w', "`n__FH_HTTP__%{http_code}")
    if ($uploadFile) {
        $args += @('-H', 'Content-Type: application/octet-stream', '--data-binary', "@$uploadFile")
    } elseif ($bodyFile) {
        $args += @('-H', 'Content-Type: application/json', '--data-binary', "@$bodyFile")
    }
    $raw = (& curl.exe @args $url | Out-String)
    $marker = '__FH_HTTP__'
    $index = $raw.LastIndexOf($marker)
    if ($index -lt 0) { throw "GitHub API 无响应状态码：$method $url" }
    $statusText = $raw.Substring($index + $marker.Length).Trim()
    $status = 0
    if (-not [int]::TryParse($statusText, [ref]$status)) { throw "GitHub API 状态码无法解析：$statusText" }
    $body = $raw.Substring(0, $index).TrimEnd("`r", "`n")
    if ($status -lt 200 -or $status -ge 300) {
        # 404 仅用于“按 tag 查已有 release”的探测，返回 $null 而不是 404 响应体（GitHub 的 404 body 非空）。
        if ($AllowNotFound -and $status -eq 404) { return $null }
        throw "GitHub API $method $url 失败：HTTP $status $body"
    }
    return $body
}

try {
    $commit = (git -C $root rev-parse --short HEAD).Trim()
    $notes = if ($NotesFile -and (Test-Path -LiteralPath $NotesFile)) { Get-Content -LiteralPath $NotesFile -Raw } else { "变更见提交 $commit。" }
    $body = @"
## FreeHand $Version

$notes

### 附件
- ``$exeName`` — SHA256 ``$exeSha``
- ``$zipName`` — SHA256 ``$zipSha``
"@
    if ($signed) { $body += "`n- ``update-manifest.json`` + ``update-manifest.json.sig`` — ed25519-signed SHA-256 manifest`n" }
    if ($gateSkipFlags.Count -gt 0) { $body += "`n### 质量闸门`n- 已按 -AllowSkipGate 跳过：$($gateSkipFlags -join ', ')；原因：$($Reason.Trim())`n" }
    $payload = [ordered]@{
        tag_name         = "v$Version"
        target_commitish = 'main'
        name             = "FreeHand $Version"
        body             = $body
        draft            = $true
        prerelease       = $false
    }
    $jsonFile = Join-Path $tmp 'release.json'
    [System.IO.File]::WriteAllText($jsonFile, ($payload | ConvertTo-Json -Depth 5), $utf8)

    $existing = Invoke-Api 'GET' "$apiBase/repos/$Repo/releases/tags/v$Version" -AllowNotFound
    if ($existing -and $existing.Trim()) {
        throw "GitHub Release v$Version 已存在：已发布版本不可覆盖（R4-07）；请提升版本号"
    }
    $created = Invoke-Api 'POST' "$apiBase/repos/$Repo/releases" $jsonFile
    $release = $created | ConvertFrom-Json
    if (-not $release.id) { throw "创建 release 失败：$created" }
    if (-not $release.upload_url) { throw "创建 release 响应缺少 upload_url：$created" }
    Write-Host "==> Release: $($release.html_url)" -ForegroundColor Green
    $uploadBaseUrl = ([string]$release.upload_url) -replace '\{[^}]*\}\s*$', ''

    $uploads = @(@($exeName, $installer), @($zipName, $sourceZip))
    if ($signed) {
        $uploads += @(@('update-manifest.json', $manifestPath), @('update-manifest.json.sig', $manifestSigPath))
    }
    foreach ($pair in $uploads) {
        $name, $file = $pair
        # R4-07: a fresh draft release has no assets; an existing asset of the same name is a conflict, never a
        # replacement (no DELETE-and-reupload).
        $sep = if ($uploadBaseUrl.Contains('?')) { '&' } else { '?' }
        $uploadUrl = $uploadBaseUrl + $sep + 'name=' + [uri]::EscapeDataString($name)
        $uploaded = Invoke-Api 'POST' $uploadUrl '' $file
        $asset = $uploaded | ConvertFrom-Json
        if (-not $asset.id) { throw "上传失败 $name：$uploaded" }
        $local = Get-Item -LiteralPath $file
        $localSha = & $shaOf $file
        $remote = (Invoke-Api 'GET' "$apiBase/repos/$Repo/releases/assets/$($asset.id)") | ConvertFrom-Json
        if ([int64]$remote.size -ne [int64]$local.Length) { throw "上传后大小不一致 $name：本地 $($local.Length) B / 远端 $($remote.size) B" }
        if ($remote.digest -and ($remote.digest -ne "sha256:$localSha")) { throw "上传后 SHA256 不一致 $name：本地 $localSha / 远端 $($remote.digest)" }
        Write-Host "  uploaded $name ($($remote.size) B, sha256 verified)"
    }
    # R4-07: publish only after every asset is uploaded and verified; a failed run leaves a draft, not a half release.
    $publishFile = Join-Path $tmp 'publish.json'
    [System.IO.File]::WriteAllText($publishFile, '{ "draft": false }', $utf8)
    $release = (Invoke-Api 'PATCH' "$apiBase/repos/$Repo/releases/$($release.id)" $publishFile) | ConvertFrom-Json
    Write-Host "==> published v${Version}: $($release.html_url)" -ForegroundColor Green
} finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
