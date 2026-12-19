#requires -Version 5.1
# From an x64 Developer PowerShell with Rust and the Windows SDK:
#   .\scripts\fuzukue-v3.ps1 Build  -Yulang C:\src\yulang
#   .\scripts\fuzukue-v3.ps1 Demo   -Yulang C:\src\yulang -Fonts C:\yumark\fonts
#   .\scripts\fuzukue-v3.ps1 Server -Yulang C:\src\yulang -Fonts C:\yumark\fonts -Root C:\papers -Home C:\data\server
#   .\scripts\fuzukue-v3.ps1 Client -Yulang C:\src\yulang -Connect 127.0.0.1:39741 -Profile C:\data\client
# For two machines set -Listen and -Connect to the server IP:port and pass
# -Tls DIR at both ends. Server uses offline chat unless given -Codex EXE.
param(
    [Parameter(Mandatory, Position = 0)]
    [ValidateSet('Build', 'Demo', 'Server', 'Client')]
    [string]$Mode,
    [Parameter(Mandatory)][string]$Yulang,
    [string]$Fonts = $env:YUMARK_FONTS,
    [string]$Root,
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

function Invoke-V3Build([string]$Project, [string[]]$Options) {
    Push-Location -LiteralPath $Project
    try {
        # The client and server have separate manifests. Use one known output directory.
        & cargo.exe build --locked --release --target-dir (Join-Path $Project 'target') @Options
        if ($LASTEXITCODE) { throw "cargo build $Options failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
}

if ($Mode -eq 'Build') {
    Invoke-V3Build $Yulang @('-p', 'yu-core', '--features', 'pdf,syntax', '--example', 'yumark_canvas')
    Invoke-V3Build $Yulang @('-p', 'yumark-app')
    Invoke-V3Build $repo @('-p', 'fuzukue-v3-server')
    Invoke-V3Build $repo @('--manifest-path', 'crates/fuzukue/Cargo.toml', '--bin', 'fuzukue-v3-client')
    return
}

function Get-V3Binary([string]$Project, [string]$Name) {
    $exe = Join-Path $Project "target/release/$Name.exe"
    if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw "Missing $exe. Run Build first." }
    return $exe
}

$previous = $env:FUZUKUE_YUMARK_CANVAS, $env:FUZUKUE_YUMARK_APP, $env:YUMARK_FONTS
try {
    if ($Mode -ne 'Client') { $server = Get-V3Binary $repo 'fuzukue-v3-server' }
    if ($Mode -ne 'Server') {
        $client = Get-V3Binary $repo 'fuzukue-v3-client'
        $env:FUZUKUE_YUMARK_APP = Get-V3Binary $Yulang 'yumark-app'
    }
    if ($Mode -ne 'Client' -or $Local -or $Fonts) {
        $env:FUZUKUE_YUMARK_CANVAS = Get-V3Binary $Yulang 'examples/yumark_canvas'
        if (!$Fonts) { throw 'Set -Fonts or YUMARK_FONTS to the Yumark font directory.' }
        $env:YUMARK_FONTS = (Resolve-Path -LiteralPath $Fonts).ProviderPath
    }

    if ($Mode -eq 'Server') {
        if (!$Root -or !$ServerHome) { throw 'Server needs -Root DIR and -Home DIR.' }
        $options = @('--home', $ServerHome, '--root', $Root, '--listen', $Listen)
        if ($Codex) { $options += @('--codex', (Resolve-Path -LiteralPath $Codex).ProviderPath) }
        else { $options += '--demo' }
        if ($Tls) { $options += @('--tls', $Tls) }
        & $server @options
        if ($LASTEXITCODE) { throw "Server exited with code $LASTEXITCODE" }
        return
    }

    $demoServer = $null
    try {
        if ($Mode -eq 'Demo') {
            # Leave edits in the new directory, never reuse an existing profile or server root.
            $run = Join-Path $env:LOCALAPPDATA "Fuzukue-v3/demo/$([guid]::NewGuid())"
            $docs = Join-Path $run 'documents'
            $ClientProfile = Join-Path $run 'client'
            $null = [IO.Directory]::CreateDirectory($docs)
            [IO.File]::Copy((Join-Path $Yulang 'examples/yumark_structure/main.yu'), (Join-Path $docs '観察ノート.yu'))
            [IO.File]::Copy((Join-Path $Yulang 'examples/yumark_slides/main.yu'), (Join-Path $docs '曲線.yu'))
            Write-Host "Demo folder: $run"

            $start = [Diagnostics.ProcessStartInfo]::new()
            $start.FileName = $server
            $start.Arguments = '--home "{0}" --root "{1}" --listen 127.0.0.1:0 --demo' -f (Join-Path $run 'server'), $docs
            $start.UseShellExecute = $false
            $start.RedirectStandardOutput = $true
            $start.CreateNoWindow = $true
            $demoServer = [Diagnostics.Process]::Start($start)
            $ready = $demoServer.StandardOutput.ReadLineAsync()
            if (!$ready.Wait(15000) -or $ready.Result -notmatch '^LISTEN (127\.0\.0\.1:\d+)$') {
                throw 'Demo server did not announce its loopback address.'
            }
            $Connect = $Matches[1]
        } elseif (!$ClientProfile) {
            throw 'Client needs -Profile DIR.'
        }

        $options = @('--connect', $Connect, '--profile', $ClientProfile)
        if ($Mode -eq 'Demo') { $options += @('--file', '観察ノート.yu') }
        elseif ($Tls) { $options += @('--tls', $Tls) }
        if ($Local) { $options += '--local' }
        & $client @options | Out-Host
        if ($LASTEXITCODE) { throw "Client exited with code $LASTEXITCODE" }
    } finally {
        if ($demoServer) {
            if (!$demoServer.HasExited) { $demoServer.Kill() }
            $demoServer.WaitForExit()
            $demoServer.Dispose()
        }
    }
} finally {
    $env:FUZUKUE_YUMARK_CANVAS, $env:FUZUKUE_YUMARK_APP, $env:YUMARK_FONTS = $previous
}
