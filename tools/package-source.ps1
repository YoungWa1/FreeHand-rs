# Source archive helper: the "package the source tree" step that was missing from build.ps1.
#
# 用法：
#   pwsh -File tools\package-source.ps1                 # 输出到 <repo>\dist\freehand-rs-src.zip
#   pwsh -File tools\package-source.ps1 -Out E:\x.zip   # 指定输出
#
# 打进去的是"读得懂的东西"：源码、文档、脚本、夹具。不打进去的是"环境"：构建产物、依赖、运行时数据。
# 文件清单直接来自 git（docs/30 L-9）：已跟踪文件加上工作树里未忽略的新文件（提交前新增的也算），
# .gitignore 就是唯一的排除清单；不再用 robocopy，也不维护第二份目录/文件黑名单。
param(
    [string]$Out = (Join-Path (Split-Path $PSScriptRoot -Parent) 'dist\freehand-rs-src.zip')
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent

if (-not (Get-Command git -ErrorAction SilentlyContinue)) { throw 'git is required to list the source files' }
$previousEncoding = [Console]::OutputEncoding
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
try {
    # -c: tracked (index) files, -o: untracked files, --exclude-standard: apply .gitignore rules like git status.
    $raw = & git -C $repo ls-files -z -c -o --exclude-standard
    if ($LASTEXITCODE -ne 0) { throw "git ls-files failed with exit code $LASTEXITCODE" }
} finally {
    [Console]::OutputEncoding = $previousEncoding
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
    $outDirectory = Split-Path -Parent $Out
    if ($outDirectory) { New-Item -ItemType Directory -Path $outDirectory -Force | Out-Null }
    if (Test-Path -LiteralPath $Out) { Remove-Item -LiteralPath $Out -Force }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::CreateFromDirectory($tree, $Out, [System.IO.Compression.CompressionLevel]::Optimal, $true)
} finally {
    Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue
}

$count = (Get-ChildItem -LiteralPath $Out).Length
Write-Host ("source archive: {0} ({1:N1} KB, {2} files)" -f $Out, ($count / 1KB), $copied)
