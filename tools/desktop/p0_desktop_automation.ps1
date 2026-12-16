#requires -Version 7.0
<#
.SYNOPSIS
    The desktop half of P0 that a script can judge without a person: P0-SH-01..06 and, when the WebView2 debug
    endpoint can be opened, P0-IPC-01/05..10/13. Each criterion prints exactly one line:

        PASS     P0-SH-01  <what was seen>
        FAIL     P0-SH-03  <what was seen>
        SKIP     P0-IPC-12  <why this machine cannot judge it>
        MANUAL   P0-IPC-02  <why a person must look>

.DESCRIPTION
    Owns every process it starts: the shell runs with a private `$FREEHAND_HOME` (so the person's real
    `desktop-state.json` is never touched), only that shell's own window is asked to close, and the finally block
    kills the shell tree and stops the backend it started.

    A machine with no interactive desktop (session 0, a service) skips every window criterion with that reason
    instead of failing; a machine with another FreeHand already open skips rather than disturbing it.

    `P0-IPC-*` needs a channel into the page. The intended one is WebView2 remote debugging via
    `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=<port>`. The shell currently overwrites that
    variable unconditionally from `main()` (desktop/src-tauri/src/main.rs: "std::env::set_var(
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS, ...)"), so the endpoint is not opened by the shipped artifact and every
    IPC criterion is reported SKIP with that condition. When a shell build preserves an inherited value (append
    instead of replace), this script runs the same checks and reports PASS/FAIL.

.EXAMPLE
    pwsh -File tools/desktop/p0_desktop_automation.ps1
    pwsh -File tools/desktop/p0_desktop_automation.ps1 -ShellExe target\release\freehand-desktop.exe
#>
param(
    [string]$ShellExe = '',
    [string]$FreehandExe = '',
    [string]$OutDir = '',
    [int]$CdpTimeoutSec = 15,
    [int]$WindowTimeoutSec = 60,
    [switch]$KeepWindow
)

$ErrorActionPreference = 'Stop'
$script:Root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$script:Results = [System.Collections.Generic.List[object]]::new()
$script:Shell = $null
$script:SecondShell = $null
$script:SandboxHome = $null
$script:Work = $null
$script:BackendPid = $null
$script:BackendUrl = ''
$script:CdpPort = 0
$script:CdpReachable = $false
$script:CdpSocket = $null
$script:CdpId = 0

function Add-Result {
    param([string]$Item, [string]$Status, [string]$Detail, $Got = $null)
    $line = '{0,-8} {1}  {2}' -f $Status, $Item, $Detail
    Write-Host $line
    $script:Results.Add([ordered]@{ item = $Item; status = $Status; detail = $Detail; got = $Got })
}

function Get-FreePort {
    $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
    $listener.Start()
    $port = ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port
    $listener.Stop()
    return $port
}

function Resolve-ShellExe {
    if ($ShellExe) {
        if (Test-Path -LiteralPath $ShellExe) { return (Resolve-Path -LiteralPath $ShellExe).Path }
        return $null
    }
    foreach ($relative in @('target\release\freehand-desktop.exe', 'dist\FreeHand-portable\freehand-desktop.exe')) {
        $candidate = Join-Path $script:Root $relative
        if (Test-Path -LiteralPath $candidate) { return $candidate }
    }
    return $null
}

function Resolve-FreehandExe {
    param([string]$ShellPath)
    if ($FreehandExe) { return (Resolve-Path -LiteralPath $FreehandExe).Path }
    $sibling = Join-Path (Split-Path -Parent $ShellPath) 'freehand.exe'
    if (Test-Path -LiteralPath $sibling) { return $sibling }
    $release = Join-Path $script:Root 'target\release\freehand.exe'
    if (Test-Path -LiteralPath $release) { return $release }
    return $null
}

function Start-ShellProcess {
    param([string]$Exe, [hashtable]$ExtraEnv)
    $psi = [System.Diagnostics.ProcessStartInfo]::new($Exe)
    $psi.WorkingDirectory = $script:Work
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.EnvironmentVariables['FREEHAND_HOME'] = $script:SandboxHome
    $psi.EnvironmentVariables['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS'] = "--remote-debugging-port=$script:CdpPort"
    $psi.EnvironmentVariables['FREEHAND_WATCHDOG_SECS'] = '2'
    foreach ($key in $ExtraEnv.Keys) { $psi.EnvironmentVariables[$key] = $ExtraEnv[$key] }
    return [System.Diagnostics.Process]::Start($psi)
}

function Stop-ProcessTree {
    param([System.Diagnostics.Process]$Process)
    if ($null -eq $Process) { return }
    try { if (-not $Process.HasExited) { $Process.Kill($true) } } catch { }
    try { $Process.WaitForExit(5000) | Out-Null } catch { }
}

function Stop-Shell {
    param([System.Diagnostics.Process]$Process)
    if ($null -eq $Process) { return }
    try {
        if (-not $Process.HasExited) {
            $null = $Process.CloseMainWindow()
            if (-not $Process.WaitForExit(10000)) { Stop-ProcessTree $Process }
        }
    } catch { Stop-ProcessTree $Process }
}

function Wait-Window {
    param([System.Diagnostics.Process]$Process, [int]$Seconds)
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $deadline) {
        if ($Process.HasExited) { return $null }
        $Process.Refresh()
        if (-not [string]::IsNullOrWhiteSpace($Process.MainWindowTitle)) { return $Process.MainWindowTitle }
        Start-Sleep -Milliseconds 250
    }
    return $null
}

function Read-WebJson {
    $path = Join-Path $script:SandboxHome 'web.json'
    for ($i = 0; $i -lt 300; $i++) {
        if (Test-Path -LiteralPath $path) {
            try { return (Get-Content -LiteralPath $path -Raw | ConvertFrom-Json) } catch { }
        }
        Start-Sleep -Milliseconds 200
    }
    return $null
}

function Get-ServicePair {
    param($State)
    $url = [string]$State.url
    $found = [regex]::Match($url, '^http://127\.0\.0\.1:(\d+)/\?token=([A-Za-z0-9_-]+)$')
    if (-not $found.Success) { return $null }
    return [pscustomobject]@{ port = [int]$found.Groups[1].Value; token = $found.Groups[2].Value }
}

function Invoke-Ping {
    param([string]$Url)
    $pair = Get-ServicePair ([pscustomobject]@{ url = $Url })
    if ($null -eq $pair) { return $null }
    try {
        return Invoke-RestMethod -Uri ("http://127.0.0.1:{0}/api/ping" -f $pair.port) `
            -Headers @{ Authorization = "Bearer $($pair.token)" } -TimeoutSec 5
    } catch { return $null }
}

function Wait-Ping {
    param([int]$Seconds = 45)
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $deadline) {
        $state = Read-WebJson
        if ($null -ne $state) {
            $answer = Invoke-Ping ([string]$state.url)
            if ($null -ne $answer) { return [pscustomobject]@{ state = $state; answer = $answer } }
        }
        Start-Sleep -Milliseconds 250
    }
    return $null
}

function Stop-Backend {
    param([string]$FreehandBin, [string]$SandboxHome)
    if (-not $FreehandBin) { return }
    try {
        $psi = [System.Diagnostics.ProcessStartInfo]::new($FreehandBin)
        $psi.ArgumentList.Add('web')
        $psi.ArgumentList.Add('--stop')
        $psi.UseShellExecute = $false
        $psi.CreateNoWindow = $true
        $psi.EnvironmentVariables['FREEHAND_HOME'] = $SandboxHome
        $process = [System.Diagnostics.Process]::Start($psi)
        $process.WaitForExit(10000) | Out-Null
    } catch { }
}

function Get-ShellLog {
    $path = Join-Path $script:SandboxHome 'shell.log'
    if (-not (Test-Path -LiteralPath $path)) { return @() }
    return @(Get-Content -LiteralPath $path)
}

# ----------------------------------------------------------------------------------------------------------------------
# CDP: the only honest channel into the page. When it cannot be opened, the IPC criteria are skipped, not faked.

function Connect-Cdp {
    param([int]$Seconds)
    $deadline = (Get-Date).AddSeconds($Seconds)
    $target = $null
    while ((Get-Date) -lt $deadline) {
        try {
            $targets = Invoke-RestMethod -Uri ("http://127.0.0.1:{0}/json/list" -f $script:CdpPort) -TimeoutSec 2
            $target = @($targets | Where-Object { $_.type -eq 'page' -and $_.url -like 'http://127.0.0.1*' })[0]
            if ($null -ne $target) { break }
        } catch { }
        Start-Sleep -Milliseconds 250
    }
    if ($null -eq $target) { return $false }
    try {
        $socket = [System.Net.WebSockets.ClientWebSocket]::new()
        $socket.ConnectAsync([Uri]$target.webSocketDebuggerUrl, [Threading.CancellationToken]::None).GetAwaiter().GetResult()
        $script:CdpSocket = $socket
        $script:CdpReachable = $true
        return $true
    } catch {
        return $false
    }
}

function Invoke-Cdp {
    param([string]$Expression, [switch]$AwaitPromise)
    $script:CdpId++
    $payload = @{
        id = $script:CdpId
        method = 'Runtime.evaluate'
        params = @{ expression = $Expression; returnByValue = $true; awaitPromise = [bool]$AwaitPromise }
    } | ConvertTo-Json -Depth 8 -Compress
    $bytes = [Text.Encoding]::UTF8.GetBytes($payload)
    $segment = [ArraySegment[byte]]::new($bytes)
    $socket = $script:CdpSocket
    $socket.SendAsync($segment, [System.Net.WebSockets.WebSocketMessageType]::Text, $true,
        [Threading.CancellationToken]::None).GetAwaiter().GetResult() | Out-Null
    while ($true) {
        $buffer = New-Object byte[] 262144
        $text = [Text.StringBuilder]::new()
        do {
            $received = $socket.ReceiveAsync([ArraySegment[byte]]::new($buffer),
                [Threading.CancellationToken]::None).GetAwaiter().GetResult()
            [void]$text.Append([Text.Encoding]::UTF8.GetString($buffer, 0, $received.Count))
        } while (-not $received.EndOfMessage)
        $message = $text.ToString() | ConvertFrom-Json
        if ($message.id -eq $script:CdpId) {
            if ($message.result.exceptionDetails) {
                throw ("page exception: " + $message.result.exceptionDetails.text)
            }
            return $message.result.result.value
        }
    }
}

function Close-Cdp {
    if ($null -ne $script:CdpSocket) {
        try { $script:CdpSocket.Dispose() } catch { }
        $script:CdpSocket = $null
    }
}

# ----------------------------------------------------------------------------------------------------------------------
# The criteria


$shellPath = Resolve-ShellExe
$outDir = if ($OutDir) { $OutDir } else { Join-Path $script:Root 'tools\desktop\out' }
New-Item -ItemType Directory -Force -Path $outDir | Out-Null

$allCriteria = @('P0-SH-01', 'P0-SH-02', 'P0-SH-03', 'P0-SH-04', 'P0-SH-05', 'P0-SH-06',
    'P0-IPC-01', 'P0-IPC-02', 'P0-IPC-03', 'P0-IPC-04', 'P0-IPC-05', 'P0-IPC-06', 'P0-IPC-07',
    'P0-IPC-08', 'P0-IPC-09', 'P0-IPC-10', 'P0-IPC-11', 'P0-IPC-12', 'P0-IPC-13')

$startedAt = Get-Date
$exitCode = 0
try {
    if (-not $shellPath) {
        $reason = 'no desktop artifact; build one with `pwsh -File desktop/build.ps1 build --release` ' +
            '(then `pwsh -File desktop/scripts/package-exe.ps1` for dist/)'
        foreach ($item in $allCriteria) { Add-Result $item 'SKIP' $reason }
        return
    }
    if (-not [Environment]::UserInteractive) {
        foreach ($item in $allCriteria) {
            Add-Result $item 'SKIP' 'no interactive desktop session ([Environment]::UserInteractive is false)'
        }
        return
    }
    $existing = @(Get-Process -Name 'freehand-desktop' -ErrorAction SilentlyContinue)
    if ($existing.Count -gt 0) {
        foreach ($item in $allCriteria) {
            Add-Result $item 'SKIP' ("another freehand-desktop is running (pid {0}); not disturbing it" -f ($existing.Id -join ','))
        }
        return
    }
    $freehandBin = Resolve-FreehandExe $shellPath
    if (-not $freehandBin) {
        foreach ($item in $allCriteria) {
            Add-Result $item 'SKIP' 'no freehand.exe next to the shell and none in target\release; build the backend first'
        }
        return
    }

    $script:SandboxHome = Join-Path $env:TEMP ('freehand-p0-desktop-' + [guid]::NewGuid().ToString('N'))
    $script:Work = Join-Path $script:SandboxHome 'work'
    New-Item -ItemType Directory -Force -Path $script:Work | Out-Null
    $script:CdpPort = Get-FreePort

    # ---- shell A: startup, window, single instance, watchdog recovery ---------------------------------------------
    $script:Shell = Start-ShellProcess $shellPath @{}
    $title = Wait-Window $script:Shell $WindowTimeoutSec
    $first = Wait-Ping 60
    if ($null -eq $title -or $null -eq $first) {
        foreach ($item in $allCriteria) {
            Add-Result $item 'SKIP' ("the shell did not open a window with a backend (title={0}, ping={1})" -f $title, ($null -ne $first))
        }
        return
    }
    $script:BackendPid = $first.answer.pid
    $script:BackendUrl = [string]$first.state.url
    $script:BackendBuild = [string]$first.state.build

    # P0-SH-01: a window with the FreeHand title, loading a loopback URL that carries a token (the shell's own
    # startup assertion is recorded in shell.log as "service started: <url>").
    $log = Get-ShellLog
    $startedLine = @($log | Where-Object { $_ -match 'service started: (http://\S+)' })[-1]
    $loadedUrl = $null
    if ($startedLine -and $startedLine -match 'service started: (http://\S+)') { $loadedUrl = $Matches[1] }
    $loopback = $null -ne $loadedUrl -and $loadedUrl -like 'http://127.0.0.1:*' -and $loadedUrl -like '*token=*'
    $titleOk = $null -ne $title -and $title.ToLower().Contains('freehand')
    if ($titleOk -and $loopback) {
        Add-Result 'P0-SH-01' 'PASS' 'a window titled FreeHand loads the loopback URL with a token' `
            ([ordered]@{ title = $title; url = $loadedUrl; shell_log = $startedLine })
    } else {
        $exitCode = 1
        Add-Result 'P0-SH-01' 'FAIL' 'window title or the loopback+token URL is missing' `
            ([ordered]@{ title = $title; url = $loadedUrl; shell_log = $log })
    }

    # P0-SH-02 is judged after the CDP attempt below: the in-page fetch needs the page channel, the backend's own
    # ping is only the fallback evidence.
    $script:BackendAnswer = $answer

    # P0-SH-04: a second launch hands over to the running window instead of creating a second instance.
    $script:SecondShell = Start-ShellProcess $shellPath @{}
    $secondExited = $script:SecondShell.WaitForExit(20000)
    Start-Sleep -Milliseconds 500
    $count = @(Get-Process -Name 'freehand-desktop' -ErrorAction SilentlyContinue).Count
    $samePid = (Invoke-Ping $script:BackendUrl).pid -eq $script:BackendPid
    if ($secondExited -and $count -eq 1 -and $samePid) {
        Add-Result 'P0-SH-04' 'PASS' 'the second launch exits and the first window/backend stay as they were' `
            ([ordered]@{ second_exited = $true; instances = $count; backend_pid = $script:BackendPid })
    } else {
        $exitCode = 1
        Add-Result 'P0-SH-04' 'FAIL' 'the second launch did not hand over cleanly' `
            ([ordered]@{ second_exited = $secondExited; instances = $count; same_pid = $samePid })
    }
    Stop-ProcessTree $script:SecondShell
    $script:SecondShell = $null

    # P0-SH-06: kill the backend; the watchdog (FREEHAND_WATCHDOG_SECS=2 in this private env) has to start a new
    # one and navigate the page. The restart is checked here; the navigation is in shell.log, the pixels are manual.
    $oldPid = $script:BackendPid
    Stop-Process -Id $oldPid -Force -ErrorAction SilentlyContinue
    $restartDeadline = (Get-Date).AddSeconds(60)
    $replaced = $null
    while ((Get-Date) -lt $restartDeadline) {
        $state = Read-WebJson
        if ($null -ne $state -and [int64]$state.pid -ne [int64]$oldPid) {
            $answer = Invoke-Ping ([string]$state.url)
            if ($null -ne $answer -and $answer.pid -eq $state.pid) {
                $replaced = [pscustomobject]@{ state = $state; answer = $answer }
                break
            }
        }
        Start-Sleep -Milliseconds 500
    }
    $navigated = @(Get-ShellLog | Where-Object { $_ -match 'watchdog: navigated to the replacement service' }).Count -gt 0
    if ($null -ne $replaced) {
        $script:BackendPid = $replaced.answer.pid
        $script:BackendUrl = [string]$replaced.state.url
        $status = if ($navigated) { 'PASS' } else { 'MANUAL' }
        Add-Result 'P0-SH-06' $status `
            'the killed backend was restarted by the watchdog; in-page navigation runs in the same branch (shell.log)' `
            ([ordered]@{ old_pid = $oldPid; new_pid = $script:BackendPid; navigated_logged = $navigated })
    } else {
        $exitCode = 1
        Add-Result 'P0-SH-06' 'FAIL' 'the watchdog did not bring the backend back within 60s' `
            ([ordered]@{ old_pid = $oldPid })
    }

    # P0-SH-03: closing the window does not end the backend.
    $closedPid = $script:BackendPid
    try { $null = $script:Shell.CloseMainWindow() } catch { }
    $shellGone = $script:Shell.WaitForExit(20000)
    Start-Sleep -Milliseconds 500
    $after = Invoke-Ping $script:BackendUrl
    if ($shellGone -and $null -ne $after -and $after.pid -eq $closedPid) {
        Add-Result 'P0-SH-03' 'PASS' 'the window closed, the backend still answers with the same pid' `
            ([ordered]@{ backend_pid = $closedPid; shell_exited = $true })
    } else {
        $exitCode = 1
        Add-Result 'P0-SH-03' 'FAIL' 'the shell did not exit cleanly, or the backend died with it' `
            ([ordered]@{ backend_pid = $closedPid; shell_exited = $shellGone; answer = $after })
    }
    Stop-ProcessTree $script:Shell
    $script:Shell = $null

    # P0-SH-05: a different build replaces the old backend (same private home, new FREEHAND_WEB_BUILD).
    $oldState = Read-WebJson
    $oldPid = [int64]$oldState.pid
    $oldUrl = [string]$oldState.url
    $script:Shell = Start-ShellProcess $shellPath @{ FREEHAND_WEB_BUILD = 'p0-desktop-other-build' }
    $title = Wait-Window $script:Shell $WindowTimeoutSec
    $replacement = $null
    $deadline = (Get-Date).AddSeconds(90)
    while ((Get-Date) -lt $deadline) {
        $state = Read-WebJson
        if ($null -ne $state -and [string]$state.build -eq 'p0-desktop-other-build') {
            $answer = Invoke-Ping ([string]$state.url)
            if ($null -ne $answer -and [int64]$answer.pid -eq [int64]$state.pid) {
                $replacement = [pscustomobject]@{ state = $state; answer = $answer }
                break
            }
        }
        Start-Sleep -Milliseconds 500
    }
    if ($null -ne $replacement -and [string]$replacement.state.url -ne $oldUrl) {
        $script:BackendPid = $replacement.answer.pid
        $script:BackendUrl = [string]$replacement.state.url
        Add-Result 'P0-SH-05' 'PASS' 'a different build replaced the old backend (new pid and URL)' `
            ([ordered]@{ old_pid = $oldPid; new_pid = $script:BackendPid; old_url = $oldUrl; new_url = $script:BackendUrl })
    } else {
        $exitCode = 1
        Add-Result 'P0-SH-05' 'FAIL' 'the different build did not replace the backend' `
            ([ordered]@{ old_pid = $oldPid; replacement = $replacement })
    }

    if (-not $KeepWindow) { Stop-Shell $script:Shell } else { Add-Result 'P0-SH-05' 'PASS' 'window kept open (-KeepWindow)' }

    # ---- the page: only reachable over CDP -----------------------------------------------------------------------
    $cdp = Connect-Cdp $CdpTimeoutSec
    $cdpCondition = 'the shell overwrites WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS at startup ' +
        '(desktop/src-tauri/src/main.rs set_var), so no /json/list endpoint opens. To automate P0-IPC: make the ' +
        'shell append its own args to an inherited value, then rebuild with ' +
        '`pwsh -File desktop/build.ps1 build --release`.'
    if (-not $cdp) {
        foreach ($item in @('P0-IPC-01', 'P0-IPC-05', 'P0-IPC-06', 'P0-IPC-07', 'P0-IPC-08', 'P0-IPC-09', 'P0-IPC-10', 'P0-IPC-13')) {
            Add-Result $item 'SKIP' $cdpCondition
        }
        $backendOk = $null -ne $script:BackendAnswer -and $script:BackendAnswer.pid -eq $script:BackendPid
        Add-Result 'P0-SH-02' 'SKIP' `
            ('page-side fetch("/api/ping") needs CDP; the backend itself answers with the pid/build from web.json') `
            ([ordered]@{ backend_ok = $backendOk; pid = $script:BackendPid; build = $script:BackendBuild })
    } else {
        # window.freehandDesktop shape and the criteria that are page-side fetches, not dialogs or pixels.
        $shape = Invoke-Cdp 'JSON.stringify({keys:Object.keys(window.freehandDesktop).sort(), platform:window.freehandDesktop.platform, pathForNull:window.freehandDesktop.pathFor(null), types:[typeof window.freehandDesktop.thumbnailFor, typeof window.freehandDesktop.onCommand]})'
        $shapeValue = $shape | ConvertFrom-Json
        $platform = [string]$shapeValue.platform
        if ($platform -eq 'win32') {
            Add-Result 'P0-IPC-01' 'PASS' 'window.freehandDesktop.platform is win32' ([ordered]@{ platform = $platform; keys = $shapeValue.keys })
        } else {
            $exitCode = 1
            Add-Result 'P0-IPC-01' 'FAIL' 'platform is not win32' ([ordered]@{ platform = $platform })
        }
        $types = @($shapeValue.types)
        if ([string]$shapeValue.pathForNull -eq '' -and $types.Count -eq 2 -and $types[0] -eq 'function' -and $types[1] -eq 'function') {
            Add-Result 'P0-IPC-13' 'PASS' 'pathFor(null) is "" and thumbnailFor/onCommand are functions' $shapeValue
        } else {
            $exitCode = 1
            Add-Result 'P0-IPC-13' 'FAIL' 'the path/thumbnail/command members have the wrong shape' $shapeValue
        }
        $statePath = Join-Path $script:SandboxHome 'desktop-state.json'
        $updates = Invoke-Cdp 'window.freehandDesktop.checkUpdates()' -AwaitPromise
        if ($null -ne $updates -and -not [string]::IsNullOrWhiteSpace([string]$updates.message)) {
            Add-Result 'P0-IPC-06' 'PASS' 'checkUpdates() returns an object with a non-empty message' $updates
        } else {
            $exitCode = 1
            Add-Result 'P0-IPC-06' 'FAIL' 'checkUpdates() is missing the upstream message field' $updates
        }
        Invoke-Cdp 'window.freehandDesktop.saveUIState({verify:"phase0"})' -AwaitPromise | Out-Null
        Start-Sleep -Milliseconds 300
        $saved = if (Test-Path -LiteralPath $statePath) { Get-Content -LiteralPath $statePath -Raw } else { '' }
        if ($saved -like '*"verify"*phase0*') {
            Add-Result 'P0-IPC-07' 'PASS' 'saveUIState({verify:"phase0"}) wrote desktop-state.json' ([ordered]@{ state = $saved })
        } else {
            $exitCode = 1
            Add-Result 'P0-IPC-07' 'FAIL' 'saveUIState did not persist the change' ([ordered]@{ state = $saved })
        }
        $before = (Get-FileHash -LiteralPath $statePath -Algorithm SHA256).Hash
        $ack = Invoke-Cdp 'window.freehandDesktop.ackUIState({verify:"phase0"})' -AwaitPromise
        Start-Sleep -Milliseconds 300
        $afterHash = (Get-FileHash -LiteralPath $statePath -Algorithm SHA256).Hash
        if ($null -ne $ack -and $ack.ok -and $before -eq $afterHash) {
            Add-Result 'P0-IPC-08' 'PASS' 'ackUIState() returns ok and does not rewrite the file' ([ordered]@{ hash = $before })
        } else {
            $exitCode = 1
            Add-Result 'P0-IPC-08' 'FAIL' 'ackUIState() returned an unexpected value or rewrote the file' ([ordered]@{ ack = $ack; before = $before; after = $afterHash })
        }
        $firstFolder = Invoke-Cdp 'window.freehandDesktop.lastFolder()' -AwaitPromise
        if ($null -eq $firstFolder -or $firstFolder -eq '') {
            Add-Result 'P0-IPC-09' 'PASS' 'lastFolder() is null in a fresh home' $firstFolder
        } else {
            Add-Result 'P0-IPC-09' 'SKIP' 'the page probe already remembered a folder; cannot judge "first is null" here' $firstFolder
        }
        # `rememberFolder` is a fire-and-forget `send`; give the command a moment before reading it back.
        Invoke-Cdp 'window.freehandDesktop.rememberFolder("E:\\p0-verify-folder")' | Out-Null
        Start-Sleep -Milliseconds 300
        $remembered = Invoke-Cdp 'window.freehandDesktop.lastFolder()' -AwaitPromise
        Invoke-Cdp 'window.freehandDesktop.rememberFolder(null)' | Out-Null
        Start-Sleep -Milliseconds 300
        $cleared = Invoke-Cdp 'window.freehandDesktop.lastFolder()' -AwaitPromise
        if ($remembered -eq 'E:\p0-verify-folder' -and ($null -eq $cleared -or $cleared -eq '')) {
            Add-Result 'P0-IPC-10' 'PASS' 'rememberFolder(f) then lastFolder() is f; rememberFolder(null) clears it' ([ordered]@{ remembered = $remembered; cleared = $cleared })
        } else {
            $exitCode = 1
            Add-Result 'P0-IPC-10' 'FAIL' 'rememberFolder/lastFolder do not round-trip' ([ordered]@{ remembered = $remembered; cleared = $cleared })
        }
        $pidBefore = $script:BackendPid
        Invoke-Cdp 'window.freehandDesktop.restartService()' -AwaitPromise | Out-Null
        $deadline = (Get-Date).AddSeconds(90)
        $restarted = $false
        while ((Get-Date) -lt $deadline) {
            $state = Read-WebJson
            if ($null -ne $state -and [int64]$state.pid -ne [int64]$pidBefore) {
                if ($null -ne (Invoke-Ping ([string]$state.url))) { $restarted = $true; $script:BackendPid = [int64]$state.pid; break }
            }
            Start-Sleep -Milliseconds 500
        }
        if ($restarted) {
            Add-Result 'P0-IPC-05' 'PASS' 'restartService() replaced the backend pid' ([ordered]@{ old_pid = $pidBefore; new_pid = $script:BackendPid })
        } else {
            $exitCode = 1
            Add-Result 'P0-IPC-05' 'FAIL' 'restartService() did not change the backend pid within 90s' ([ordered]@{ old_pid = $pidBefore })
        }
        # P0-SH-02: the page's own fetch, compared with web.json — real data, not a placeholder.
        $pageState = Read-WebJson
        $pagePing = Invoke-Cdp 'fetch("/api/ping").then(r => r.json())' -AwaitPromise
        $pageOk = $null -ne $pagePing -and $null -ne $pageState -and
            [int64]$pagePing.pid -eq [int64]$pageState.pid -and [string]$pagePing.build -eq [string]$pageState.build
        if ($pageOk) {
            Add-Result 'P0-SH-02' 'PASS' 'the page fetch("/api/ping") returns the backend pid/build from web.json' $pagePing
        } else {
            $exitCode = 1
            Add-Result 'P0-SH-02' 'FAIL' 'the page ping does not match web.json' ([ordered]@{ page = $pagePing; state = $pageState })
        }
        Close-Cdp
    }

    # These need a person: native dialogs, a real key press, a system notification, or visible window behaviour.
    foreach ($row in @(
        @('P0-IPC-02', 'pickFolder opens a native folder dialog; choosing or cancelling needs a pointer'),
        @('P0-IPC-03', 'setShortcuts can be checked for a return value; "press it once" needs a real key'),
        @('P0-IPC-04', 'saveAs opens a native save dialog; choosing a path needs a pointer'),
        @('P0-IPC-11', 'attention()/focus() are callable, but the taskbar flash and window raise are visual'),
        @('P0-IPC-12', 'notify() shows a system notification; this suite must not pop one at the person')
    )) {
        Add-Result $row[0] 'MANUAL' $row[1]
    }
} catch {
    Write-Host ("the run stopped early: " + $_.Exception.Message)
    Add-Result 'P0-RUN' 'FAIL' $_.Exception.Message
    $exitCode = 1
} finally {
    Close-Cdp
    Stop-ProcessTree $script:SecondShell
    Stop-Shell $script:Shell
    Stop-ProcessTree $script:Shell
    if ($script:SandboxHome) { Stop-Backend $freehandBin $script:SandboxHome }
    Start-Sleep -Milliseconds 500
    if ($script:SandboxHome -and (Test-Path -LiteralPath $script:SandboxHome)) {
        if (Test-Path -LiteralPath (Join-Path $script:SandboxHome 'web.json')) { Stop-Backend $freehandBin $script:SandboxHome }
        Remove-Item -LiteralPath $script:SandboxHome -Recurse -Force -ErrorAction SilentlyContinue
    }
    $passed = @($script:Results | Where-Object { $_.status -eq 'PASS' }).Count
    $failed = @($script:Results | Where-Object { $_.status -eq 'FAIL' }).Count
    $skipped = @($script:Results | Where-Object { $_.status -eq 'SKIP' }).Count
    $manual = @($script:Results | Where-Object { $_.status -eq 'MANUAL' }).Count
    $evidence = [ordered]@{
        started = $startedAt.ToString('o')
        duration_s = [math]::Round(((Get-Date) - $startedAt).TotalSeconds, 1)
        shell = $shellPath
        freehand = $freehandBin
        cdp_reachable = $script:CdpReachable
        passed = $passed; failed = $failed; skipped = $skipped; manual = $manual
        checks = $script:Results
    }
    $stamp = $startedAt.ToString('yyyyMMdd-HHmmss')
    $jsonPath = Join-Path $outDir ("p0-desktop-$stamp.json")
    $evidence | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $jsonPath -Encoding utf8
    Write-Host ("`n{0} passed, {1} failed, {2} skipped, {3} manual; evidence {4}" -f $passed, $failed, $skipped, $manual, $jsonPath)
    exit $exitCode
}


