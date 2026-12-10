param(
    [Parameter(Mandatory = $true, ParameterSetName = 'Repository')][string]$Repository,
    [Parameter(Mandatory = $true, ParameterSetName = 'Source')][string]$Source,
    [Parameter(Mandatory = $true)][string]$Revision,
    [Parameter(Mandatory = $true)][string]$BuildRoot,
    [Alias('Toryo')][string]$ReleaseTool,
    [string]$TargetDirectory,
    [ValidateRange(1, 64)][int]$BuildJobs
)

$ErrorActionPreference = 'Stop'
if ($BuildJobs) { $env:CARGO_BUILD_JOBS = [string]$BuildJobs }
$fromArchive = $PSCmdlet.ParameterSetName -eq 'Source'
if ($fromArchive) {
    $commit = $Revision
    if ($commit -cnotmatch '^[0-9a-f]{40}$') { throw 'Expected an archived commit ID.' }
} else {
    $commit = & git.exe -C $Repository rev-parse --verify "${Revision}^{commit}"
    if ($LASTEXITCODE -ne 0) { throw 'Cannot resolve the build revision.' }
    $main = & git.exe -C $Repository rev-list --first-parent refs/heads/main
    if ($LASTEXITCODE -ne 0 -or $commit -cnotin $main) { throw 'The revision is outside the first-parent history of local main.' }
}
$root = [IO.Path]::GetFullPath($BuildRoot)
$job = Join-Path $root ("source-" + [guid]::NewGuid().ToString('N'))
$bundle = Join-Path $job 'source.tar'
if (!$fromArchive) { $Source = Join-Path $job 'tree' }
$bin = Join-Path $job 'bin'
$package = Join-Path $root "windows-x64-$commit"
if (Test-Path -LiteralPath $package) { throw "Package already exists: $package" }
$null = New-Item -ItemType Directory -Force -Path $job
$packaged = $false
try {
    if (!$fromArchive) {
        $null = New-Item -ItemType Directory -Path $Source
        & git.exe -C $Repository archive --format=tar "--output=$bundle" $commit
        if ($LASTEXITCODE -ne 0) { throw 'Cannot export the promoted revision.' }
        & tar.exe -xf $bundle -C $Source
        if ($LASTEXITCODE -ne 0) { throw 'Cannot extract the promoted revision.' }
    }
    $env:FUZUKUE_CLIENT_BUILD_ID = $commit
    # The dogfood builder initializes the native toolchain and builds the release binaries.
    & (Join-Path $Source 'scripts\build-dogfood-windows.ps1') -Root $root -Source $Source -Destination $bin -ChannelBuild -TargetDirectory $TargetDirectory
    # Use the archived source's packager when it introduces the updater carrier.
    # An orchestrator may still have passed an older release tool.
    $updaterSource = Join-Path $Source 'crates\toryo-core\src\bin\fuzukue-updater.rs'
    if (!$ReleaseTool -or (Test-Path -LiteralPath $updaterSource -PathType Leaf)) {
        & cargo.exe build --locked --offline --release --manifest-path (Join-Path $Source 'Cargo.toml') -p toryo-core --features developer-release --bin fuzukue-release
        if ($LASTEXITCODE -ne 0) { throw 'Cannot build the development release tool.' }
        $ReleaseTool = Join-Path $env:CARGO_TARGET_DIR 'release\fuzukue-release.exe'
    }
    & $ReleaseTool package $Source $commit $bin $package
    if ($LASTEXITCODE -ne 0) { throw 'Cannot package the native artifacts.' }
    $client = Join-Path $package 'artifacts\client\windows-x64\fuzukue-client.exe'
    $bytes = [IO.File]::ReadAllBytes($client)
    if (-not [Text.Encoding]::ASCII.GetString($bytes).Contains($commit)) { throw 'Packaged client build ID is missing.' }
    # The GUI subsystem still writes to explicitly redirected standard handles.
    $info = [Diagnostics.ProcessStartInfo]::new($client, '--build-id')
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $process = [Diagnostics.Process]::Start($info)
    try {
        $stderr = $process.StandardError.ReadToEndAsync()
        $actualId = $process.StandardOutput.ReadToEnd().Trim()
        $process.WaitForExit()
        if ($process.ExitCode -ne 0 -or $actualId -cne $commit) {
            throw "Packaged client build ID does not match the revision. $($stderr.GetAwaiter().GetResult())"
        }
    } finally {
        $process.Dispose()
    }
    if ([BitConverter]::ToUInt16($bytes, [BitConverter]::ToInt32($bytes, 0x3c) + 0x5c) -ne 2) {
        throw 'Packaged client is missing the Windows GUI subsystem.'
    }
    if ($fromArchive) {
        foreach ($component in @('server\windows-x64\fuzukue-server.exe','toryo\windows-x64\toryo.exe','toryo\windows-x64\toryo-server.exe')) {
            $actualId = & (Join-Path $package ("artifacts\" + $component)) --build-id
            if ($LASTEXITCODE -ne 0 -or $actualId -cne $commit) {
                throw "Packaged $component build ID does not match the revision."
            }
        }
    }
    # Older promoted snapshots predate the enrollment kit.
    $launcherSource = Join-Path $source 'crates\toryo-core\src\bin\fuzukue-launcher.rs'
    if ((Test-Path -LiteralPath $launcherSource -PathType Leaf) -or
        (Test-Path -LiteralPath (Join-Path $source 'crates\fuzukue-launcher\Cargo.toml') -PathType Leaf)) {
        $launcher = Join-Path $package 'artifacts\server\windows-x64\fuzukue-launcher.exe'
        $bytes = [IO.File]::ReadAllBytes($launcher)
        if ([BitConverter]::ToUInt16($bytes, [BitConverter]::ToInt32($bytes, 0x3c) + 0x5c) -ne 2) {
            throw 'Packaged launcher is missing the Windows GUI subsystem.'
        }
        $enrollment = Join-Path $package 'enrollment'
        $null = New-Item -ItemType Directory -Path $enrollment
        $files = @(
            $launcher
            (Join-Path $bin 'toryo.exe')
            (Join-Path $source 'scripts\install-managed-windows.ps1')
            (Join-Path $source 'scripts\dogfood-windows.ps1')
            (Join-Path $source 'crates\fuzukue\assets\app-icon\windows\fuzukue.ico')
        )
        Copy-Item -LiteralPath $files -Destination $enrollment
    }
    $packaged = $true
} finally {
    if ($packaged) { Remove-Item -LiteralPath $job -Recurse -Force }
    else { Write-Warning "Build source retained at $job." }
}
