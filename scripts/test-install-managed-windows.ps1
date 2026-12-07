$ErrorActionPreference = 'Stop'
$testRoot = Join-Path ([IO.Path]::GetTempPath()) ("fuzukue-enrollment-test-" + [Guid]::NewGuid())
try {
    $root = Join-Path $testRoot 'install'
    $programs = Join-Path $testRoot 'Programs'
    $startup = Join-Path $testRoot 'Startup'
    $state = Join-Path $root 'update-install'
    $null = New-Item -ItemType Directory -Force -Path $state, $programs, $startup
    Set-Content -LiteralPath (Join-Path $state 'state.json') -Value '{}'
    $bootstrap = Join-Path $testRoot 'toryo.exe'
    Set-Content -LiteralPath $bootstrap -Value 'test bootstrap'
    $registrar = Join-Path $PSScriptRoot 'install-managed-windows.ps1'
    $arguments = @{
        Bootstrap = $bootstrap
        Root = $root
        ProgramsDirectory = $programs
        StartupDirectory = $startup
    }

    & $registrar @arguments | Out-Null
    $programLink = Join-Path $programs 'Fuzukue.lnk'
    $startupLink = Join-Path $startup 'Fuzukue.lnk'
    if (!(Test-Path -LiteralPath $programLink)) { throw 'Default Start menu shortcut missing' }
    if (Test-Path -LiteralPath $startupLink) { throw 'Default enrollment enabled autostart' }
    if (!(Test-Path -LiteralPath (Join-Path $root 'update-bootstrap\managed\toryo.exe'))) { throw 'Bootstrap missing' }
    if (!(Test-Path -LiteralPath (Join-Path $root 'managed-dogfood-windows.ps1'))) { throw 'Managed launcher missing' }
    $shell = New-Object -ComObject WScript.Shell
    $link = $shell.CreateShortcut($programLink)
    if ($link.TargetPath -ne (Join-Path $env:SystemRoot 'System32\wscript.exe') -or
        $link.WorkingDirectory -ne $root -or $link.Arguments -notmatch 'launch.js') {
        throw 'Start menu shortcut does not launch the managed hidden host'
    }
    & $registrar @arguments -AutoStart | Out-Null
    if (!(Test-Path -LiteralPath $startupLink)) { throw 'Opt-in Startup shortcut missing' }
    $startupShortcut = $shell.CreateShortcut($startupLink)
    if ($startupShortcut.TargetPath -ne $link.TargetPath -or $startupShortcut.Arguments -ne $link.Arguments) {
        throw 'Startup and Start menu shortcuts differ'
    }
    $arguments.StartupDirectory = Join-Path $testRoot 'missing'
    & $registrar @arguments | Out-Null
    $failed = $false
    try { & $registrar @arguments -AutoStart | Out-Null } catch { $failed = $true }
    if (!$failed) { throw 'Opt-in accepted a missing Startup directory' }
    Write-Output 'PASS: default Start menu only; opt-in Startup; managed copies and hidden shortcut; directory validation'
} finally {
    if (Test-Path -LiteralPath $testRoot) { Remove-Item -LiteralPath $testRoot -Recurse -Force }
}
