param(
    [string]$Root,
    [switch]$Bootstrap,
    [switch]$Background,
    [string]$SetupProfile,
    [ValidatePattern('^[0-9a-f]{40}$')]
    [string]$RequireCommit
)

$ErrorActionPreference = 'Stop'
if (!$Root) {
    . (Join-Path $PSScriptRoot 'self-update-state.ps1')
    $Root = Resolve-SelfUpdateRoot
}
$root = [IO.Path]::GetFullPath($Root)
$session = $null
$attachOnly = $false
if ($Background -and !(Test-Path -LiteralPath (Join-Path $root 'resident-server') -PathType Leaf)) { return }
$install = Join-Path $root 'update-install'
try {
    $session = [IO.File]::Open((Join-Path $root 'self-update-session.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
} catch [IO.IOException] {
    if ($Bootstrap) { throw }
    if ($Background -or !(Test-Path -LiteralPath (Join-Path $root 'resident-server') -PathType Leaf)) { return }
    $attachOnly = $true
}
$native = $null
try {

    if (!$Bootstrap -and !(Test-Path -LiteralPath (Join-Path $install 'state.json'))) {
        throw 'Complete the self-update installer before launching Fuzukue.'
    }
    $enrollment = if ($Bootstrap -and $SetupProfile) {
        $SetupProfile | ConvertFrom-Json
    } else {
        Get-Content -LiteralPath (Join-Path $root 'self-update.json') -Raw | ConvertFrom-Json
    }
    $windowsRepo = $enrollment.windows_repository
    if (!$windowsRepo) { $windowsRepo = Join-Path $env:USERPROFILE 'fuzukue' }
    $principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
    if ($principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'Run Fuzukue from a normal Windows session.'
    }
    $bootstrapDir = Join-Path $root 'update-bootstrap'
    $supervisor = Join-Path $root 'managed-dogfood-windows.ps1'
    if ($Bootstrap) {
        if (!$RequireCommit) { throw 'Initial publication requires -RequireCommit.' }
        # The initial release needs the same Toryo workspace before the signed stack exists.
        $management = Join-Path $root 'windows\toryo'
        $ownerKey = Join-Path $root 'windows\owner-key'
        $endpoint = Join-Path $management 'endpoint'
        $drain = Join-Path $root 'drain-toryo'
        $null = New-Item -ItemType Directory -Force -Path $management
        foreach ($path in $ownerKey, $endpoint, $drain) {
            if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
        }
        $env:FUZUKUE_IDLE_SHUTDOWN_FILE = $drain
        $options = @{
            ArgumentList = ('"{0}" fuzukue-dogfood --agent-owner --owner-key-file "{1}" --windows-test-runner unelevated' -f $management, $ownerKey)
            WorkingDirectory = $root
            RedirectStandardOutput = Join-Path $root 'toryo-bootstrap.log'
            RedirectStandardError = Join-Path $root 'toryo-bootstrap.err'
            WindowStyle = 'Hidden'
            PassThru = $true
        }
        $native = Start-Process -FilePath (Join-Path $bootstrapDir 'toryo-server.exe') @options
        $null = $native.Handle
        for ($i = 0; !(Test-Path -LiteralPath $endpoint) -or !(Test-Path -LiteralPath $ownerKey); $i++) {
            if ($native.HasExited -or $i -ge 120) { throw "Windows Toryo did not start. See $root\toryo-bootstrap.err." }
            Start-Sleep -Milliseconds 250
        }
        & $supervisor -Action EnrollNativeWorkspace -Root $root -WindowsRepository $windowsRepo -ApproveWindowsIsolation
        $wslSetup = @('--distribution', $enrollment.distro, '--user', $enrollment.user, '--exec',
            '/usr/bin/bash', "$($enrollment.repository)/scripts/setup-self-update-wsl.sh", 'bootstrap-build',
            $enrollment.repository, $enrollment.state, $root.Replace('\', '/'), $windowsRepo.Replace('\', '/'), $RequireCommit)
        & wsl.exe @wslSetup
    } else {
        foreach ($name in 'FUZUKUE_UPDATE_FEED', 'FUZUKUE_DOGFOOD_FEED', 'FUZUKUE_UPDATE_WSL_FEED',
            'FUZUKUE_UPDATE_INSTALL', 'FUZUKUE_UPDATE_TORYO_DIR', 'FUZUKUE_UPDATE_SERVER_DIR',
            'FUZUKUE_UPDATE_CLIENT_DIR', 'FUZUKUE_UPDATE_WSL_CLIENT_ADDRESS', 'FUZUKUE_DOGFOOD_KEEP_TORYO',
            'FUZUKUE_DOGFOOD_TAILSCALE_LISTEN', 'FUZUKUE_DOGFOOD_OPERATOR_ADDRESS') {
            [Environment]::SetEnvironmentVariable($name, $null, 'Process')
        }
        $env:FUZUKUE_UPDATE_ON_START = if ($env:FUZUKUE_STABLE_WINDOWS_LAUNCHER) { '1' } else { $null }
        $env:FUZUKUE_CLIENT_STATE_DIR = Join-Path $root 'client-state'
        $env:FUZUKUE_WINDOWS_REPOSITORY = $windowsRepo
        $launchArgs = @('update', 'start-windows', $install, $supervisor, '-Root', $root,
            '-Distro', $enrollment.distro, '-WslUser', $enrollment.user,
            '-WslState', $enrollment.state, '-WslWorkspace', $enrollment.repository,
            '-WslScript', "$($enrollment.state)/update-bootstrap/dogfood-wsl.sh",
            '-SelfUpdateToryo', '-ApproveWindowsIsolation', '-WslLocalWorkspace', '-Port', $enrollment.port)
        if ($Background) { $launchArgs += '-Background' }
        if ($attachOnly) { $env:FUZUKUE_RESIDENT_ATTACH_ONLY = '1' }
        if ($enrollment.tailscale) { $launchArgs += @('-Tailscale', '-LoopbackWithTailscale') }
        & (Join-Path $bootstrapDir 'toryo.exe') @launchArgs
    }
    if ($LASTEXITCODE -ne 0) { throw "Fuzukue exited with code $LASTEXITCODE. See the logs in $root." }
} catch {
    Add-Content -LiteralPath (Join-Path $root 'self-update-launcher.err') -Value $_
    throw
} finally {
    if ($native -and !$native.HasExited) {
        $null = New-Item -ItemType File -Force -Path $drain
        if (!$native.WaitForExit(30000)) {
            $native.Kill()
            $native.WaitForExit()
        }
    }
    if ($attachOnly) { Remove-Item Env:FUZUKUE_RESIDENT_ATTACH_ONLY -ErrorAction SilentlyContinue }
    if ($session) { $session.Dispose() }
}
