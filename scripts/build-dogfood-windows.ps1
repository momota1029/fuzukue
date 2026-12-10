param(
    [string]$Root = (Join-Path $env:LOCALAPPDATA 'Fuzukue-Dogfood'),
    [string]$Source = (Join-Path $Root 'source'),
    [string]$Destination = (Join-Path $Root 'bin'),
    [switch]$ChannelBuild,
    [string]$TargetDirectory
)

$ErrorActionPreference = 'Stop'
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$vs) { throw 'Preinstalled Visual C++ tools were not found' }
Import-Module (Join-Path $vs 'Common7\Tools\Microsoft.VisualStudio.DevShell.dll')
Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-arch=x64 -host_arch=x64'

$root = [IO.Path]::GetFullPath($Root)
$env:TEMP = Join-Path $root 'tmp'
$env:TMP = $env:TEMP
$env:TMPDIR = $env:TEMP
$bin = [IO.Path]::GetFullPath($Destination)
$null = New-Item -Force -ItemType Directory -Path $bin, $env:TEMP
$env:CARGO_TARGET_DIR = if ($TargetDirectory) { [IO.Path]::GetFullPath($TargetDirectory) } elseif ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'build-windows' }
$env:CARGO_INCREMENTAL = '0'
$env:RUST_FONTCONFIG_DLOPEN = '1'

Push-Location -LiteralPath $Source
try {
    # Run scripts/check.ps1 for development checks. TODO: Invoke it here for
    # channel builds once the extra debug build and test cost is measured.
    cargo.exe build --locked --offline --release -p fuzukue-server -p fuzukue-git-watch
    if ($LASTEXITCODE) { throw "fuzukue-server or fuzukue-git-watch build failed ($LASTEXITCODE)" }
    # The release profile compiles and embeds the Windows shaders using the SDK.
    cargo.exe build --locked --offline --release --manifest-path crates/fuzukue/Cargo.toml --features fuzukue-client --bin fuzukue-client
    if ($LASTEXITCODE) { throw "fuzukue-client build failed ($LASTEXITCODE)" }
    cargo.exe build --locked --offline --release -p toryo-core --bins
    if ($LASTEXITCODE) { throw "Toryo build failed ($LASTEXITCODE)" }
    $executables = @('fuzukue-server.exe', 'fuzukue-client.exe', 'fuzukue-git-watch.exe', 'toryo.exe', 'toryo-server.exe')
    if (Test-Path -LiteralPath 'crates/fuzukue-launcher/Cargo.toml' -PathType Leaf) {
        cargo.exe build --locked --offline --release -p fuzukue-launcher
        if ($LASTEXITCODE) { throw "Fuzukue launcher build failed ($LASTEXITCODE)" }
        $executables += 'fuzukue-launcher.exe'
    } elseif (Test-Path -LiteralPath 'crates/toryo-core/src/bin/fuzukue-launcher.rs' -PathType Leaf) {
        $executables += 'fuzukue-launcher.exe'
    }
    if ($ChannelBuild -and (Test-Path -LiteralPath 'crates/toryo-core/src/bin/fuzukue-updater.rs' -PathType Leaf)) {
        $executables += 'fuzukue-updater.exe'
    }
    foreach ($name in $executables) {
        Copy-Item -LiteralPath (Join-Path $env:CARGO_TARGET_DIR "release\$name") -Destination $bin
    }
} finally {
    Pop-Location
}
