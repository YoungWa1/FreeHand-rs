# Source archive helper: the "package the source tree" step that was missing from build.ps1.
#
# 用法：
#   pwsh -File tools\package-source.ps1                      # 工作树打包：已跟踪 + 未忽略的新文件（兼容旧行为）
#   pwsh -File tools\package-source.ps1 -Commit HEAD         # 从 git 提交对象打包（发布用：与发布提交一致）
#   pwsh -File tools\package-source.ps1 -Commit <sha> -Out E:\x.zip
#
# 打进去的是"读得懂的东西"：源码、文档、脚本、夹具。不打进去的是"环境"：构建产物、依赖、运行时数据。
# 默认模式（不传 -Commit）文件清单来自工作树（git ls-files -c -o --exclude-standard，兼容旧行为）；
# -Commit 模式只从已提交树（git archive）取文件，工作树里的未提交改动/未跟踪文件不会进入 zip，
# 保证源码包与发布提交严格一致。两种模式都不维护第二份目录/文件黑名单。
param(
    [string]$Out = (Join-Path (Split-Path $PSScriptRoot -Parent) 'dist\freehand-rs-src.zip'),
    # 要打包的 git 提交（ref 或 sha）。留空 = 兼容旧行为，按当前工作树打包。
    [string]$Commit = '',
    # 仓库根目录（默认本脚本上一级；测试可指向临时 git 仓库）。
    [string]$RepoRoot = ''
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$repo = if ($RepoRoot) { [System.IO.Path]::GetFullPath($RepoRoot) } else { Split-Path $PSScriptRoot -Parent }
$zipPrefix = 'freehand-rs/'

if (-not (Get-Command git -ErrorAction SilentlyContinue)) { throw 'git is required to list the source files' }
$previousEncoding = [Console]::OutputEncoding
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
try {
    if ($Commit) {
        # Capture $LASTEXITCODE right after the native command: a pipeline (Select-Object -First 1) can clear it.
        $resolvedRaw = & git -C $repo rev-parse --verify "$Commit^{commit}" 2>$null
        $resolveCode = $LASTEXITCODE
        $resolved = ''
        if ($resolvedRaw) {
            $first = if ($resolvedRaw -is [array]) { $resolvedRaw[0] } else { $resolvedRaw }
            $resolved = ([string]$first).Trim()
        }
        if ($resolveCode -ne 0 -or -not $resolved) { throw "git rev-parse 无法解析提交：$Commit" }
        $rawTree = & git -C $repo ls-tree -r -z --name-only $resolved
        if ($LASTEXITCODE -ne 0) { throw "git ls-tree failed with exit code $LASTEXITCODE" }
    } else {
        $resolved = ''
        # -c: tracked (index) files, -o: untracked files, --exclude-standard: apply .gitignore rules like git status.
        $raw = & git -C $repo ls-files -z -c -o --exclude-standard
        if ($LASTEXITCODE -ne 0) { throw "git ls-files failed with exit code $LASTEXITCODE" }
    }
} finally {
    [Console]::OutputEncoding = $previousEncoding
}

$outDirectory = Split-Path -Parent $Out
if ($outDirectory) { New-Item -ItemType Directory -Path $outDirectory -Force | Out-Null }

if ($Commit) {
    $paths = (@($rawTree) -join "`0") -split "`0" | Where-Object { $_ -ne '' }
    if (@($paths).Count -eq 0) { throw "提交 $resolved 里没有可打包的文件" }
    $tmpZip = Join-Path ([System.IO.Path]::GetTempPath()) ("freehand-src-" + [guid]::NewGuid().ToString('N') + '.zip')
    try {
        # git archive 只读取提交对象（不含工作树改动/未跟踪文件），--prefix 保持与旧模式相同的 freehand-rs/ 根目录。
        & git -C $repo archive --format=zip "--prefix=$zipPrefix" -o $tmpZip $resolved
        if ($LASTEXITCODE -ne 0) { throw "git archive failed with exit code $LASTEXITCODE" }
        if (-not (Test-Path -LiteralPath $tmpZip -PathType Leaf)) { throw "git archive 没有产出 zip：$resolved" }
        if (Test-Path -LiteralPath $Out) { Remove-Item -LiteralPath $Out -Force }
        Move-Item -LiteralPath $tmpZip -Destination $Out -Force
    } finally {
        if (Test-Path -LiteralPath $tmpZip) { Remove-Item -LiteralPath $tmpZip -Force -ErrorAction SilentlyContinue }
    }
    $copied = @($paths).Count
    $count = (Get-Item -LiteralPath $Out).Length
    $short = $resolved.Substring(0, [Math]::Min(12, $resolved.Length))
    Write-Host ("source archive: {0} ({1:N1} KB, {2} files, commit {3})" -f $Out, ($count / 1KB), $copied, $short)
    exit 0
}

$paths = (@($raw) -join "`0") -split "`0" | Where-Object { $_ -ne '' }

$staging = Join-Path ([System.IO.Path]::GetTempPath()) ("freehand-src-" + [guid]::NewGuid().ToString('N'))
$tree = Join-Path $staging 'freehand-rs'
$copied = 0
try {
    New-Item -ItemType Directory -Path $tree -Force | Out-Null
    foreach ($relative in $paths) {
        $native = $relative.Replace('/', [System.IO.Path]::DirectorySeparatorChar)
        $source = Join-Path $repo $native
        # The index can list a file deleted in the work tree but not yet staged for deletion.
        if (-not (Test-Path -LiteralPath $source -PathType Leaf)) { continue }
        $target = Join-Path $tree $native
        $parent = Split-Path -Parent $target
        if (-not (Test-Path -LiteralPath $parent)) { New-Item -ItemType Directory -Path $parent -Force | Out-Null }
        [System.IO.File]::Copy($source, $target, $true)
        $copied++
    }
    if ($copied -eq 0) { throw 'git ls-files listed no source files' }
    if (Test-Path -LiteralPath $Out) { Remove-Item -LiteralPath $Out -Force }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::CreateFromDirectory($tree, $Out, [System.IO.Compression.CompressionLevel]::Optimal, $true)
} finally {
    Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue
}

$count = (Get-ChildItem -LiteralPath $Out).Length
Write-Host ("source archive: {0} ({1:N1} KB, {2} files, working tree)" -f $Out, ($count / 1KB), $copied)
