# 清理测试构建的陈旧哈希目录（源码评审 2027-01-02 F9）。
#
# 每次 `cargo test` 链接都会在 `debug/build/<crate>/<hash>/out` 留下一个测试 exe + PDB（约 250 MB），
# 历史哈希目录会累积到数十 GB，曾把 C 盘写满并导致 LNK1285（PDB 损坏）/ LNK1140（PDB 超出限制）失败。
# 本脚本只删除 `freehand-*` 包下比 -KeepDays 更旧的哈希目录，保留当前构建与第三方依赖；不触碰源码和 deps/。
#
#   pwsh -File scripts/clean-test-cache.ps1                # 清理 7 天前的历史哈希目录
#   pwsh -File scripts/clean-test-cache.ps1 -WhatIf         # 只列出将删除的目录和大小
#   pwsh -File scripts/clean-test-cache.ps1 -KeepDays 0     # 清理除今天以外的全部历史目录
param(
    [int]$KeepDays = 7,
    [string]$TargetDir = $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path (Get-Location) 'target' }),
    [switch]$WhatIf
)

$ErrorActionPreference = 'Stop'
$cutoff = (Get-Date).AddDays(-$KeepDays)
$build = Join-Path $TargetDir 'debug\build'
if (-not (Test-Path -LiteralPath $build)) {
    Write-Host "没有找到 $build（先跑一次 cargo test，或设置 CARGO_TARGET_DIR）"
    exit 0
}

$freed = 0L
$removed = 0
foreach ($crate in Get-ChildItem -LiteralPath $build -Directory -Filter 'freehand-*') {
    foreach ($hash in Get-ChildItem -LiteralPath $crate.FullName -Directory) {
        if ($hash.LastWriteTime -ge $cutoff) { continue }
        $size = [long](Get-ChildItem -LiteralPath $hash.FullName -File -ErrorAction SilentlyContinue |
            Measure-Object -Property Length -Sum).Sum
        if ($WhatIf) {
            Write-Host ("将删除：{0}（{1} MB）" -f $hash.FullName, [math]::Round($size / 1MB))
        } else {
            # 用 .NET 的目录删除接口替代 PowerShell 删除命令：脚本要清理的正是数百 MB 的旧目录。
            [System.IO.Directory]::Delete($hash.FullName, $true)
        }
        $freed += $size
        $removed++
    }
}

$verb = if ($WhatIf) { '将释放' } else { '已释放' }
Write-Host ("{0} {1} 个旧哈希目录，约 {2} MB" -f $verb, $removed, [math]::Round($freed / 1MB))
