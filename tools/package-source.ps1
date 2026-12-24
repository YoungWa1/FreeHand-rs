# Source archive helper: the "package the source tree" step that was missing from build.ps1.
#
# 用法：
#   pwsh -File tools\package-source.ps1                 # 输出到 <repo>\dist\freehand-rs-src.zip
#   pwsh -File tools\package-source.ps1 -Out E:\x.zip   # 指定输出
#
# 打进去的是"读得懂的东西"：源码、文档、脚本、夹具。不打进去的是"环境"：构建产物、依赖、运行时数据。
# 排除清单写死在这里，任何人跑同一条命令得到同一棵树；新增顶层产物目录时同步这份清单，不要临时手写 robocopy。
param(
    [string]$Out = (Join-Path (Split-Path $PSScriptRoot -Parent) 'dist\freehand-rs-src.zip')
)
$ErrorActionPreference = 'Stop'

$repo = Split-Path $PSScriptRoot -Parent
$directories = @(
    'target', 'target-build', '.git', '.cargo-home', 'node_modules', 'freehand-rs',
    '.freehand-home', '.webview-data', '.tmp-test', 'dist',
    # Work-tree and tool caches that are git-ignored but were still copied (F109/C6).
    '.scratch', '.agents', '.tmp-build', '__pycache__',
    'dist-app', '.electron'
)
# Ignored build by-products copied by robocopy in the past (F109/C6).
$files = @('*.pyc', 'drag-report.json')

$staging = Join-Path ([System.IO.Path]::GetTempPath()) ("freehand-src-" + [guid]::NewGuid().ToString('N'))
$tree = Join-Path $staging 'freehand-rs'
New-Item -ItemType Directory -Path $tree -Force | Out-Null

# Robocopy matches a bare directory name at any depth; use the absolute root path so only <repo>uild is excluded
# (desktop/build holds tracked packaging assets and must stay in the source archive).
$rootBuild = Join-Path $repo 'build'
$robocopyArgs = @($repo, $tree, '/E', '/NFL', '/NDL', '/NJH', '/NP', '/XD') + $directories + @($rootBuild) + @('/XF') + $files
& robocopy @robocopyArgs | Out-Null
# robocopy: 0-7 是成功（有差异），>=8 才是失败。
if ($LASTEXITCODE -ge 8) { throw "robocopy failed with exit code $LASTEXITCODE" }

New-Item -ItemType Directory -Path (Split-Path $Out -Parent) -Force | Out-Null
if (Test-Path -LiteralPath $Out) { Remove-Item -LiteralPath $Out -Force }
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory($tree, $Out, [System.IO.Compression.CompressionLevel]::Optimal, $true)
Remove-Item -LiteralPath $staging -Recurse -Force

$count = (Get-ChildItem -LiteralPath $Out).Length
Write-Host ("source archive: {0} ({1:N1} KB)" -f $Out, ($count / 1KB))
