#requires -Version 5.1
# From an x64 Developer PowerShell with Rust and the Windows SDK:
#   .\scripts\fuzukue-v3.ps1 Build  -Yulang C:\src\yulang
#   .\scripts\fuzukue-v3.ps1 Package -Yulang C:\src\yulang -Fonts C:\yumark\fonts -Destination "$env:USERPROFILE\Downloads\Fuzukue-v3"
#   .\scripts\fuzukue-v3.ps1 Demo   -Yulang C:\src\yulang -Fonts C:\yumark\fonts
#   .\scripts\fuzukue-v3.ps1 Server -Yulang C:\src\yulang -Fonts C:\yumark\fonts -Root C:\papers -Home C:\data\server
#   .\scripts\fuzukue-v3.ps1 Client -Yulang C:\src\yulang -Connect 127.0.0.1:39741 -Profile C:\data\client
# For two machines set -Listen and -Connect to the server IP:port and pass
# -Tls DIR at both ends. Server defaults to offline chat. Pass -Agents for
# OpenRouter, Claude Code or an auto-detected Codex, or -Codex EXE for a fixed CLI.
param(
    [Parameter(Mandatory, Position = 0)]
    [ValidateSet('Build', 'Package', 'Start', 'Demo', 'Server', 'Client')]
    [string]$Mode,
    [Parameter(Mandatory)][string]$Yulang,
    [string]$Fonts = $env:YUMARK_FONTS,
    [string]$Destination,
    [string]$FuzukueTarget,
    [string]$YulangTarget,
    [string]$Root,
    [string[]]$Folder,
    [string]$Name,
    [string[]]$Peer = @(),
    [string[]]$PeerTls,
    [switch]$WithWsl,
    [string]$WslServer,
    [string]$WslCanvas,
    [string]$WslClient,
    [string]$WslApp,
    [Alias('Home')][string]$ServerHome,
    [string]$Listen = '127.0.0.1:39741',
    [string]$Codex,
    [string]$Connect = '127.0.0.1:39741',
    [Alias('Profile')][string]$ClientProfile,
    [string]$Tls,
    [switch]$ManageWorkspaces,
    [switch]$KeepAlive,
    [switch]$Development,
    [switch]$Local,
    [switch]$Agents
)

$ErrorActionPreference = 'Stop'
if ($Agents -and ($Mode -ne 'Server' -or $Codex)) {
    throw 'Use -Agents with Server only. Choose either -Agents or -Codex EXE.'
}
$repo = Split-Path -Parent $PSScriptRoot
# In the distribution this script lives in data/scripts and the client is
# Start.exe. A checkout (including one named data) keeps Cargo's binary name.
$packaged = !$FuzukueTarget -and (Split-Path -Leaf $repo) -eq 'data' -and
    !(Test-Path -LiteralPath (Join-Path $repo 'Cargo.toml'))
$Yulang = (Resolve-Path -LiteralPath $Yulang).ProviderPath

function Resolve-V3Target([string]$Project, [string]$Target) {
    if (!$Target) { return Join-Path $Project 'target' }
    return $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Target)
}

$FuzukueTarget = Resolve-V3Target $repo $FuzukueTarget
$YulangTarget = Resolve-V3Target $Yulang $YulangTarget

function Invoke-V3Build([string]$Project, [string]$Target, [string[]]$Options) {
    Push-Location -LiteralPath $Project
    try {
        # The client and server have separate manifests. Use one known output directory.
        & cargo.exe build --locked --release --target-dir $Target @Options
        if ($LASTEXITCODE) { throw "cargo build $Options failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
}

if ($Mode -eq 'Build') {
    $parser = @('--config', (Join-Path $PSScriptRoot 'yulang-windows.toml'))
    Invoke-V3Build $Yulang $YulangTarget ($parser + @('-p', 'yu-core', '--features', 'pdf,syntax', '--example', 'yumark_canvas'))
    Invoke-V3Build $Yulang $YulangTarget ($parser + @('-p', 'yumark-app', '-p', 'yulang-lsp'))
    Invoke-V3Build $repo $FuzukueTarget @('-p', 'fuzukue-v3-server')
    Invoke-V3Build $repo $FuzukueTarget @('--manifest-path', 'crates/fuzukue/Cargo.toml', '--bin', 'fuzukue-v3-client')
    return
}

if ($Mode -eq 'Package') {
    if (!$Destination -or !$Fonts) { throw 'Package needs -Destination DIR and -Fonts DIR.' }
    & (Join-Path $PSScriptRoot 'package-v3-windows.ps1') -Destination $Destination -Fonts $Fonts `
        -Yulang $Yulang -FuzukueTarget $FuzukueTarget -YulangTarget $YulangTarget `
        -WslServer $WslServer -WslCanvas $WslCanvas -WslClient $WslClient -WslApp $WslApp
    return
}

function Get-V3Binary([string]$Target, [string]$Name) {
    $exe = Join-Path $Target "release/$Name.exe"
    if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw "Missing $exe. Run Build first." }
    return $exe
}

function Start-FuzukueServerTray([string]$Desk, [string]$ServerExe, [string]$Data, [string]$SharedAddress) {
    # The optional sharing monitor already owns this endpoint's stop/retry
    # controls. Keep one icon, so a deliberate stop also pauses retry.
    if ($SharedAddress) {
        $monitor = $null
        if ([Threading.Mutex]::TryOpenExisting("Local\Fuzukue-v3-share-$SharedAddress", [ref]$monitor)) {
            $monitor.Dispose()
            return
        }
    }
    # A lease survives until this launcher's window closes, including abnormal
    # termination. The independent icon does not inherit Start.exe's pipes.
    $dir = Join-Path $Desk 'tray'
    $null = [IO.Directory]::CreateDirectory($dir)
    $path = Join-Path $dir ([Guid]::NewGuid().ToString('N') + '.active')
    $lease = [IO.FileStream]::new($path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write,
        [IO.FileShare]::Read, 1, [IO.FileOptions]::DeleteOnClose)
    try {
        $scriptFile = Join-Path $PSScriptRoot 'fuzukue-v3-local-tray.ps1'
        $start = [Diagnostics.ProcessStartInfo]::new()
        $start.FileName = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
        $start.WorkingDirectory = $dir
        $start.Arguments = '-NoProfile -NonInteractive -STA -WindowStyle Hidden -File "{0}" -Desk "{1}" -Server "{2}" -Data "{3}"' -f $scriptFile, $Desk, $ServerExe, $Data.TrimEnd('\','/')
        $start.UseShellExecute = $true
        $start.WindowStyle = 'Hidden'
        [Diagnostics.Process]::Start($start).Dispose()
        return $lease
    } catch {
        $lease.Dispose()
        throw
    }
}

$desktop = $null
$previous = $env:FUZUKUE_YUMARK_CANVAS, $env:FUZUKUE_YUMARK_APP, $env:FUZUKUE_YULANG_LSP, $env:YUMARK_FONTS, $env:FUZUKUE_YUMARK_EXAMPLES
try {
    if ($Mode -ne 'Client') { $server = Get-V3Binary $FuzukueTarget 'fuzukue-v3-server' }
    if ($Mode -ne 'Server') {
        if ($packaged) {
            $client = (Resolve-Path -LiteralPath (Join-Path (Split-Path -Parent $repo) 'Start.exe')).ProviderPath
        } else {
            $client = Get-V3Binary $FuzukueTarget 'fuzukue-v3-client'
        }
        $env:FUZUKUE_YUMARK_EXAMPLES = Join-Path $Yulang 'examples'
        $env:FUZUKUE_YULANG_LSP = Get-V3Binary $YulangTarget 'yulang-lsp'
        $env:FUZUKUE_YUMARK_APP = Get-V3Binary $YulangTarget 'yumark-app'
    }
    if ($Mode -ne 'Client' -or $Local -or $Fonts) {
        $env:FUZUKUE_YUMARK_CANVAS = Get-V3Binary $YulangTarget 'examples/yumark_canvas'
        if (!$Fonts) { throw 'Set -Fonts or YUMARK_FONTS to the Yumark font directory.' }
        $env:YUMARK_FONTS = (Resolve-Path -LiteralPath $Fonts).ProviderPath
    }

    if ($Mode -eq 'Server') {
        if (!$Root -or !$ServerHome) { throw 'Server needs -Root DIR and -Home DIR.' }
        $options = @('--home', $ServerHome, '--root', $Root, '--listen', $Listen)
        foreach ($item in $Folder) { $options += @('--folder', $item) }
        if ($Codex) { $options += @('--codex', (Resolve-Path -LiteralPath $Codex).ProviderPath) }
        elseif ($Agents) { $options += '--agents' }
        else { $options += '--demo' }
        if ($Tls) { $options += @('--tls', $Tls) }
        if ($ManageWorkspaces) { $options += '--manage-workspaces' }
        if ($KeepAlive) { $options += '--keep-alive' }
        if ($Development) { $options += '--development' }
        & $server @options
        if ($LASTEXITCODE) { throw "Server exited with code $LASTEXITCODE" }
        return
    }

    $wslDemo = $null
    $demoServer = $null
    $trayLease = $null
    try {
        $chatBackend = '--demo'
        $wslBackend = '--demo'
        if ($Mode -eq 'Start') {
            $available = & $server --check-agents --home (Join-Path $env:LOCALAPPDATA 'Fuzukue-v3/desk/server')
            if ($LASTEXITCODE) { throw 'Failed to check AI providers.' }
            $windowsReady = $available -eq 'local'
            $paired = Test-Path -LiteralPath (Join-Path $Yulang 'scripts/demo-v3-wsl.sh') -PathType Leaf
            if ($WithWsl) {
                if (!$paired) { throw 'WSL files are missing.' }
                $available = "include-$available"
            } elseif ($paired) {
                $available = "offer-$available"
            }
            $ClientProfile = Join-Path $env:LOCALAPPDATA 'Fuzukue-v3/desk/client'
            # A pipeline makes Windows PowerShell wait for the GUI process.
            $choice = & $client --profile $ClientProfile --choose-chat $available | Out-String
            if ($LASTEXITCODE) { throw 'Failed to select the chat mode.' }
            $choice = $choice.Trim()
            if (!$choice) { return }
            if ($choice -cnotmatch '^FUZUKUE_CHAT=(codex|demo)(\+wsl)?$') { throw 'Unknown chat mode.' }
            $startMode = $choice.Substring('FUZUKUE_CHAT='.Length)
            if (!$Name) { $Name = 'Windows' }
            if ($windowsReady -and $startMode.StartsWith('codex')) { $chatBackend = '--agents' }
            # The client owns the optional WSL child so that connections can
            # be added and removed without tearing down the Windows session.
            $WithWsl = $false
        }
        if ($Mode -in 'Start', 'Demo') {
            # This workspace is independent of earlier one-shot demo folders.
            $run = Join-Path $env:LOCALAPPDATA 'Fuzukue-v3/desk'
            $docs = Join-Path $run 'documents'
            $ClientProfile = Join-Path $run 'client'
            $null = [IO.Directory]::CreateDirectory($docs)
            Write-Host "Documents: $docs"

            $start = [Diagnostics.ProcessStartInfo]::new()
            $start.FileName = $server
            # The helper joins the lock owner first. Only the winner of the
            # history lock starts a listener, even on simultaneous launches.
            $start.Arguments = '--desktop --reuse --home "{0}" --root "{1}" --listen 127.0.0.1:0 {2}' -f (Join-Path $run 'server'), $docs, $chatBackend
            $identity = Join-Path $ClientProfile 'local-tls.txt'
            if (!$Tls -and [IO.File]::Exists($identity)) {
                $Tls = [IO.File]::ReadAllText($identity).Trim()
            }
            if ($Tls) {
                if (![IO.Path]::IsPathRooted($Tls) -or $Tls.Contains('"')) { throw 'Expected an absolute client certificate directory.' }
                $Tls = $Tls.TrimEnd('\', '/')
                $start.Arguments += ' --client-tls "{0}"' -f $Tls
            }
            # ShellExecute isolates the server from Start.exe's output pipes.
            # A redirected .NET child would keep the first launcher waiting
            # for EOF until the last window closed, even after PowerShell quit.
            $start.UseShellExecute = $true
            $start.WindowStyle = 'Hidden'
            $ready = Join-Path $run ('.listen.' + [Guid]::NewGuid().ToString('N'))
            $start.Arguments += ' --ready-file "{0}"' -f $ready
            try {
                $demoServer = [Diagnostics.Process]::Start($start)
                $timer = [Diagnostics.Stopwatch]::StartNew()
                while (![IO.File]::Exists($ready)) {
                    if ($demoServer.HasExited) { break }
                    if ($timer.Elapsed.TotalSeconds -ge 15) { throw 'Timed out waiting for the local server.' }
                    Start-Sleep -Milliseconds 50
                }
                if (![IO.File]::Exists($ready)) { throw 'The local server exited during startup.' }
                $line = [IO.File]::ReadAllText($ready)
            } finally {
                [IO.File]::Delete($ready)
            }
            $sharedAddress = $null
            if ($line -cmatch '^LISTEN (127\.0\.0\.1:\d+) ([0-9a-f]{32})$') {
                $Connect = $Matches[1]
                $desktop = "$Connect=$($Matches[2])"
                $Tls = $null
            } elseif ($line -cmatch '^CONNECT ([0-9a-f.:\[\]]+:\d+) (tls|plain)$') {
                $Connect = $Matches[1]
                $sharedAddress = $Connect
                if ($Matches[2] -eq 'plain') { $Tls = $null }
                elseif (!$Tls) { throw 'A client certificate is required.' }
            } elseif ($line.StartsWith('ERROR ')) {
                throw $line.Substring(6)
            } else {
                throw 'Could not open the local server.'
            }
            if ($WithWsl) {
                # The directory is passed by the OS. No user paths are interpolated into a shell command.
                $wsl = [Diagnostics.ProcessStartInfo]::new()
                $wsl.FileName = Join-Path $env:SystemRoot 'System32\wsl.exe'
                $wsl.WorkingDirectory = $Yulang
                $wsl.Arguments = "--exec /bin/bash scripts/demo-v3-wsl.sh $wslBackend"
                $wsl.UseShellExecute = $false
                $wsl.RedirectStandardOutput = $true
                $wsl.RedirectStandardInput = $true
                $wsl.CreateNoWindow = $true
                $wslDemo = [Diagnostics.Process]::Start($wsl)
                $remote = $wslDemo.StandardOutput.ReadLineAsync()
                if (!$remote.Wait(30000)) { throw 'Timed out waiting for WSL.' }
                if ($remote.Result -cmatch '^LISTEN (127\.0\.0\.1:\d+) ([0-9a-f]{32})$') {
                    $address = $Matches[1]
                    if ($desktop) { $desktop += ';' }
                    $desktop += "$address=$($Matches[2])"
                } elseif ($remote.Result -cmatch '^CONNECT (127\.0\.0\.1:\d+) plain$') {
                    $address = $Matches[1]
                } else {
                    throw 'WSL could not start. Check the default distribution or select Windows.'
                }
                if ($Connect -eq $address) { throw 'Demo servers chose the same port. Try again.' }
                $Peer += "WSL=$address"
            }
            try { $trayLease = Start-FuzukueServerTray $run $server $Yulang $sharedAddress }
            catch { Write-Warning "Cannot show server tray: $($_.Exception.Message)" }
        } elseif (!$ClientProfile) {
            throw 'Client needs -Profile DIR.'
        }

        $options = @('--connect', $Connect, '--profile', $ClientProfile)
        if ($Mode -eq 'Start') {
            $options += @('--remember-start', $startMode)
            if ($paired) { $options += @('--wsl-dir', (Resolve-Path -LiteralPath $Yulang).ProviderPath) }
        }
        if ($Tls) { $options += @('--tls', $Tls) }
        if ($Name) { $options += @('--name', $Name) }
        foreach ($item in $Peer) { $options += @('--server', $item) }
        foreach ($item in $PeerTls) { $options += @('--server-tls', $item) }
        if ($Local) { $options += '--local' }
        $previousDesktop = $env:FUZUKUE_DESKTOP
        try {
            $env:FUZUKUE_DESKTOP = $desktop
            & $client @options | Out-Host
        } finally { $env:FUZUKUE_DESKTOP = $previousDesktop }
        if ($LASTEXITCODE) { throw "Client exited with code $LASTEXITCODE" }
    } finally {
        if ($trayLease) { $trayLease.Dispose() }
        if ($demoServer) {
            # Give the last server time to release the installation before
            # auto-update. Other windows or an ongoing job can keep it alive.
            $null = $demoServer.WaitForExit(5000)
            $demoServer.Dispose()
        }
        if ($wslDemo) {
            $wslDemo.StandardInput.Close()
            $null = $wslDemo.WaitForExit(5000)
            $wslDemo.Dispose()
        }
    }
} finally {
    $env:FUZUKUE_YUMARK_CANVAS, $env:FUZUKUE_YUMARK_APP, $env:FUZUKUE_YULANG_LSP, $env:YUMARK_FONTS, $env:FUZUKUE_YUMARK_EXAMPLES = $previous
}
