#requires -Version 5.1
# Windows PowerShell. Only the disposable history directory is targeted.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Server)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'fuzukue-v3-tray-control.ps1')
$Server = (Resolve-Path -LiteralPath $Server).ProviderPath
# Exercise file locks on the same volume as the default history. TEMP may
# point to a RAM disk or a network share without Windows file locking.
$desk = Join-Path $env:LOCALAPPDATA ('Temp\Fuzukue tray ' + [Guid]::NewGuid().ToString('N'))
$docs = Join-Path $desk 'documents'
$history = Join-Path $desk 'server'
$null = [IO.Directory]::CreateDirectory($docs)
$options = @{ Platform = 'Windows'; Server = $Server; ServerHome = $history; Data = $desk }
$launched = [Collections.Generic.List[Diagnostics.Process]]::new()
function Start-TrayFixture([string]$Name) {
    $ready = Join-Path $desk $Name
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $Server
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardError = $true
    $start.Arguments = '--desktop --reuse --demo --root "{0}" --home "{1}" --listen 127.0.0.1:0 --ready-file "{2}"' -f $docs, $history, $ready
    $child = [Diagnostics.Process]::Start($start)
    $launched.Add($child)
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while (![IO.File]::Exists($ready)) {
        if ($child.HasExited) { throw $child.StandardError.ReadToEnd() }
        if ($timer.Elapsed.TotalSeconds -gt 15) { throw 'Server startup timed out' }
        Start-Sleep -Milliseconds 30
    }
    $line = [IO.File]::ReadAllText($ready)
    if ($line -notmatch '^LISTEN 127\.0\.0\.1:[0-9]+ [0-9a-f]{32}$') { throw $line }
    return $line
}

try {
    if ((Invoke-FuzukueControl @options) -ne 'STOPPED' -or [IO.Directory]::Exists($history)) { throw 'Started a server on probe' }
    $first = Start-TrayFixture 'first'
    $state = Invoke-FuzukueControl @options
    if ($state -cnotmatch '^DESKTOP ([a-f0-9]{32})$') { throw "Unexpected status $state" }
    $token = $Matches[1]
    if ($first.EndsWith($token)) { throw 'The control id must be separate from the desktop credential' }
    if ((Start-TrayFixture 'second') -cne $first -or !$launched[1].WaitForExit(5000) -or $launched[1].ExitCode -ne 0) {
        throw 'Second launch did not join the existing server'
    }
    if ((Invoke-FuzukueControl @options -Session ('0' * 32)) -ne 'STALE') { throw 'Accepted wrong session' }
    $result = Invoke-FuzukueControl @options -Session $token
    if ($result -ne 'STOPPED' -or !$launched[0].WaitForExit(5000) -or $launched[0].ExitCode -ne 0) {
        throw "Could not stop the selected session ($result)"
    }
    if ((Invoke-FuzukueControl @options) -ne 'STOPPED') { throw 'Probe restarted the server' }
    if ((Start-TrayFixture 'restart') -ceq $first) { throw 'Reused a dead server' }
    if ((Invoke-FuzukueControl @options -Session $token) -ne 'STALE') { throw 'Old action affected a later server' }
    $current = Invoke-FuzukueControl @options
    if ($current -cnotmatch '^DESKTOP ([a-f0-9]{32})$') { throw "Missing new server ($current)" }
    if ((Invoke-FuzukueControl @options -Session $Matches[1]) -ne 'STOPPED') { throw 'Second stop failed' }
    Write-Output 'Windows: reuse, old control rejection, explicit stop and restart passed'

    # Render from the real menu without registering an icon or changing the
    # desktop DPI. No distribution needs to be installed on the test runner.
    $tray = Join-Path $PSScriptRoot 'fuzukue-v3-local-tray.ps1'
    $sizes = foreach ($dpi in 96,192) {
        $png = Join-Path $desk "tray-$dpi.png"
        & $tray -Desk $desk -Server $Server -Data $desk -Snapshot $png -SnapshotDpi $dpi
        $image = [Drawing.Image]::FromFile($png)
        try { $image.Size } finally { $image.Dispose() }
    }
    if ($sizes[1].Height -lt $sizes[0].Height * 1.5 -or $sizes[1].Width -lt $sizes[0].Width * 1.5) {
        throw 'Tray menu did not scale at 200%'
    }
    Write-Output 'Windows: tray menu scales from 100% to 200%'
} finally {
    foreach ($child in $launched) {
        if (!$child.WaitForExit(5000)) { $child.Kill(); $child.WaitForExit() }
        $child.Dispose()
    }
    [IO.Directory]::Delete($desk, $true)
}
