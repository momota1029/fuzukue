# Run from a Windows environment with the MSVC toolchain and Windows SDK.
$ErrorActionPreference = 'Stop'

function Show-Usage {
    Write-Host 'Usage: check.ps1 [--server] [--i18n] [--client] [--toryo]'
}

$server = $i18n = $client = ($args.Count -eq 0)
$toryo = $false
foreach ($option in $args) {
    switch ($option) {
        '--server' { $server = $true }
        '--i18n' { $i18n = $true }
        '--client' { $client = $true }
        '--toryo' { $toryo = $true }
        { $_ -in '--help', '-h' } { Show-Usage; exit 0 }
        default { Show-Usage; throw "Unknown check option: $option" }
    }
}

function Invoke-Check {
    param([string]$Step, [string[]]$CargoArguments)
    Write-Host "Checking $Step..."
    try {
        & cargo.exe @CargoArguments
        if ($LASTEXITCODE -ne 0) { throw "Cargo exited with code $LASTEXITCODE." }
    } catch {
        throw "Failed: $Step. $_"
    }
    Write-Host "Passed: $Step"
}

Push-Location -LiteralPath (Join-Path $PSScriptRoot '..')
$originalTarget = $env:CARGO_TARGET_DIR
try {
    if ($originalTarget) {
        $env:CARGO_TARGET_DIR = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($originalTarget)
    }
    if ($server) {
        Invoke-Check 'server tests' @('test', '--offline', '--locked', '-p', 'fuzukue-server')
    }
    if ($i18n) {
        Invoke-Check 'i18n tests' @('test', '--offline', '--locked', '-p', 'fuzukue-i18n')
    }
    if ($client) {
        Push-Location -LiteralPath 'crates/fuzukue'
        try {
            Invoke-Check 'Windows client type-check' @('check', '--offline', '--locked', '--target', 'x86_64-pc-windows-msvc', '--features', 'fuzukue-client', '--bin', 'fuzukue-client')
        } finally {
            Pop-Location
        }
    }
    if ($toryo) {
        Invoke-Check 'Toryo tests' @('test', '--offline', '--locked', '-p', 'toryo-core')
    }
} finally {
    $env:CARGO_TARGET_DIR = $originalTarget
    Pop-Location
}
