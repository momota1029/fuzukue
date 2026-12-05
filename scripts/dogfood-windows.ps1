param(
    [ValidateSet('Start', 'Stop')]
    [string]$Action = 'Start',
    [switch]$NoClient,
    [ValidatePattern('^[A-Za-z0-9._-]+$')]
    [string]$Distro = 'Ubuntu-26.04',
    [ValidatePattern('^[A-Za-z0-9._-]+$')]
    [string]$WslUser = 'momota1029',
    [ValidatePattern('^[A-Za-z0-9._-]+$')]
    [string]$Model = 'gpt-6.2-sol'
)

$ErrorActionPreference = 'Stop'
$port = 49964
$root = Join-Path $env:LOCALAPPDATA 'Fuzukue-Dogfood'
$bin = Join-Path $root 'bin'
$serverHome = Join-Path $root 'server'
$lockPath = Join-Path $root 'session.lock'
$stopPath = Join-Path $root 'stop-session'
$null = New-Item -ItemType Directory -Force -Path $root

function Get-SessionLock {
    try {
        return [IO.File]::Open($lockPath, 'OpenOrCreate', 'ReadWrite', 'None')
    } catch [IO.IOException] {
        if (($_.Exception.HResult -band 0xffff) -ne 32) { throw }
        return $null
    }
}

$lock = Get-SessionLock
if ($Action -eq 'Stop') {
    if ($lock) {
        $lock.Dispose()
        Write-Host 'Dogfood is already stopped.'
        exit
    }
    $null = New-Item -ItemType File -Force -Path $stopPath
    for ($i = 0; $i -lt 120; $i++) {
        Start-Sleep -Milliseconds 250
        $lock = Get-SessionLock
        if ($lock) {
            $lock.Dispose()
            Write-Host 'Dogfood stopped.'
            exit
        }
    }
    throw "Dogfood is still shutting down. See the logs in $root"
}
if (!$lock) { throw 'Dogfood is already starting or running.' }

$worker = $null
$server = $null
$client = $null
$linuxHome = "/home/$WslUser"
$linuxState = "$linuxHome/.local/state/fuzukue-dogfood"
$workerScript = "$linuxHome/fuzukue-dogfood-setup/scripts/dogfood-wsl.sh"
$wslState = "\\wsl.localhost\$Distro\home\$WslUser\.local\state\fuzukue-dogfood"
$wslArgs = @('--distribution', $Distro, '--user', $WslUser, '--cd', $linuxHome, '--exec', 'bash', $workerScript)
$run = [guid]::NewGuid().ToString('N')
try {
    if (Test-Path -LiteralPath $stopPath) { Remove-Item -LiteralPath $stopPath }
    $serverExe = Join-Path $bin 'fuzukue-server.exe'
    $clientExe = Join-Path $bin 'fuzukue-client.exe'
    if (!(Test-Path -LiteralPath $serverExe -PathType Leaf)) { throw "Missing $serverExe" }
    if (!$NoClient -and !(Test-Path -LiteralPath $clientExe -PathType Leaf)) { throw "Missing $clientExe" }
    $probe = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, $port)
    $probe.Server.ExclusiveAddressUse = $true
    try { $probe.Start() } finally { $probe.Stop() }

    $worker = Start-Process wsl.exe -ArgumentList ($wslArgs + @('start', $run)) -PassThru -WindowStyle Hidden `
        -RedirectStandardOutput (Join-Path $root 'toryo.log') -RedirectStandardError (Join-Path $root 'toryo.err')
    $readyPath = Join-Path $wslState 'ready.json'
    for ($i = 0; ; $i++) {
        if (Test-Path -LiteralPath $stopPath) { return }
        if ($worker.HasExited -or $i -ge 240) { throw "Toryo did not start. See $root\toryo.err" }
        if (Test-Path -LiteralPath $readyPath) {
            $ready = Get-Content -LiteralPath $readyPath -Raw -Encoding UTF8 | ConvertFrom-Json
            if ($ready.run -eq $run) { break }
        }
        Start-Sleep -Milliseconds 250
    }

    $env:TEMP = Join-Path $root 'tmp'
    $env:TMP = $env:TEMP
    $env:TMPDIR = $env:TEMP
    $null = New-Item -ItemType Directory -Force -Path $serverHome, $env:TEMP
    foreach ($name in 'CODEX_HOME', 'OPENAI_API_KEY', 'CODEX_API_KEY', 'FUZUKUE_SERVER_CODEX') {
        [Environment]::SetEnvironmentVariable($name, $null, 'Process')
    }
    $argv = ConvertTo-Json -InputObject @($ready.test.argv) -Compress
    $config = @"
port = $port

[models]
front = "$Model"
front_effort = "low"
command = "$Model"

[toryo]
host = "dogfood-wsl"
distro = "$Distro"
user = "$WslUser"
bridge = "$linuxState/bin/toryo-server"
socket = "$linuxState/socket"
owner_key_file = '$wslState\owner-key'
project_workspace = "$($ready.workspace)"
project_model = "$Model"
writable = true

[toryo.test]
argv = $argv
timeout = $($ready.test.timeout)
"@
    [IO.File]::WriteAllText((Join-Path $serverHome 'config.toml'), $config, [Text.UTF8Encoding]::new($false))
    $server = Start-Process $serverExe -ArgumentList ('serve --home "{0}"' -f $serverHome) -PassThru -WindowStyle Hidden `
        -WorkingDirectory $serverHome -RedirectStandardOutput (Join-Path $root 'server.log') `
        -RedirectStandardError (Join-Path $root 'server.err')
    for ($i = 0; ; $i++) {
        if (Test-Path -LiteralPath $stopPath) { return }
        if ($server.HasExited -or $i -ge 120) { throw "fuzukue-server did not start. See $root\server.err" }
        $tcp = [Net.Sockets.TcpClient]::new()
        try { $tcp.Connect('127.0.0.1', $port); break }
        catch [Net.Sockets.SocketException] { Start-Sleep -Milliseconds 250 }
        finally { $tcp.Dispose() }
    }

    if (!$NoClient) {
        $client = Start-Process $clientExe -ArgumentList "127.0.0.1:$port" -PassThru -WorkingDirectory $root `
            -RedirectStandardOutput (Join-Path $root 'client.log') -RedirectStandardError (Join-Path $root 'client.err')
    }
    Write-Host "fuzukue dogfood is running on 127.0.0.1:$port. Run Stop-Dogfood.cmd to stop it."
    while (!(Test-Path -LiteralPath $stopPath)) {
        if ($server.HasExited -or $worker.HasExited) { throw "A dogfood process exited. See the logs in $root" }
        Start-Sleep -Milliseconds 500
    }
} finally {
    if ($client -and !$client.HasExited) { $null = $client.CloseMainWindow() }
    if ($server -and !$server.HasExited) { $server.Kill(); $server.WaitForExit() }
    if ($worker -and !$worker.HasExited) {
        & wsl.exe @wslArgs stop
        if ($LASTEXITCODE -ne 0 -or !$worker.WaitForExit(25000)) {
            Write-Warning "Toryo did not finish shutting down. See $root\toryo.err"
        }
    }
    $lock.Dispose()
}
