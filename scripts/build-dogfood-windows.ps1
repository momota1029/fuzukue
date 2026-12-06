param(
    [string]$Root = (Join-Path $env:LOCALAPPDATA 'Fuzukue-Dogfood'),
    [string]$Source = (Join-Path $Root 'source'),
    [string]$Destination = (Join-Path $Root 'bin'),
    [switch]$ChannelBuild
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
$env:CARGO_TARGET_DIR = Join-Path $root 'build-windows'
$env:CARGO_INCREMENTAL = '0'
$env:CARGO_PROFILE_DEV_DEBUG = '0'
$env:RUST_FONTCONFIG_DLOPEN = '1'

Push-Location -LiteralPath $Source
try {
    cargo.exe build --locked --offline -p fuzukue-server -p fuzukue-git-watch
    if ($LASTEXITCODE) { throw "fuzukue-server or fuzukue-git-watch build failed ($LASTEXITCODE)" }
    $clientProfile = @()
    if ($ChannelBuild) {
        # Use the SDK shader compiler and embed the shader bytes in the client.
        $clientProfile = @('--config', 'profile.dev.package.gpui-pre-windows.debug-assertions=false')
    }
    cargo.exe build --locked --offline --manifest-path crates/fuzukue/Cargo.toml --features fuzukue-client --bin fuzukue-client @clientProfile
    if ($LASTEXITCODE) { throw "fuzukue-client build failed ($LASTEXITCODE)" }
    cargo.exe build --locked --offline -p toryo-core --bins
    if ($LASTEXITCODE) { throw "Toryo build failed ($LASTEXITCODE)" }
    foreach ($name in 'fuzukue-server.exe', 'fuzukue-client.exe', 'fuzukue-git-watch.exe', 'toryo.exe', 'toryo-server.exe') {
        Copy-Item -LiteralPath (Join-Path $env:CARGO_TARGET_DIR "debug\$name") -Destination $bin
    }
    if (!$ChannelBuild) {
        Write-Host "Keep the two HLSL files under $((Get-Location).Path)\vendor\gpui-pre-windows\src for the client renderer."
    }
} finally {
    Pop-Location
}
