param(
    [ValidatePattern('^/[A-Za-z0-9/._-]+$')]
    [string]$Repository = '/home/momota1029/fuzukue',
    [ValidatePattern('^[A-Za-z0-9._-]+$')]
    [string]$Distro = 'Ubuntu-26.04',
    [ValidatePattern('^[A-Za-z0-9._-]+$')]
    [string]$WslUser = 'momota1029',
    [ValidatePattern('^/[A-Za-z0-9/._-]+$')]
    [string]$WslState,
    [string]$Root,
    [string]$LegacyRoot = (Join-Path $env:LOCALAPPDATA 'Fuzukue-Dogfood'),
    [string]$ProgramsDirectory = [Environment]::GetFolderPath('Programs'),
    [string]$StartupDirectory = [Environment]::GetFolderPath('Startup'),
    [string]$LauncherExe,
    [ValidateRange(1024, 65535)][int]$Port = 49964,
    [switch]$LoopbackOnly,
    [switch]$NoLaunch,
    [switch]$MigrateRootOnly,
    [switch]$BootstrapRelease,
    [ValidatePattern('^[0-9a-f]{40}$')]
    [string]$RequireCommit,
    [string]$WindowsRepository = (Join-Path $env:USERPROFILE 'fuzukue')
)

$ErrorActionPreference = 'Stop'
if ($BootstrapRelease -and (!$RequireCommit -or $MigrateRootOnly)) {
    throw '-BootstrapRelease requires -RequireCommit and cannot be used with -MigrateRootOnly.'
}
$encoding = [Text.UTF8Encoding]::new($false)
if ($MigrateRootOnly) {
    & (Join-Path $PSScriptRoot 'migrate-state-root.ps1') -Repository $Repository -ProgramsDirectory $ProgramsDirectory
    return
}
. (Join-Path $PSScriptRoot 'self-update-state.ps1')
if (!$Root) { $Root = Resolve-SelfUpdateRoot }
if (!$WslState) { $WslState = Resolve-SelfUpdateWslState $Distro $WslUser }
$root = [IO.Path]::GetFullPath($Root).TrimEnd('\')
$legacy = [IO.Path]::GetFullPath($LegacyRoot)
$defaultLegacy = Join-Path $env:LOCALAPPDATA 'Fuzukue-Dogfood'
$principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
if ($principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Use a normal, non-administrator PowerShell window.'
}
if ($root -in $legacy.TrimEnd('\'), $defaultLegacy -or
    $root -notmatch '^[A-Za-z]:\\' -or $root.Contains('%') -or
    $WslState -in "/home/$WslUser/.local/state/fuzukue-dogfood") {
    throw 'Choose dedicated Windows and WSL self-update directories.'
}

$git = Get-Command git.exe -CommandType Application | Select-Object -First 1
$gitBash = Join-Path (Split-Path -Parent (Split-Path -Parent $git.Source)) 'bin\bash.exe'
if (!(Test-Path -LiteralPath $gitBash -PathType Leaf)) { throw 'Git for Windows Bash was not found next to git.exe.' }
$wslWindowsPath = (Join-Path $env:SystemRoot 'System32\wsl.exe').Replace('\', '/')
$wslBashPath = '/' + $wslWindowsPath.Substring(0, 1).ToLowerInvariant() + $wslWindowsPath.Substring(2)
$windowsPath = $root.Replace('\', '/')
$setup = "$Repository/scripts/setup-self-update-wsl.sh"
function Invoke-WslSetup([string]$Action, [string]$Value) {
    $wslBase = @('--distribution', $Distro, '--user', $WslUser, '--exec')
    $arguments = @($setup, $Action, $Repository, $WslState, $windowsPath, $windowsRepo.Replace('\', '/'), $Value)
    if ($Action -eq 'prepare' -and $RequireCommit) { $arguments += $RequireCommit }
    & wsl.exe @wslBase /usr/bin/bash @arguments
    if ($LASTEXITCODE -ne 0) { throw "WSL self-update setup failed during $Action ($LASTEXITCODE)." }
}

function Write-SetupFile([string]$Path, [string]$Content) {
    $temporary = "$Path.pending"
    [IO.File]::WriteAllText($temporary, $Content, $encoding)
    if ([IO.File]::Exists($Path)) {
        [IO.File]::Replace($temporary, $Path, [NullString]::Value)
    } else {
        [IO.File]::Move($temporary, $Path)
    }
}

function Write-SelfUpdateSkills([string]$MigrationJournal) {
    # v2 catalogs server\skills. The Codex desk also reads the native skill
    # directory under its working directory, which is this same server home.
    $skill = @'
---
name: fuzukue-local-self-update
description: Run this user's enrolled fuzukue self-update when they explicitly say __TRIGGER__ or explicitly request a build of fuzukue itself.
---

This personal skill applies to this user's enrolled fuzukue installation. For an explicit __TRIGGER__ in the fuzukue conversation, run this exact command from the front desk's Windows PowerShell:

    & '__GIT_BASH__' -lc "MSYS_NO_PATHCONV=1 '__GIT_WSL__' --distribution __DISTRO__ --user __USER__ --exec /usr/bin/bash __REPOSITORY__/scripts/self-update.sh --require-commit FULL_SHA --wait"

Keep the Git Bash wrapper and MSYS_NO_PATHCONV setting. Run from a process that stays alive until --wait returns, such as a persistent terminal or a Windows scheduled task that waits for its child. If the launching process exits early, the Windows submitter receives stdin EOF and cancels its job. The desktop installation root is __INSTALL_ROOT__.

The command submits paired release jobs to the native Windows and WSL Toryos. Each job builds a pinned Git snapshot of the requested commit from its enrolled checkout (__WINDOWS_REPOSITORY__ or __REPOSITORY__).

When the user asks to update or build fuzukue, select the worker environment by the command and toolchain it needs. Open the relevant folder in that environment. Use `list_jobs` and `job_status` to follow related jobs. Complete the requested integration before selecting its release SHA.

FULL_SHA must equal the current tip returned by git ls-remote origin refs/heads/main in the WSL checkout. An earlier commit on main is rejected. Ask for the SHA if the release request does not identify it. A checkout missing the object can retrieve it without changing branches or working files.

For separate command jobs, use the same verified full SHA and an isolated source snapshot of that commit on each platform. Dispatch these commands in their respective environments with absolute paths and distinct writable build roots; use the platform's release tool and keep Cargo concurrency appropriate to the host:

- WSL: `bash SOURCE/scripts/build-update-linux.sh --source SOURCE FULL_SHA BUILD_ROOT RELEASE_TOOL`. The package is `BUILD_ROOT/linux-x64-FULL_SHA`, with binaries under `artifacts/COMPONENT/linux-x64/`.
- Windows PowerShell: `& 'SOURCE\scripts\build-update-windows.ps1' -Source 'SOURCE' -Revision 'FULL_SHA' -BuildRoot 'BUILD_ROOT' -ReleaseTool 'RELEASE_TOOL' -BuildJobs 1`. The package is `BUILD_ROOT\windows-x64-FULL_SHA`, with binaries under `artifacts\COMPONENT\windows-x64\`.

Replace SOURCE, BUILD_ROOT and RELEASE_TOOL with absolute paths in that job's environment, and FULL_SHA with the verified commit ID. Source mode accepts a full SHA for an already verified snapshot. Repository mode requires the revision on local main's first-parent history. These commands produce local packages for inspection. Use the paired release command for publication.

Report the run ID, both Toryo job IDs, and the outcome. If started from a scheduled task, use --status to follow the run while the task keeps the launch process alive.

When the user asks how the update went, look up the run ID from this conversation and replace RUN_ID in this command:

    & '__GIT_BASH__' -lc "MSYS_NO_PATHCONV=1 '__GIT_WSL__' --distribution __DISTRO__ --user __USER__ --exec /usr/bin/bash __REPOSITORY__/scripts/self-update.sh --status RUN_ID"

If no run ID appears in the conversation, omit RUN_ID to read the latest enrolled run. Report the actual result and job IDs. Tell the user to press __UPDATE_BUTTON__ when publication succeeds. Status never starts a new build. Run a build only in response to an explicit request to update fuzukue itself, and preserve the current desk permission mode.
'@
    $skill = $skill.Replace('__INSTALL_ROOT__', $root)
    $trigger = -join (0x66F4, 0x65B0, 0x3057, 0x3066 | ForEach-Object { [char]$_ })
    $updateButton = -join (0x518D, 0x8D77, 0x52D5, 0x3057, 0x3066, 0x66F4, 0x65B0 | ForEach-Object { [char]$_ })
    $skill = $skill.Replace('__GIT_BASH__', $gitBash.Replace('\', '/').Replace("'", "''")).Replace('__GIT_WSL__', $wslBashPath)
    $skill = $skill.Replace('__DISTRO__', $Distro).Replace('__USER__', $WslUser).Replace('__REPOSITORY__', $Repository)
    $skill = $skill.Replace('__WINDOWS_REPOSITORY__', $windowsRepo)
    $skill = $skill.Replace('__TRIGGER__', $trigger).Replace('__UPDATE_BUTTON__', $updateButton)
    foreach ($directory in 'skills\fuzukue-local-self-update', '.agents\skills\fuzukue-local-self-update') {
        $location = Join-Path (Join-Path $root 'server') $directory
        $null = New-Item -ItemType Directory -Force -Path $location
        $skillPath = Join-Path $location 'SKILL.md'
        if (![IO.File]::Exists($skillPath) -or
            [IO.File]::ReadAllText($skillPath) -match '\A---\r?\nname: fuzukue-local-self-update\r?\n') {
            if ($MigrationJournal) {
                $backupPath = Join-Path (Join-Path $MigrationJournal 'files\server') "$directory\SKILL.md"
                $null = [IO.Directory]::CreateDirectory((Split-Path -Parent $backupPath))
                if ([IO.File]::Exists($skillPath) -and ![IO.File]::Exists($backupPath) -and
                    [IO.File]::ReadAllText($skillPath) -cne $skill) {
                    [IO.File]::Copy($skillPath, $backupPath)
                }
            }
            Write-SetupFile $skillPath $skill
        } else {
            Write-Warning "Existing personal skill preserved: $skillPath"
        }
    }
}

$null = Get-Command cargo.exe, codex.exe -CommandType Application
$windowsRepo = [IO.Path]::GetFullPath($WindowsRepository)
if ($windowsRepo -notmatch '^[A-Za-z]:\\' -or $windowsRepo.Contains('%')) {
    throw 'Use a Windows-local Git checkout for the build source.'
}
& git.exe -C $windowsRepo show-ref --verify --quiet refs/heads/main
if ($LASTEXITCODE -ne 0) { throw "Local main is missing from $windowsRepo." }
$null = New-Item -ItemType Directory -Force -Path $root
$setupLock = [IO.File]::Open((Join-Path $root 'self-update-setup.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
$running = $null
try {
    $config = Join-Path $root 'self-update.json'
    $settings = [ordered]@{
        distro = $Distro; user = $WslUser; repository = $Repository; windows_repository = $windowsRepo
        state = $WslState; port = $Port; tailscale = !$LoopbackOnly
    }
    $profileJson = ConvertTo-Json -Compress $settings
    if (Test-Path -LiteralPath $config) {
        $previous = [IO.File]::ReadAllText($config) | ConvertFrom-Json
        if ($previous.distro -cne $Distro -or $previous.user -cne $WslUser -or $previous.state -cne $WslState -or
            $previous.port -ne $Port -or $previous.tailscale -ne !$LoopbackOnly) {
            throw 'Use the existing distro, user, state, port, and listener settings for this installation.'
        }
    } elseif (Test-Path -LiteralPath (Join-Path $root 'update-install\state.json')) {
        throw 'This directory already contains a managed installation.'
    }
    $needsBootstrap = $BootstrapRelease -or
        !(Test-Path -LiteralPath (Join-Path $root 'update-feed\channels\dogfood\manifest.json') -PathType Leaf) -or
        ($previous -and !$previous.windows_repository)
    if ($needsBootstrap -and !$RequireCommit) {
        throw 'Initial publication requires -RequireCommit with the full lowercase SHA of origin main.'
    }
    $running = [IO.File]::Open((Join-Path $root 'self-update-session.lock'), 'OpenOrCreate', 'ReadWrite', 'None')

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
                $oldAttachments = Join-Path $legacy 'server\attachments'
                if (Test-Path -LiteralPath $oldAttachments -PathType Container) {
                    $attachments = Join-Path $server 'attachments'
                    $null = New-Item -ItemType Directory -Force -Path $attachments
                    Get-ChildItem -LiteralPath $oldAttachments -File | Where-Object {
                        !($_.Attributes -band [IO.FileAttributes]::ReparsePoint)
                    } | ForEach-Object {
                        Copy-Item -LiteralPath $_.FullName -Destination $attachments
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
    $updater = Join-Path $bootstrapDir 'toryo.exe'
    $bootstrapTools = @($updater, (Join-Path $bootstrapDir 'fuzukue-release.exe'), (Join-Path $bootstrapDir 'toryo-server.exe'))
    $null = New-Item -ItemType Directory -Force -Path $bootstrapDir
    $archive = Join-Path $root 'bootstrap-source.tar'
    if (Test-Path -LiteralPath $archive -PathType Leaf) {
        $source = Join-Path $root ('bootstrap-' + [guid]::NewGuid().ToString('N'))
        $env:CARGO_TARGET_DIR = Join-Path $root 'release-work\cargo-target'
        $env:CARGO_INCREMENTAL = '0'
        $env:FUZUKUE_CLIENT_BUILD_ID = [IO.File]::ReadAllText((Join-Path $root 'bootstrap-source.revision')).Trim()
        $env:TEMP = Join-Path $root 'tmp'
        $env:TMP = $env:TEMP
        $env:TMPDIR = $env:TEMP
        $null = New-Item -ItemType Directory -Force -Path $source, $env:TEMP
        try {
            & tar.exe -xf $archive -C $source
            if ($LASTEXITCODE -ne 0) { throw 'Cannot extract the committed Windows bootstrap source.' }
            Push-Location -LiteralPath $source
            try {
                & cargo.exe build --locked --offline --release -j2 -p toryo-core --features developer-release --bin fuzukue-release --bin toryo --bin toryo-server
                if ($LASTEXITCODE -ne 0) { throw 'Cannot build the Windows Toryo bootstrap tools.' }
            } finally { Pop-Location }
            foreach ($executable in $bootstrapTools) {
                $built = Join-Path $env:CARGO_TARGET_DIR ("release\" + [IO.Path]::GetFileName($executable))
                Copy-Item -LiteralPath $built -Destination $executable -Force
            }
        } finally {
            Remove-Item -LiteralPath $source -Recurse -Force
        }
        Move-Item -LiteralPath (Join-Path $root 'bootstrap-source.revision') -Destination (Join-Path $bootstrapDir 'revision') -Force
        Remove-Item -LiteralPath $archive
    }

    $launcher = Join-Path $root 'start-self-update-windows.ps1'
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'start-self-update-windows.ps1') -Destination $launcher -Force
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'self-update-state.ps1') -Destination $root -Force
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'dogfood-windows.ps1') -Destination (Join-Path $root 'managed-dogfood-windows.ps1') -Force
    $feed = Join-Path $root 'update-feed'
    if ($needsBootstrap) {
        $running.Dispose()
        $running = $null
        & $launcher -Root $root -Bootstrap -SetupProfile $profileJson -RequireCommit $RequireCommit
        $running = [IO.File]::Open((Join-Path $root 'self-update-session.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
    }
    Write-SetupFile $config $profileJson
    Invoke-WslSetup install ''
    $install = Join-Path $root 'update-install'
    if (!(Test-Path -LiteralPath (Join-Path $install 'state.json') -PathType Leaf)) {
        & $updater update init $install $feed (Join-Path $root 'trusted-public-key') dogfood
        if ($LASTEXITCODE -ne 0) { throw 'Cannot initialize the signed Windows install.' }
    }

    $portable = Join-Path $root 'remote-client'
    $null = New-Item -ItemType Directory -Force -Path $portable
    $windowsPackage = Join-Path $portable 'windows-x64.zip'
    if (!(Test-Path -LiteralPath $windowsPackage -PathType Leaf)) {
        $state = Get-Content -LiteralPath (Join-Path $install 'state.json') -Raw | ConvertFrom-Json
        $revision = $state.current.client.revision
        $staging = Join-Path $portable ([guid]::NewGuid().ToString('N'))
        $null = New-Item -ItemType Directory -Path $staging
        try {
            $client = Join-Path $staging 'fuzukue-client.exe'
            Copy-Item -LiteralPath (Join-Path $install "versions\$revision\client\fuzukue-client.exe") -Destination $client
            $public = Join-Path $root 'trusted-public-key'
            $initArguments = '--initialize-client-update dogfood {0} "{1}"' -f $state.sequence, $public
            $init = Start-Process -FilePath $client -ArgumentList $initArguments -PassThru -Wait
            if ($init.ExitCode -ne 0 -or !(Test-Path -LiteralPath (Join-Path $staging 'update-install\state.json'))) {
                throw 'Could not enroll the portable Windows client.'
            }
            $temporaryPackage = Join-Path $staging 'client.zip'
            $contents = @($client, (Join-Path $staging 'update-install'))
            Compress-Archive -LiteralPath $contents -DestinationPath $temporaryPackage
            Move-Item -LiteralPath $temporaryPackage -Destination $windowsPackage
        } finally {
            Remove-Item -LiteralPath $staging -Recurse -Force
        }
    }
    Invoke-WslSetup remote-client ''

    Write-SelfUpdateSkills

    if (!$LauncherExe) {
        $manifest = Join-Path $PSScriptRoot '..\Cargo.toml'
        $env:CARGO_TARGET_DIR = Join-Path $root 'release-work\cargo-target'
        & cargo.exe build --manifest-path $manifest --locked --offline --release -p fuzukue-launcher
        if ($LASTEXITCODE -ne 0) { throw 'Cannot build the Windows launcher.' }
        $LauncherExe = Join-Path $env:CARGO_TARGET_DIR 'release\fuzukue-launcher.exe'
    }
    $launcherExePath = Join-Path $bootstrapDir 'fuzukue-launcher.exe'
    $launcherSource = (Resolve-Path -LiteralPath $LauncherExe).ProviderPath
    if ($launcherSource -ne $launcherExePath) {
        Copy-Item -LiteralPath $launcherSource -Destination $launcherExePath -Force
    }
    $null = New-Item -ItemType Directory -Force -Path $ProgramsDirectory
    $linkPath = Join-Path $ProgramsDirectory 'Fuzukue Self Update.lnk'
    . (Join-Path $PSScriptRoot 'register-self-update-shortcuts.ps1')
    Register-SelfUpdateShortcuts $root $launcherExePath $linkPath $StartupDirectory
    Write-Output $linkPath
    $running.Dispose()
    $running = $null
    if (!$NoLaunch) { Start-Process -FilePath $launcherExePath }
} finally {
    if ($running) { $running.Dispose() }
    $setupLock.Dispose()
}
