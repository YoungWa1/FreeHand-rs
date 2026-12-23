#requires -Version 7.1
<#
.SYNOPSIS
    一条命令出发布：安装包 + 源码 zip + 提交/推送 + GitHub Release + 上传资产。

.DESCRIPTION
    对应 docs/28 §4 / §6 的“发布流程脚本化”。步骤：
      1. desktop\scripts\package-exe.ps1 -ProductVersion <Version>（构建 NSIS 安装包，同步 APP_VERSION）
      2. tools\package-source.ps1（源码 zip）
      3. git add/commit（有变更时）、push main（重试）
      4. GitHub REST API 建 release（tag v<Version>，target main；已存在则复用）
      5. 上传 .exe 与 .zip 资产，打印 URL 与 SHA256

    凭据：优先 $env:GITHUB_TOKEN；否则从 Git Credential Manager（`git credential fill`）读取。

.EXAMPLE
    pwsh -File tools\release.ps1 -Version 0.1.5.26 -NotesFile notes.md
#>
param(
    [Parameter(Mandatory)][string]$Version,
    [string]$NotesFile = '',
    [string]$CommitMessage = '',
    [switch]$SkipTests,
    [switch]$AllowUnsigned,
    [switch]$SkipBuild,
    [switch]$NoPush,
    [string]$Repo = ''
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
if ($Version -notmatch '^\d+\.\d+\.\d+(\.\d+)?$') { throw "版本号必须是三段或四段数字：$Version" }
. (Join-Path $root 'env.ps1') -Quiet

function Invoke-Checked([string]$what, [scriptblock]$block) {
    Write-Host "==> $what" -ForegroundColor Cyan
    & $block
    if ($LASTEXITCODE -ne 0) { throw "$what 失败（exit $LASTEXITCODE）" }
}

# 1. 静态门禁 + 测试（可跳过）
Invoke-Checked 'cargo test -p freehand-gates --test gates repository_static_checks_pass' { pwsh -NoProfile -File (Join-Path $root 'build.ps1') test -p freehand-gates --test gates repository_static_checks_pass }
Invoke-Checked 'cargo test -p freehand-gates --test gates acceptance_gate_passes' { pwsh -NoProfile -File (Join-Path $root 'build.ps1') test -p freehand-gates --test gates acceptance_gate_passes }
Invoke-Checked 'cargo test -p freehand-gates --test gates parity_guard_passes' { pwsh -NoProfile -File (Join-Path $root 'build.ps1') test -p freehand-gates --test gates parity_guard_passes }
$installer = Join-Path $root "dist\installer\FreeHand_${Version}_x64-setup.exe"
$sourceZip = Join-Path $root "dist\freehand-rs-src-$Version.zip"
if ($SkipBuild) {
    # Resume a run whose push/API step failed: reuse the artifacts already produced for this version.
    foreach ($p in @($installer, $sourceZip)) { if (-not (Test-Path -LiteralPath $p)) { throw "缺少已有产物：$p（去掉 -SkipBuild 重新构建）" } }
    Write-Host '==> 跳过测试与打包，复用已有产物' -ForegroundColor Yellow
} else {
    if (-not $SkipTests) {
        # The same gates CI runs (F108): formatting, clippy, the workspace suite, the Electron+TS desktop tests and frontend tests.
        Invoke-Checked 'cargo fmt --all --check' { pwsh -NoProfile -File (Join-Path $root 'build.ps1') fmt --all --check }
        Invoke-Checked 'cargo clippy（workspace）' { pwsh -NoProfile -File (Join-Path $root 'build.ps1') clippy --workspace --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks }
        Invoke-Checked 'cargo test（workspace）' { pwsh -NoProfile -File (Join-Path $root 'build.ps1') test --workspace --no-fail-fast }
        Invoke-Checked 'desktop Electron+TypeScript tests' { pwsh -NoProfile -File (Join-Path $root 'desktop\scripts\build-desktop.ps1') -TestOnly }
        Invoke-Checked 'web frontend tests' { node --test (Join-Path $root 'tools\web-tests\dom.test.mjs'), (Join-Path $root 'tools\web-tests\frontend-state.test.mjs'), (Join-Path $root 'tools\web-tests\i18n.test.mjs'), (Join-Path $root 'tools\web-tests\i18n-coverage.test.mjs'), (Join-Path $root 'tools\web-tests\turn-fold.test.mjs') }
    }
    # 2. 安装包与源码包
    Invoke-Checked "package-exe $Version" { pwsh -NoProfile -File (Join-Path $root 'desktop\scripts\package-exe.ps1') -ProductVersion $Version }
    if (-not (Test-Path -LiteralPath $installer)) { throw "安装包未生成：$installer" }
    Invoke-Checked "package-source $Version" { pwsh -NoProfile -File (Join-Path $root 'tools\package-source.ps1') -Out $sourceZip }
}

$shaOf = { param($p) (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash.ToLowerInvariant() }
$exeSha = & $shaOf $installer
$zipSha = & $shaOf $sourceZip
$exeName = Split-Path $installer -Leaf
$zipName = Split-Path $sourceZip -Leaf
Write-Host "  $exeName  $((Get-Item $installer).Length) B  $exeSha"
Write-Host "  $zipName  $((Get-Item $sourceZip).Length) B  $zipSha"

# 3. 提交与推送
if (-not $NoPush) {
    Invoke-Checked 'git add' { git add -A }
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

# 4. GitHub 凭据（env 优先，否则 GCM）
$token = $env:GITHUB_TOKEN
if (-not $token) {
    $lines = "protocol=https`nhost=github.com`n`n" | git credential fill 2>$null
    $hit = $lines | Where-Object { $_ -like 'password=*' } | Select-Object -First 1
    if ($hit) { $token = $hit.Substring(9) }
}
if (-not $token) { throw '没有 GitHub 凭据：设置 $env:GITHUB_TOKEN 或先通过 git 登录一次 GitHub' }
if (-not $Repo) {
    $origin = git remote get-url origin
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
$manifestPath = Join-Path $tmp 'update-manifest.json'
$manifestSigPath = Join-Path $tmp 'update-manifest.json.sig'
$manifest = [ordered]@{ version = $Version; assets = @([ordered]@{ name = $exeName; sha256 = $exeSha }) }
[System.IO.File]::WriteAllText($manifestPath, ($manifest | ConvertTo-Json -Depth 5), $utf8)
$signKey = if ($env:FREEHAND_UPDATE_SIGN_KEY) { $env:FREEHAND_UPDATE_SIGN_KEY } else { '' }
$signed = $false
if ($signKey -and (Test-Path -LiteralPath $signKey)) {
    # `node -e <script> <arg1> <arg2>` exposes the user arguments at argv[1]/argv[2] (argv[0] is the node binary;
    # there is no script filename). Reading argv[2]/argv[3] tried to parse the manifest as a private key and made
    # every signed release fail with ERR_OSSL_UNSUPPORTED before the GitHub API was called.
    $signScript = 'const c=require("crypto"),f=require("fs");const k=c.createPrivateKey(f.readFileSync(process.argv[1],"utf8"));const d=f.readFileSync(process.argv[2]);process.stdout.write(c.sign(null,d,k).toString("hex"));'
    $sigHex = (& node -e $signScript $signKey $manifestPath | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or $sigHex.Length -ne 128) { throw "签名 update-manifest.json 失败（node exit $LASTEXITCODE, sig=$($sigHex.Length) hex）" }
    [System.IO.File]::WriteAllText($manifestSigPath, $sigHex, $utf8)
    $signed = $true
    Write-Host "  update-manifest.json signed (ed25519, $($sigHex.Length) hex)" -ForegroundColor Green
} else {
    if (-not $AllowUnsigned) {
        throw '未设置 FREEHAND_UPDATE_SIGN_KEY（ed25519 私钥 PKCS#8 PEM）：默认拒绝发布无签名清单；确需发布请显式加 -AllowUnsigned。'
    }
    Write-Host '  [警告] 未设置 FREEHAND_UPDATE_SIGN_KEY：按 -AllowUnsigned 发布不带签名清单，桌面壳只提示、不会自动安装更新。' -ForegroundColor Yellow
}

function Invoke-Api([string]$method, [string]$url, [string]$bodyFile = '', [string]$uploadFile = '') {
    $args = @('-s', '-X', $method, '-H', "@$headerFile", '-H', 'Accept: application/vnd.github+json')
    if ($uploadFile) {
        $args += @('-H', 'Content-Type: application/octet-stream', '--data-binary', "@$uploadFile")
    } elseif ($bodyFile) {
        $args += @('-H', 'Content-Type: application/json', '--data-binary', "@$bodyFile")
    }
    $out = & curl.exe @args $url
    return $out
}

try {
    $commit = (git rev-parse --short HEAD).Trim()
    $notes = if ($NotesFile -and (Test-Path -LiteralPath $NotesFile)) { Get-Content -LiteralPath $NotesFile -Raw } else { "变更见提交 $commit。" }
    $body = @"
## FreeHand $Version

$notes

### 附件
- ``$exeName`` — SHA256 ``$exeSha``
- ``$zipName`` — SHA256 ``$zipSha``
"@
    if ($signed) { $body += "`n- ``update-manifest.json`` + ``update-manifest.json.sig`` — ed25519-signed SHA-256 manifest`n" }
    $payload = [ordered]@{
        tag_name         = "v$Version"
        target_commitish = 'main'
        name             = "FreeHand $Version"
        body             = $body
        draft            = $false
        prerelease       = $false
    }
    $jsonFile = Join-Path $tmp 'release.json'
    [System.IO.File]::WriteAllText($jsonFile, ($payload | ConvertTo-Json -Depth 5), $utf8)

    $existing = Invoke-Api 'GET' "https://api.github.com/repos/$Repo/releases/tags/v$Version"
    $release = $null
    try { $release = $existing | ConvertFrom-Json } catch { }
    if ($release -and $release.id) {
        Write-Host "==> 复用已存在的 release v$Version（id $($release.id)）" -ForegroundColor Yellow
    } else {
        $created = Invoke-Api 'POST' "https://api.github.com/repos/$Repo/releases" $jsonFile
        $release = $created | ConvertFrom-Json
        if (-not $release.id) { throw "创建 release 失败：$created" }
    }
    Write-Host "==> Release: $($release.html_url)" -ForegroundColor Green

    $uploads = @(@($exeName, $installer), @($zipName, $sourceZip))
    if ($signed) {
        $uploads += @(@('update-manifest.json', $manifestPath), @('update-manifest.json.sig', $manifestSigPath))
    }
    foreach ($pair in $uploads) {
        $name, $file = $pair
        $uploaded = Invoke-Api 'POST' "https://uploads.github.com/repos/$Repo/releases/$($release.id)/assets?name=$name" '' $file
        $asset = $uploaded | ConvertFrom-Json
        if (-not $asset.id) { throw "上传失败 $name：$uploaded" }
        Write-Host "  uploaded $name ($($asset.size) B)"
    }
    Write-Host "done: $($release.html_url)" -ForegroundColor Green
} finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
