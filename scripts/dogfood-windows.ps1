param(
    [ValidateSet('Start', 'Stop', 'Promote', 'Update', 'Revert', 'EnrollNativeWorkspace')]
    [string]$Action = 'Start',
    [switch]$NoClient,
    [switch]$RemoteUpdate,
    [switch]$FollowUpdates,
    [switch]$RemoteUpdateChild,
    [switch]$KeepToryo,
    [switch]$RemoteToryoOwner,
    [string]$RemoteUpdateAddress = '127.0.0.1',
    [ValidateRange(1024, 65535)]
    [int]$RemoteUpdatePort = 49965,
    [switch]$EnableGitWatch,
    [switch]$Tailscale,
    [switch]$LoopbackWithTailscale,
    [switch]$WindowsReadOnly,
    [switch]$SelfUpdateToryo,
    [switch]$WslLocalWorkspace,
    [switch]$ApproveWindowsIsolation,
    [ValidatePattern('^[A-Za-z0-9._-]+$')]
    [string]$Distro = 'Ubuntu-26.04',
    [ValidatePattern('^[A-Za-z0-9._-]+$')]
    [string]$WslUser = 'momota1029',
    [ValidatePattern('^[A-Za-z0-9._-]+$')]
    [string]$Model = 'gpt-6.2-sol',
    [ValidatePattern('^[A-Za-z0-9._-]+$')]
    [string]$WindowsModel = $Model,
    [ValidateSet('codex', 'claude')]
    [string]$DeskAdapter = 'codex',
    [ValidatePattern('^[A-Za-z0-9._-]+$')]
    [string]$FrontModel,
    [ValidateRange(1024, 65535)]
    [int]$Port = 49964,
    [string]$Root,
    [ValidatePattern('^/[A-Za-z0-9/._-]+$')]
    [string]$WslState,
    [ValidatePattern('^/[A-Za-z0-9/._-]+$')]
    [string]$WslScript,
    [ValidatePattern('^/[A-Za-z0-9/._-]+$')]
    [string]$WslWorkspace,
    [string]$WindowsRepository = $env:FUZUKUE_WINDOWS_REPOSITORY,
    [string]$WslClientAddress = $env:FUZUKUE_UPDATE_WSL_CLIENT_ADDRESS,
    [string]$Job
)

$ErrorActionPreference = 'Stop'
$Background = $env:FUZUKUE_RESIDENT_BACKGROUND -eq '1'
$tailscaleAddress = '100.94.101.24'
$listenAddress = if ($Tailscale -and !$LoopbackWithTailscale) { $tailscaleAddress } else { '127.0.0.1' }
$DeskAdapter = $DeskAdapter.ToLowerInvariant()
if (!$FrontModel) { $FrontModel = if ($DeskAdapter -eq 'claude') { 'sonnet' } else { $Model } }
if ($Action -eq 'Start' -and $DeskAdapter -eq 'claude' -and !$env:FUZUKUE_SERVER_CLAUDE) {
    $claude = Join-Path $env:USERPROFILE '.local\bin\claude.exe'
    if (Test-Path -LiteralPath $claude -PathType Leaf) {
        $env:FUZUKUE_SERVER_CLAUDE = $claude
    } else {
        $onPath = Get-Command claude.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if (!$onPath) { throw "Claude Code was not found. Set FUZUKUE_SERVER_CLAUDE to its executable path." }
        $env:FUZUKUE_SERVER_CLAUDE = $onPath.Source
    }
}
$legacyRoot = Join-Path $env:LOCALAPPDATA 'Fuzukue-Dogfood'
if (!$WslState -and $Root -eq $legacyRoot) { $WslState = "/home/$WslUser/.local/state/fuzukue-dogfood" }
if (!$Root -or !$WslState) {
    . (Join-Path $PSScriptRoot 'self-update-state.ps1')
    if (!$Root) { $Root = Resolve-SelfUpdateRoot }
    if (!$WslState) { $WslState = Resolve-SelfUpdateWslState $Distro $WslUser }
}
if (!$WslScript) {
    $WslScript = if ($Root -eq $legacyRoot) {
        "/home/$WslUser/fuzukue-dogfood-setup/scripts/dogfood-wsl.sh"
    } else {
        "$WslState/update-bootstrap/dogfood-wsl.sh"
    }
}
$root = [IO.Path]::GetFullPath($root)
$updateInstall = Join-Path $root 'update-install'
$updateToryo = if ($FollowUpdates -and $env:FUZUKUE_WINDOWS_UPDATER) {
    $env:FUZUKUE_WINDOWS_UPDATER
} else {
    Join-Path $root 'update-bootstrap\toryo.exe'
}
$workerInstall = Join-Path $root 'toryo-install'
$managed = Test-Path -LiteralPath (Join-Path $updateInstall 'state.json') -PathType Leaf
$supervised = $RemoteUpdate -or $FollowUpdates -or $managed
$updateChannel = if ($managed) {
    (Get-Content -LiteralPath (Join-Path $updateInstall 'state.json') -Raw | ConvertFrom-Json).channel
} else { 'dogfood' }
$feedSource = Join-Path $updateInstall 'update-feed-source'
$updateFeed = if ($env:FUZUKUE_UPDATE_FEED) {
    $env:FUZUKUE_UPDATE_FEED
} elseif ($env:FUZUKUE_DOGFOOD_FEED) {
    $env:FUZUKUE_DOGFOOD_FEED
} elseif (Test-Path -LiteralPath $feedSource -PathType Leaf) {
    [IO.File]::ReadAllText($feedSource)
} elseif ($updateChannel -eq 'stable') {
    'github:momota1029/fuzukue'
} else {
    Join-Path $root 'update-feed'
}
$updateWslArgs = @('--distribution', $Distro, '--user', $WslUser, '--exec',
    'bash', $WslScript, '--state', $WslState)
if ($WslWorkspace) { $updateWslArgs += @('--workspace', $WslWorkspace) }
$updateWslArgs += @('--channel', $updateChannel)
if ($env:FUZUKUE_UPDATE_WSL_FEED) {
    $updateWslArgs += @('--update-feed', $env:FUZUKUE_UPDATE_WSL_FEED)
} elseif ($updateFeed -match '^(https?://|github:)') {
    $updateWslArgs += @('--update-feed', $updateFeed)
}

$approveIsolation = $ApproveWindowsIsolation -or (!$WindowsReadOnly -and $root -eq $legacyRoot)
$bin = Join-Path $root 'bin'
$toryoBin = if ($env:FUZUKUE_UPDATE_TORYO_DIR) { $env:FUZUKUE_UPDATE_TORYO_DIR } else { $bin }
$serverBin = if ($env:FUZUKUE_UPDATE_SERVER_DIR) { $env:FUZUKUE_UPDATE_SERVER_DIR } else { $bin }
$clientBin = if ($env:FUZUKUE_UPDATE_CLIENT_DIR) { $env:FUZUKUE_UPDATE_CLIENT_DIR } else { $bin }
$serverHome = Join-Path $root 'server'
$environmentRoutes = Join-Path $root 'worker-routes.toml'
$watchState = Join-Path $root 'git-watch'
$lockPath = Join-Path $root 'session.lock'
$remoteChildLockPath = Join-Path $root 'remote-child.lock'
$workerOwnerLockPath = Join-Path $root 'worker-owner.lock'
$workerReadyPath = Join-Path $root 'worker-owner-ready'
$stopPath = Join-Path $root 'stop-session'
$serverDrain = Join-Path $root 'drain-server'
$nativeDrain = Join-Path $root 'drain-toryo'
$remoteRequest = Join-Path $root 'remote-update.request'
$remoteResult = Join-Path $root 'remote-update-result.json'
$remoteLog = Join-Path $root 'remote-update.log'
$startupFile = Join-Path $root 'update-startup.json'
$residentSetting = Join-Path $root 'resident-server'
$openResidentClient = Join-Path $root 'open-resident-client'
$residentSupported = $FollowUpdates -and !$NoClient -and $env:FUZUKUE_RESIDENT_LAUNCHER -eq '1' -and
    (Test-Path -LiteralPath (Join-Path $root 'start-self-update-windows.ps1') -PathType Leaf)
$clientReady = Join-Path $root 'update-client-ready'
$githubBuild = $SelfUpdateToryo -and $FollowUpdates -and !$KeepToryo -and !$NoClient -and
    (Test-Path -LiteralPath (Join-Path $root 'github-distribution') -PathType Leaf)
$githubReady = Join-Path $root 'github-ready.json'
$githubRestart = Join-Path $root 'github-restart'
$githubResume = Join-Path $root 'github-resume'
$githubHelper = @('--distribution', $Distro, '--user', $WslUser, '--exec', '/usr/bin/python3',
    '-I', "$WslState/update-bootstrap/activate_v2.py")
if (!$WindowsRepository) { $WindowsRepository = Join-Path $env:USERPROFILE 'fuzukue' }
$repo = [IO.Path]::GetFullPath($WindowsRepository)
$nativeState = Join-Path $root 'windows'
$management = Join-Path $nativeState 'toryo'
$key = Join-Path $nativeState 'owner-key'
$nativeId = Join-Path $nativeState 'workspace-id'
$nativeTest = Join-Path $nativeState 'project-test.json'
$encoding = [Text.UTF8Encoding]::new($false)
$null = New-Item -ItemType Directory -Force -Path $root

function Get-FileLock([string]$Path) {
    try {
        return [IO.File]::Open($Path, 'OpenOrCreate', 'ReadWrite', 'None')
    } catch [IO.IOException] {
        if (($_.Exception.HResult -band 0xffff) -ne 32) { throw }
        return $null
    }
}

function Test-ProcessLock([string]$Path) {
    if (!(Test-Path -LiteralPath $Path)) { return $false }
    $childLock = Get-FileLock $Path
    if (!$childLock) { return $true }
    $childLock.Dispose()
    $false
}

function Get-Json([string]$Path) {
    Get-Content -LiteralPath $Path -Raw -Encoding UTF8 | ConvertFrom-Json
}

function Start-LoggedProcess($Executable, $Arguments, $Label, $WorkingDirectory) {
    $options = @{
        ArgumentList = $Arguments
        PassThru = $true
        WorkingDirectory = $WorkingDirectory
        RedirectStandardOutput = Join-Path $root "$Label.log"
        RedirectStandardError = Join-Path $root "$Label.err"
    }
    if ($Label -ne 'client') {
        $options.WindowStyle = 'Hidden'
    }
    $process = Start-Process $Executable @options
    # Windows PowerShell needs an open handle to read the exit code after a drain.
    $null = $process.Handle
    $process
}

function Stop-LoggedProcess($Process) {
    if (!$Process -or $Process.HasExited) { return }
    # Windows can leave a Codex child running if only the server is terminated.
    & taskkill.exe /PID $Process.Id /T /F | Out-Null
    if ($LASTEXITCODE -ne 0 -and !$Process.HasExited) { $Process.Kill() }
    $Process.WaitForExit()
}

function Invoke-Toryo([string]$Scope, [hashtable]$Request) {
    $OutputEncoding = $encoding
    $json = ConvertTo-Json -InputObject $Request -Depth 10 -Compress
    $response = $json | & (Join-Path $toryoBin 'toryo.exe') $management $key $Scope
    if ($LASTEXITCODE -ne 0) { throw "Native Toryo request failed: $($Request.op)." }
    $reply = $response | ConvertFrom-Json
    if ($reply.type -eq 'error') { throw "Native Toryo rejected $($Request.op)." }
    $reply.value
}

function Get-WorkspaceRoot($Workspace) {
    $path = -join ($Workspace.root | ForEach-Object { [char]$_ })
    if ($path.StartsWith('\\?\')) { return $path.Substring(4) }
    $path
}

function Open-NativeWorkspace {
    & git.exe -C $repo show-ref --verify --quiet refs/heads/main
    if ($LASTEXITCODE -ne 0) { throw "Local main is missing from $repo." }
    $workspace = $null
    if (Test-Path -LiteralPath $nativeId) {
        try {
            $id = [IO.File]::ReadAllText($nativeId).Trim()
            $workspace = Invoke-Toryo owner @{ op = 'get_workspace'; workspace = $id }
        } catch {
            Write-Verbose "Reading the former Windows workspace failed. $_"
        }
    }
    if (!$workspace -or (Get-WorkspaceRoot $workspace) -ne $repo) {
        $hasher = [Security.Cryptography.SHA256]::Create()
        try {
            $pathHash = [BitConverter]::ToString($hasher.ComputeHash($encoding.GetBytes($repo))).Replace('-', '')
        } finally {
            $hasher.Dispose()
        }
        $registered = Invoke-Toryo owner @{
            op = 'register_workspace'
            request = "windows-project-$pathHash"
            root = @($repo.ToCharArray() | ForEach-Object { [int]$_ })
            settings = @{ slots = 1; allowed_ignored_inputs = @() }
        }
        $workspace = $registered.accepted
        $id = $workspace.id
    }
    if ((Get-WorkspaceRoot $workspace) -ne $repo) {
        throw "Toryo registered a different Windows root: $(Get-WorkspaceRoot $workspace)"
    }
    if ($workspace.state -ne 'Open') {
        # Confirm and plan turns use ReadOnly even on a writable route. Toryo
        # records separate isolation approvals for each execution mode.
        $modes = if ($WindowsReadOnly) { @('ReadOnly') } else { @('Writable', 'ReadOnly') }
        foreach ($mode in $modes) {
            $execution = Invoke-Toryo owner @{ op = 'workspace_execution'; workspace = $id; mode = $mode }
            if ($execution.policy.unavailable) {
                throw "Windows workspace runner unavailable: $($execution.policy.unavailable)"
            }
            if ($execution.approval_required -and !$execution.approved) {
                if (!$approveIsolation) {
                    throw 'Toryo requires owner approval for Windows AppContainer isolation. See the dogfood guide.'
                }

                $null = Invoke-Toryo owner @{
                    op = 'approve_weak_isolation'; workspace = $id
                    request = "dogfood-approve-$run-$mode"; reviewed = $execution.policy
                }
            }
        }
        $null = Invoke-Toryo owner @{
            op = 'open_workspace'; workspace = $id; request = "dogfood-open-$run"
        }
    }
    [IO.File]::WriteAllText($nativeId, $id, $encoding)
}

function Invoke-Promotion([string]$JobId) {
    if (!$JobId) { throw 'Specify the Toryo job ID with -Job.' }
    $promotionLock = Get-FileLock (Join-Path $nativeState 'promote.lock')
    if (!$promotionLock) { throw 'Native Toryo promotion is already running.' }
    try {
        $request = @{
            op = 'integration'; job = $JobId
            config = @{ test = Get-Json $nativeTest; checkout_branch = 'main' }
        }
        do {
            $report = Invoke-Toryo agent $request
            if ($report.state -eq 'pending') { Start-Sleep -Seconds 1 }
        } while ($report.state -eq 'pending')
        $report
        if ($report.state -ne 'promoted') { throw "Toryo promotion is $($report.state)." }
    } finally {
        $promotionLock.Dispose()
    }
}

function Invoke-UpdateCommand([string]$Executable, [string[]]$Arguments) {
    # Windows PowerShell wraps native stderr in error records when it is redirected.
    $ErrorActionPreference = 'Continue'
    $global:LASTEXITCODE = $null
    $output = @(& $Executable @Arguments 2>&1)
    $code = $global:LASTEXITCODE
    $lines = @($output | ForEach-Object { $_.ToString() })
    if ($supervised) {
        if ($lines.Count) { Add-Content -LiteralPath $remoteLog -Value $lines -ErrorAction Stop }
    } else {
        $lines | Out-Host
    }
    @{
        Succeeded = ($code -eq 0)
        Failure = $(if ($lines -match '^(Error: )?installation is busy; close the managed processes before updating$') { 'busy' } else { 'failed' })
        Output = $lines
    }
}

function Get-ToryoProtocol([string]$Executable, [string[]]$Arguments) {
    $step = Invoke-UpdateCommand $Executable $Arguments
    $window = @($step.Output -match '^\d+:\d+:\d+$')
    if (!$step.Succeeded -or $window.Count -ne 1) {
        throw "Could not determine the retained Toryo protocol window. See $remoteLog"
    }
    $window[0]
}

function Get-RetainedToryoProtocols {
    Get-ToryoProtocol $updateToryo @('update', 'protocol', $workerInstall, 'toryo')
    Get-ToryoProtocol 'wsl.exe' ($updateWslArgs + @('protocol'))
}

function Invoke-ManagedDogfoodUpdate {
    $step = Invoke-UpdateCommand $updateToryo @('update', 'idle', $updateInstall)
    if (!$step.Succeeded) { return $step.Failure }
    if ($KeepToryo) {
        $protocols = @(Get-RetainedToryoProtocols)
        $step = Invoke-UpdateCommand $updateToryo (@('update', 'apply-apps', $updateInstall, $updateFeed, $updateChannel) + $protocols)
        if (!$step.Succeeded) { return $step.Failure }
        return 'completed'
    }
    if ($supervised) {
        $step = Invoke-UpdateCommand 'wsl.exe' ($updateWslArgs + @('idle'))
        if (!$step.Succeeded) { return $step.Failure }
    }
    $step = Invoke-UpdateCommand $updateToryo @('update', 'protocol', $updateInstall, 'server')
    if (!$step.Succeeded) { return $step.Failure }
    $serverProtocol = @($step.Output -match '^\d+:\d+:\d+$')
    if ($serverProtocol.Count -ne 1) { return 'failed' }
    $wslUpdate = @($updateWslArgs)
    if ($env:FUZUKUE_UPDATE_EXPECT_SEQUENCE) {
        $wslUpdate += @('--expect-sequence', $env:FUZUKUE_UPDATE_EXPECT_SEQUENCE)
    }
    $step = Invoke-UpdateCommand 'wsl.exe' ($wslUpdate + @('update', $serverProtocol[0]))
    if (!$step.Succeeded) { return $step.Failure }
    $step = Invoke-UpdateCommand 'wsl.exe' ($updateWslArgs + @('protocol'))
    if (!$step.Succeeded) { return $step.Failure }
    $workerProtocol = @($step.Output -match '^\d+:\d+:\d+$')
    if ($workerProtocol.Count -ne 1) { return 'failed' }
    $step = Invoke-UpdateCommand $updateToryo @('update', 'apply', $updateInstall, $updateFeed,
        $updateChannel, 'server', $workerProtocol[0])
    if (!$step.Succeeded) { return $step.Failure }
    'completed'
}

function Get-ManagedLaunchArguments {
    $arguments = @('-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', $PSCommandPath)
    foreach ($parameter in $PSBoundLaunchParameters.GetEnumerator()) {
        if ($parameter.Value -is [System.Management.Automation.SwitchParameter]) {
            if ($parameter.Value.IsPresent) { $arguments += "-$($parameter.Key)" }
        } else {
            $arguments += @("-$($parameter.Key)", [string]$parameter.Value)
        }
    }
    $arguments
}

function Test-GitHubIdle {
    foreach ($role in 'server','toryo','wsl') {
        $path = Join-Path $root "github-$role.idle"
        if (![IO.File]::Exists($path)) { return $false }
        $age = ([DateTime]::UtcNow - [IO.File]::GetLastWriteTimeUtc($path)).TotalSeconds
        if ($age -lt 0 -or $age -ge 2) { return $false }
    }
    return $true
}

function Restore-GitHubFeed {
    $step = Invoke-UpdateCommand 'wsl.exe' ($githubHelper + @('recover', $WslState))
    if (!$step.Succeeded) { throw 'Cannot confirm the previous paired installation.' }
}

function Start-GitHubTrial([string]$Selected) {
    if (![IO.File]::Exists($githubReady)) { return }
    $nativeIdle = Invoke-UpdateCommand $updateToryo @('update', 'idle', $updateInstall)
    $workerIdle = Invoke-UpdateCommand 'wsl.exe' ($updateWslArgs + @('idle'))
    if (!$nativeIdle.Succeeded -or !$workerIdle.Succeeded) { return }
    $params = $githubHelper + @('begin', $WslState)
    if ($Selected) { $params += $Selected }
    $step = Invoke-UpdateCommand 'wsl.exe' $params
    $offered = @($step.Output -match '^\d+$')
    if (!$step.Succeeded -or $offered.Count -ne 1) {
        Restore-GitHubFeed
        return
    }
    $sequence = $offered[0]
    [IO.File]::WriteAllText($startupFile, $sequence, $encoding)
    $env:FUZUKUE_UPDATE_EXPECT_SEQUENCE = $sequence
    try {
        $result = Invoke-SupervisedUpdate
    } finally {
        Remove-Item Env:FUZUKUE_UPDATE_EXPECT_SEQUENCE -ErrorAction SilentlyContinue
    }
    if ($result -ne 'completed') {
        Undo-SupervisedUpdate ([uint64]$sequence)
        Complete-RemoteUpdate $result
    }
}

function Complete-RemoteUpdate([string]$Result) {
    if ($githubBuild -and $Result -ne 'completed') { Restore-GitHubFeed }
    Add-Content -LiteralPath $remoteLog -Value ('{0:o} {1}' -f [DateTime]::UtcNow, $Result)
    $temporary = "$remoteResult.new"
    [IO.File]::WriteAllText($temporary, (ConvertTo-Json -InputObject $Result -Compress), $encoding)
    if ([IO.File]::Exists($remoteResult)) {
        [IO.File]::Replace($temporary, $remoteResult, [NullString]::Value)
    } else {
        [IO.File]::Move($temporary, $remoteResult)
    }
    foreach ($path in $remoteRequest, $startupFile) {
        if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
    }
}

function Undo-SupervisedUpdate([uint64]$Sequence) {
    $windows = Get-Json (Join-Path $updateInstall 'state.json')
    $workerProtocol = Get-ToryoProtocol 'wsl.exe' ($updateWslArgs + @('protocol'))
    if ($windows.sequence -eq $Sequence -and $windows.held -ne $windows.channel_revision) {
        $step = Invoke-UpdateCommand $updateToryo @('update', 'revert', $updateInstall, 'server', $workerProtocol)
        if (!$step.Succeeded) { throw 'Could not restore the Windows installation.' }
    }
    $step = Invoke-UpdateCommand 'wsl.exe' ($updateWslArgs + @('status'))
    if (!$step.Succeeded) { throw 'Could not read the WSL installation status.' }
    $wsl = ($step.Output -join "`n") | ConvertFrom-Json
    if ($wsl.sequence -eq $Sequence -and $wsl.phase -ne 'reverted') {
        $serverProtocol = Get-ToryoProtocol $updateToryo @('update', 'protocol', $updateInstall, 'server')
        $step = Invoke-UpdateCommand 'wsl.exe' ($updateWslArgs + @('revert', $serverProtocol))
        if (!$step.Succeeded) { throw 'Could not restore the WSL installation.' }
    }
}

function Invoke-SupervisedUpdate {
    Add-Content -LiteralPath $remoteLog -Value ('{0:o} applying verified update' -f [DateTime]::UtcNow)
    try {
        Invoke-ManagedDogfoodUpdate
    } catch {
        Add-Content -LiteralPath $remoteLog -Value $_.ToString()
        'failed'
    }
}

function Wait-ForListenAddress {
    if (!$FollowUpdates -or !$Tailscale -or $LoopbackWithTailscale) { return }
    while (!(Test-Path -LiteralPath $stopPath)) {
        foreach ($interface in [Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces()) {
            if ($listenAddress -in $interface.GetIPProperties().UnicastAddresses.Address.IPAddressToString) {
                return
            }
        }
        Start-Sleep -Seconds 2
    }
}

function Invoke-RemoteManagedSession([string[]]$Arguments) {
    # The Windows native launcher waits for the child and keeps its lease until then.
    $ErrorActionPreference = 'Continue'
    $global:LASTEXITCODE = $null
    $powerShell = Join-Path $PSHOME 'powershell.exe'
    $revision = (Get-Json (Join-Path $updateInstall 'state.json')).current.server.revision
    $installedScript = Join-Path $updateInstall "versions\$revision\server\dogfood-windows.ps1"
    if (Test-Path -LiteralPath $installedScript -PathType Leaf) {
        $Arguments[[Array]::IndexOf($Arguments, '-File') + 1] = $installedScript
    }
    & $updateToryo update run $updateInstall $powerShell @Arguments 2>&1 | ForEach-Object {
        Add-Content -LiteralPath $remoteLog -Value $_.ToString() -ErrorAction Stop
    }
    if ($null -eq $LASTEXITCODE) { throw 'Could not launch the managed Dogfood session.' }
    $LASTEXITCODE
}

function Start-IndependentToryo([string[]]$Arguments) {
    $owner = $null
    if (!(Test-ProcessLock $workerOwnerLockPath)) {
        if (Test-Path -LiteralPath $workerReadyPath) { Remove-Item -LiteralPath $workerReadyPath }
        $powershell = Join-Path $PSHOME 'powershell.exe'
        $nativeArgs = @('update', 'run', $workerInstall, $powershell) + $Arguments + '-RemoteToryoOwner'
        $commandLine = ($nativeArgs | ForEach-Object {
            if ($_.Contains('"')) { throw 'Dogfood launch arguments cannot contain double quotes.' }
            '"{0}"' -f ($_ -replace '(\\+)$', '$1$1')
        }) -join ' '
        $owner = Start-LoggedProcess $updateToryo $commandLine worker-owner $root
    }
    for ($i = 0; !(Test-Path -LiteralPath $workerReadyPath); $i++) {
        if (Test-Path -LiteralPath $stopPath) { return $false }
        if (($owner -and $owner.HasExited) -or $i -ge 480) {
            throw "The independent Toryo supervisor did not report readiness. See $root\worker-owner.err"
        }
        Start-Sleep -Milliseconds 250
    }
    $true
}

if ($Action -eq 'EnrollNativeWorkspace') {
    $toryoBin = Join-Path $root 'update-bootstrap'
    $run = [guid]::NewGuid().ToString('N')
    Open-NativeWorkspace
    return
}

$PSBoundLaunchParameters = $PSBoundParameters
if ($KeepToryo -and !(Test-Path -LiteralPath (Join-Path $workerInstall 'state.json') -PathType Leaf)) {
    throw "Initialize the independent signed Toryo installation at $workerInstall first."
}
if ($RemoteToryoOwner -and (!$KeepToryo -or !$RemoteUpdateChild -or $env:FUZUKUE_UPDATE_INSTALL -ne $workerInstall)) {
    throw 'The Toryo owner requires its independent managed installation.'
}
if ($KeepToryo -and $Action -eq 'Start' -and !$RemoteUpdate) { throw '-KeepToryo requires -RemoteUpdate.' }
if ($RemoteUpdateChild -and (!$supervised -or !$env:FUZUKUE_UPDATE_INSTALL)) {
    throw 'The update child must be started by the managed supervisor.'
}
if ($Background -and (!$residentSupported -or
    (!$RemoteUpdateChild -and !(Test-Path -LiteralPath $residentSetting -PathType Leaf)))) {
    return
}
if ($FollowUpdates -and (!$managed -or !$env:FUZUKUE_WINDOWS_UPDATER)) {
    throw 'FollowUpdates requires the managed Windows launcher.'
}
if ($RemoteUpdate -and $Action -eq 'Start') {
    if (!$NoClient -or !$managed -or !(Test-Path -LiteralPath $updateToryo -PathType Leaf)) {
        throw 'Remote update requires a managed Dogfood installation and -NoClient.'
    }
    $operatorAddress = [Net.IPAddress]::Parse($RemoteUpdateAddress)
    $bytes = $operatorAddress.GetAddressBytes()
    $tailscale = if ($bytes.Length -eq 4) {
        $bytes[0] -eq 100 -and $bytes[1] -ge 64 -and $bytes[1] -lt 128
    } else {
        ($bytes[0..5] -join '.') -eq '253.122.17.92.161.224'
    }
    if (!([Net.IPAddress]::IsLoopback($operatorAddress)) -and !$tailscale) {
        throw 'The remote update address must be a loopback or Tailscale address.'
    }
    if ($RemoteUpdatePort -eq $Port) { throw 'The remote update port must differ from the server port.' }
    if ($RemoteUpdateChild -and !$RemoteToryoOwner) {
        $env:FUZUKUE_DOGFOOD_OPERATOR_ADDRESS = [Net.IPEndPoint]::new($operatorAddress, $RemoteUpdatePort).ToString()
        if ($KeepToryo) { $env:FUZUKUE_DOGFOOD_KEEP_TORYO = '1' }
    }
}
if ($RemoteUpdateChild -and !$RemoteToryoOwner) {
    $env:FUZUKUE_DOGFOOD_OPERATOR_ROOT = $root
    $env:FUZUKUE_UPDATE_FEED = $updateFeed
    $env:FUZUKUE_UPDATE_CHANNEL = $updateChannel
}
if ($supervised -and $Action -eq 'Start' -and !$RemoteUpdateChild) {
    if ($env:FUZUKUE_UPDATE_INSTALL) { throw 'Start the supervisor outside the update lease.' }
    $session = Get-FileLock $lockPath
    if (!$session) { throw 'Dogfood is already starting or running.' }
    try {
        if ((Test-ProcessLock $remoteChildLockPath) -or (!$KeepToryo -and (Test-ProcessLock $workerOwnerLockPath))) {
            throw 'A previous Dogfood child is still running. Use -Action Stop before starting again.'
        }
        if (Test-Path -LiteralPath $stopPath) { Remove-Item -LiteralPath $stopPath }
        if ((Test-Path -LiteralPath $remoteRequest) -or (Test-Path -LiteralPath $startupFile)) {
            if (Test-Path -LiteralPath $startupFile) { Undo-SupervisedUpdate (Get-Json $startupFile) }
            Complete-RemoteUpdate 'interrupted'
        }
        if ($githubBuild) {
            Restore-GitHubFeed
            Remove-Item Env:FUZUKUE_UPDATE_ON_START -ErrorAction SilentlyContinue
            Remove-Item -LiteralPath $githubResume,$githubRestart -ErrorAction SilentlyContinue
            if (!$Background -or [IO.File]::Exists($openResidentClient)) { Start-GitHubTrial '' }
        } elseif ($env:FUZUKUE_UPDATE_ON_START -eq '1' -and $SelfUpdateToryo -and !$KeepToryo) {
            Remove-Item Env:FUZUKUE_UPDATE_ON_START
            $check = Invoke-UpdateCommand $updateToryo @('update', 'check-sequence', $updateInstall, $updateFeed, $updateChannel)
            $offered = @($check.Output -match '^\d+$')
            if ($check.Succeeded -and $offered.Count -eq 1) {
                $sequence = $offered[0]
                [IO.File]::WriteAllText($startupFile, $sequence, $encoding)
                $env:FUZUKUE_UPDATE_EXPECT_SEQUENCE = $sequence
                try {
                    $result = Invoke-SupervisedUpdate
                } finally {
                    Remove-Item Env:FUZUKUE_UPDATE_EXPECT_SEQUENCE -ErrorAction SilentlyContinue
                }
                if ($result -ne 'completed') {
                    Undo-SupervisedUpdate ([uint64]$sequence)
                    Complete-RemoteUpdate $result
                }
            }
        }
        $arguments = @(Get-ManagedLaunchArguments) + '-RemoteUpdateChild'
        if ($KeepToryo -and !(Start-IndependentToryo $arguments)) { return }
        while (!(Test-Path -LiteralPath $stopPath)) {
            Wait-ForListenAddress
            if (Test-Path -LiteralPath $stopPath) { break }
            $exitCode = Invoke-RemoteManagedSession $arguments
            $stopped = Test-Path -LiteralPath $stopPath
            if ((Test-Path -LiteralPath $startupFile) -and !$stopped) {
                Undo-SupervisedUpdate (Get-Json $startupFile)
                Complete-RemoteUpdate 'failed'
                if ($githubBuild) { [IO.File]::WriteAllText($openResidentClient, '', $encoding) }
                continue
            }
            if (!$stopped -and $exitCode -ne 0) {
                if (Test-Path -LiteralPath $remoteRequest) { Complete-RemoteUpdate 'failed' }
                throw "Managed Dogfood exited ($exitCode). See $remoteLog"
            }
            if ($githubBuild -and !$stopped -and [IO.File]::Exists($githubResume)) {
                $selected = [IO.File]::ReadAllText($githubResume).Trim()
                Remove-Item -LiteralPath $githubResume
                Start-GitHubTrial $selected
                [IO.File]::WriteAllText($openResidentClient, '', $encoding)
                continue
            }
            if (!(Test-Path -LiteralPath $remoteRequest)) { break }
            if ($stopped) {
                Complete-RemoteUpdate 'interrupted'
                break
            }
            $selected = [IO.File]::ReadAllText($remoteRequest).Trim()
            if (!$selected) {
                Complete-RemoteUpdate (Invoke-SupervisedUpdate)
                continue
            }
            [IO.File]::WriteAllText($startupFile, $selected, $encoding)
            $env:FUZUKUE_UPDATE_EXPECT_SEQUENCE = $selected
            try {
                $result = Invoke-SupervisedUpdate
            } finally {
                Remove-Item Env:FUZUKUE_UPDATE_EXPECT_SEQUENCE -ErrorAction SilentlyContinue
            }
            if ($result -eq 'completed') {
                Remove-Item -LiteralPath $remoteRequest
            } else {
                Undo-SupervisedUpdate ([uint64]$selected)
                Complete-RemoteUpdate $result
            }
        }
    } finally {
        $session.Dispose()
    }
    return
}

if ($Action -in 'Update', 'Revert' -or ($Action -eq 'Start' -and $managed -and !$env:FUZUKUE_UPDATE_INSTALL)) {
    if (!$managed -or !(Test-Path -LiteralPath $updateToryo -PathType Leaf)) {
        throw 'Initialize the Windows update installation and its native Toryo bootstrap first.'
    }
    $session = Get-FileLock (Join-Path $root 'session.lock')
    if (!$session) { throw 'Dogfood is running. The update is waiting for it to stop.' }
    try {
        if ((Test-ProcessLock $remoteChildLockPath) -or (!$KeepToryo -and (Test-ProcessLock $workerOwnerLockPath))) {
            throw 'A previous Dogfood child is still running. Use -Action Stop before updating.'
        }
        if ($Action -eq 'Revert') {
            if ($KeepToryo) {
                $protocols = @(Get-RetainedToryoProtocols)
                $step = Invoke-UpdateCommand $updateToryo (@('update', 'revert-apps', $updateInstall) + $protocols)
                if (!$step.Succeeded) { throw "Dogfood application rollback is $($step.Failure)." }
                return
            }
            & wsl.exe @updateWslArgs idle
            if ($LASTEXITCODE -ne 0) { throw 'WSL Dogfood rollback is waiting for the installation to stop.' }
            $workerProtocol = & wsl.exe @updateWslArgs protocol
            if ($LASTEXITCODE -ne 0) { throw 'Cannot read the WSL Toryo protocol window.' }
            & $updateToryo update revert $updateInstall server $workerProtocol
            if ($LASTEXITCODE -ne 0) { throw 'Windows Dogfood rollback is deferred.' }
            $serverProtocol = & $updateToryo update protocol $updateInstall server
            if ($LASTEXITCODE -ne 0) { throw 'Cannot read the reverted Windows server protocol window.' }
            & wsl.exe @updateWslArgs revert $serverProtocol
            if ($LASTEXITCODE -ne 0) { throw 'WSL Dogfood rollback is deferred. Run Revert again to resume.' }
            return
        }
        if ((Invoke-ManagedDogfoodUpdate) -ne 'completed') {
            if ($Action -eq 'Update') { throw 'Dogfood update is deferred. Check the native update status.' }
            Write-Warning 'Dogfood update is deferred. Starting the current installations.'
        }
    } finally {
        $session.Dispose()
    }
    if ($Action -eq 'Update') { return }
    $arguments = @(Get-ManagedLaunchArguments)
    & $updateToryo update run $updateInstall (Join-Path $PSHOME 'powershell.exe') @arguments
    exit $LASTEXITCODE
}

if ($Action -eq 'Promote') {
    Invoke-Promotion $Job
    exit
}

$lock = if ($RemoteToryoOwner) { Get-FileLock $workerOwnerLockPath }
    elseif ($RemoteUpdateChild) { Get-FileLock $remoteChildLockPath }
    else { Get-FileLock $lockPath }
if ($Action -eq 'Stop') {
    if ($lock) {
        $childRunning = (Test-ProcessLock $remoteChildLockPath) -or (Test-ProcessLock $workerOwnerLockPath)
        $lock.Dispose()
        if (!$childRunning) {
            Write-Host 'Dogfood is already stopped.'
            exit
        }
    }
    $null = New-Item -ItemType File -Force -Path $stopPath
    for ($i = 0; $i -lt 120; $i++) {
        Start-Sleep -Milliseconds 250
        $lock = Get-FileLock $lockPath
        if ($lock) {
            $childRunning = (Test-ProcessLock $remoteChildLockPath) -or (Test-ProcessLock $workerOwnerLockPath)
            $lock.Dispose()
            if (!$childRunning) {
                Write-Host 'Dogfood stopped.'
                exit
            }
        }
    }
    throw "Dogfood is still shutting down. See the logs in $root"
}
if (!$lock) { throw 'Dogfood is already starting or running.' }

$wsl = $null
$native = $null
$server = $null
$client = $null
$gitWatch = $null
$linuxHome = "/home/$WslUser"
$wslShare = "\\wsl.localhost\$Distro" + $WslState.Replace('/', '\')
$wslCache = Join-Path $root 'wsl-route.json'
$wslArgs = @('--distribution', $Distro, '--user', $WslUser, '--cd', $linuxHome, '--exec', 'bash', $WslScript)
$wslArgs += @('--state', $WslState)
if ($WslWorkspace) { $wslArgs += @('--workspace', $WslWorkspace) }
if ($WslLocalWorkspace) { $wslArgs += '--local-workspace' }
if ($WslClientAddress) { $wslArgs += @('--client', $WslClientAddress) }
$run = [guid]::NewGuid().ToString('N')
$endpoint = Join-Path $management 'endpoint'

try {
    if (!$RemoteUpdateChild -and (Test-Path -LiteralPath $stopPath)) {
        Remove-Item -LiteralPath $stopPath
    }
    foreach ($path in $serverDrain, $nativeDrain) {
        if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
    }
    $serverExe = Join-Path $serverBin 'fuzukue-server.exe'
    $clientExe = Join-Path $clientBin 'fuzukue-client.exe'
    $watchExe = Join-Path $serverBin 'fuzukue-git-watch.exe'
    if (!$RemoteToryoOwner) {
        if ($EnableGitWatch -and !(Test-Path -LiteralPath $watchExe -PathType Leaf)) { throw "Missing $watchExe" }
        if (!(Test-Path -LiteralPath $serverExe -PathType Leaf)) { throw "Missing $serverExe" }
        if (!$NoClient -and !(Test-Path -LiteralPath $clientExe -PathType Leaf)) { throw "Missing $clientExe" }
        $probe = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Parse($listenAddress), $port)
        $probe.Server.ExclusiveAddressUse = $true
        try { $probe.Start() } finally { $probe.Stop() }
    }

    $env:TEMP = Join-Path $root 'tmp'
    $env:TMP = $env:TEMP
    $env:TMPDIR = $env:TEMP
    $null = New-Item -ItemType Directory -Force -Path $serverHome, $env:TEMP, $nativeState
    foreach ($name in 'CODEX_HOME', 'OPENAI_API_KEY', 'CODEX_API_KEY', 'FUZUKUE_SERVER_CODEX') {
        [Environment]::SetEnvironmentVariable($name, $null, 'Process')
    }

    if (!$KeepToryo -or $RemoteToryoOwner) {
        if (!(Test-Path -LiteralPath $nativeTest)) {
            $test = @{
                argv = @('powershell.exe', '-NoProfile', '-NonInteractive', '-Command',
                    'if (!(Select-String -LiteralPath Cargo.toml -SimpleMatch "[workspace]" -Quiet)) { exit 1 }')
                timeout = 30000
            }
            [IO.File]::WriteAllText($nativeTest, (ConvertTo-Json $test -Compress), $encoding)
        }
        try {
            $wsl = Start-LoggedProcess wsl.exe ($wslArgs + @('start', $run)) toryo $root
        } catch {
            Write-Warning "WSL Toryo could not start. See $root\toryo.err"
        }
        try {
            foreach ($path in $key, $endpoint) {
                if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
            }
            $nativeExe = Join-Path $toryoBin 'toryo-server.exe'
            $nativeArgs = '"{0}" fuzukue-dogfood --agent-owner --owner-key-file "{1}"' -f $management, $key
            if ($SelfUpdateToryo) { $nativeArgs += ' --windows-test-runner unelevated' }
            if ($githubBuild) { $env:FUZUKUE_V2_IDLE = Join-Path $root 'github-toryo.idle' }
            $env:FUZUKUE_IDLE_SHUTDOWN_FILE = $nativeDrain
            $native = Start-LoggedProcess $nativeExe $nativeArgs toryo-windows $nativeState
            for ($i = 0; !(Test-Path -LiteralPath $endpoint); $i++) {
                if (Test-Path -LiteralPath $stopPath) { return }
                if ($native.HasExited -or $i -ge 120) { throw 'Native Toryo did not publish its endpoint.' }
                Start-Sleep -Milliseconds 250
            }
            if (!(Test-Path -LiteralPath (Join-Path $root 'bootstrap-v2'))) { Open-NativeWorkspace }
        } catch {
            Write-Warning "Windows default project setup did not finish. $_ See $root\toryo-windows.err"
        }

        $wslReady = $null
        $readyPath = Join-Path $wslShare 'ready.json'
        for ($i = 0; $wsl -and !$wsl.HasExited -and $i -lt 240; $i++) {
            if (Test-Path -LiteralPath $stopPath) { return }
            try {
                if (Test-Path -LiteralPath $readyPath) {
                    $ready = Get-Json $readyPath
                    if ($ready.run -eq $run) {
                        $wslReady = $ready
                        [IO.File]::WriteAllText($wslCache, (ConvertTo-Json @{
                            share = $wslShare; workspace = $ready.workspace; test = $ready.test; bridge = $ready.bridge
                        } -Depth 6 -Compress), $encoding)
                        break
                    }
                }
            } catch {
                Write-Warning "Could not read or cache the WSL readiness report. $_"
                break
            }
            Start-Sleep -Milliseconds 250
        }
        if (!$wslReady) {
            Write-Warning "WSL Toryo did not report readiness. See $root\toryo.err"
            if (Test-Path -LiteralPath $wslCache) {
                $cached = Get-Json $wslCache
                if ($cached.share -eq $wslShare) { $wslReady = $cached }
            }
            if (!$wslReady) {
                try {
                    $wslId = Join-Path $wslShare 'workspace-id'
                    $wslTest = Join-Path $wslShare 'project-test.json'
                    if ((Test-Path -LiteralPath $wslId) -and (Test-Path -LiteralPath $wslTest)) {
                        $wslReady = @{ workspace = [IO.File]::ReadAllText($wslId).Trim(); test = Get-Json $wslTest }
                    }
                } catch {
                    Write-Warning "Could not read the WSL workspace settings. $_"
                }
            }
        }

        $routes = @{}
        $wslKey = ConvertTo-Json -InputObject (Join-Path $wslShare 'owner-key') -Compress
        $nativeDirectory = ConvertTo-Json -InputObject $management -Compress
        $nativeKey = ConvertTo-Json -InputObject $key -Compress
        $projectTest = ''
        if ($wslReady.test) {
            $argv = ConvertTo-Json -InputObject @($wslReady.test.argv) -Compress
            $projectTest = @"
[toryo.test]
argv = $argv
timeout = $($wslReady.test.timeout)
"@
        }
        $bridge = if ($wslReady.bridge) { $wslReady.bridge } else { "$WslState/environment-bridge" }
        $checkoutSetting = if ($SelfUpdateToryo -and $WslLocalWorkspace) { 'integration_checkout_branch = "main"' } else { '' }
        $routes.wsl = @"
[[toryo]]
name = "wsl"
host = "dogfood-wsl"
distro = "$Distro"
user = "$WslUser"
bridge = "$bridge"
socket = "$WslState/socket"
owner_key_file = $wslKey
project_workspace = "$($wslReady.workspace)"
project_model = "$Model"
writable = true
$checkoutSetting
$projectTest
"@
        $workspace = ''
        if ((Test-Path -LiteralPath $nativeId) -and (Test-Path -LiteralPath $endpoint)) {
            try {
                $id = [IO.File]::ReadAllText($nativeId).Trim()
                $registered = Invoke-Toryo owner @{ op = 'get_workspace'; workspace = $id }
                if ($registered.state -eq 'Open' -and (Get-WorkspaceRoot $registered) -eq $repo) {
                    $workspace = $id
                }
            } catch {
                Write-Verbose "The Windows release workspace is unavailable. $_"
            }
        }
        $sharePolicy = ($approveIsolation -and $workspace -ne '').ToString().ToLowerInvariant()
        $writable = (!$WindowsReadOnly).ToString().ToLowerInvariant()
        $routes.windows = @"
[[toryo]]
name = "windows"
host = "dogfood-windows"
management_directory = $nativeDirectory
owner_key_file = $nativeKey
project_workspace = "$workspace"
environment_policy_from_project = $sharePolicy
project_model = "$WindowsModel"
integration_checkout_branch = "main"
writable = $writable
"@
        if (!$WindowsReadOnly -and $workspace -and (Test-Path -LiteralPath $nativeTest)) {
            $test = Get-Json $nativeTest
            $argv = ConvertTo-Json -InputObject @($test.argv) -Compress
            $routes.windows += @"

[toryo.test]
argv = $argv
timeout = $($test.timeout)
"@
        }
        $default = if ($wslReady -or !(Test-Path -LiteralPath $endpoint)) { 'wsl' } else { 'windows' }
        $config = @"
port = $port
listen_address = "$listenAddress"
default_workspace = "$default"

[desk]
adapter = "$DeskAdapter"

[models]
front = "$FrontModel"
front_effort = "low"
command = "$Model"

$($routes.wsl)

$($routes.windows)
"@
    }
    if (!$KeepToryo -or $RemoteToryoOwner) {
        [IO.File]::WriteAllText($environmentRoutes, $config, $encoding)
    }
    if ($RemoteToryoOwner) {
        $null = New-Item -ItemType File -Force -Path $workerReadyPath
        while (!(Test-Path -LiteralPath $stopPath)) { Start-Sleep -Milliseconds 500 }
        return
    }
    if ($KeepToryo) {
        if (!(Test-Path -LiteralPath $environmentRoutes)) {
            $environmentRoutes = Join-Path $serverHome 'worker-routes.toml'
        }
        $config = [IO.File]::ReadAllText($environmentRoutes)
    }
    if ($EnableGitWatch) {
        $watchCommand = ConvertTo-Json -InputObject $watchExe -Compress
        $watchArgs = ConvertTo-Json -InputObject @('mcp', '--state', $watchState) -Compress
        $config += @"


[desk.mcp_servers.git_watch]
command = $watchCommand
args = $watchArgs
tool_timeout_sec = 3600

[desk.mcp_servers.git_watch.tools.push]
approval_mode = "approve"
"@
    }
    # The managed installer can still launch a server that predates the endpoint sidecar.
    $legacyConfig = $config -replace '(?m)^environment_policy_from_project = (true|false)\r?\n', ''
    $serverConfig = Join-Path $serverHome 'config.toml'
    # Carry forward values written by releases that saved UI defaults in config.toml.
    # The generated config places all root keys before the first table.
    if (Test-Path -LiteralPath $serverConfig -PathType Leaf) {
        $oldRootKeys = ([IO.File]::ReadAllText($serverConfig) -split '(?m)^\s*\[', 2)[0]
        $chatDefaults = [regex]::Matches($oldRootKeys,
            '(?m)^[ \t]*(?:default_permission_mode|max_active_jobs_per_thread|toryo_slots_per_workspace)[ \t]*=[^\r\n]*')
        if ($chatDefaults.Count -gt 0) {
            $legacyConfig = ($chatDefaults.Value -join "`n") + "`n" + $legacyConfig
        }
    }
    [IO.File]::WriteAllText($serverConfig, $legacyConfig, $encoding)
    $env:FUZUKUE_ENVIRONMENT_ROUTES = $environmentRoutes
    if ($githubBuild) { $env:FUZUKUE_V2_IDLE = Join-Path $root 'github-server.idle' }
    $env:FUZUKUE_IDLE_SHUTDOWN_FILE = $serverDrain
    if ($Tailscale -and $LoopbackWithTailscale) {
        $env:FUZUKUE_DOGFOOD_TAILSCALE_LISTEN = $tailscaleAddress
    }
    $server = Start-LoggedProcess $serverExe ('serve --home "{0}"' -f $serverHome) server $serverHome
    # Keep the process handle so PowerShell can read the exit code after it exits.
    $null = $server.Handle
    for ($i = 0; ; $i++) {
        if (Test-Path -LiteralPath $stopPath) { return }
        if ($server.HasExited -or $i -ge 120) { throw "fuzukue-server did not start. See $root\server.err" }
        $tcp = [Net.Sockets.TcpClient]::new()
        try { $tcp.Connect($listenAddress, $port); break }
        catch [Net.Sockets.SocketException] { Start-Sleep -Milliseconds 250 }
        finally { $tcp.Dispose() }
    }

    if ($EnableGitWatch) {
        $gitWatch = Start-LoggedProcess $watchExe ('run --state "{0}" --address {1}:{2}' -f $watchState, $listenAddress, $port) git-watch $root
    }
    if ($WslClientAddress -and $wsl -and !$wsl.HasExited) {
        $null = New-Item -ItemType File -Force -Path (Join-Path $wslShare 'start-client')
    }
    function Start-SessionClient {
        if ($githubBuild) {
            Remove-Item -LiteralPath $githubRestart -ErrorAction SilentlyContinue
            $env:FUZUKUE_V2_PROFILE = $root
        }
        if ($managed) { $env:FUZUKUE_MANAGED_CLIENT = '1' }
        if ($residentSupported) { $env:FUZUKUE_RESIDENT_PROFILE = $root }
        if (Test-Path -LiteralPath $clientReady) { Remove-Item -LiteralPath $clientReady }
        $env:FUZUKUE_CLIENT_UPDATE_READY = $clientReady
        Start-LoggedProcess $clientExe "${listenAddress}:$port" client $root
    }
    if ($githubBuild -and [IO.File]::Exists($startupFile)) {
        if (!$native -or $native.HasExited -or !$wsl -or $wsl.HasExited -or !$wslReady -or $wslReady.run -ne $run) {
            throw 'Updated workers did not become ready.'
        }
        # Exercise the candidate client handshake before exposing an editable window.
        $probe = Invoke-UpdateCommand $clientExe @('--v2-health', "${listenAddress}:$port")
        $expected = (Get-Json (Join-Path $updateInstall 'state.json')).current.client.revision
        if (!$probe.Succeeded -or $expected -cnotin $probe.Output -or $server.HasExited) {
            throw 'The candidate client did not connect.'
        }
    }
    if (!$NoClient -and (!$Background -or (Test-Path -LiteralPath $openResidentClient))) {
        Remove-Item -LiteralPath $openResidentClient -ErrorAction SilentlyContinue
        $client = Start-SessionClient
    }
    if (Test-Path -LiteralPath $startupFile) {
        if (!$native -or $native.HasExited -or !$wsl -or $wsl.HasExited -or !$wslReady -or $wslReady.run -ne $run) {
            throw 'The updated Toryo services did not become ready.'
        }
        $expected = (Get-Json (Join-Path $updateInstall 'state.json')).current.client.revision
        $readyPaths = @()
        if ($client) { $readyPaths += $clientReady }
        if ($WslClientAddress) { $readyPaths += (Join-Path $wslShare 'client-ready') }
        foreach ($ready in $readyPaths) {
            for ($i = 0; ; $i++) {
                if (($client -and $client.HasExited) -or $wsl.HasExited -or $server.HasExited -or $i -ge 180) {
                    throw 'An updated client did not connect.'
                }
                if ((Test-Path -LiteralPath $ready) -and [IO.File]::ReadAllText($ready) -ceq $expected) { break }
                Start-Sleep -Milliseconds 250
            }
        }
        if ($githubBuild) {
            if (!$client -or $client.HasExited -or $native.HasExited -or $server.HasExited -or $wsl.HasExited) {
                throw 'Incomplete startup after the client handshake.'
            }
            $sequence = [IO.File]::ReadAllText($startupFile).Trim()
            $commit = Invoke-UpdateCommand 'wsl.exe' ($githubHelper + @('commit', $WslState, $sequence))
            if (!$commit.Succeeded) { throw 'Could not confirm the updated pair.' }
        }
        Complete-RemoteUpdate 'completed'
    }
    if ($KeepToryo) {
        Write-Host "fuzukue dogfood is running on ${listenAddress}:$port."
    } else {
        Write-Host "fuzukue dogfood is running on ${listenAddress}:$port (default workspace: $default)."
    }
    $draining = $false
    while (!(Test-Path -LiteralPath $stopPath)) {
        if ($server.HasExited) {
            if ($draining -or ($RemoteUpdateChild -and (Test-Path -LiteralPath $remoteRequest))) {
                $draining = $true
                $server.WaitForExit()
                break
            }
            throw "fuzukue-server exited. See $root\server.err"
        }
        $resident = $residentSupported -and (Test-Path -LiteralPath $residentSetting -PathType Leaf)
        $updatePending = $RemoteUpdateChild -and (Test-Path -LiteralPath $remoteRequest)
        if ($githubBuild -and !$draining -and !$updatePending -and (!$client -or $client.HasExited) -and
            ([IO.File]::Exists($githubRestart) -or [IO.File]::Exists($openResidentClient))) {
            $selected = ''
            if ([IO.File]::Exists($githubRestart)) {
                $selected = [IO.File]::ReadAllText($githubRestart).Trim()
                Remove-Item -LiteralPath $githubRestart
            }
            if ([IO.File]::Exists($githubReady) -and (Test-GitHubIdle)) {
                [IO.File]::WriteAllText($githubResume, $selected, $encoding)
                $null = New-Item -ItemType File -Force -Path $serverDrain
                $draining = $true
            } else {
                Remove-Item -LiteralPath $openResidentClient -ErrorAction SilentlyContinue
                $client = Start-SessionClient
            }
        }
        if ($residentSupported -and !$draining -and !$updatePending -and
            (Test-Path -LiteralPath $openResidentClient)) {
            Remove-Item -LiteralPath $openResidentClient
            if (!$client -or $client.HasExited) { $client = Start-SessionClient }
        }
        if ($managed -and !$resident -and !$draining -and
            (($client -and $client.HasExited) -or ($Background -and !$client))) {
            Write-Host 'Dogfood is waiting for work to finish before stopping.'
            $null = New-Item -ItemType File -Force -Path $serverDrain
            $draining = $true
        }
        if ($gitWatch -and $gitWatch.HasExited) {
            Write-Warning "Git watcher exited. See $root\git-watch.err"
            $gitWatch = $null
        }
        Start-Sleep -Milliseconds 500
    }
    if ($draining -and !(Test-Path -LiteralPath $stopPath)) {
        if ($server.ExitCode -ne 0) {
            throw "fuzukue-server exited during shutdown ($($server.ExitCode)). See $root\server.err"
        }
        if ($KeepToryo) { return }
        # The server has stopped admitting work and committed its results.
        if ($native -and !$native.HasExited) {
            $null = New-Item -ItemType File -Force -Path $nativeDrain
        }
        while ($wsl -and !$wsl.HasExited -and !(Test-Path -LiteralPath $stopPath)) {
            & wsl.exe @wslArgs drain
            if ($LASTEXITCODE -eq 0) { break }
            Write-Warning 'Could not request WSL Toryo idle shutdown. Retrying.'
            Start-Sleep -Seconds 2
        }
        while (($native -and !$native.HasExited) -or ($wsl -and !$wsl.HasExited)) {
            if (Test-Path -LiteralPath $stopPath) { break }
            Start-Sleep -Milliseconds 250
        }
    }
} finally {
    try {
        if ($client -and !$client.HasExited) {
            # Never close a distribution window because a trial timed out.
            if (!$githubBuild -or ![IO.File]::Exists($startupFile)) {
                $null = $client.CloseMainWindow()
            }
            if ($managed) { $client.WaitForExit() }
        }
        if ($githubBuild -and [IO.File]::Exists($startupFile)) {
            # A failed probe may race a scheduled job. Let the candidate stop
            # admitting work and drain before releasing the leases for rollback.
            if ($server -and !$server.HasExited) {
                [IO.File]::WriteAllText($serverDrain, '', $encoding)
                $server.WaitForExit()
            }
            if ($native -and !$native.HasExited) {
                [IO.File]::WriteAllText($nativeDrain, '', $encoding)
                $native.WaitForExit()
            }
            while ($wsl -and !$wsl.HasExited) {
                & wsl.exe @wslArgs drain
                $null = $wsl.WaitForExit(1000)
            }
        }
        Stop-LoggedProcess $gitWatch
        Stop-LoggedProcess $server
        if ($native) {
            Stop-LoggedProcess $native
            foreach ($path in $key, $endpoint) {
                if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
            }
        }
        if ($wsl -and !$wsl.HasExited) {
            & wsl.exe @wslArgs stop
            if ($LASTEXITCODE -ne 0 -or !$wsl.WaitForExit(25000)) {
                Write-Warning "WSL Toryo did not finish shutting down. See $root\toryo.err"
            }
        }
    } finally {
        if ($RemoteToryoOwner -and (Test-Path -LiteralPath $workerReadyPath)) {
            Remove-Item -LiteralPath $workerReadyPath
        }
        foreach ($path in $serverDrain, $nativeDrain) {
            if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
        }
        $lock.Dispose()
    }
}
