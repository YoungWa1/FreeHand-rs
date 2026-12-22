# Build/test helper for the desktop shell.
#
# Three environment facts this machine forces on us:
#   * cargo needs the MSVC environment, which only VsDevCmd provides here;
#   * the user-level cargo config points crates-io at rsproxy.cn, which answers 502/504, so builds use a private
#     CARGO_HOME that has no replacement at all;
#   * the linker writes into %TEMP%, which this machine does not allow outside the workspace, so TEMP/TMP are
#     redirected too.
#
# Paths resolve from this script's directory, so the repository can move without breaking the build.
#
# Usage: pwsh -File desktop/build.ps1 build
#        pwsh -File desktop/build.ps1 test
#        pwsh -File desktop/build.ps1 run
param(
    [Parameter(Mandatory = $true)][string]$Action,
    [Parameter(ValueFromRemainingArguments = $true)][string[]]$Rest
)
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $PSCommandPath
$vs = 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\Tools\VsDevCmd.bat'
if (-not $env:CARGO_HOME -or -not (Test-Path -LiteralPath (Join-Path $env:CARGO_HOME 'registry'))) {
    # Prefer the Medium-integrity toolchain copy env.ps1 uses; the Low tree's cache is not writable for downloads.
    $mediumCargo = Join-Path $env:LOCALAPPDATA 'rust-env\cargo-home'
    $env:CARGO_HOME = if (Test-Path -LiteralPath (Join-Path $mediumCargo 'bin\cargo.exe')) { $mediumCargo } else { 'E:\Agent\.cargo-home' }
}
$cargoBin = Join-Path $env:CARGO_HOME 'bin'
if (Test-Path -LiteralPath $cargoBin) { $env:PATH = "$cargoBin;$env:PATH" }
$env:TEMP = 'E:\Agent\.tmp-build'
$env:TMP = 'E:\Agent\.tmp-build'
New-Item -ItemType Directory -Force $env:TEMP | Out-Null
$manifest = Join-Path $here 'src-tauri\Cargo.toml'
$cargo = @($Action, '--manifest-path', $manifest) + @($Rest)
$cmd = 'call "{0}" -arch=x64 -no_logo >nul 2>nul && set "CARGO_HOME={1}" && set "TEMP={2}" && set "TMP={2}" && cargo {3}' -f $vs, $env:CARGO_HOME, $env:TEMP, ($cargo -join ' ')
cmd /c $cmd
exit $LASTEXITCODE
