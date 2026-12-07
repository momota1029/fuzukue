param(
    [ValidatePattern('^/[A-Za-z0-9/._-]+$')]
    [string]$Repository = '/home/momota1029/fuzukue-integration-v11',
    [ValidatePattern('^[A-Za-z0-9._-]+$')]
    [string]$Distro = 'Ubuntu-26.04',
    [ValidatePattern('^[A-Za-z0-9._-]+$')]
    [string]$WslUser = 'momota1029',
    [ValidatePattern('^/[A-Za-z0-9/._-]+$')]
    [string]$WslState = "/home/$WslUser/.local/state/fuzukue-self-update",
    [string]$Root = (Join-Path $env:LOCALAPPDATA 'Fuzukue-SelfUpdate'),
    [string]$LegacyRoot = (Join-Path $env:LOCALAPPDATA 'Fuzukue-Dogfood'),
    [string]$ProgramsDirectory = [Environment]::GetFolderPath('Programs'),
    [ValidateRange(1024, 65535)][int]$Port = 49966,
    [switch]$NoLaunch
)

$ErrorActionPreference = 'Stop'
$encoding = [Text.UTF8Encoding]::new($false)
$root = [IO.Path]::GetFullPath($Root)
$legacy = [IO.Path]::GetFullPath($LegacyRoot)
$defaultLegacy = Join-Path $env:LOCALAPPDATA 'Fuzukue-Dogfood'
$production = Join-Path $env:LOCALAPPDATA 'Fuzukue'
$principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
if ($principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Use a normal, non-administrator PowerShell window.'
}
if ($root.TrimEnd('\') -in $legacy.TrimEnd('\'), $production, $defaultLegacy -or
    $root -notmatch '^[A-Za-z]:\\' -or $root.Contains('%') -or
    $WslState -in "/home/$WslUser/.local/state/fuzukue-dogfood", "/home/$WslUser/.local/state/fuzukue") {
    throw 'Choose dedicated Windows and WSL self-update directories.'
}

$windowsPath = $root.Replace('\', '/')
$wslBase = @('--distribution', $Distro, '--user', $WslUser, '--exec')
$setup = "$Repository/scripts/setup-self-update-wsl.sh"
function Invoke-WslSetup([string]$Action, [string]$Value) {
    & wsl.exe @wslBase /usr/bin/bash $setup $Action $Repository $WslState $windowsPath $Value
    if ($LASTEXITCODE -ne 0) { throw "WSL self-update setup failed during $Action ($LASTEXITCODE)." }
}

$null = New-Item -ItemType Directory -Force -Path $root
$setupLock = [IO.File]::Open((Join-Path $root 'self-update-setup.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
try {
    $config = Join-Path $root 'self-update.json'
    $settings = [ordered]@{ distro = $Distro; user = $WslUser; repository = $Repository; state = $WslState; port = $Port }
    $profileJson = ConvertTo-Json -Compress $settings
    if (Test-Path -LiteralPath $config) {
        if ([IO.File]::ReadAllText($config) -cne $profileJson) {
            throw 'This directory already has a different self-update enrollment.'
        }
    } else {
        if (Test-Path -LiteralPath (Join-Path $root 'update-install\state.json')) {
            throw 'This directory already contains a managed installation.'
        }
        [IO.File]::WriteAllText($config, $profileJson, $encoding)
    }
    $running = [IO.File]::Open((Join-Path $root 'self-update-session.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
    $running.Dispose()

    $server = Join-Path $root 'server'
    $database = Join-Path $server 'conversations.sqlite3'
    $oldDatabase = Join-Path $legacy 'server\conversations.sqlite3'
    if (!(Test-Path -LiteralPath $database) -and (Test-Path -LiteralPath $oldDatabase -PathType Leaf)) {
        $backup = Join-Path $root 'migration\conversations.pre-enrollment.sqlite3'
        $incoming = Join-Path $root 'migration\incoming.sqlite3'
        $null = New-Item -ItemType Directory -Force -Path $server, (Split-Path -Parent $backup)
        if (!(Test-Path -LiteralPath $backup -PathType Leaf)) {
            $locks = @()
            try {
                foreach ($name in 'session.lock', 'remote-child.lock', 'worker-owner.lock') {
                    $lockPath = Join-Path $legacy $name
                    if (Test-Path -LiteralPath $lockPath) {
                        try { $locks += [IO.File]::Open($lockPath, 'Open', 'Read', 'Read') }
                        catch [IO.IOException] { throw 'Close the previous Fuzukue Dogfood stack and wait for its jobs to finish.' }
                    }
                }
                # Work from a private copy so SQLite can recover a journal without writing into the old installation.
                foreach ($suffix in '', '-wal', '-journal', '-shm') {
                    if (Test-Path -LiteralPath "$incoming$suffix") { Remove-Item -LiteralPath "$incoming$suffix" }
                    if ($suffix -ne '-shm' -and (Test-Path -LiteralPath "$oldDatabase$suffix" -PathType Leaf)) {
                        Copy-Item -LiteralPath "$oldDatabase$suffix" -Destination "$incoming$suffix"
                    }
                }
                Invoke-WslSetup snapshot ''
            } finally {
                foreach ($lock in $locks) { $lock.Dispose() }
            }
        }
        Copy-Item -LiteralPath $backup -Destination "$database.incoming" -Force
        Move-Item -LiteralPath "$database.incoming" -Destination $database
    }

    Invoke-WslSetup prepare ([string]$Port)
    $bootstrapDir = Join-Path $root 'update-bootstrap'
    $workerExe = Join-Path $bootstrapDir 'fuzukue-release.exe'
    $updater = Join-Path $bootstrapDir 'toryo.exe'
    $null = New-Item -ItemType Directory -Force -Path $bootstrapDir
    if (!(Test-Path -LiteralPath $workerExe -PathType Leaf) -or !(Test-Path -LiteralPath $updater -PathType Leaf)) {
        $archive = Join-Path $root 'bootstrap-source.tar'
        $source = Join-Path $root ('bootstrap-' + [guid]::NewGuid().ToString('N'))
        $env:CARGO_TARGET_DIR = Join-Path $root 'release-work\cargo-target'
        $env:CARGO_INCREMENTAL = '0'
        $env:TEMP = Join-Path $root 'tmp'
        $env:TMP = $env:TEMP
        $env:TMPDIR = $env:TEMP
        $null = New-Item -ItemType Directory -Force -Path $source, $env:TEMP
        try {
            & tar.exe -xf $archive -C $source
            if ($LASTEXITCODE -ne 0) { throw 'Cannot extract the committed Windows bootstrap source.' }
            Push-Location -LiteralPath $source
            try {
                & cargo.exe build --locked --offline --release -j2 -p toryo-core --features developer-release --bin fuzukue-release --bin toryo
                if ($LASTEXITCODE -ne 0) { throw 'Cannot build the Windows release worker and updater.' }
            } finally { Pop-Location }
            foreach ($executable in $updater, $workerExe) {
                $built = Join-Path $env:CARGO_TARGET_DIR ("release\" + [IO.Path]::GetFileName($executable))
                Copy-Item -LiteralPath $built -Destination $executable -Force
            }
        } finally {
            Remove-Item -LiteralPath $source -Recurse -Force
        }
        Remove-Item -LiteralPath $archive
    }

    $launcher = Join-Path $root 'start-self-update-windows.ps1'
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'start-self-update-windows.ps1') -Destination $launcher -Force
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'dogfood-windows.ps1') -Destination (Join-Path $root 'managed-dogfood-windows.ps1') -Force
    $feed = Join-Path $root 'update-feed'
    if (!(Test-Path -LiteralPath (Join-Path $feed 'channels\dogfood\manifest.json') -PathType Leaf)) {
        & $launcher -Root $root -Bootstrap
    }
    Invoke-WslSetup install ''
    $install = Join-Path $root 'update-install'
    if (!(Test-Path -LiteralPath (Join-Path $install 'state.json') -PathType Leaf)) {
        & $updater update init $install $feed (Join-Path $root 'trusted-public-key') dogfood
        if ($LASTEXITCODE -ne 0) { throw 'Cannot initialize the signed Windows install.' }
    }

    $icon = Join-Path $bootstrapDir 'fuzukue.ico'
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot '..\crates\fuzukue\assets\app-icon\windows\fuzukue.ico') -Destination $icon -Force
    $null = New-Item -ItemType Directory -Force -Path $ProgramsDirectory
    $linkPath = Join-Path $ProgramsDirectory 'Fuzukue Self Update.lnk'
    $shell = New-Object -ComObject WScript.Shell
    $link = $shell.CreateShortcut($linkPath)
    $link.TargetPath = Join-Path $PSHOME 'powershell.exe'
    $link.Arguments = '-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File "{0}" -Root "{1}"' -f $launcher, $root
    $link.WorkingDirectory = $root
    $link.IconLocation = "$icon,0"
    $link.Description = 'Open the local Fuzukue self-update installation'
    $link.Save()
    Write-Output $linkPath
    if (!$NoLaunch) { Start-Process -FilePath $linkPath }
} finally {
    $setupLock.Dispose()
}
