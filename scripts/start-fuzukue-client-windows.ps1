# Launch from Windows PowerShell. Each invocation creates a fresh dogfood session.
param(
    [Parameter(Mandatory)][string]$Bin,
    [string]$DisposableProject,
    [ValidateRange(1, 65535)][int]$Port = 49943,
    [string]$Model = 'gpt-6.2-sol',
    [string[]]$TestArgv,
    [ValidateSet('elevated', 'unelevated', 'appcontainer')][string]$WindowsTestRunner = 'elevated',
    [ValidateRange(1, [int]::MaxValue)][int]$TestTimeoutMs = 120000
)
$ErrorActionPreference = 'Stop'
$binDir = (Resolve-Path -LiteralPath $Bin).Path
foreach ($name in 'toryo-server.exe', 'toryo.exe', 'fuzukue-server.exe', 'fuzukue-client.exe') {
    if (!(Test-Path -LiteralPath (Join-Path $binDir $name) -PathType Leaf)) { throw "Missing $name in $binDir" }
}
$run = Join-Path $env:LOCALAPPDATA ('Fuzukue-Stage3\runs\' + [guid]::NewGuid().ToString('N'))
$state = Join-Path $run 'toryo'
$key = Join-Path $run 'bootstrap.key'
$serverHome = Join-Path $run 'fuzukue-server'
$utf8 = New-Object Text.UTF8Encoding($false)
$OutputEncoding = $utf8

function New-Repository($path) {
    git init -q -b main $path
    if ($LASTEXITCODE) { throw 'git init failed' }
    git -C $path commit -q --allow-empty -m 'Initialize disposable dogfood workspace' -m 'Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>'
    if ($LASTEXITCODE) { throw 'Initial commit failed' }
}
function Invoke-Owner($body) {
    $json = ConvertTo-Json $body -Depth 32 -Compress
    $reply = $json | & (Join-Path $binDir 'toryo.exe') $state $key owner
    if ($LASTEXITCODE) { throw "Toryo rejected $($body.op)" }
    return ($reply | ConvertFrom-Json).value
}
function Open-Workspace($path, $role, $mode) {
    $id = (Invoke-Owner @{op='register_workspace'; request="register-$role"; root=[int[]]$path.ToCharArray()
            settings=@{slots=1; allowed_ignored_inputs=@()}}).accepted.id
    $policy = Invoke-Owner @{op='workspace_execution'; workspace=$id; mode=$mode}
    if ($policy.policy.unavailable) { throw "Runner unavailable for $role" }
    if ($policy.approval_required) {
        $null = Invoke-Owner @{op='approve_weak_isolation'; workspace=$id; request="approve-$role"; reviewed=$policy.policy}
    }
    $null = Invoke-Owner @{op='open_workspace'; workspace=$id; request="open-$role"}
    return $id
}

$null = New-Item -ItemType Directory -Path $serverHome -Force
if ($DisposableProject) { $project = (Resolve-Path -LiteralPath $DisposableProject).Path } else {
    $project = Join-Path $run 'project'
    New-Repository $project
}
if ($Model -notmatch '^[A-Za-z0-9._-]+$') { throw 'Expected a model ID' }
# Check the requested loopback port before launching a client on it.
$probe = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, $Port)
$probe.Server.ExclusiveAddressUse = $true
try { $probe.Start() } finally { $probe.Stop() }

$server = $null
$client = $null
$toryo = Start-Process (Join-Path $binDir 'toryo-server.exe') -WorkingDirectory $run -PassThru -ArgumentList @(
    ('"{0}"' -f $state), 'fuzukue-server', '--agent-owner', '--owner-key-file', ('"{0}"' -f $key),
    '--windows-test-runner', $WindowsTestRunner
)
try {
    for ($i = 0; !(Test-Path (Join-Path $state 'endpoint')); $i++) {
        if ($toryo.HasExited -or $i -ge 150) { throw 'Toryo did not publish its endpoint' }
        Start-Sleep -Milliseconds 100
    }
    $projectId = Open-Workspace $project 'project' 'Writable'
    $config = @"
port = $Port
[models]
front = "$Model"
command = "$Model"
[toryo]
host = "native-$(Split-Path $run -Leaf)"
management_directory = '../toryo'
owner_key_file = '-'
project_workspace = "$projectId"
project_model = "$Model"
writable = true
"@
    if ($TestArgv) {
        $testRunner = (Invoke-Owner @{op='workspace_execution'; workspace=$projectId; mode='Writable'}).windows_test_runner
        Write-Host "Shared tests use $($testRunner.runner). External network allowed: $($testRunner.allow_network). Loopback allowed: $($testRunner.allow_local_connections)."
        $argvJson = ConvertTo-Json -InputObject $TestArgv -Compress
        $config += "`n[toryo.test]`nargv = $argvJson`ntimeout = $TestTimeoutMs`n"
    }
    [IO.File]::WriteAllText((Join-Path $serverHome 'config.toml'), $config, $utf8)
    $start = [Diagnostics.ProcessStartInfo]::new((Join-Path $binDir 'fuzukue-server.exe'), ('serve --home "{0}"' -f $serverHome))
    $start.UseShellExecute = $false
    $start.RedirectStandardInput = $true
    $start.WorkingDirectory = $run
    $owner = [IO.File]::ReadAllText($key).Trim()
    Remove-Item -LiteralPath $key
    $server = [Diagnostics.Process]::Start($start)
    $server.StandardInput.WriteLine($owner)
    $server.StandardInput.Close()
    $owner = $null
    for ($i = 0; ; $i++) {
        if ($server.HasExited -or $i -ge 150) { throw 'fuzukue-server did not start' }
        $tcp = [Net.Sockets.TcpClient]::new()
        try { $tcp.Connect('127.0.0.1', $Port); break }
        catch [Net.Sockets.SocketException] { Start-Sleep -Milliseconds 100 }
        finally { $tcp.Dispose() }
    }
    $client = Start-Process (Join-Path $binDir 'fuzukue-client.exe') -ArgumentList "127.0.0.1:$Port" -WorkingDirectory $run -PassThru
    Write-Host "Session $run on 127.0.0.1:$Port (client $($client.Id), fuzukue-server $($server.Id), Toryo $($toryo.Id))"
    Write-Host 'To stop this session, close fuzukue-client.'
    while (!$client.HasExited -and !$server.HasExited -and !$toryo.HasExited) { Start-Sleep -Milliseconds 500 }
} finally {
    if (Test-Path -LiteralPath $key) { Remove-Item -LiteralPath $key }
    if ($client -and !$client.HasExited) { $null = $client.CloseMainWindow() }
    if ($server -and !$server.HasExited) { $server.Kill(); $server.WaitForExit() }
    if (!$toryo.HasExited) { $toryo.Kill(); $toryo.WaitForExit() }
}
