#requires -Version 5.1
# Compile a self-contained Windows installer from the exact portable archive.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Archive,
    [Parameter(Mandatory)][string]$Destination,
    [Parameter(Mandatory)][ValidatePattern('^(v3\.0\.0-preview\.[1-9][0-9]*|Build [1-9][0-9]*)$')][string]$Version,
    [ValidatePattern('^[0-9a-fA-F]{64}$')][string]$ExpectedSha256
)
$ErrorActionPreference = 'Stop'
$archivePath = (Resolve-Path -LiteralPath $Archive).ProviderPath
$output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
if (Test-Path -LiteralPath $output) { throw "Choose a new output file: $output" }
$sha = (Get-FileHash -Algorithm SHA256 -LiteralPath $archivePath).Hash.ToLowerInvariant()
if ($ExpectedSha256 -and $ExpectedSha256 -ne $sha) { throw 'Windows archive checksum mismatch' }
$framework = Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319'
$source = Join-Path $PSScriptRoot 'windows-setup'
$icon = (Resolve-Path -LiteralPath "$PSScriptRoot\..\..\crates\fuzukue\assets\app-icon\windows\fuzukue.ico").ProviderPath
$stage = Join-Path (Split-Path -Parent $output) ('setup-' + [guid]::NewGuid().ToString('N'))
$null = [IO.Directory]::CreateDirectory($stage)
try {
    [IO.File]::WriteAllLines("$stage\Fuzukue.txt", @("FUZUKUE_SETUP_ZIP_SHA256=$sha", $Version), [Text.Encoding]::ASCII)
    $options = @(
        '/nologo', '/target:winexe', '/platform:x64', '/optimize+', '/warnaserror+', '/codepage:65001',
        "/out:$stage\Fuzukue-Setup.exe", "/win32icon:$icon", "/win32manifest:$source\app.manifest",
        '/reference:System.IO.Compression.dll', '/reference:System.IO.Compression.FileSystem.dll',
        '/reference:System.Xaml.dll', "/reference:$framework\WPF\WindowsBase.dll",
        "/reference:$framework\WPF\PresentationCore.dll", "/reference:$framework\WPF\PresentationFramework.dll",
        "/resource:$archivePath,Fuzukue.zip", "/resource:$stage\Fuzukue.txt,Fuzukue.txt",
        "/resource:$source\Window.xaml,Window.xaml", "/resource:$icon,Fuzukue.ico",
        "$source\Installer.cs", "$source\Window.cs"
    )
    & "$framework\csc.exe" @options
    if ($LASTEXITCODE) { throw "Failed to build Windows setup ($LASTEXITCODE)" }
    [IO.File]::Move("$stage\Fuzukue-Setup.exe", $output)
    Get-FileHash -Algorithm SHA256 -LiteralPath $output
} finally {
    [IO.Directory]::Delete($stage, $true)
}
