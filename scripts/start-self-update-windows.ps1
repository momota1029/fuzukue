param(
    [Parameter(Mandatory = $true)][string]$Root,
    [switch]$Bootstrap
)

$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath($Root)
$profile = Get-Content -LiteralPath (Join-Path $root 'self-update.json') -Raw | ConvertFrom-Json
$install = Join-Path $root 'update-install'
if (!$Bootstrap -and !(Test-Path -LiteralPath (Join-Path $install 'state.json'))) {
    throw 'Complete the self-update installer before launching Fuzukue.'
}

try {
    $session = [IO.File]::Open((Join-Path $root 'self-update-session.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
} catch [IO.IOException] {
    if ($Bootstrap) { throw }
    return
}
$worker = $null
$stop = Join-Path $root 'release-worker.stop'
try {
    $principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
    if ($principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'Run Fuzukue from a normal Windows session.'
    }
    if (Test-Path -LiteralPath $stop) { Remove-Item -LiteralPath $stop }
    $bootstrapDir = Join-Path $root 'update-bootstrap'
    $workerExe = Join-Path $bootstrapDir 'fuzukue-release.exe'
    $spool = Join-Path $root 'release-spool'
    $work = Join-Path $root 'release-work'
    $env:CARGO_BUILD_JOBS = '2'
    $workerOptions = @{
        ArgumentList = ('worker "{0}" "{1}" "{2}"' -f $spool, $work, $stop)
        WindowStyle = 'Hidden'
        PassThru = $true
        RedirectStandardOutput = Join-Path $root 'release-worker.log'
        RedirectStandardError = Join-Path $root 'release-worker.err'
    }
    $worker = Start-Process -FilePath $workerExe @workerOptions
    $null = $worker.Handle
    if ($worker.WaitForExit(250)) { throw "Could not start the release worker. See $root\release-worker.err." }
    if ($Bootstrap) {
        & wsl.exe --distribution $profile.distro --user $profile.user --exec /usr/bin/bash "$($profile.repository)/scripts/self-update.sh"
    } else {
        foreach ($name in 'FUZUKUE_UPDATE_FEED', 'FUZUKUE_DOGFOOD_FEED', 'FUZUKUE_UPDATE_WSL_FEED',
            'FUZUKUE_UPDATE_INSTALL', 'FUZUKUE_UPDATE_TORYO_DIR', 'FUZUKUE_UPDATE_SERVER_DIR',
            'FUZUKUE_UPDATE_CLIENT_DIR', 'FUZUKUE_UPDATE_WSL_CLIENT_ADDRESS', 'FUZUKUE_DOGFOOD_KEEP_TORYO') {
            [Environment]::SetEnvironmentVariable($name, $null, 'Process')
        }
        $env:FUZUKUE_CLIENT_STATE_DIR = Join-Path $root 'client-state'
        $launchArgs = @('update', 'start-windows', $install, (Join-Path $root 'managed-dogfood-windows.ps1'),
            '-Root', $root, '-Distro', $profile.distro, '-WslUser', $profile.user,
            '-WslState', $profile.state, '-WslWorkspace', $profile.repository,
            '-WslScript', "$($profile.state)/update-bootstrap/dogfood-wsl.sh",
            '-WslOnly', '-WslLocalWorkspace', '-Port', $profile.port)
        & (Join-Path $bootstrapDir 'toryo.exe') @launchArgs
    }
    if ($LASTEXITCODE -ne 0) { throw "Fuzukue exited with code $LASTEXITCODE. See the logs in $root." }
} catch {
    Add-Content -LiteralPath (Join-Path $root 'self-update-launcher.err') -Value $_
    throw
} finally {
    if ($worker -and !$worker.HasExited) {
        $null = New-Item -ItemType File -Force -Path $stop
        $worker.WaitForExit()
    }
    $session.Dispose()
}
