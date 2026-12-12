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
$originalBuildDir = $env:CARGO_BUILD_BUILD_DIR
try {
    $target = if ($env:FUZUKUE_WORKER_TARGET_DIR) { $env:FUZUKUE_WORKER_TARGET_DIR } else { $originalTarget }
    if (!$target) {
        $repo = (Get-Location).ProviderPath
        $gitDir = & git.exe rev-parse --path-format=absolute --git-common-dir 2>$null
        if ($LASTEXITCODE -eq 0 -and (Split-Path $gitDir -Leaf) -eq '.git') {
            $repo = (Resolve-Path (Split-Path $gitDir -Parent)).ProviderPath
        }
        $managementDirs = if ($env:TORYO_MANAGEMENT_DIR) {
            @($env:TORYO_MANAGEMENT_DIR)
        } else {
            . (Join-Path $PSScriptRoot 'self-update-state.ps1')
            Join-Path (Resolve-SelfUpdateRoot) 'windows\toryo'
            Join-Path $env:LOCALAPPDATA 'Fuzukue-Dogfood\windows\toryo'
        }
        # Windows Toryo hashes the canonical (verbatim) local workspace path.
        $sha = [Security.Cryptography.SHA256]::Create()
        try {
            $hash = [BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes('\\?\' + $repo))).Replace('-', '').ToLowerInvariant()
        } finally {
            $sha.Dispose()
        }
        foreach ($management in $managementDirs) {
            if (!(Test-Path -LiteralPath $management -PathType Container)) { continue }
            $candidate = Join-Path $management ("build-cache\repo-$hash")
            if ($env:TORYO_MANAGEMENT_DIR -or (Test-Path -LiteralPath $candidate -PathType Container)) {
                $target = Join-Path $candidate 'target'
                break
            }
        }
        if (!$target) { $target = Join-Path $repo 'target\worker-shared' }
    }
    $env:CARGO_TARGET_DIR = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($target)
    $env:CARGO_BUILD_BUILD_DIR = $env:CARGO_TARGET_DIR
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
    $env:CARGO_BUILD_BUILD_DIR = $originalBuildDir
    Pop-Location
}
