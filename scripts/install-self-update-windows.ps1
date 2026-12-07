param(
    [ValidatePattern('^/[A-Za-z0-9/._-]+$')]
    [string]$Repository = '/home/momota1029/fuzukue',
    [ValidatePattern('^[A-Za-z0-9._-]+$')]
    [string]$Distro = 'Ubuntu-26.04',
    [ValidatePattern('^[A-Za-z0-9._-]+$')]
    [string]$WslUser = 'momota1029',
    [ValidatePattern('^/[A-Za-z0-9/._-]+$')]
    [string]$WslState = "/home/$WslUser/.local/state/fuzukue-self-update",
    [string]$Root = (Join-Path $env:LOCALAPPDATA 'Fuzukue-SelfUpdate'),
    [string]$LegacyRoot = (Join-Path $env:LOCALAPPDATA 'Fuzukue-Dogfood'),
    [string]$ProgramsDirectory = [Environment]::GetFolderPath('Programs'),
    [ValidateRange(1024, 65535)][int]$Port = 49964,
    [switch]$LoopbackOnly,
    [switch]$NoLaunch,
    [ValidatePattern('^/[A-Za-z0-9/._-]+$')]
    [string]$ReenrollFrom
)

$ErrorActionPreference = 'Stop'
if ($ReenrollFrom -and (!$PSBoundParameters.ContainsKey('Root') -or
    !$PSBoundParameters.ContainsKey('Repository') -or $Repository -ceq $ReenrollFrom)) {
    throw 'Re-enrollment requires an explicit Windows root, old repository and different destination repository.'
}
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

if (!$ReenrollFrom) { $null = Get-Command cargo.exe, codex.exe -CommandType Application }
$git = Get-Command git.exe -CommandType Application | Select-Object -First 1
$gitBash = Join-Path (Split-Path -Parent (Split-Path -Parent $git.Source)) 'bin\bash.exe'
if (!(Test-Path -LiteralPath $gitBash -PathType Leaf)) { throw 'Git for Windows Bash was not found next to git.exe.' }
$wslWindowsPath = (Join-Path $env:SystemRoot 'System32\wsl.exe').Replace('\', '/')
$wslBashPath = '/' + $wslWindowsPath.Substring(0, 1).ToLowerInvariant() + $wslWindowsPath.Substring(2)
$windowsPath = $root.Replace('\', '/')
$setup = "$Repository/scripts/setup-self-update-wsl.sh"
function Invoke-WslSetup([string]$Action, [string]$Value, [string[]]$Additional = @()) {
    $wslBase = @('--distribution', $Distro, '--user', $WslUser, '--exec')
    & wsl.exe @wslBase /usr/bin/bash $setup $Action $Repository $WslState $windowsPath $Value @Additional
    if ($LASTEXITCODE -ne 0) { throw "WSL self-update setup failed during $Action ($LASTEXITCODE)." }
}

function Write-EnrollmentFile([string]$Path, [string]$Content) {
    $temporary = "$Path.reenroll"
    [IO.File]::WriteAllText($temporary, $Content, $encoding)
    if ([IO.File]::Exists($Path)) {
        [IO.File]::Replace($temporary, $Path, [NullString]::Value)
    } else {
        [IO.File]::Move($temporary, $Path)
    }
}

function Write-SelfUpdateSkills([switch]$Replace) {
    # v2 catalogs server\skills. The Codex desk also reads the native skill
    # directory under its working directory, which is this same server home.
    $skill = @'
---
name: fuzukue-local-self-update
description: Run this user's enrolled fuzukue self-update when they explicitly say __TRIGGER__ or explicitly request a build of fuzukue itself.
---

This personal skill applies to this user's enrolled fuzukue installation. For an explicit __TRIGGER__ in the fuzukue conversation, run this exact command from the front desk's Windows PowerShell:

    & '__GIT_BASH__' -lc "MSYS_NO_PATHCONV=1 '__GIT_WSL__' --distribution __DISTRO__ --user __USER__ --exec /usr/bin/bash __REPOSITORY__/scripts/self-update.sh"

Keep the Git Bash wrapper and MSYS_NO_PATHCONV setting. The desk's direct PowerShell-to-WSL invocation fails on this PC.

The command submits normal release jobs to the running Windows and WSL Toryos. It builds the committed state of the enrolled checkout. Untracked files are left out of the build.

When the user explicitly asks to update or build fuzukue, carry that request through integration and release admission. Delegate source edits, including Windows client changes, to the enrolled default workspace. Use `list_jobs` and `job_status` for related work, then check the enrolled checkout's branch, cleanliness and HEAD through the normal desk permissions. Verify that HEAD contains the intended commit or the tested promotion of its change before launching. When there is no pending change in the request or thread, use the current committed HEAD.

If the intended change is already in a WSL integration job, follow that job and avoid submitting it twice. If a verified commit is still in a separate checkout or a failed Windows job, use the normal approved WSL project job to recover its exact change. Give the worker the commit and its verified diff when the object is unavailable in WSL. Use Toryo's configured tests and wait for its promotion receipt for the enrolled branch. Keep the explicit update request and recovery job ID in a thread TODO without closing it on integration. On completion, verify the resulting commit in the enrolled checkout, then start the requested build under the original permission rules. The user request authorizes the continuation and the worker's report provides evidence. If the source commit, intended scope, or required approval is missing, ask one concrete question or present the approval card for that step. For uncommitted work, ask which already committed revision to build or whether the user wants to finish and explicitly commit the change first.

Once verified, append `--require-commit FULL_SHA` to the launch command, using the integrated commit (or the verified enrolled HEAD for a build of the current revision). Pass only a full hexadecimal commit ID. The launch waits for release admission and reports the receipts. If verification or integration fails, identify the exact blocked decision or step and keep the update pending.

For separate command jobs, use the same verified full SHA and an isolated source snapshot of that commit on each platform. Dispatch these commands in their respective environments with absolute paths and distinct writable build roots; use the platform's release tool and keep Cargo concurrency appropriate to the host:

- WSL: `bash SOURCE/scripts/build-update-linux.sh --source SOURCE FULL_SHA BUILD_ROOT RELEASE_TOOL`. The package is `BUILD_ROOT/linux-x64-FULL_SHA`, with binaries under `artifacts/COMPONENT/linux-x64/`.
- Windows PowerShell: `& 'SOURCE\scripts\build-update-windows.ps1' -Source 'SOURCE' -Revision 'FULL_SHA' -BuildRoot 'BUILD_ROOT' -ReleaseTool 'RELEASE_TOOL' -BuildJobs 1`. The package is `BUILD_ROOT\windows-x64-FULL_SHA`, with binaries under `artifacts\COMPONENT\windows-x64\`.

Replace SOURCE, BUILD_ROOT and RELEASE_TOOL with absolute paths in that job's environment, and FULL_SHA with the verified commit ID. Source mode accepts a full SHA for an already verified snapshot; repository mode instead requires the revision on local main's first-parent history. These build jobs produce packages; coordinate admission and publication separately under the user's permissions.

Reply after the launch command returns. Report the run ID and both Toryo job IDs. Say when the command returned an existing run. If admission is still pending, report the available IDs and keep the run ID for a later check. If the launch failed, report the actual error. Do not wait in this desk turn for the jobs to finish.

When the user asks how the update went, look up the run ID from this conversation and replace RUN_ID in this command:

    & '__GIT_BASH__' -lc "MSYS_NO_PATHCONV=1 '__GIT_WSL__' --distribution __DISTRO__ --user __USER__ --exec /usr/bin/bash __REPOSITORY__/scripts/self-update.sh --status RUN_ID"

If no run ID appears in the conversation, omit RUN_ID to read the latest enrolled run. Report the actual result and job IDs. Tell the user to press __UPDATE_BUTTON__ when publication succeeds. Status never starts a new build. Run a build only in response to an explicit request to update fuzukue itself, and preserve the current desk permission mode.
'@
    $trigger = -join (0x66F4, 0x65B0, 0x3057, 0x3066 | ForEach-Object { [char]$_ })
    $updateButton = -join (0x518D, 0x8D77, 0x52D5, 0x3057, 0x3066, 0x66F4, 0x65B0 | ForEach-Object { [char]$_ })
    $skill = $skill.Replace('__GIT_BASH__', $gitBash.Replace('\', '/').Replace("'", "''")).Replace('__GIT_WSL__', $wslBashPath)
    $skill = $skill.Replace('__DISTRO__', $Distro).Replace('__USER__', $WslUser).Replace('__REPOSITORY__', $Repository)
    $skill = $skill.Replace('__TRIGGER__', $trigger).Replace('__UPDATE_BUTTON__', $updateButton)
    foreach ($directory in 'skills\fuzukue-local-self-update', '.agents\skills\fuzukue-local-self-update') {
        $location = Join-Path (Join-Path $root 'server') $directory
        $null = New-Item -ItemType Directory -Force -Path $location
        $skillPath = Join-Path $location 'SKILL.md'
        if ($Replace) {
            Write-EnrollmentFile $skillPath $skill
            continue
        }
        try {
            $file = [IO.File]::Open($skillPath, 'CreateNew', 'Write', 'None')
            try {
                $bytes = $encoding.GetBytes($skill)
                $file.Write($bytes, 0, $bytes.Length)
            } finally { $file.Dispose() }
        } catch [IO.IOException] {
            if (!(Test-Path -LiteralPath $skillPath -PathType Leaf)) { throw }
            if ([IO.File]::ReadAllText($skillPath) -cne $skill) {
                Write-Warning "Existing personal skill preserved: $skillPath"
            }
        }
    }
}

$null = New-Item -ItemType Directory -Force -Path $root
$setupLock = [IO.File]::Open((Join-Path $root 'self-update-setup.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
$running = $null
try {
    $config = Join-Path $root 'self-update.json'
    $pending = Join-Path $root 'self-update-reenrollment.pending'
    if (!$ReenrollFrom -and [IO.File]::Exists($pending)) {
        throw 'Finish the pending re-enrollment with -ReenrollFrom.'
    }
    if ($ReenrollFrom) {
        $running = [IO.File]::Open((Join-Path $root 'self-update-session.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
        $profile = [IO.File]::ReadAllText($config) | ConvertFrom-Json
        if ($profile.repository -cne $ReenrollFrom -and $profile.repository -cne $Repository) {
            throw 'The Windows profile belongs to a different enrollment.'
        }
        $Distro = $profile.distro
        $WslUser = $profile.user
        $WslState = $profile.state
        if ($WslState -in "/home/$WslUser/.local/state/fuzukue-dogfood", "/home/$WslUser/.local/state/fuzukue") {
            throw 'Choose a dedicated WSL self-update directory.'
        }
        $clone = Join-Path $root 'workspace-windows'
        $dirty = & git.exe -C $clone status --porcelain --untracked-files=no
        if ($LASTEXITCODE -ne 0 -or $dirty) { throw "Expected a clean Windows clone at $clone." }
        $scriptDirectory = & wsl.exe --distribution $Distro --user $WslUser --exec /usr/bin/wslpath -u $PSScriptRoot
        if ($LASTEXITCODE -ne 0 -or !$scriptDirectory) { throw 'Cannot locate the WSL enrollment writer.' }
        $setup = "$scriptDirectory/setup-self-update-wsl.sh"
        if ([IO.File]::Exists($pending) -and [IO.File]::ReadAllText($pending) -cne $Repository) {
            throw 'Finish the pending re-enrollment with its original destination.'
        }
        $launcher = Join-Path $root 'start-self-update-windows.ps1'
        Write-EnrollmentFile $launcher ([IO.File]::ReadAllText((Join-Path $PSScriptRoot 'start-self-update-windows.ps1')))
        Write-EnrollmentFile $pending $Repository
        Invoke-WslSetup reenroll ([string]$profile.port) @($ReenrollFrom)
        & git.exe -C $clone -c core.hooksPath=NUL checkout --no-overwrite-ignore -B dogfood-work dogfood
        if ($LASTEXITCODE -ne 0) { throw 'Cannot select the new revision in the Windows clone.' }
        $supervisor = Join-Path $root 'managed-dogfood-windows.ps1'
        Write-EnrollmentFile $supervisor ([IO.File]::ReadAllText((Join-Path $PSScriptRoot 'dogfood-windows.ps1')))

        $route = Join-Path $root 'wsl-route.json'
        if ([IO.File]::Exists($route)) { [IO.File]::Delete($route) }
        Write-SelfUpdateSkills -Replace
        $profile.repository = $Repository
        Write-EnrollmentFile $config (ConvertTo-Json -Compress $profile)
        [IO.File]::Delete($pending)
        Write-Output "Re-enrolled $root in $Repository"
        return
    }
    $settings = [ordered]@{
        distro = $Distro; user = $WslUser; repository = $Repository; state = $WslState
        port = $Port; tailscale = !$LoopbackOnly
    }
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
    $running = $null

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

    $clone = Join-Path $root 'workspace-windows'
    & git.exe -C $clone show-ref --quiet --verify refs/heads/dogfood-work
    if ($LASTEXITCODE -ne 0) {
        & git.exe -C $clone -c core.hooksPath=NUL checkout -B dogfood-work dogfood
        if ($LASTEXITCODE -ne 0) { throw 'Cannot populate the dedicated Windows Toryo clone.' }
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
    if ($running) { $running.Dispose() }
    $setupLock.Dispose()
}
