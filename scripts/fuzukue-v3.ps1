#requires -Version 5.1
# From an x64 Developer PowerShell with Rust and the Windows SDK:
#   .\scripts\fuzukue-v3.ps1 Build  -Yulang C:\src\yulang
#   .\scripts\fuzukue-v3.ps1 Package -Yulang C:\src\yulang -Fonts C:\yumark\fonts -Destination "$env:USERPROFILE\Downloads\Fuzukue-v3"
#   .\scripts\fuzukue-v3.ps1 Demo   -Yulang C:\src\yulang -Fonts C:\yumark\fonts
#   .\scripts\fuzukue-v3.ps1 Server -Yulang C:\src\yulang -Fonts C:\yumark\fonts -Root C:\papers -Home C:\data\server
#   .\scripts\fuzukue-v3.ps1 Client -Yulang C:\src\yulang -Connect 127.0.0.1:39741 -Profile C:\data\client
# For two machines set -Listen and -Connect to the server IP:port and pass
# -Tls DIR at both ends. Server uses offline chat unless given -Codex EXE.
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
    [switch]$Local
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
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
    Invoke-V3Build $Yulang $YulangTarget @('-p', 'yu-core', '--features', 'pdf,syntax', '--example', 'yumark_canvas')
    Invoke-V3Build $Yulang $YulangTarget @('-p', 'yumark-app', '-p', 'yulang-lsp')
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

$desktop = $null
$previous = $env:FUZUKUE_YUMARK_CANVAS, $env:FUZUKUE_YUMARK_APP, $env:FUZUKUE_YULANG_LSP, $env:YUMARK_FONTS
try {
    if ($Mode -ne 'Client') { $server = Get-V3Binary $FuzukueTarget 'fuzukue-v3-server' }
    if ($Mode -ne 'Server') {
        $client = Get-V3Binary $FuzukueTarget 'fuzukue-v3-client'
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
        else { $options += '--demo' }
        if ($Tls) { $options += @('--tls', $Tls) }
        & $server @options
        if ($LASTEXITCODE) { throw "Server exited with code $LASTEXITCODE" }
        return
    }

    $wslDemo = $null
    $demoServer = $null
    try {
        $chatBackend = '--demo'
        $wslBackend = '--demo'
        if ($Mode -eq 'Start') {
            $available = & $server --check-codex
            if ($LASTEXITCODE) { throw 'Failed to locate the Codex CLI.' }
            $windowsReady = $available -eq 'local'
            $wslReady = $false
            $paired = Test-Path -LiteralPath (Join-Path $Yulang 'scripts/demo-v3-wsl.sh') -PathType Leaf
            if ($WithWsl) {
                if (!$paired) { throw 'WSL files are missing.' }
                $available = "include-$available"
            } elseif ($paired) {
                $available = "offer-$available"
            }
            $choice = & $client --choose-chat $available
            if ($LASTEXITCODE) { throw 'Failed to select the chat mode.' }
            if (!$choice) { return }
            $WithWsl = $paired -and $choice -cin @('FUZUKUE_CHAT=codex+wsl','FUZUKUE_CHAT=demo+wsl')
            if ($WithWsl) {
                $choice = $choice.Split('+')[0]
                if ($choice -ceq 'FUZUKUE_CHAT=codex') {
                    Push-Location -LiteralPath $Yulang
                    try {
                        $probe = & "$env:SystemRoot\System32\wsl.exe" --exec /bin/bash scripts/demo-v3-wsl.sh --check-codex
                        if ($LASTEXITCODE) { throw 'WSL could not start. Check the default distribution or select Windows.' }
                        $wslReady = $probe -eq 'local'
                    } finally { Pop-Location }
                    if (!$windowsReady -and !$wslReady) { throw 'Codex CLI was not found on Windows or WSL.' }
                }
            }
            if (!$Name) { $Name = 'Windows' }
            if ($choice -ceq 'FUZUKUE_CHAT=codex' -and ($windowsReady -or $wslReady)) {
                if ($windowsReady) { $chatBackend = '--local-codex' }
                if ($wslReady) { $wslBackend = '--local-codex' }
            } elseif ($choice -cne 'FUZUKUE_CHAT=demo') { throw 'Unknown chat mode.' }
        }
        if ($Mode -in 'Start', 'Demo') {
            # This workspace is independent of earlier one-shot demo folders.
            $run = Join-Path $env:LOCALAPPDATA 'Fuzukue-v3/desk'
            $docs = Join-Path $run 'documents'
            $ClientProfile = Join-Path $run 'client'
            $null = [IO.Directory]::CreateDirectory($docs)
            $seeded = Join-Path $run 'examples-ready'
            if (!(Test-Path -LiteralPath $seeded)) {
                foreach ($pair in @(@('yumark_structure', '観察ノート.yu'), @('yumark_slides', '曲線.yu'))) {
                    $example = Join-Path $docs $pair[1]
                    if (!(Test-Path -LiteralPath $example)) {
                        [IO.File]::Copy((Join-Path $Yulang "examples/$($pair[0])/main.yu"), $example)
                    }
                }
                [IO.File]::WriteAllText($seeded, 'v1')
            }
            Write-Host "Demo folder: $run"

            $start = [Diagnostics.ProcessStartInfo]::new()
            $start.FileName = $server
            $start.Arguments = '--desktop --home "{0}" --root "{1}" --listen 127.0.0.1:0 {2}' -f (Join-Path $run 'server'), $docs, $chatBackend
            $start.UseShellExecute = $false
            $start.RedirectStandardOutput = $true
            $start.CreateNoWindow = $true
            $demoServer = [Diagnostics.Process]::Start($start)
            $ready = $demoServer.StandardOutput.ReadLineAsync()
            if (!$ready.Wait(15000) -or $ready.Result -notmatch '^LISTEN (127\.0\.0\.1:\d+) ([0-9a-f]{32})$') {
                throw 'Demo server did not announce its loopback address.'
            }
            $Connect = $Matches[1]
            $desktop = "$Connect=$($Matches[2])"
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
                if (!$remote.Wait(30000) -or $remote.Result -notmatch '^LISTEN (127\.0\.0\.1:\d+) ([0-9a-f]{32})$') {
                    throw 'WSL could not start. Check the default distribution or select Windows.'
                }
                if ($Connect -eq $Matches[1]) { throw 'Demo servers chose the same port. Try again.' }
                $desktop += ";$($Matches[1])=$($Matches[2])"
                $Peer += "WSL=$($Matches[1])"
            }
        } elseif (!$ClientProfile) {
            throw 'Client needs -Profile DIR.'
        }

        $options = @('--connect', $Connect, '--profile', $ClientProfile)
        if ($Mode -in 'Start', 'Demo' -and (Test-Path -LiteralPath (Join-Path $docs '観察ノート.yu') -PathType Leaf)) { $options += @('--file', '観察ノート.yu') }
        elseif ($Tls) { $options += @('--tls', $Tls) }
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
        if ($demoServer) {
            if (!$demoServer.HasExited) { $demoServer.Kill() }
            $demoServer.WaitForExit()
            $demoServer.Dispose()
        }
        if ($wslDemo) {
            # EOF releases only this launcher's child in WSL. Other sessions keep running.
            $wslDemo.StandardInput.Close()
            if (!$wslDemo.WaitForExit(8000)) { $wslDemo.Kill() }
            $wslDemo.Dispose()
        }
    }
} finally {
    $env:FUZUKUE_YUMARK_CANVAS, $env:FUZUKUE_YUMARK_APP, $env:FUZUKUE_YULANG_LSP, $env:YUMARK_FONTS = $previous
}
