# Runtime checks for the Electron desktop shell that cannot run inside the headless acceptance gate.
#
# These scenarios need an interactive Windows desktop session and a built shell:
#   * single-instance  (P0-SH-04): launch the shell twice; the second instance hands off to the first
#                                  (no second app process survives, the first stays alive).
#   * watchdog         (P0-SH-06): launch the shell, kill its backend process from web.json, and wait
#                                  for keepServer to restart the service (web.json pid changes, new pid alive).
#
# Dependencies: Windows + interactive desktop session + desktop/dist-app/win-unpacked/freehand-desktop.exe
# (or $env:CARGO_TARGET_DIR\electron-app\win-unpacked\freehand-desktop.exe) + a freehand runtime binary
# (FREEHAND_BIN or target/{debug,release}/freehand.exe). No test may run while a person's own FreeHand
# instance is open; the script refuses instead of disturbing it.
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('single-instance', 'watchdog')]
    [string]$Scenario,
    [string]$DesktopExe = '',
    [string]$RuntimeExe = '',
    [int]$TimeoutSec = 90,
    [switch]$KeepTemp
)

$ErrorActionPreference = 'Stop'

function Find-DesktopExe {
    if ($DesktopExe) {
        if (Test-Path -LiteralPath $DesktopExe) { return (Resolve-Path -LiteralPath $DesktopExe).Path }
        throw "FREEHAND_DESKTOP_EXE not found: $DesktopExe"
    }
    $root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
    $candidates = @()
    if ($env:CARGO_TARGET_DIR) { $candidates += Join-Path $env:CARGO_TARGET_DIR 'electron-app\win-unpacked\freehand-desktop.exe' }
    if ($env:LOCALAPPDATA) { $candidates += Join-Path $env:LOCALAPPDATA 'fh-target\electron-app\win-unpacked\freehand-desktop.exe' }
    $candidates += Join-Path $root 'desktop\dist-app\win-unpacked\freehand-desktop.exe'
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate) { return (Resolve-Path -LiteralPath $candidate).Path }
    }
    throw "No built desktop shell found. Build first: pwsh -File desktop/scripts/build-desktop.ps1 (or package-exe.ps1). Looked in: $($candidates -join '; ')"
}

function Find-RuntimeExe {
    if ($RuntimeExe) {
        if (Test-Path -LiteralPath $RuntimeExe) { return (Resolve-Path -LiteralPath $RuntimeExe).Path }
        throw "RuntimeExe not found: $RuntimeExe"
    }
    if ($env:FREEHAND_BIN -and (Test-Path -LiteralPath $env:FREEHAND_BIN)) { return $env:FREEHAND_BIN }
    $root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
    $bases = @((Join-Path $root 'target'))
    if ($env:CARGO_TARGET_DIR) { $bases += $env:CARGO_TARGET_DIR }
    if ($env:LOCALAPPDATA) { $bases += (Join-Path $env:LOCALAPPDATA 'fh-target') }
    foreach ($base in $bases) {
        foreach ($profile in @('debug', 'release')) {
            foreach ($name in @('freehand.exe', 'freehand-rs.exe')) {
                $candidate = Join-Path $base "$profile\$name"
                if (Test-Path -LiteralPath $candidate) { return (Resolve-Path -LiteralPath $candidate).Path }
            }
        }
    }
    throw "No freehand runtime binary found; set FREEHAND_BIN or build with cargo build -p freehand-cli."
}

function Read-WebState([string]$home) {
    $path = Join-Path $home 'web.json'
    if (-not (Test-Path -LiteralPath $path)) { return $null }
    try { return (Get-Content -LiteralPath $path -Raw | ConvertFrom-Json) } catch { return $null }
}

function Stop-Tree([int]$processId) {
    try { & taskkill /F /T /PID $processId *> $null } catch { }
}

$exe = Find-DesktopExe
$runtime = Find-RuntimeExe
$interactive = [Environment]::UserInteractive
if (-not $interactive) {
    Write-Error 'No interactive desktop session ([Environment]::UserInteractive is False); run this on a Windows desktop/CI platform job.'
    exit 2
}
$running = @(Get-Process -Name 'freehand-desktop' -ErrorAction SilentlyContinue)
if ($running.Count -gt 0) {
    Write-Error "$($running.Count) freehand-desktop process(es) already running; refusing to disturb them."
    exit 2
}

$stamp = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
$base = Join-Path ([IO.Path]::GetTempPath()) "freehand-desktop-runtime-$Scenario-$PID-$stamp"
$home = Join-Path $base 'home'
$work = Join-Path $base 'work'
New-Item -ItemType Directory -Force -Path $home, $work | Out-Null
$result = [ordered]@{ scenario = $Scenario; passed = $false; detail = ''; desktop_exe = $exe; runtime_exe = $runtime }

$env:FREEHAND_HOME = $home
$env:HOME = $home
$env:USERPROFILE = $home
$env:FREEHAND_BIN = $runtime
$env:GIT_CEILING_DIRECTORIES = $base
$env:FREEHAND_DESKTOP_EXE = $exe

try {
    if ($Scenario -eq 'single-instance') {
        $first = Start-Process -FilePath $exe -WorkingDirectory $work -PassThru
        $deadline = (Get-Date).AddSeconds($TimeoutSec)
        $state = $null
        while ((Get-Date) -lt $deadline) {
            $state = Read-WebState $home
            if ($state -and $state.pid) { break }
            if ($first.HasExited) { break }
            Start-Sleep -Milliseconds 500
        }
        if (-not $state -or -not $state.pid) {
            $result.detail = 'first instance did not boot a backend (no web.json pid)'
        } else {
            $second = Start-Process -FilePath $exe -WorkingDirectory $work -PassThru
            Start-Sleep -Seconds 5
            $remaining = @(Get-Process -Name 'freehand-desktop' -ErrorAction SilentlyContinue)
            $firstAlive = -not $first.HasExited
            if ($firstAlive -and $remaining.Count -eq 1 -and $second.HasExited) {
                $result.passed = $true
                $result.detail = "second launch handed off to the existing instance (processes=$($remaining.Count), web.json pid=$($state.pid))"
            } else {
                $result.detail = "expected one surviving app process: firstAlive=$firstAlive, secondExited=$($second.HasExited), processes=$($remaining.Count)"
            }
            if (-not $second.HasExited) { Stop-Tree $second.Id }
        }
        if (-not $first.HasExited) { Stop-Tree $first.Id }
        $state = Read-WebState $home
        if ($state -and $state.pid) { Stop-Tree ([int]$state.pid) }
    }
    else {
        $shell = Start-Process -FilePath $exe -WorkingDirectory $work -PassThru
        $deadline = (Get-Date).AddSeconds($TimeoutSec)
        $state = $null
        while ((Get-Date) -lt $deadline) {
            $state = Read-WebState $home
            if ($state -and $state.pid) { break }
            if ($shell.HasExited) { break }
            Start-Sleep -Milliseconds 500
        }
        if (-not $state -or -not $state.pid) {
            $result.detail = 'shell did not boot a backend (no web.json pid)'
        } else {
            $oldPid = [int]$state.pid
            Stop-Tree $oldPid
            # keepServer pings every 60s and restarts after two consecutive misses; allow 75s + margin.
            $waitUntil = (Get-Date).AddSeconds([Math]::Max($TimeoutSec, 75))
            $newPid = 0
            while ((Get-Date) -lt $waitUntil) {
                Start-Sleep -Seconds 1
                $now = Read-WebState $home
                if ($now -and $now.pid -and [int]$now.pid -ne $oldPid) {
                    $candidate = [int]$now.pid
                    if (Get-Process -Id $candidate -ErrorAction SilentlyContinue) {
                        $newPid = $candidate
                        break
                    }
                }
            }
            if ($newPid -ne 0) {
                $result.passed = $true
                $result.detail = "backend restarted after kill: old pid=$oldPid new pid=$newPid"
            } else {
                $result.detail = "backend pid did not change within the watchdog window (old pid=$oldPid)"
            }
        }
        if (-not $shell.HasExited) { Stop-Tree $shell.Id }
        $state = Read-WebState $home
        if ($state -and $state.pid) { Stop-Tree ([int]$state.pid) }
    }
}
finally {
    Remove-Item Env:FREEHAND_HOME, Env:HOME, Env:USERPROFILE, Env:FREEHAND_BIN, Env:GIT_CEILING_DIRECTORIES, Env:FREEHAND_DESKTOP_EXE -ErrorAction SilentlyContinue
    if (-not $KeepTemp) { Remove-Item -LiteralPath $base -Recurse -Force -ErrorAction SilentlyContinue }
}

$result | ConvertTo-Json -Compress
if ($result.passed) { exit 0 } else { exit 1 }
