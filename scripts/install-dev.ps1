#requires -Version 5.1
[CmdletBinding(SupportsShouldProcess)]
param(
    [Parameter(Mandatory)][ValidatePattern('^[A-Za-z0-9][A-Za-z0-9._-]*$')][string]$Distro,
    [Parameter(Mandatory)][ValidatePattern('^/[^"\r\n]+$')][string]$TrustedCheckout,
    [switch]$NoLaunch,
    [switch]$Rollback
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT' -or $env:PROCESSOR_ARCHITECTURE -ne 'AMD64') {
    throw 'Run in x64 PowerShell on Windows x64.'
}
$wsl = Get-Command wsl.exe -CommandType Application -ErrorAction SilentlyContinue
if (-not $wsl) { throw 'Install WSL2 and a Linux distribution. Check wsl.exe --list --verbose.' }
if (-not $Rollback) {
    if (-not (Get-Command cargo.exe -CommandType Application -ErrorAction SilentlyContinue)) {
        throw 'Install Rust stable x86_64-pc-windows-msvc, Visual Studio C++ Build Tools and Windows SDK.'
    }
}
$command = @('--distribution', $Distro, '--exec', '/bin/sh',
             "$TrustedCheckout/scripts/install-dev.sh", '--trusted-checkout', $TrustedCheckout,
             '--windows-wsl2')
if ($NoLaunch) { $command += '--no-launch' }
if ($Rollback) { $command += '--rollback' }
if ($WhatIfPreference) {
    $command += '--dry-run'
} elseif (-not $PSCmdlet.ShouldProcess("$Distro $TrustedCheckout", 'Install fuzukue Dev and register the per-user shortcut')) {
    return
}
& $wsl.Source @command
if ($LASTEXITCODE -ne 0) {
    throw "Developer setup failed ($LASTEXITCODE). Check wsl.exe --list --verbose, the absolute Linux checkout path and WSL interoperability."
}
Write-Host "Manual launch: wsl.exe -d $Distro --exec /bin/sh -c 'exec ~/.fuzukue-dev/fuzukue-dev'"
