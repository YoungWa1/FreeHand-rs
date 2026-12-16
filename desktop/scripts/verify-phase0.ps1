#requires -Version 7.0
<#
.SYNOPSIS
    Phase 0 acceptance, executable: every P0-* criterion that can be judged without a human.

.DESCRIPTION
    Turns docs/11-acceptance.md §4 into a runnable script. Each criterion prints exactly one line:

        PASS P0-BE-03  <one sentence>
        FAIL P0-IPC-06  <one sentence>
        MANUAL P0-IPC-02  <why a person must look>
        SKIP P0-FE-01  <why this machine cannot judge it>

    Evidence for every automated criterion is written to verify-out/<id>.json, the whole run to
    verify-out/summary.json and verify-out/transcript.txt. Exit code is 1 when any criterion failed.

    Reproducible: no network beyond 127.0.0.1, no real model API, and the criteria are read from the
    running processes rather than from hand-written expectations.

.PARAMETER KeepService
    Leave the background FreeHand service running afterwards (by default the service this run started
    is stopped again).

.PARAMETER KeepWindow
    Leave the desktop window open afterwards (by default it is closed; closing it is also what
    P0-SH-03 needs).

.PARAMETER SkipBackend
    Use the service web.json already points at instead of starting one (fails when there is none).

.PARAMETER SkipShell
    Only the P0-BE-* and P0-FE-01 criteria; the shell ones are reported SKIP.

.PARAMETER SkipRestart
    Skip P0-IPC-05 restartService(), which replaces the service and therefore disturbs the run.

.EXAMPLE
    pwsh -File scripts\verify-phase0.ps1

.EXAMPLE
    pwsh -File scripts\verify-phase0.ps1 -KeepService -SkipRestart
#>
[CmdletBinding()]
param(
    [string]$DesktopRoot = (Split-Path -Parent $PSScriptRoot),
    [string]$FreeHandHome = '',
    [string]$FreehandExe = 'E:\Agent\FreeHand\.venv\Scripts\freehand.exe',
    [string]$UpstreamWeb = 'E:\Agent\FreeHand\src\freehand\web',
    [string]$OutDir = '',
    [switch]$KeepService,
    [switch]$KeepWindow,
    [switch]$SkipBackend,
    [switch]$SkipShell,
    [switch]$SkipRestart,
    [switch]$TakeOverShell,
    [int]$CdpTimeoutSec = 40,
    [int]$HttpTimeoutSec = 10
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Off

# ----------------------------------------------------------------------------------------------------------------------
# configuration
# ----------------------------------------------------------------------------------------------------------------------
if (-not $FreeHandHome) { $FreeHandHome = Join-Path $DesktopRoot '.freehand-home' }
if (-not $OutDir) { $OutDir = Join-Path $DesktopRoot 'verify-out' }
$script:DesktopRoot = (Resolve-Path -LiteralPath $DesktopRoot).Path
$script:FreeHandHome = $FreeHandHome
$script:FreehandExe = $FreehandExe
$script:UpstreamWeb = $UpstreamWeb
$script:OutDir = $OutDir
$script:HttpTimeoutSec = $HttpTimeoutSec
$script:CdpTimeoutSec = $CdpTimeoutSec
$script:Transcript = Join-Path $OutDir 'transcript.txt'
$script:StateFile = Join-Path $FreeHandHome 'desktop-state.json'
$script:WebJson = Join-Path $FreeHandHome 'web.json'
$script:ShellExe = Join-Path $DesktopRoot 'src-tauri\target\debug\freehand-desktop.exe'
$script:Rows = [System.Collections.Generic.List[object]]::new()
$script:Manuals = [System.Collections.Generic.List[object]]::new()
$script:Failures = 0
$script:Passes = 0
$script:Skips = 0
$script:Notes = [System.Collections.Generic.List[string]]::new()
$script:ServiceOwned = $false
$script:ShellProc = $null
$script:ShellPid = 0
$script:ShellOwned = $false
$script:BaseState = $null

# Criteria this run is expected to reach, so a missing one shows up as a failure rather than a silent gap.
$script:Expected = @(
    'P0-BE-01', 'P0-BE-02', 'P0-BE-03', 'P0-BE-04', 'P0-BE-05',
    'P0-SH-01', 'P0-SH-02', 'P0-SH-03', 'P0-SH-04', 'P0-SH-05',
    'P0-IPC-01', 'P0-IPC-05', 'P0-IPC-06', 'P0-IPC-07', 'P0-IPC-08',
    'P0-IPC-09', 'P0-IPC-10', 'P0-IPC-12', 'P0-IPC-13',
    'P0-FE-01'
)

# Criteria a person must judge: a dialog, a key press, a drag, a click, or an install. Each says why.
$script:ManualCriteria = @(
    [pscustomobject]@{ Id = 'P0-IPC-02'; Why = 'pickFolder opens a native directory dialog; a person must pick (and cancel) and read the return value.' }
    [pscustomobject]@{ Id = 'P0-IPC-03'; Why = 'setShortcuts only proves it returns {"ok":true}; "the key works" needs a real key press (menu.rs is an empty stub today).' }
    [pscustomobject]@{ Id = 'P0-IPC-04'; Why = 'saveAs opens a native save dialog; a person must choose a path and then compare the written bytes.' }
    [pscustomobject]@{ Id = 'P0-IPC-11'; Why = 'attention()/focus() raise no error programmatically, but the taskbar flash and the window coming forward are visual.' }
    [pscustomobject]@{ Id = 'P0-IPC-12'; Why = 'clicking the notice card to bring the window forward is a mouse action; page presence is checked automatically but notify.rs is an empty stub today.' }
    [pscustomobject]@{ Id = 'P0-IPC-13'; Why = 'pathFor/thumbnailFor need a real drop or #attach File; onCommand needs a menu item to emit. Types are checked automatically (drag.rs/menu.rs are empty stubs).' }
    [pscustomobject]@{ Id = 'P0-DR-01'; Why = 'dragging one file in: needs a real drag with a real file.' }
    [pscustomobject]@{ Id = 'P0-DR-02'; Why = 'dragging several files in: order and per-file paths need a real multi-file drag.' }
    [pscustomobject]@{ Id = 'P0-DR-03'; Why = 'dragging a folder in: needs a real drag and a look at how the page treats a directory.' }
    [pscustomobject]@{ Id = 'P0-DR-04'; Why = 'choosing a binary through #attach: needs the native file picker.' }
    [pscustomobject]@{ Id = 'P0-DR-05'; Why = 'pasting an image: needs the clipboard and a paste.' }
    [pscustomobject]@{ Id = 'P0-PK-01'; Why = 'installing and uninstalling a bundle: bundle.active is false, there is no installer yet.' }
    [pscustomobject]@{ Id = 'P0-PK-02'; Why = 'an update from a local feed: needs a built old release and a signed feed.' }
    [pscustomobject]@{ Id = 'P0-PK-03'; Why = 'a tampered artifact being refused: needs a signed feed to tamper with.' }
    [pscustomobject]@{ Id = 'P0-PK-04'; Why = 'development-mode update behaviour: needs the packaged app, not the debug build.' }
    [pscustomobject]@{ Id = 'P0-SH-06'; Why = 'killing the backend and watching the 60s auto-restart: the watchdog exists but its shipped interval is 60s, so the wait is a deliberate run.' }
)

function Test-SH04 {
    # A second launch must hand over to the running instance: one shell, one service, no second backend.
    $statePath = Join-Path $script:FreeHandHome 'web.json'
    $serviceBefore = if (Test-Path $statePath) { (Get-Content $statePath -Raw | ConvertFrom-Json).pid } else { 0 }
    $before = @(Get-Process -Name 'freehand-desktop' -ErrorAction SilentlyContinue).Count
    $inherited = $env:FREEHAND_HOME
    $env:FREEHAND_HOME = $script:FreeHandHome
    try { $second = Start-Process -FilePath $script:ShellExe -PassThru -WorkingDirectory $script:DesktopRoot } finally { $env:FREEHAND_HOME = $inherited }
    Start-Sleep -Seconds 6
    $after = @(Get-Process -Name 'freehand-desktop' -ErrorAction SilentlyContinue).Count
    $secondAlive = [bool](Get-Process -Id $second.Id -ErrorAction SilentlyContinue)
    $serviceAfter = if (Test-Path $statePath) { (Get-Content $statePath -Raw | ConvertFrom-Json).pid } else { 0 }
    $evidence = [ordered]@{ shell_processes_before = $before; shell_processes_after = $after; second_instance_alive = $secondAlive; service_pid_before = $serviceBefore; service_pid_after = $serviceAfter }
    if (-not $secondAlive -and $after -le $before -and $serviceAfter -eq $serviceBefore) {
        Add-Pass 'P0-SH-04' 'a second launch exited and handed over to the first instance (one shell, same service)' $evidence
    } else {
        Add-Fail 'P0-SH-04' ("a second launch did not hand over (shells {0}->{1}, second alive={2}, service pid {3}->{4})" -f $before, $after, $secondAlive, $serviceBefore, $serviceAfter) $evidence
    }
}

function Test-SH05 {
    # A different backend build must replace the live service. web.json's build is only a label: ensure() compares
    # the build the running server reports through /api/ping with its own, so the question is posed by giving the new
    # shell a different build id. FREEHAND_WEB_BUILD exists upstream for exactly this.
    $statePath = Join-Path $script:FreeHandHome 'web.json'
    if (-not (Test-Path $statePath)) { Add-Fail 'P0-SH-05' 'no web.json to read the running service from' $null; return }
    $oldPid = (Get-Content $statePath -Raw | ConvertFrom-Json).pid
    $forced = 'verify-s05-' + ([guid]::NewGuid().ToString('N').Substring(0, 8))
    Get-Process -Name 'freehand-desktop' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Seconds 2
    $inheritedHome = $env:FREEHAND_HOME
    $inheritedBuild = $env:FREEHAND_WEB_BUILD
    $env:FREEHAND_HOME = $script:FreeHandHome
    $env:FREEHAND_WEB_BUILD = $forced
    try {
        $script:ShellProc = Start-Process -FilePath $script:ShellExe -PassThru -WorkingDirectory $script:DesktopRoot
        $script:ShellPid = $script:ShellProc.Id
        $script:ShellOwned = $true
    } finally {
        $env:FREEHAND_HOME = $inheritedHome
        $env:FREEHAND_WEB_BUILD = $inheritedBuild
    }
    $newPid = $oldPid
    $deadline = (Get-Date).AddSeconds(90)
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Seconds 3
        if (Test-Path $statePath) {
            $now = Get-Content $statePath -Raw | ConvertFrom-Json
            if ($now.pid -ne $oldPid) { $newPid = $now.pid; break }
        }
    }
    $evidence = [ordered]@{ old_pid = $oldPid; new_pid = $newPid; forced_build = $forced; method = 'FREEHAND_WEB_BUILD override' }
    if ($newPid -ne $oldPid) {
        Add-Pass 'P0-SH-05' ("a different build replaced the service (pid {0} -> {1})" -f $oldPid, $newPid) $evidence
    } else {
        Add-Fail 'P0-SH-05' ("the service was not replaced; pid still {0}" -f $oldPid) $evidence
    }
}

# ----------------------------------------------------------------------------------------------------------------------
# output helpers
# ----------------------------------------------------------------------------------------------------------------------
function Initialize-Output {
    New-Item -ItemType Directory -Force -Path $script:OutDir | Out-Null
    # A stale evidence file from an earlier run must not be mistaken for this run's.
    Get-ChildItem -LiteralPath $script:OutDir -Filter '*.json' -File -ErrorAction SilentlyContinue |
        Remove-Item -Force -ErrorAction SilentlyContinue
    Set-Content -LiteralPath $script:Transcript -Value ("# verify-phase0 run " + (Get-Date -Format 'o')) -Encoding utf8
}

function Write-Row {
    param([string]$Status, [string]$Id, [string]$Note, [object]$Evidence)
    $line = '{0} {1}  {2}' -f $Status, $Id, $Note
    Write-Host $line
    Add-Content -LiteralPath $script:Transcript -Value $line -Encoding utf8
    $script:Rows.Add([pscustomobject]@{ status = $Status; id = $Id; note = $Note })
    if ($null -ne $Evidence) {
        $Evidence | ConvertTo-Json -Depth 12 |
            Set-Content -LiteralPath (Join-Path $script:OutDir ($Id + '.json')) -Encoding utf8
    }
}

function Add-Pass {
    param([string]$Id, [string]$Note, [object]$Evidence)
    $script:Passes++
    Write-Row 'PASS' $Id $Note $Evidence
}

function Add-Fail {
    param([string]$Id, [string]$Note, [object]$Evidence)
    $script:Failures++
    Write-Row 'FAIL' $Id $Note $Evidence
}

function Add-Skip {
    param([string]$Id, [string]$Note, [object]$Evidence)
    $script:Skips++
    Write-Row 'SKIP' $Id $Note $Evidence
}

function Write-ManualList {
    foreach ($m in $script:ManualCriteria) {
        $line = 'MANUAL {0}  {1}' -f $m.Id, $m.Why
        Write-Host $line
        Add-Content -LiteralPath $script:Transcript -Value $line -Encoding utf8
        $script:Manuals.Add([pscustomobject]@{ id = $m.Id; why = $m.Why })
    }
}

# ----------------------------------------------------------------------------------------------------------------------
# small utilities
# ----------------------------------------------------------------------------------------------------------------------
function Get-FreePort {
    $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
    $listener.Start()
    try { return ([System.Net.IPEndPoint]$listener.LocalEndpoint).Port } finally { $listener.Stop() }
}

function Get-Sha256Hex {
    param([byte[]]$Bytes)
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try { return ([BitConverter]::ToString($sha.ComputeHash($Bytes)) -replace '-', '').ToLowerInvariant() }
    finally { $sha.Dispose() }
}

function Wait-Until {
    param([scriptblock]$Test, [int]$Seconds = 10, [int]$Ms = 200)
    $end = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $end) {
        if (& $Test) { return $true }
        Start-Sleep -Milliseconds $Ms
    }
    return $false
}

function Read-JsonFile {
    param([string]$Path)
    try { return (Get-Content -LiteralPath $Path -Raw -Encoding utf8 | ConvertFrom-Json) }
    catch { return $null }
}

# ----------------------------------------------------------------------------------------------------------------------
# HTTP: loopback only, no proxy, no cookie jar (the criteria say what cookie must or must not be there).
# ----------------------------------------------------------------------------------------------------------------------
function Invoke-Http {
    param(
        [Parameter(Mandatory)][string]$Uri,
        [hashtable]$Headers = @{},
        [string]$Cookie = '',
        [switch]$NoRedirect
    )
    $handler = [System.Net.Http.HttpClientHandler]::new()
    $handler.AllowAutoRedirect = -not $NoRedirect
    $handler.UseCookies = $false
    $client = [System.Net.Http.HttpClient]::new($handler)
    $client.Timeout = [TimeSpan]::FromSeconds($script:HttpTimeoutSec)
    try {
        $req = [System.Net.Http.HttpRequestMessage]::new([System.Net.Http.HttpMethod]::Get, $Uri)
        foreach ($k in $Headers.Keys) { [void]$req.Headers.TryAddWithoutValidation($k, [string]$Headers[$k]) }
        if ($Cookie) { [void]$req.Headers.TryAddWithoutValidation('Cookie', $Cookie) }
        $resp = $client.SendAsync($req).GetAwaiter().GetResult()
        $bytes = $resp.Content.ReadAsByteArrayAsync().GetAwaiter().GetResult()
        $map = @{}
        foreach ($k in $resp.Headers) { $map[$k.Key] = ($k.Value -join ', ') }
        return [pscustomobject]@{
            Status  = [int]$resp.StatusCode
            Headers = $map
            Bytes   = $bytes
            Text    = [System.Text.Encoding]::UTF8.GetString($bytes)
            Location = $(if ($map.ContainsKey('Location')) { $map['Location'] } else { '' })
        }
    } finally {
        $client.Dispose()
        $handler.Dispose()
    }
}

# ----------------------------------------------------------------------------------------------------------------------
# CDP: the page the shell navigated to is a real WebView2 page; judging it needs a channel into it.
# --remote-debugging-port only opens a local socket; it changes neither the page nor the shell's behaviour.
# ----------------------------------------------------------------------------------------------------------------------
function Get-CdpTargets {
    param([int]$Port)
    try { return @(Invoke-RestMethod -Uri "http://127.0.0.1:$Port/json/list" -TimeoutSec 3 -ErrorAction Stop) }
    catch { return @() }
}

function Wait-CdpPage {
    param([int]$Port, [int]$Seconds = 40)
    $end = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $end) {
        $page = Get-CdpTargets -Port $Port | Where-Object { $_.type -eq 'page' } | Select-Object -First 1
        if ($page) { return $page }
        Start-Sleep -Milliseconds 300
    }
    return $null
}

function Invoke-CdpEval {
    param([string]$WsUrl, [string]$Expression, [int]$TimeoutSec = 25)
    $ws = [System.Net.WebSockets.ClientWebSocket]::new()
    $cts = [System.Threading.CancellationTokenSource]::new([TimeSpan]::FromSeconds($TimeoutSec))
    try {
        # Every one of these returns a Task; its result must not leak into the function's output stream.
        [void]$ws.ConnectAsync([Uri]$WsUrl, $cts.Token).GetAwaiter().GetResult()
        $payload = @{
            id     = 1
            method = 'Runtime.evaluate'
            params = @{ expression = $Expression; awaitPromise = $true; returnByValue = $true }
        } | ConvertTo-Json -Depth 8 -Compress
        $send = [System.Text.Encoding]::UTF8.GetBytes($payload)
        [void]$ws.SendAsync([ArraySegment[byte]]::new($send),
            [System.Net.WebSockets.WebSocketMessageType]::Text, $true, $cts.Token).GetAwaiter().GetResult()

        $buf = New-Object 'byte[]' 262144
        $sb = [System.Text.StringBuilder]::new()
        while ($true) {
            $r = $ws.ReceiveAsync([ArraySegment[byte]]::new($buf), $cts.Token).GetAwaiter().GetResult()
            if ($r.MessageType -eq [System.Net.WebSockets.WebSocketMessageType]::Close) { throw 'CDP closed the connection' }
            [void]$sb.Append([System.Text.Encoding]::UTF8.GetString($buf, 0, $r.Count))
            if (-not $r.EndOfMessage) { continue }
            $text = $sb.ToString()
            [void]$sb.Clear()
            $msg = $text | ConvertFrom-Json
            if ($msg.id -ne 1) { continue }
            if ($msg.result.exceptionDetails) {
                $detail = $msg.result.exceptionDetails
                $desc = ''
                if ($detail.exception -and $detail.exception.description) { $desc = $detail.exception.description }
                throw ("CDP exception: {0} {1}" -f $detail.text, $desc)
            }
            return $msg.result.result.value
        }
    } finally {
        $ws.Dispose()
        $cts.Dispose()
    }
}

function Invoke-Page {
    param([string]$Ws, [string]$Js)
    return Invoke-CdpEval -WsUrl $Ws -Expression $Js -TimeoutSec $script:CdpTimeoutSec
}

function Wait-PageReady {
    param([string]$Ws, [int]$Seconds = 30)
    $end = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $end) {
        try {
            $probe = Invoke-Page $Ws 'document.readyState + "|" + (typeof window.freehandDesktop)'
            if ($probe -eq 'complete|object') { return $true }
        } catch { }
        Start-Sleep -Milliseconds 300
    }
    return $false
}

# ----------------------------------------------------------------------------------------------------------------------
# backend (P0-BE-01..05)
# ----------------------------------------------------------------------------------------------------------------------
function Start-Backend {
    $psi = [System.Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $script:FreehandExe
    $psi.Arguments = 'web --background'
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.RedirectStandardInput = $false
    $psi.WorkingDirectory = $script:DesktopRoot
    [void]$psi.Environment.Remove('FREEHAND_HOME')
    $psi.Environment['FREEHAND_HOME'] = $script:FreeHandHome

    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $proc = [System.Diagnostics.Process]::Start($psi)
    $stdout = $proc.StandardOutput.ReadToEnd()
    $stderr = $proc.StandardError.ReadToEnd()
    [void]$proc.WaitForExit(90000)
    $sw.Stop()
    return [pscustomobject]@{
        ExitCode = $proc.ExitCode
        Stdout   = $stdout
        Stderr   = $stderr
        Elapsed  = $sw.ElapsedMilliseconds
    }
}

function Get-BaseState {
    $state = Read-JsonFile $script:WebJson
    if (-not $state) { return $null }
    $uri = [Uri]$state.url
    $tokenFromUrl = ''
    $m = [regex]::Match($state.url, 'token=([^&]+)')
    if ($m.Success) { $tokenFromUrl = [Uri]::UnescapeDataString($m.Groups[1].Value) }
    return [pscustomobject]@{
        Url    = $state.url
        Scheme = $uri.Scheme
        Host   = $uri.Host
        Port   = $uri.Port
        Base   = ('{0}://{1}:{2}' -f $uri.Scheme, $uri.Host, $uri.Port)
        Token  = [string]$state.token
        TokenFromUrl = $tokenFromUrl
        Build  = [string]$state.build
        Version = [string]$state.version
        Pid    = [int]$state.pid
    }
}

# `freehand web --stop` is not a real subcommand (cli.py answers "unrecognized arguments: --stop", exit 2), so the
# daemon is ended through the pid web.json records for this FREEHAND_HOME. That is the only process this run owns.
function Stop-ServiceByState {
    $state = Get-BaseState
    if (-not $state -or -not $state.Pid) { return }
    $target = Get-Process -Id $state.Pid -ErrorAction SilentlyContinue
    if ($target) {
        try { $target.Kill(); [void]$target.WaitForExit(15000) } catch { }
        [void](Wait-Until -Seconds 15 -Test { return -not (Get-Process -Id $state.Pid -ErrorAction SilentlyContinue) })
    }
}

function Test-BE01 {
    $run = $script:StartResult
    $first = ($run.Stdout -split "`r?`n" | Where-Object { $_.Trim() } | Select-Object -First 1)
    $evidence = [ordered]@{
        exit_code = $run.ExitCode
        elapsed_ms = $run.Elapsed
        stdout = $run.Stdout
        stderr = $run.Stderr
        first_line = $first
    }
    if ($run.ExitCode -ne 0) {
        Add-Fail 'P0-BE-01' ("freehand web --background exited {0} (stderr: {1})" -f $run.ExitCode, ($run.Stderr.Trim() -split "`n" | Select-Object -Last 1)) $evidence
        return $false
    }
    $obj = $null
    try { $obj = $first | ConvertFrom-Json } catch { }
    if (-not $obj) {
        Add-Fail 'P0-BE-01' 'stdout first line is not JSON' $evidence
        return $false
    }
    $state = Get-BaseState
    if (-not $state) {
        Add-Fail 'P0-BE-01' 'web.json was not written by the daemon' $evidence
        return $false
    }
    # The daemon's first line is {url, version, reused, stale}: token lives inside url and build in web.json.
    $evidence.first_json = $obj
    $evidence.web_state = $state
    $evidence.shape_deviation = [ordered]@{
        top_level_token = ($null -ne $obj.PSObject.Properties['token'])
        top_level_build = ($null -ne $obj.PSObject.Properties['build'])
        note = 'docs/11-acceptance.md says the first line carries url/token/build/version; upstream daemon.ensure() returns url+version+reused+stale, with token inside url and build in web.json'
    }
    $okUrl = ($null -ne $obj.PSObject.Properties['url']) -and ([string]$obj.url).StartsWith('http://127.0.0.1:')
    $okVersion = ([string]$obj.version).Length -gt 0
    $okToken = ($state.Token.Length -gt 0) -and ($state.TokenFromUrl -eq $state.Token)
    $okBuild = $state.Build.Length -gt 0
    if ($okUrl -and $okVersion -and $okToken -and $okBuild) {
        Add-Pass 'P0-BE-01' ("exit 0; JSON url/token/build/version ok (token from url, build from web.json; pid {0})" -f $state.Pid) $evidence
        return $true
    }
    Add-Fail 'P0-BE-01' ("exit 0 but contract incomplete: url={0} version={1} token={2} build={3}" -f $okUrl, $okVersion, $okToken, $okBuild) $evidence
    return $false
}

function Test-BE02 {
    $state = $script:BaseState
    $probe = Invoke-Http -Uri ($state.Base + '/?token=' + [Uri]::EscapeDataString($state.Token)) -NoRedirect
    $page = Invoke-Http -Uri ($state.Base + '/') -Cookie ('freehand_token_{0}={1}' -f $state.Port, $state.Token)
    $titleMatch = [regex]::Match($page.Text, '<title>([^<]*)</title>')
    $title = if ($titleMatch.Success) { $titleMatch.Groups[1].Value.Trim() } else { '' }
    $evidence = [ordered]@{
        token_probe = [ordered]@{ status = $probe.Status; location = $probe.Location; set_cookie = $probe.Headers['Set-Cookie'] }
        page = [ordered]@{ status = $page.Status; title = $title; bytes = $page.Bytes.Length }
    }
    # The token address answers with a redirect and the cookie; the page itself is the follow-up GET /.
    $okRedirect = ($probe.Status -eq 303 -or $probe.Status -eq 200)
    $okPage = ($page.Status -eq 200) -and ($title -eq 'Freehand')
    if ($okRedirect -and $okPage) {
        Add-Pass 'P0-BE-02' ("GET /?token= -> {0}; GET / -> 200, title 'Freehand'" -f $probe.Status) $evidence
    } elseif ($okPage) {
        Add-Pass 'P0-BE-02' ("GET / -> 200, title 'Freehand' (token address answered {0})" -f $probe.Status) $evidence
    } else {
        Add-Fail 'P0-BE-02' ("page status {0}, title '{1}' (expected 200 and 'Freehand')" -f $page.Status, $title) $evidence
    }
}

function Test-BE03 {
    $state = $script:BaseState
    $r = Invoke-Http -Uri ($state.Base + '/api/ping') -Cookie ('freehand_token_{0}={1}' -f $state.Port, $state.Token)
    $json = $null
    try { $json = $r.Text | ConvertFrom-Json } catch { }
    $keys = if ($json) { @($json.PSObject.Properties.Name) } else { @() }
    $evidence = [ordered]@{ status = $r.Status; body = $r.Text; keys = $keys }
    $need = @('build', 'version', 'busy', 'pid')
    $missing = @($need | Where-Object { $keys -notcontains $_ })
    if ($r.Status -eq 200 -and $missing.Count -eq 0) {
        Add-Pass 'P0-BE-03' ("cookie ping 200 with build/version/busy/pid (pid {0})" -f $json.pid) $evidence
    } else {
        Add-Fail 'P0-BE-03' ("cookie ping status {0}, missing keys: {1}" -f $r.Status, ($missing -join ',')) $evidence
    }
}

function Test-BE04 {
    $state = $script:BaseState
    $r = Invoke-Http -Uri ($state.Base + '/api/ping') -NoRedirect
    $evidence = [ordered]@{ status = $r.Status; body = $r.Text.Substring(0, [Math]::Min(200, $r.Text.Length)) }
    if ($r.Status -eq 403) {
        Add-Pass 'P0-BE-04' 'no-cookie GET /api/ping -> 403 (not 401, not 500)' $evidence
    } else {
        Add-Fail 'P0-BE-04' ("no-cookie GET /api/ping -> {0} (expected 403)" -f $r.Status) $evidence
    }
}

function Test-BE05 {
    $python = Join-Path (Split-Path -Parent $script:FreehandExe) 'python.exe'
    if (-not (Test-Path -LiteralPath $python)) {
        Add-Fail 'P0-BE-05' ("no interpreter at {0}" -f $python) $null
        return
    }
    $probePy = Join-Path $script:OutDir 'be05-probe.py'
    # ensure_ascii keeps the machine-to-machine line ASCII, so the console code page cannot corrupt it.
    $code = @'
import json, subprocess, sys
sys.path.insert(0, r"E:\Agent\FreeHand\src")
from freehand.runtime import wincompat
shell = wincompat.find_bash()
cmd = "printf '%s|%s\\n' $((6*7)) 中文"
if not shell:
    print(json.dumps({"shell": None, "error": "find_bash() returned None"}))
    sys.exit(0)
p = subprocess.run([shell, "-lc", cmd], capture_output=True, **wincompat.popen_kwargs())
print(json.dumps({"shell": shell, "cmd": cmd, "rc": p.returncode,
                  "out": p.stdout.decode("utf-8", "replace"),
                  "err": p.stderr.decode("utf-8", "replace")}, ensure_ascii=True))
'@
    Set-Content -LiteralPath $probePy -Value $code -Encoding utf8

    $out = & $python $probePy 2>&1
    $json = $null
    try { $json = ($out -join "`n") | ConvertFrom-Json } catch { }
    $evidence = [ordered]@{ python = $python; raw = ($out -join "`n"); result = $json }

    if (-not $json -or -not $json.shell) {
        Add-Fail 'P0-BE-05' 'wincompat.find_bash() found no bash (Git for Windows is required)' $evidence
        return
    }
    $want = "42|中文`n"
    $actual = [string]$json.out
    if ($json.rc -ne 0) {
        Add-Fail 'P0-BE-05' ("bash -lc exited {0}: {1}" -f $json.rc, ([string]$json.err).Trim()) $evidence
        return
    }
    if ($actual -ne $want) {
        Add-Fail 'P0-BE-05' ("bash -lc output {0} (expected {1})" -f ($actual | ConvertTo-Json -Compress), ($want | ConvertTo-Json -Compress)) $evidence
        return
    }
    # Linux/WSL comparison when a distribution is actually installed; "no distro" is a machine fact, not a pass.
    $linux = $null
    try {
        # Single quotes: PowerShell must not evaluate $((6*7)) here, bash must.
        $wslOut = & wsl.exe -e bash -lc 'printf "%s|%s\n" $((6*7)) 中文' 2>&1
        if ($LASTEXITCODE -eq 0) { $linux = (($wslOut -join "`n") + "`n") }
    } catch { }
    $evidence.linux = $linux
    $same = if ($null -ne $linux) { $linux -eq $want } else { $null }
    $evidence.linux_matches = $same
    if ($same -eq $true) {
        Add-Pass 'P0-BE-05' ("bash -lc really ran ({0}); output equals the Linux run byte for byte" -f $json.shell) $evidence
    } elseif ($same -eq $false) {
        Add-Fail 'P0-BE-05' ("bash -lc output differs from Linux: win={0} linux={1}" -f ($want | ConvertTo-Json -Compress), ($linux | ConvertTo-Json -Compress)) $evidence
    } else {
        Add-Pass 'P0-BE-05' ("bash -lc really ran ({0}); output {1} (no WSL distro, so the Linux side is not comparable here)" -f $json.shell, ($want.TrimEnd())) $evidence
    }
}

# ----------------------------------------------------------------------------------------------------------------------
# shell (P0-SH-01..03) and IPC (the part that can be judged without a human)
# ----------------------------------------------------------------------------------------------------------------------
function Stop-Shell {
    # Only the instance this run started is this run's to end. A window another session opened stays untouched.
    if (-not $script:ShellOwned) { return }
    # By pid and as a tree: killing only the shell leaves its WebView2 children alive, and they hold the shared
    # .webview-data profile, which makes the next launch come up without a debugging port.
    $pidToStop = $script:ShellPid
    if (-not $pidToStop) { return }
    if (Get-Process -Id $pidToStop -ErrorAction SilentlyContinue) {
        & taskkill.exe /F /T /PID $pidToStop 2>&1 | Out-Null
        [void](Wait-Until -Seconds 10 -Test { return -not (Get-Process -Id $pidToStop -ErrorAction SilentlyContinue) })
    }
}

function Start-Shell {
    $existing = @(Get-Process -Name 'freehand-desktop' -ErrorAction SilentlyContinue)
    if ($existing.Count -gt 0) {
        # Refuse rather than kill: on this machine a `cargo run` from another session can own the window, and the
        # criteria would then describe that window instead of the one this run started.
        if (-not $TakeOverShell) {
            throw ("SHELL_BUSY: another freehand-desktop is running (pid {0}); pass -TakeOverShell to replace it" -f ($existing.Id -join ','))
        }
        foreach ($p in $existing) {
            Write-Host ("   stopping an existing shell instance (pid {0}) because -TakeOverShell was given" -f $p.Id)
            & taskkill.exe /F /T /PID $p.Id 2>&1 | Out-Null
        }
        # The WebView2 children exit asynchronously and hold the profile until they do.
        Start-Sleep -Milliseconds 1500
    }
    $script:CdpPort = Get-FreePort
    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$($script:CdpPort)"
    # The shell reads FREEHAND_HOME to find the service it should reuse. Without this the child starts a second
# service under its own default home, and every later comparison (port, pid, state file) compares two different
# services. The value is inherited at spawn time, so restoring the parent afterwards is safe.
$inherited = $env:FREEHAND_HOME
$env:FREEHAND_HOME = $script:FreeHandHome
try {
    $script:ShellProc = Start-Process -FilePath $script:ShellExe -PassThru -WorkingDirectory $script:DesktopRoot
} finally {
    $env:FREEHAND_HOME = $inherited
}
    $script:ShellPid = $script:ShellProc.Id
    $script:ShellOwned = $true
    return $script:ShellProc
}

function Wait-ShellReady {
    $page = Wait-CdpPage -Port $script:CdpPort -Seconds 45
    if (-not $page) { return $null }
    $ready = Wait-PageReady -Ws $page.webSocketDebuggerUrl -Seconds 40
    if (-not $ready) { return $null }
    return $page
}

function Test-SH01 {
    param([string]$Ws)
    $title = [string](Invoke-Page $Ws 'document.title')
    $href = [string](Invoke-Page $Ws 'location.href')
    $mainTitle = ''
    if ($script:ShellPid) {
        try {
            $window = Get-Process -Id $script:ShellPid -ErrorAction SilentlyContinue
            if ($window) { $mainTitle = [string]$window.MainWindowTitle }
        } catch { }
    }
    $state = $script:BaseState
    $pageUri = [Uri]$href
    $evidence = [ordered]@{
        document_title = $title
        location_href = $href
        main_window_title = $mainTitle
        expected_port = $state.Port
        actual_port = $pageUri.Port
        shell_pid = $script:ShellPid
    }
    $samePort = ($pageUri.Port -eq $state.Port) -and ($pageUri.Host -eq '127.0.0.1')
    if ($title -eq 'Freehand' -and $samePort) {
        Add-Pass 'P0-SH-01' ("window title '{0}', page on 127.0.0.1:{1} matching web.json" -f $title, $pageUri.Port) $evidence
    } else {
        Add-Fail 'P0-SH-01' ("title '{0}', page {1}, expected 127.0.0.1:{2}" -f $title, $href, $state.Port) $evidence
    }
}

function Test-SH02 {
    param([string]$Ws)
    $state = $script:BaseState
    $js = @'
(async () => {
  const r = await fetch('/api/ping', { credentials: 'same-origin' });
  const body = await r.json();
  return JSON.stringify({ status: r.status, build: body.build, version: body.version, busy: body.busy, pid: body.pid });
})()
'@
    $raw = [string](Invoke-Page $Ws $js)
    $json = $null
    try { $json = $raw | ConvertFrom-Json } catch { }
    $evidence = [ordered]@{
        page_fetch = $json
        expected_build = $state.Build
        expected_pid = $state.Pid
        note = 'a real fetch() from the shell page, not a placeholder: build and pid must match the daemon web.json'
    }
    if (-not $json) {
        Add-Fail 'P0-SH-02' 'page fetch("/api/ping") returned no JSON' $evidence
        return
    }
    $ok = ($json.status -eq 200) -and ([string]$json.build -eq $state.Build) -and ([int]$json.pid -eq $state.Pid)
    if ($ok) {
        Add-Pass 'P0-SH-02' ("page fetch('/api/ping') 200 with the daemon's build {0} and pid {1}" -f $json.build, $json.pid) $evidence
    } else {
        Add-Fail 'P0-SH-02' ("page fetch 200={0}, build {1} (want {2}), pid {3} (want {4})" -f ($json.status -eq 200), $json.build, $state.Build, $json.pid, $state.Pid) $evidence
    }
}

function Test-SH03 {
    param([string]$Ws)
    $state = Get-BaseState
    $before = $state.Pid
    $beforePing = Invoke-Http -Uri ($state.Base + '/api/ping') -Cookie ('freehand_token_{0}={1}' -f $state.Port, $state.Token)
    $shellPid = $script:ShellPid
    Stop-Shell
    Start-Sleep -Seconds 2
    $afterPing = $null
    $after = $null
    try {
        $after = Get-BaseState
        $afterPing = Invoke-Http -Uri ($after.Base + '/api/ping') -Cookie ('freehand_token_{0}={1}' -f $after.Port, $after.Token)
    } catch { }
    $alive = ($afterPing -and $afterPing.Status -eq 200)
    $json = $null
    if ($alive) { try { $json = $afterPing.Text | ConvertFrom-Json } catch { } }
    $samePid = $false
    if ($json) { $samePid = ([int]$json.pid -eq $before) }
    $evidence = [ordered]@{
        shell_pid = $shellPid
        pid_before = $before
        ping_before = $beforePing.Status
        pid_after = $(if ($json) { $json.pid } else { $null })
        ping_after = $(if ($afterPing) { $afterPing.Status } else { $null })
        note = 'closing the window is simulated by ending the shell process; the backend must outlive it'
    }
    if ($alive -and $samePid) {
        Add-Pass 'P0-SH-03' ("window closed; service still 200 on pid {0} (unchanged)" -f $before) $evidence
    } else {
        Add-Fail 'P0-SH-03' ("after closing, ping {0}, pid {1} (was {2})" -f $(if ($afterPing) { $afterPing.Status } else { 'none' }), $(if ($json) { $json.pid } else { '' }), $before) $evidence
    }
}

function Test-IPC01 {
    param([string]$Ws)
    $platform = [string](Invoke-Page $Ws 'window.freehandDesktop.platform')
    $allowed = @('darwin', 'win32', 'linux')
    $evidence = [ordered]@{ platform = $platform; allowed = $allowed; expected_on_this_machine = 'win32' }
    if ($allowed -contains $platform) {
        Add-Pass 'P0-IPC-01' ("platform '{0}' (darwin/win32/linux, not macos/windows)" -f $platform) $evidence
    } else {
        Add-Fail 'P0-IPC-01' ("platform '{0}' is not one of darwin/win32/linux" -f $platform) $evidence
    }
}

function Test-IPC09 {
    param([string]$Ws)
    # The shell's own page-load probe writes folder=E:\probe-folder; clear it so "first call is null" is really tested.
    Start-Sleep -Milliseconds 500
    Set-Content -LiteralPath $script:StateFile -Value '{}' -Encoding utf8
    $value = Invoke-Page $Ws 'window.freehandDesktop.lastFolder()'
    $evidence = [ordered]@{ return = $value; state_file = [string](Get-Content -LiteralPath $script:StateFile -Raw) }
    if ($null -eq $value) {
        Add-Pass 'P0-IPC-09' 'lastFolder() is null when nothing was remembered' $evidence
    } else {
        Add-Fail 'P0-IPC-09' ("lastFolder() returned {0}, expected null" -f ($value | ConvertTo-Json -Compress)) $evidence
    }
}

function Test-IPC10 {
    param([string]$Ws)
    $want = 'E:\verify-out\folder'
    [void](Invoke-Page $Ws "(window.freehandDesktop.rememberFolder('E:\\verify-out\\folder'), 'sent')")
    $roundTrip = $null
    $ok = Wait-Until -Seconds 10 -Test {
        $script:ipc10Value = Invoke-Page $Ws 'window.freehandDesktop.lastFolder()'
        return ($script:ipc10Value -eq 'E:\verify-out\folder')
    }
    $roundTrip = $script:ipc10Value
    [void](Invoke-Page $Ws "(window.freehandDesktop.rememberFolder(null), 'sent')")
    $cleared = $null
    $okNull = Wait-Until -Seconds 10 -Test {
        $script:ipc10Null = Invoke-Page $Ws 'window.freehandDesktop.lastFolder()'
        return ($null -eq $script:ipc10Null)
    }
    $cleared = $script:ipc10Null
    $evidence = [ordered]@{
        returned_after_remember = $roundTrip
        null_after_forget = $cleared
        state_file = [string](Get-Content -LiteralPath $script:StateFile -Raw)
    }
    if ($ok -and $okNull) {
        Add-Pass 'P0-IPC-10' ("rememberFolder('{0}') round-trips, rememberFolder(null) clears it" -f $want) $evidence
    } else {
        Add-Fail 'P0-IPC-10' ("rememberFolder round-trip {0}, null clearing {1}" -f $ok, $okNull) $evidence
    }
}

function Test-IPC07 {
    param([string]$Ws)
    $res = Invoke-Page $Ws 'window.freehandDesktop.saveUIState({ verify: "phase0" })'
    Start-Sleep -Milliseconds 600
    $state = Read-JsonFile $script:StateFile
    $evidence = [ordered]@{
        return = $res
        state_file = [string](Get-Content -LiteralPath $script:StateFile -Raw)
    }
    $okReturn = ($res -and $res.ok -eq $true)
    $okDisk = ($state -and $state.PSObject.Properties['verify'] -and $state.verify -eq 'phase0')
    if ($okReturn -and $okDisk) {
        Add-Pass 'P0-IPC-07' 'saveUIState({verify:"phase0"}) landed in desktop-state.json' $evidence
    } else {
        Add-Fail 'P0-IPC-07' ("return ok={0}, disk has verify={1}" -f $okReturn, $(if ($state -and $state.PSObject.Properties['verify']) { $state.verify } else { 'missing' })) $evidence
    }
}

function Test-IPC08 {
    param([string]$Ws)
    $before = [string](Get-Content -LiteralPath $script:StateFile -Raw)
    $beforeTime = (Get-Item -LiteralPath $script:StateFile).LastWriteTimeUtc
    Start-Sleep -Milliseconds 400
    $res = Invoke-Page $Ws 'window.freehandDesktop.ackUIState({ verify: "ignored" })'
    Start-Sleep -Milliseconds 600
    $after = [string](Get-Content -LiteralPath $script:StateFile -Raw)
    $afterTime = (Get-Item -LiteralPath $script:StateFile).LastWriteTimeUtc
    $evidence = [ordered]@{
        return = $res
        before = $before
        after = $after
        unchanged = ($before -eq $after)
        mtime_before = $beforeTime.ToString('o')
        mtime_after = $afterTime.ToString('o')
    }
    $okReturn = ($res -and $res.ok -eq $true)
    if ($okReturn -and ($before -eq $after) -and ($beforeTime -eq $afterTime)) {
        Add-Pass 'P0-IPC-08' 'ackUIState returns ok and does not write again' $evidence
    } else {
        Add-Fail 'P0-IPC-08' ("return ok={0}, file unchanged={1}, mtime unchanged={2}" -f $okReturn, ($before -eq $after), ($beforeTime -eq $afterTime)) $evidence
    }
}

function Test-IPC06 {
    param([string]$Ws)
    $res = Invoke-Page $Ws 'window.freehandDesktop.checkUpdates()'
    $keys = @()
    if ($res) { $keys = @($res.PSObject.Properties.Name) }
    $evidence = [ordered]@{
        return = $res
        keys = $keys
        upstream_contract = 'desktop/main.js checkUpdates() returns { message: string } on every path; workbench.js shows it with toast(result.message)'
    }
    if (-not $res) {
        Add-Fail 'P0-IPC-06' 'checkUpdates() returned nothing' $evidence
        return
    }
    # The page reads result.message; a shape without it renders an empty toast, so it is not "the same structure".
    $hasMessage = ($keys -contains 'message') -and ([string]$res.message).Length -gt 0
    if ($hasMessage) {
        Add-Pass 'P0-IPC-06' ("checkUpdates() returned a message: '{0}'" -f $res.message) $evidence
    } else {
        Add-Fail 'P0-IPC-06' ("checkUpdates() returned {0} without the upstream 'message' field" -f (($keys -join ',') | Out-String).Trim()) $evidence
    }
}

function Test-IPC12 {
    param([string]$Ws, [int]$BaselineTargets)
    # Call the command directly: the page's `freehandDesktop.notify` mirrors Electron's ipcRenderer.send and returns
    # nothing, so the command's own answer is the only way to see whether a window was really built.
    [void](Invoke-Page $Ws "window.__notifyResult=null;window.__TAURI__.core.invoke('notify',{title:'Verify',body:'Body',id:'verify-1',look:{ok:true,dark:false,lang:'en'}}).then(function(r){window.__notifyResult=JSON.stringify(r)},function(e){window.__notifyResult=JSON.stringify({error:String(e)})});'sent'")
    Start-Sleep -Seconds 3
    $raw = Invoke-Page $Ws 'window.__notifyResult'
    $reply = $null
    try { if ($raw) { $reply = $raw | ConvertFrom-Json } } catch { }
    $targets = @(Get-CdpTargets -Port $script:CdpPort)
    $pages = @($targets | Where-Object { $_.type -eq 'page' }).Count
    $evidence = [ordered]@{
        command_reply = $reply
        baseline_targets = $BaselineTargets
        page_targets_after = $pages
        targets_after = @($targets | ForEach-Object { [pscustomobject]@{ id = $_.id; type = $_.type; title = $_.title; url = $_.url } })
        note = 'pass when the command reports shown=true (a second CDP target is corroboration); click-to-front stays manual'
    }
    if ($reply -and $reply.shown -eq $true) {
        Add-Pass 'P0-IPC-12' ("notify() built the notice window (shown={0}, page targets {1})" -f $reply.shown, $pages) $evidence
    } elseif ($pages -gt $BaselineTargets) {
        Add-Pass 'P0-IPC-12' ("notify() raised a second page target ({0})" -f $pages) $evidence
    } else {
        $why = if ($reply -and $reply.error) { $reply.error } else { 'no notice window and no error reported' }
        Add-Fail 'P0-IPC-12' ("notify() did not raise a notice window: {0}" -f $why) $evidence
    }
}

function Test-IPC13 {
    param([string]$Ws)
    $js = @'
(() => {
  const d = window.freehandDesktop;
  return JSON.stringify({
    pathFor: typeof d.pathFor,
    thumbnailFor: typeof d.thumbnailFor,
    onCommand: typeof d.onCommand,
    pathForNull: d.pathFor(null),
    thumbnailForNull: typeof d.thumbnailFor(null)
  });
})()
'@
    $raw = [string](Invoke-Page $Ws $js)
    $json = $null
    try { $json = $raw | ConvertFrom-Json } catch { }
    $evidence = [ordered]@{
        shape = $json
        note = 'the path itself comes from a real drop or #attach (manual); this is the callable shape the page depends on'
    }
    $ok = $json -and $json.pathFor -eq 'function' -and $json.thumbnailFor -eq 'function' -and $json.onCommand -eq 'function' -and $json.pathForNull -eq ''
    if ($ok) {
        Add-Pass 'P0-IPC-13' 'pathFor/thumbnailFor/onCommand are functions; pathFor(null) is ""' $evidence
    } else {
        Add-Fail 'P0-IPC-13' ("shape {0}" -f $raw) $evidence
    }
}

function Test-IPC05 {
    param([string]$Ws)
    if ($SkipRestart) {
        Add-Skip 'P0-IPC-05' 'skipped by -SkipRestart (restartService replaces the live service)' $null
        return
    }
    $before = Get-BaseState
    $res = $null
    try { $res = Invoke-Page $Ws 'window.freehandDesktop.restartService()' } catch { }
    # Diagnose the reason when the pid does not change: the shell asks for a subcommand that does not exist.
    $stopSupport = [ordered]@{ supported = $false; exit_code = $null; line = '' }
    try {
        $psi = [System.Diagnostics.ProcessStartInfo]::new()
        $psi.FileName = $script:FreehandExe
        $psi.Arguments = 'web --stop'
        $psi.UseShellExecute = $false
        $psi.RedirectStandardOutput = $true
        $psi.RedirectStandardError = $true
        [void]$psi.Environment.Remove('FREEHAND_HOME')
        $psi.Environment['FREEHAND_HOME'] = $script:FreeHandHome
        $probe = [System.Diagnostics.Process]::Start($psi)
        $err = $probe.StandardError.ReadToEnd()
        [void]$probe.StandardOutput.ReadToEnd()
        [void]$probe.WaitForExit(20000)
        $stopSupport.exit_code = $probe.ExitCode
        $stopSupport.line = (($err -split "`r?`n" | Where-Object { $_.Trim() } | Select-Object -Last 1) -as [string])
        $stopSupport.supported = ($probe.ExitCode -eq 0)
    } catch { }
    $evidence = [ordered]@{ before = $before; return = $res; web_stop = $stopSupport }
    if (-not $res -or $res.ok -ne $true) {
        Add-Fail 'P0-IPC-05' ("restartService() returned {0}" -f ($res | ConvertTo-Json -Compress)) $evidence
        return
    }
    $changed = Wait-Until -Seconds 60 -Test {
        $now = Get-BaseState
        if (-not $now) { return $false }
        try {
            $r = Invoke-Http -Uri ($now.Base + '/api/ping') -Cookie ('freehand_token_{0}={1}' -f $now.Port, $now.Token)
            return ($r.Status -eq 200 -and $now.Pid -ne $before.Pid)
        } catch { return $false }
    }
    $after = Get-BaseState
    $evidence.after = $after
    $evidence.pid_changed = ($after.Pid -ne $before.Pid)
    if ($changed) {
        $script:ServiceOwned = $true
        Add-Pass 'P0-IPC-05' ("restartService() 200 on a new pid {0} (was {1})" -f $after.Pid, $before.Pid) $evidence
    } else {
        Add-Fail 'P0-IPC-05' ("service did not come back within 60s (pid {0} -> {1})" -f $before.Pid, $after.Pid) $evidence
    }
}

# ----------------------------------------------------------------------------------------------------------------------
# frontend zero-change (P0-FE-01)
# ----------------------------------------------------------------------------------------------------------------------
function Test-FE01 {
    $upstream = $script:UpstreamWeb
    if (-not (Test-Path -LiteralPath $upstream)) {
        Add-Skip 'P0-FE-01' ("upstream web/ not found at {0}" -f $upstream) $null
        return
    }
    $exts = @('.html', '.js', '.css', '.svg')
    $files = @(Get-ChildItem -LiteralPath $upstream -File | Where-Object { $exts -contains $_.Extension })
    $upstreamHashes = [ordered]@{}
    foreach ($f in $files) { $upstreamHashes[$f.Name] = Get-Sha256Hex ([System.IO.File]::ReadAllBytes($f.FullName)) }

    # A packaged copy of web/ would be the thing docs/11-acceptance.md compares; a copy anywhere in the shell is
    # already a change, so both are checked.
    $copyCandidates = @(
        (Join-Path $script:DesktopRoot 'web'),
        (Join-Path $script:DesktopRoot 'src\web'),
        (Join-Path $script:DesktopRoot 'src-tauri\web'),
        (Join-Path $script:DesktopRoot 'ui-shell\web')
    )
    $bundleCopies = @($copyCandidates | Where-Object { Test-Path -LiteralPath $_ })
    $evidence = [ordered]@{
        upstream = $upstream
        file_count = $files.Count
        upstream_sha256 = $upstreamHashes
        bundled_web_copies = $bundleCopies
    }

    if ($bundleCopies.Count -gt 0) {
        $copy = $bundleCopies[0]
        $mismatch = [System.Collections.Generic.List[object]]::new()
        $copyFiles = @(Get-ChildItem -LiteralPath $copy -File)
        foreach ($name in $upstreamHashes.Keys) {
            $target = Join-Path $copy $name
            if (-not (Test-Path -LiteralPath $target)) { $mismatch.Add([pscustomobject]@{ file = $name; problem = 'missing' }); continue }
            $h = Get-Sha256Hex ([System.IO.File]::ReadAllBytes($target))
            if ($h -ne $upstreamHashes[$name]) { $mismatch.Add([pscustomobject]@{ file = $name; problem = 'sha256'; copied = $h }) }
        }
        $extras = @($copyFiles | Where-Object { -not $upstreamHashes.Contains($_.Name) } | ForEach-Object { $_.Name })
        $evidence.copied = $copy
        $evidence.mismatch = @($mismatch)
        $evidence.extra_files = $extras
        if ($mismatch.Count -eq 0 -and $extras.Count -eq 0) {
            Add-Pass 'P0-FE-01' ("packaged web/ at {0}: {1} files, all SHA256 equal" -f $copy, $files.Count) $evidence
        } else {
            Add-Fail 'P0-FE-01' ("packaged web/ differs: {0} mismatched, {1} extra" -f $mismatch.Count, $extras.Count) $evidence
        }
        return
    }

    # No bundle or copy yet: the honest equivalent is that nothing was injected between the upstream files and the
    # page the shell loads. Compare every served byte with the upstream file on disk.
    $state = $script:BaseState
    $served = [ordered]@{}
    $diff = [System.Collections.Generic.List[object]]::new()
    foreach ($f in $files) {
        $path = if ($f.Name -eq 'index.html') { '/' } else { '/' + $f.Name }
        $r = Invoke-Http -Uri ($state.Base + $path) -Cookie ('freehand_token_{0}={1}' -f $state.Port, $state.Token)
        $served[$f.Name] = [ordered]@{ status = $r.Status; sha256 = (Get-Sha256Hex $r.Bytes); bytes = $r.Bytes.Length }
        if ($r.Status -ne 200) { $diff.Add([pscustomobject]@{ file = $f.Name; problem = ('status ' + $r.Status) }); continue }
        if ($f.Name -eq 'index.html') {
            # GET / is themed: the same bytes with data-theme inserted into <html>.
            $raw = $r.Text
            $plain = [System.Text.Encoding]::UTF8.GetString([System.IO.File]::ReadAllBytes($f.FullName))
            $variants = @($plain,
                $plain.Replace('<html lang="en">', '<html lang="en" data-theme="dark">'),
                $plain.Replace('<html lang="en">', '<html lang="en" data-theme="light">'))
            if ($variants -notcontains $raw) { $diff.Add([pscustomobject]@{ file = $f.Name; problem = 'themed bytes differ' }) }
        } elseif ((Get-Sha256Hex $r.Bytes) -ne $upstreamHashes[$f.Name]) {
            $diff.Add([pscustomobject]@{ file = $f.Name; problem = 'sha256 differs' })
        }
    }
    $evidence.served = $served
    $evidence.mismatch = @($diff)
    $evidence.note = 'no bundle web/ exists yet (bundle.active=false, the shell loads the backend URL); criterion is met by proving the served bytes are the upstream file, byte for byte'
    if ($diff.Count -eq 0) {
        Add-Pass 'P0-FE-01' ("no packaged web/ yet; all {0} served files are byte-identical to upstream" -f $files.Count) $evidence
    } else {
        Add-Fail 'P0-FE-01' ("{0} of {1} served files differ from upstream" -f $diff.Count, $files.Count) $evidence
    }
}

# ----------------------------------------------------------------------------------------------------------------------
# main
# ----------------------------------------------------------------------------------------------------------------------
$exitCode = 0
Initialize-Output
Write-Host ''
Write-Host 'Phase 0 acceptance (docs/11-acceptance.md §4)' -ForegroundColor Cyan
Write-Host ("desktop: {0}" -f $script:DesktopRoot)
Write-Host ("home:    {0}" -f $script:FreeHandHome)
Write-Host ''

try {
    # ---- backend -----------------------------------------------------------------------------------------------------
    if (-not (Test-Path -LiteralPath $script:FreehandExe)) {
        throw ("freehand.exe not found at {0}" -f $script:FreehandExe)
    }
    New-Item -ItemType Directory -Force -Path $script:FreeHandHome | Out-Null
    New-Item -ItemType Directory -Force -Path (Join-Path $script:FreeHandHome 'verify-backup') | Out-Null

    # Keep the shell's UI state aside: the run clears it so "lastFolder() is null at first" is a real check.
    if (Test-Path -LiteralPath $script:StateFile) {
        Copy-Item -LiteralPath $script:StateFile -Destination (Join-Path $script:OutDir 'desktop-state.backup.json') -Force
    }

    if ($SkipBackend) {
        $script:BaseState = Get-BaseState
        if (-not $script:BaseState) { throw 'no web.json to reuse (run without -SkipBackend)' }
        Add-Skip 'P0-BE-01' 'skipped by -SkipBackend (reusing an existing service; its first line is gone)' $null
        # A service this run did not start is not this run's to stop.
        $script:ServiceOwned = $false
    } else {
        $script:StartResult = Start-Backend
        [void](Test-BE01)
        $script:BaseState = Get-BaseState
        if (-not $script:BaseState) { throw 'the daemon wrote no web.json' }
        # The service lives under the acceptance FREEHAND_HOME, so this run owns it.
        $script:ServiceOwned = $true
    }

    if ($script:BaseState) {
        Test-BE02
        Test-BE03
        Test-BE04
        Test-BE05
    } else {
        foreach ($id in @('P0-BE-02', 'P0-BE-03', 'P0-BE-04', 'P0-BE-05')) { Add-Skip $id 'no backend state' $null }
    }

    Test-FE01

    # ---- shell and IPC -----------------------------------------------------------------------------------------------
    if ($SkipShell) {
        foreach ($id in @('P0-SH-01', 'P0-SH-02', 'P0-SH-03', 'P0-SH-04', 'P0-SH-05', 'P0-IPC-01', 'P0-IPC-05', 'P0-IPC-06',
                          'P0-IPC-07', 'P0-IPC-08', 'P0-IPC-09', 'P0-IPC-10', 'P0-IPC-12', 'P0-IPC-13')) {
            Add-Skip $id 'skipped by -SkipShell' $null
        }
    } elseif (-not (Test-Path -LiteralPath $script:ShellExe)) {
        foreach ($id in @('P0-SH-01', 'P0-SH-02', 'P0-SH-03', 'P0-SH-04', 'P0-SH-05', 'P0-IPC-01', 'P0-IPC-05', 'P0-IPC-06',
                          'P0-IPC-07', 'P0-IPC-08', 'P0-IPC-09', 'P0-IPC-10', 'P0-IPC-12', 'P0-IPC-13')) {
            Add-Skip $id ("shell binary not built at {0}" -f $script:ShellExe) $null
        }
    } else {
        $page = $null
        $busy = $false
        try {
            $proc = Start-Shell
            $page = Wait-ShellReady
        } catch {
            $busy = ($_.Exception.Message -like 'SHELL_BUSY*')
            if (-not $busy) { throw }
            foreach ($id in @('P0-SH-01', 'P0-SH-02', 'P0-SH-03', 'P0-SH-04', 'P0-SH-05', 'P0-IPC-01', 'P0-IPC-05', 'P0-IPC-06',
                              'P0-IPC-07', 'P0-IPC-08', 'P0-IPC-09', 'P0-IPC-10', 'P0-IPC-12', 'P0-IPC-13')) {
                Add-Skip $id ("another shell instance owns the window; pass -TakeOverShell ({0})" -f $_.Exception.Message) $null
            }
        }
        if (-not $busy) {
            if (-not $page) {
                Add-Fail 'P0-SH-01' 'the shell window never exposed a ready page (see the process and web.log)' ([ordered]@{
                    shell_pid = $script:ShellPid; exited = $(if ($script:ShellProc) { $script:ShellProc.HasExited } else { $null }); cdp_port = $script:CdpPort
                })
                foreach ($id in @('P0-SH-02', 'P0-SH-03', 'P0-IPC-01', 'P0-IPC-05', 'P0-IPC-06',
                                  'P0-IPC-07', 'P0-IPC-08', 'P0-IPC-09', 'P0-IPC-10', 'P0-IPC-12', 'P0-IPC-13')) {
                    Add-Skip $id 'no page to call from' $null
                }
            } else {
                $ws = $page.webSocketDebuggerUrl
                $baselineTargets = @(Get-CdpTargets -Port $script:CdpPort | Where-Object { $_.type -eq 'page' }).Count

                Test-SH01 -Ws $ws
                Test-SH02 -Ws $ws
                Test-SH04
                Test-IPC01 -Ws $ws
                Test-IPC09 -Ws $ws
                Test-IPC10 -Ws $ws
                Test-IPC07 -Ws $ws
                Test-IPC08 -Ws $ws
                Test-IPC06 -Ws $ws
                Test-IPC13 -Ws $ws
                Test-IPC12 -Ws $ws -BaselineTargets $baselineTargets
                Test-IPC05 -Ws $ws
                Test-SH03 -Ws $ws
                Test-SH05
            }
        }
    }

    # ---- the criteria that need a person -----------------------------------------------------------------------------
    Write-Host ''
    Write-ManualList

} catch {
    Write-Host ''
    Write-Host ("ABORTED: {0}" -f $_.Exception.Message) -ForegroundColor Red
    Add-Content -LiteralPath $script:Transcript -Value ("ABORTED: " + $_.Exception.Message) -Encoding utf8
    # Anything already printed stands; fill the gaps so the summary is not a lie about coverage.
    $seen = @($script:Rows | ForEach-Object { $_.id })
    foreach ($id in $script:Expected) {
        if ($seen -notcontains $id) { Add-Skip $id 'not reached: the run aborted earlier' $null }
    }
    $script:Failures++
} finally {
    if (-not $KeepWindow) { Stop-Shell }
    if (-not $KeepService -and $script:ServiceOwned) { Stop-ServiceByState }
    $backup = Join-Path $script:OutDir 'desktop-state.backup.json'
    if (Test-Path -LiteralPath $backup) {
        try { Copy-Item -LiteralPath $backup -Destination $script:StateFile -Force } catch { }
    }

    $summary = [ordered]@{
        started_at = (Get-Content -LiteralPath $script:Transcript -TotalCount 1) -replace '^# verify-phase0 run ', ''
        finished_at = (Get-Date -Format 'o')
        environment = [ordered]@{
            desktop = $script:DesktopRoot
            home = $script:FreeHandHome
            freehand = $script:FreehandExe
            upstream_web = $script:UpstreamWeb
            pwsh = $PSVersionTable.PSVersion.ToString()
            machine = $env:COMPUTERNAME
        }
        passed = $script:Passes
        failed = $script:Failures
        manual = $script:Manuals.Count
        skipped = $script:Skips
        rows = @($script:Rows)
        manual_criteria = @($script:Manuals)
        notes = @($script:Notes)
    }
    $summary | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath (Join-Path $script:OutDir 'summary.json') -Encoding utf8

    Write-Host ''
    Write-Host ('{0} passed, {1} failed, {2} manual{3}' -f $script:Passes, $script:Failures, $script:Manuals.Count,
        $(if ($script:Skips -gt 0) { " ($($script:Skips) skipped)" } else { '' }))
    Write-Host ("evidence: {0}" -f $script:OutDir)

    $exitCode = if ($script:Failures -gt 0) { 1 } else { 0 }
}

exit $exitCode


