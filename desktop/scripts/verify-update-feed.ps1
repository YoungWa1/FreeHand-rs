#requires -Version 7.1
<#
.SYNOPSIS
    离线校验 Tauri 自动更新 feed（latest.json）。全程不联网。

.DESCRIPTION
    这是 release-updates.js 三条防呆在 Tauri 侧的重写，覆盖：
      1. 版本单调：新版本必须大于当前版本 / 上一份 feed 的版本，且 tag 与版本一致；
      2. 产物齐套：latest.json 必须带齐四平台键，每项有 url，本地有对应产物；
      3. 签名存在：每项 signature 非空且格式像 minisign；-ArtifactDir 下必须有同名 .sig，
         且 .sig 内容与 feed 里的 signature 完全一致。

    latest.json 的平台键是 {os}-{arch}（不是 target triple）：
      darwin-aarch64 / darwin-x86_64 / linux-x86_64 / windows-x86_64
    每个键的值形如：
      { "signature": "untrusted comment: ...\nRWT...", "url": "https://.../FreeHand_0.2.0_x64-setup.exe" }

.EXAMPLE
    pwsh -File scripts/verify-update-feed.ps1 -Feed latest.json -CurrentVersion 0.1.0

.EXAMPLE
    # 本地发布目录：既校验结构，也校验产物与 .sig 是否真的在旁边
    pwsh -File scripts/verify-update-feed.ps1 -Feed dist/latest.json -ArtifactDir dist -CurrentVersion 0.1.0
#>
[CmdletBinding()]
param(
    # latest.json 路径；给目录时自动找 <目录>/latest.json。
    [Parameter(Mandatory, Position = 0)]
    [string]$Feed,

    # 当前已安装版本；给了就要求 feed 版本严格更大（版本单调）。
    [string]$CurrentVersion,

    # 上一份 feed；给了就要求本 feed 版本严格更大。
    [string]$PreviousFeed,

    # 发布 tag，如 v0.2.0；给了就要求 tag == "v" + version。
    [string]$Tag,

    # 必须存在的平台键。
    [string[]]$Platforms = @('darwin-aarch64', 'darwin-x86_64', 'linux-x86_64', 'windows-x86_64'),

    # 允许平台键不全（本地联调残缺 feed 时用；发布前不要带）。
    [switch]$AllowMissingPlatforms,

    # 本地产物目录：校验每个平台 url 的文件名存在，以及同名 .sig 存在且内容一致。
    [string]$ArtifactDir,

    # 允许 http://（默认只接受 https://）。
    [switch]$AllowHttp
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

$script:failures = [System.Collections.Generic.List[string]]::new()
$script:checks = 0

function Add-Pass([string]$Text) {
    $script:checks++
    Write-Host "  [通过] $Text" -ForegroundColor Green
}

function Add-Fail([string]$Text) {
    $script:checks++
    $script:failures.Add($Text)
    Write-Host "  [失败] $Text" -ForegroundColor Red
}

function Add-Info([string]$Text) {
    Write-Host "         $Text" -ForegroundColor DarkGray
}

# 语义化版本：只比较 major.minor.patch 与 prerelease，够用于单调性判断。
function ConvertTo-Semver([string]$Value) {
    if ([string]::IsNullOrWhiteSpace($Value)) { return $null }
    $match = [regex]::Match($Value.Trim(),
        '^(?<major>0|[1-9]\d*)\.(?<minor>0|[1-9]\d*)\.(?<patch>0|[1-9]\d*)(?:-(?<pre>[0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$')
    if (-not $match.Success) { return $null }
    return [pscustomobject]@{
        Raw        = $Value.Trim()
        Major      = [int]$match.Groups['major'].Value
        Minor      = [int]$match.Groups['minor'].Value
        Patch      = [int]$match.Groups['patch'].Value
        Prerelease = $match.Groups['pre'].Value
    }
}

function Compare-Semver($Left, $Right) {
    foreach ($part in 'Major', 'Minor', 'Patch') {
        if ($Left.$part -ne $Right.$part) { return [math]::Sign($Left.$part - $Right.$part) }
    }
    # 没有 prerelease 的版本更高（1.0.0 > 1.0.0-rc.1）。
    $leftPre = $Left.Prerelease
    $rightPre = $Right.Prerelease
    if ([string]::IsNullOrEmpty($leftPre) -and [string]::IsNullOrEmpty($rightPre)) { return 0 }
    if ([string]::IsNullOrEmpty($leftPre)) { return 1 }
    if ([string]::IsNullOrEmpty($rightPre)) { return -1 }
    $leftParts = $leftPre -split '\.'
    $rightParts = $rightPre -split '\.'
    for ($i = 0; $i -lt [math]::Max($leftParts.Count, $rightParts.Count); $i++) {
        if ($i -ge $leftParts.Count) { return -1 }
        if ($i -ge $rightParts.Count) { return 1 }
        $a = $leftParts[$i]
        $b = $rightParts[$i]
        $aNumeric = $a -match '^\d+$'
        $bNumeric = $b -match '^\d+$'
        if ($aNumeric -and $bNumeric) {
            $diff = [int]$a - [int]$b
            if ($diff -ne 0) { return [math]::Sign($diff) }
        } elseif ($aNumeric) {
            return -1
        } elseif ($bNumeric) {
            return 1
        } else {
            $cmp = [string]::CompareOrdinal($a, $b)
            if ($cmp -ne 0) { return [math]::Sign($cmp) }
        }
    }
    return 0
}

# minisign .sig 的内容是“untrusted comment 行 + base64 行”，latest.json 存的是整段文本。
function Test-MinisignSignature([string]$Signature) {
    if ([string]::IsNullOrWhiteSpace($Signature)) { return '签名为空' }
    $lines = @($Signature -split "\r?\n" | Where-Object { $_.Trim().Length -gt 0 })
    if ($lines.Count -eq 0) { return '签名为空' }
    $body = $null
    if ($lines[0] -like 'untrusted comment:*') {
        if ($lines.Count -lt 2) { return '只有 untrusted comment，缺少签名正文' }
        $body = $lines[1].Trim()
    } else {
        $body = $lines[0].Trim()
    }
    if ($body.Length -lt 48) { return "签名正文太短（$($body.Length) 字符），不像 minisign" }
    if ($body -notmatch '^[A-Za-z0-9+/=]+$') { return '签名正文不是 base64' }
    return $null
}

# 归一化空白后比较，避免 CRLF / 行尾差异造成误报。
function Get-CompactText([string]$Text) {
    return ($Text -replace '\s+', '')
}

# ---- 0. 定位文件 -----------------------------------------------------------
if (Test-Path -LiteralPath $Feed -PathType Container) {
    $Feed = Join-Path $Feed 'latest.json'
}
if (-not (Test-Path -LiteralPath $Feed)) {
    Write-Host "[失败] 找不到 feed：$Feed" -ForegroundColor Red
    exit 1
}
$Feed = (Resolve-Path -LiteralPath $Feed).Path

Write-Host ''
Write-Host "校验更新 feed：$Feed" -ForegroundColor Cyan
Write-Host ''

# ---- 1. JSON 可解析 --------------------------------------------------------
# 注意变量名不能叫 $Feed：强类型参数 [string]$Feed 会把赋值强制转成字符串。
try {
    $raw = Get-Content -LiteralPath $Feed -Raw -Encoding utf8
    $document = $raw | ConvertFrom-Json
    Add-Pass 'JSON 可解析'
} catch {
    Add-Fail "JSON 不可解析：$($_.Exception.Message)"
    Write-Host ''
    Write-Host '校验未通过。' -ForegroundColor Red
    exit 1
}

if ($null -eq $document -or $document -isnot [pscustomobject]) {
    Add-Fail 'JSON 顶层必须是对象'
    Write-Host ''
    Write-Host '校验未通过。' -ForegroundColor Red
    exit 1
}

# ---- 2. 版本字段 -----------------------------------------------------------
$version = ConvertTo-Semver ([string]$document.version)
if (-not $version) {
    Add-Fail "version 缺失或不是合法语义化版本：'$($document.version)'"
} else {
    Add-Pass "version = $($version.Raw)"
}

if ($document.PSObject.Properties.Name -contains 'pub_date' -and $document.pub_date) {
    $parsedDate = [datetimeoffset]::MinValue
    if ([datetimeoffset]::TryParse([string]$document.pub_date, [ref]$parsedDate)) {
        Add-Pass "pub_date = $($document.pub_date)"
    } else {
        Add-Fail "pub_date 不是可解析的时间：'$($document.pub_date)'"
    }
}

# 三条防呆之一：版本单调（相对于已安装版本 / 上一份 feed）。
$comparisonBase = $null
$comparisonLabel = $null
if ($CurrentVersion) {
    $comparisonBase = ConvertTo-Semver $CurrentVersion
    $comparisonLabel = "当前版本 $CurrentVersion"
    if (-not $comparisonBase) { Add-Fail "CurrentVersion 不是合法语义化版本：'$CurrentVersion'" }
}
if ($PreviousFeed) {
    if (-not (Test-Path -LiteralPath $PreviousFeed)) {
        Add-Fail "找不到上一份 feed：$PreviousFeed"
    } else {
        try {
            $previous = Get-Content -LiteralPath $PreviousFeed -Raw -Encoding utf8 | ConvertFrom-Json
            $comparisonBase = ConvertTo-Semver ([string]$previous.version)
            $comparisonLabel = "上一份 feed 的 $($previous.version)"
            if (-not $comparisonBase) { Add-Fail "上一份 feed 的 version 不合法：'$($previous.version)'" }
        } catch {
            Add-Fail "上一份 feed 不可解析：$($_.Exception.Message)"
        }
    }
}
if ($comparisonBase -and $version) {
    if ((Compare-Semver $version $comparisonBase) -gt 0) {
        Add-Pass "版本单调递增：$($comparisonBase.Raw) -> $($version.Raw)"
    } else {
        Add-Fail "版本未单调递增：$($comparisonBase.Raw) -> $($version.Raw)（拒绝覆盖/回退）"
    }
}

if ($Tag) {
    if ($version -and $Tag -eq "v$($version.Raw)") {
        Add-Pass "tag 与版本一致：$Tag"
    } else {
        Add-Fail "tag 与版本不一致：tag='$Tag'，version='$($version.Raw)'"
    }
}

# ---- 3. 平台键与每项字段 ---------------------------------------------------
$platformObject = $document.platforms
if ($null -eq $platformObject -or $platformObject -isnot [pscustomobject]) {
    Add-Fail 'platforms 缺失或不是对象'
    Write-Host ''
    Write-Host '校验未通过。' -ForegroundColor Red
    exit 1
}

$present = @($platformObject.PSObject.Properties.Name)
Add-Info ("发现的平台键：" + $(if ($present.Count) { $present -join ', ' } else { '（无）' }))

foreach ($key in $Platforms) {
    $entry = $platformObject.PSObject.Properties[$key]
    if (-not $entry) {
        if ($AllowMissingPlatforms) {
            Write-Host "  [警告] 缺少平台键 $key（-AllowMissingPlatforms 放行）" -ForegroundColor Yellow
        } else {
            Add-Fail "缺少平台键 $key"
        }
        continue
    }

    $value = $entry.Value
    if ($null -eq $value -or $value -isnot [pscustomobject]) {
        Add-Fail "$key 的值不是对象"
        continue
    }

    $url = [string]$value.url
    $signature = [string]$value.signature

    # 三条防呆之一：产物齐套（每一项都必须能被下载）。
    if ([string]::IsNullOrWhiteSpace($url)) {
        Add-Fail "$key.url 为空"
    } else {
        $uri = $null
        if (-not [uri]::TryCreate($url, [System.UriKind]::Absolute, [ref]$uri)) {
            Add-Fail "$key.url 不是绝对 URL：$url"
        } elseif ($uri.Scheme -notin @('https', 'http')) {
            Add-Fail "$key.url 协议是 $($uri.Scheme)，只接受 http(s)：$url"
        } elseif ($uri.Scheme -eq 'http' -and -not $AllowHttp) {
            Add-Fail "$key.url 是 http，发布态必须 https：$url"
        } else {
            Add-Pass "$key.url = $url"
        }
    }

    # 三条防呆之一：签名存在。
    $signatureProblem = Test-MinisignSignature $signature
    if ($signatureProblem) {
        Add-Fail "$key.signature 有误：$signatureProblem"
    } else {
        Add-Pass "$key.signature 非空且格式像 minisign"
    }

    if (-not $url) { continue }

    # 本地发布目录：产物与 .sig 必须真的在旁边。
    if ($ArtifactDir) {
        $artifactDirFull = (Resolve-Path -LiteralPath $ArtifactDir -ErrorAction SilentlyContinue)
        if (-not $artifactDirFull) {
            Add-Fail "ArtifactDir 不存在：$ArtifactDir"
            continue
        }
        $fileName = [System.Uri]::UnescapeDataString(([uri]$url).Segments[-1])
        $artifactPath = Join-Path $artifactDirFull.Path $fileName
        if (-not (Test-Path -LiteralPath $artifactPath -PathType Leaf)) {
            Add-Fail "$key 的产物不在 ArtifactDir：$fileName"
            continue
        }
        if ((Get-Item -LiteralPath $artifactPath).Length -eq 0) {
            Add-Fail "$key 的产物是空文件：$fileName"
            continue
        }
        $sigPath = "$artifactPath.sig"
        if (-not (Test-Path -LiteralPath $sigPath -PathType Leaf)) {
            Add-Fail "$key 缺少签名文件：$fileName.sig"
            continue
        }
        $sigText = Get-Content -LiteralPath $sigPath -Raw -Encoding utf8
        if ([string]::IsNullOrWhiteSpace($sigText)) {
            Add-Fail "$key 的签名文件为空：$fileName.sig"
            continue
        }
        if ((Get-CompactText $sigText) -ne (Get-CompactText $signature)) {
            Add-Fail "$key 的 signature 与 $fileName.sig 内容不一致"
            continue
        }
        Add-Pass "$key 产物与 .sig 齐套：$fileName（$((Get-Item -LiteralPath $artifactPath).Length) 字节）"
    }
}

# ---- 结果 ------------------------------------------------------------------
Write-Host ''
if ($script:failures.Count -eq 0) {
    Write-Host "校验通过（$($script:checks) 项检查）。" -ForegroundColor Green
    exit 0
}

Write-Host "校验未通过：$($script:failures.Count) 处问题。" -ForegroundColor Red
foreach ($failure in $script:failures) {
    Write-Host "  - $failure" -ForegroundColor Red
}
exit 1
