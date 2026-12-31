<#
.SYNOPSIS
    本机工具链环境（Rust / NSIS / TMP；可选：Python、官方 Copilot CLI runtime、Rust Copilot 适配器），只设置**当前进程**的环境变量。

.DESCRIPTION
    本项目的构建、测试、文档脚本与打包都依赖几个不在系统 PATH 里的工具链位置。为了不改机器、不装软件，
    这些位置集中在这里发现一次，进程内生效；子进程（pwsh/cmd/cargo）继承。

    用法（任选一种）：
        . .\env.ps1                 # 在当前 shell 生效，之后可直接 cargo / pwsh -File build.ps1
        . .\env.ps1 -Quiet          # 同上但不打印清单（脚本内部用）
        pwsh -File .\env.ps1        # 只打印“当前发现的工具链”，不修改调用者

    自动引用：`build.ps1`、`desktop/scripts/build-desktop.ps1`、`desktop/scripts/package-exe.ps1` 都会在开头
    dot-source 本文件，因此它们**裸用也能成功**（不必先手工 export 一堆变量）。

    设计约束（需求方 2026-12-09）：不安装、不升级、不修改任何已装软件或系统设置；缺什么就报出可操作的位置。
#>
param(
    # 由其它脚本 dot-source 时传，避免每次构建都打印一遍清单。
    [switch]$Quiet
)

$ErrorActionPreference = 'Stop'

$problems = [System.Collections.Generic.List[string]]::new()

# 仓库位于 <Agent 根>/FreeHand-rs 时，上一级是本机工具链/共享临时目录所在的 Agent 根（不再写死盘符路径）。
$agentRoot = Split-Path -Parent $PSScriptRoot

# ---- Rust 工具链 ----------------------------------------------------------------------------------------------------
# 本机有两份工具链，内容相同、**完整性标签不同**：
#   * `E:\Agent\.cargo-home` / `.rustup` 在带 `Low Mandatory Level` 的目录树里 → 它们启动的进程是 Low IL，
#     写不了 `%TEMP%`（LNK1104）、MSYS 的 bash 也建不了命名对象（0xC0000022）；
#   * `%LOCALAPPDATA%\rust-env` 下有一份 Medium 树的副本（2026-12-09 复制，内容一致），优先用它。
# RUSTUP_HOME 是必需的：cargo 是 rustup 的 shim，缺它时会去碰 C:\Users\<user>\.rustup 并报“拒绝访问”。
$mediumRust = Join-Path $env:LOCALAPPDATA 'rust-env'
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME }
    elseif (Test-Path -LiteralPath (Join-Path $mediumRust 'cargo-home\bin\cargo.exe')) { Join-Path $mediumRust 'cargo-home' }
    elseif (Test-Path -LiteralPath (Join-Path $agentRoot '.cargo-home\bin\cargo.exe')) { Join-Path $agentRoot '.cargo-home' }
    else { $null }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME }
    elseif (Test-Path -LiteralPath (Join-Path $mediumRust 'rustup\toolchains')) { Join-Path $mediumRust 'rustup' }
    elseif (Test-Path -LiteralPath (Join-Path $agentRoot '.rustup\toolchains')) { Join-Path $agentRoot '.rustup' }
    else { $null }
if (-not $cargoHome -or -not (Test-Path -LiteralPath (Join-Path $cargoHome 'bin\cargo.exe'))) {
    $problems.Add('Rust：cargo 不在默认位置。设 CARGO_HOME 指向含 bin\cargo.exe 的目录（本机优先：%LOCALAPPDATA%\rust-env\cargo-home）。')
} else {
    $env:CARGO_HOME = $cargoHome
}
if (-not $rustupHome -or -not (Test-Path -LiteralPath (Join-Path $rustupHome 'toolchains'))) {
    $problems.Add('Rust：RUSTUP_HOME 缺失或没有 toolchains（本机优先：%LOCALAPPDATA%\rust-env\rustup）；缺它时 cargo 会报 “could not create home directory: C:\Users\<user>\.rustup: 拒绝访问”。')
} else {
    $env:RUSTUP_HOME = $rustupHome
}

if ($cargoHome) {
    $cargoBin = Join-Path $cargoHome 'bin'
    if (($env:PATH -split ';') -notcontains $cargoBin) { $env:PATH = "$cargoBin;$env:PATH" }
}

# ---- CARGO_TARGET_DIR（绕开工作区的 Low 完整性标签） -----------------------------------------------------------------
# `E:\Agent` 整棵目录树带 `Mandatory Label\Low Mandatory Level`（icacls 可证）。继承下来的每个 exe 都以 Low IL
# 运行，于是：链接器写不了 `%TEMP%`（LNK1104）；MSYS 的 bash 建不了 `\BaseNamedObjects\msys-…`（0xC0000022），
# terminal/tools_gate 这类真跑 bash 的测试全部失败。改标签需要管理员，本机没有；把**构建产物**放到 Medium 树
# 即可绕开，源码与工作区不动。
$cargoTarget = $env:CARGO_TARGET_DIR
if (-not $cargoTarget) {
    # 优先用与 Agent 目录同级的 fh-target（本机 E:h-target）：它不在 Low 完整性树里、也不占系统盘；
    # 存在即用，不再默认落到 %LOCALAPPDATA%h-target。
    $sibling = Join-Path (Split-Path -Parent $agentRoot) 'fh-target'
    $cargoTarget = if (Test-Path -LiteralPath $sibling) { $sibling } else { Join-Path $env:LOCALAPPDATA 'fh-target' }
    $env:CARGO_TARGET_DIR = $cargoTarget
}
if (-not (Test-Path -LiteralPath $cargoTarget)) { New-Item -ItemType Directory -Force -Path $cargoTarget | Out-Null }

# ---- TMP / TEMP -----------------------------------------------------------------------------------------------------
# 低完整性（Low IL）与 Medium 进程都能写 Low 目录，但 Low 进程写不了 Medium 的 %TEMP%（PermissionError/LNK1104）。
# 本机的工作区 `E:\Agent` 是 Low 树，所以默认把 TMP/TEMP 指到它下面的可写目录：两边都安全。工作区不可用时
# （换机）回落到系统 %TEMP%。
function Test-DirWritable([string]$Path) {
    if (-not $Path) { return $false }
    try {
        $probe = Join-Path $Path ("freehand-env-probe-{0}.tmp" -f [guid]::NewGuid().ToString('N'))
        [System.IO.File]::WriteAllText($probe, 'ok')
        Remove-Item -LiteralPath $probe -Force -ErrorAction Stop
        return $true
    } catch {
        return $false
    }
}

# 临时目录不能落在 git 仓库里面：测试夹具用 TEMP 建工作区，`git rev-parse --show-toplevel` /
# `git ls-files` 会一路向上找到外层仓库（本机 `E:\Agent` 自己就是一个 git 仓库），把项目根答成外层目录、
# 把文件列表换成外层仓库的内容（2026-12-15 实测：2 个 upstream_server 用例因此稳定失败，另有 1 个中断用例偶发）。
function Test-InsideGit([string]$Path) {
    $dir = $Path
    while ($dir) {
        if (Test-Path -LiteralPath (Join-Path $dir '.git')) { return $true }
        $parent = Split-Path -Parent $dir
        if (-not $parent -or $parent -eq $dir) { break }
        $dir = $parent
    }
    return $false
}

$sharedTmp = Join-Path $agentRoot '.tmp-build'
if ((Test-Path -LiteralPath $agentRoot) -and -not (Test-Path -LiteralPath $sharedTmp)) {
    New-Item -ItemType Directory -Force -Path $sharedTmp | Out-Null
}
# 优先 E 盘同级临时目录（本机 E:\tmp），避免把编译/测试临时文件写到 C 盘；
# 只有 E 盘候选都不可用时才回落到 LOCALAPPDATA。
$siblingTmp = Join-Path (Split-Path -Parent $agentRoot) 'tmp'
if (-not (Test-Path -LiteralPath $siblingTmp)) {
    try { New-Item -ItemType Directory -Force -Path $siblingTmp | Out-Null } catch {}
}
$localTmp = Join-Path $env:LOCALAPPDATA 'fh-tmp'
$tempChoice = @($sharedTmp, $siblingTmp, $localTmp) |
    Where-Object { (Test-Path -LiteralPath $_) -and (Test-DirWritable $_) -and -not (Test-InsideGit $_) } |
    Select-Object -First 1
if (-not $tempChoice) {
    if (-not (Test-Path -LiteralPath $localTmp)) {
        New-Item -ItemType Directory -Force -Path $localTmp | Out-Null
    }
    $tempChoice = @($localTmp) |
        Where-Object { (Test-Path -LiteralPath $_) -and (Test-DirWritable $_) -and -not (Test-InsideGit $_) } |
        Select-Object -First 1
}
if (-not $tempChoice -and ($env:TMP -and (Test-DirWritable $env:TMP) -and -not (Test-InsideGit $env:TMP))) {
    $tempChoice = $env:TMP
}
if ($tempChoice) {
    $env:TMP = $tempChoice
    $env:TEMP = $tempChoice
} elseif (-not (Test-DirWritable $env:TMP)) {
    $problems.Add("TMP：$($env:TMP) 不可写，链接器会报 LNK1104。设 TMP/TEMP 指向两个完整性级别都可写、且不在 git 仓库内的目录。")
}

# ---- NSIS（只有打安装包时用） --------------------------------------------------------------------------------------
# 同样优先 Medium 副本：makensis 会写 `CARGO_TARGET_DIR`（Medium），Low 的 makensis 写不进去。
$nsisCandidates = @(
    (Join-Path $env:LOCALAPPDATA 'runtime-medium\nsis-3.13'),
    $env:NSIS_PATH,
    (Join-Path $agentRoot '.tmp-build\nsis\nsis-3.13')
) | Where-Object { $_ }
$nsis = $null
foreach ($candidate in $nsisCandidates) {
    foreach ($exe in @('makensis.exe', 'Bin\makensis.exe')) {
        if (Test-Path -LiteralPath (Join-Path $candidate $exe)) {
            $nsis = if ($exe -eq 'Bin\makensis.exe') { Join-Path $candidate 'Bin' } else { $candidate }
            break
        }
    }
    if ($nsis) { break }
}
if ($nsis) {
    $env:NSIS_PATH = $nsis
} else {
    $problems.Add('NSIS：找不到 makensis.exe。打安装包前设 NSIS_PATH 指向 NSIS 3.x 目录；只编译/测试时不影响。')
}

# ---- 可选组件（找到就设置/提示，不报 problem；日常构建、测试、门禁不需要它们） -----------------------------------------
# Python：官方 Copilot SDK 适配器（FREEHAND_COPILOT_PYTHON）与归档的 parity/夹具工具用；仓库内已无 .py。
$pythonCandidates = @(
    $env:FREEHAND_PYTHON,
    (Join-Path $env:LOCALAPPDATA 'runtime-medium\py-embed\python.exe'),
    (Join-Path $env:LOCALAPPDATA 'runtime-medium\py-embed-parity\python.exe'),
    (Join-Path $agentRoot '.py-embed\python.exe'),
    (Join-Path $agentRoot 'fh-audit-parity\pyembed\python.exe'),
    (Join-Path $agentRoot 'FreeHand\.venv\Scripts\python.exe')
) | Where-Object { $_ }
$python = $null
foreach ($candidate in $pythonCandidates) {
    if (-not (Test-Path -LiteralPath $candidate)) { continue }
    try {
        & $candidate -c 'import sys; sys.exit(0 if sys.version_info >= (3, 9) else 1)' *> $null
        if ($LASTEXITCODE -eq 0) { $python = $candidate; break }
    } catch { }
}
if ($python) {
    $env:FREEHAND_PYTHON = $python
    $env:FREEHAND_TEST_PYTHON = $python
    $env:PYTHONIOENCODING = 'utf-8'
    $pythonDir = Split-Path -Parent $python
    if (($env:PATH -split ';') -notcontains $pythonDir) { $env:PATH = "$pythonDir;$env:PATH" }
}

# 官方 Copilot CLI runtime（`freehand-copilot-bridge` 直连它；也可显式设 COPILOT_CLI_PATH）。
$copilotCli = $env:COPILOT_CLI_PATH
if (-not $copilotCli) {
    $cached = Get-ChildItem (Join-Path $env:LOCALAPPDATA 'copilot-sdk\cli\*\prebuilds\win32-x64\copilot.exe') -ErrorAction SilentlyContinue |
        Sort-Object FullName -Descending | Select-Object -First 1
    if ($cached) { $copilotCli = $cached.FullName }
}
if (-not $copilotCli) {
    foreach ($name in @('copilot.exe', 'copilot')) {
        $found = Get-Command $name -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($found) { $copilotCli = $found.Source; break }
    }
}
if ($copilotCli -and (Test-Path -LiteralPath $copilotCli)) { $env:COPILOT_CLI_PATH = $copilotCli }

# Rust Copilot 适配器（`cargo build -p freehand-extras` 生成；核心会自动发现可执行文件同目录/祖先目录里的它）。
$copilotBridge = $null
foreach ($profile in @('debug', 'release')) {
    $candidate = Join-Path $env:CARGO_TARGET_DIR ("{0}\freehand-copilot-bridge.exe" -f $profile)
    if (Test-Path -LiteralPath $candidate) { $copilotBridge = $candidate; break }
}

# ---- 报告 -----------------------------------------------------------------------------------------------------------
if (-not $Quiet) {
    Write-Host '本机工具链（只影响当前进程；没有安装或修改任何软件）' -ForegroundColor Cyan
    Write-Host ("  Rust      {0}  ·  {1}" -f (& cargo --version 2>$null), $env:RUSTUP_HOME)
    Write-Host ("  NSIS      {0}" -f ($(if ($env:NSIS_PATH) { $env:NSIS_PATH } else { '（未找到，只影响打安装包）' })))
    Write-Host ("  TMP       {0}" -f $env:TMP)
    Write-Host ("  TARGET    {0}" -f $env:CARGO_TARGET_DIR)
    Write-Host ("  Python    {0}" -f $(if ($env:FREEHAND_PYTHON) { "$($env:FREEHAND_PYTHON)  （可选）" } else { '（可选，未找到；日常构建/测试/门禁不需要）' }))
    Write-Host ("  Copilot   {0}" -f $(if ($env:COPILOT_CLI_PATH) { $env:COPILOT_CLI_PATH } else { '（可选，未找到官方 Copilot CLI runtime）' }))
    Write-Host ("  Bridge    {0}" -f $(if ($copilotBridge) { $copilotBridge } else { '（未构建；cargo build -p freehand-extras 生成 freehand-copilot-bridge）' }))
}
foreach ($problem in $problems) { Write-Warning $problem }
if (-not $Quiet -and $problems.Count -gt 0) {
    Write-Host '把上面提到的目录设成对应环境变量即可（这些位置本机都已存在，不需要安装任何软件）。' -ForegroundColor Yellow
}

# dot-source 会把函数留在调用者作用域；这个助手只属于本文件。
Remove-Item Function:\Test-DirWritable -ErrorAction SilentlyContinue
Remove-Variable problems -Scope Local -ErrorAction SilentlyContinue

# ---- Visual Studio 定位（IT-12，2026-12-24）------------------------------------------------------------- //
# 优先 vswhere 查找已安装的 VS（不安装/不修改任何软件）；找不到再回退到本机已知的 BuildTools/Community 路径。
function Find-VsDevCmd {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (Test-Path -LiteralPath $vswhere) {
        foreach ($root in @(& $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath 2>$null)) {
            if ($root) {
                $candidate = Join-Path $root 'Common7\Tools\VsDevCmd.bat'
                if (Test-Path -LiteralPath $candidate) { return $candidate }
            }
        }
    }
    foreach ($candidate in @(
        'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\Tools\VsDevCmd.bat',
        'C:\Program Files\Microsoft Visual Studio\2022\Community\Common7\Tools\VsDevCmd.bat',
        'C:\Program Files\Microsoft Visual Studio\2022\Professional\Common7\Tools\VsDevCmd.bat',
        'C:\Program Files\Microsoft Visual Studio\2022\Enterprise\Common7\Tools\VsDevCmd.bat'
    )) {
        if (Test-Path -LiteralPath $candidate) { return $candidate }
    }
    return $null
}
