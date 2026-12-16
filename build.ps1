# Build/test helper.
#
# 用法：
#   pwsh -File build.ps1 build                     # cargo build，整个 workspace
#   pwsh -File build.ps1 test                      # cargo test，整个 workspace
#   pwsh -File build.ps1 test -p freehand-core -- --nocapture
#
# 本机有两个绕不开的事实，脚本在这里自动处理（不装软件、不改系统）：
#   * cargo 不在系统 PATH，rustup 需要 RUSTUP_HOME：由 `env.ps1` 发现并设进本进程；
#   * MSVC 环境只能由 VsDevCmd 注入，且必须与 cargo 在同一个 cmd 会话里执行。
# 因此本脚本裸用即可；手工设 CARGO_HOME/RUSTUP_HOME/PATH/TMP 仍然有效（env.ps1 优先尊重已有值）。
#
# 参数不声明 `param(...)`，而是直接读 `$args`：PowerShell 的参数绑定会把 cargo 自己的短参数
# （`-p`、`-D` 等）当成脚本/公共参数的缩写（`-p` 撞 `-ProgressAction`，`-D` 撞 `-Debug`）而报
# “参数名不明确”，`build.ps1 test -p freehand-core` 曾经因此根本跑不起来。没有 `param` 块时
# 所有参数原样落在 `$args` 里，脚本只做转发。
$argv = @($args)
if ($argv.Count -lt 1 -or -not $argv[0]) {
    Write-Error '用法: pwsh -File build.ps1 <build|test|check|clippy|fmt|...> [cargo 参数...]'
    exit 2
}
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot 'env.ps1') -Quiet

$vs = 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\Tools\VsDevCmd.bat'
if (-not (Test-Path -LiteralPath $vs)) {
    Write-Error ("找不到 VsDevCmd.bat：$vs`n" +
        'MSVC 的 link.exe 只能从这里取得；本机应装 VS 2022 BuildTools（未安装时不要在源码里找替代方案）。')
    exit 1
}

$cargo = @($argv | ForEach-Object { [string]$_ })
# 参数里可能含空格（例如带路径的 --manifest-path）；cmd 需要引号，cargo 自己会剥掉。
$quoted = $cargo | ForEach-Object {
    if ($_ -match '[ \t"]') { '"' + ($_ -replace '"', '\"') + '"' } else { $_ }
}
$cmd = 'call "{0}" -arch=x64 -no_logo >nul 2>nul && cargo {1}' -f $vs, ($quoted -join ' ')
cmd /c $cmd
exit $LASTEXITCODE
