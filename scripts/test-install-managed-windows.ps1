$ErrorActionPreference = 'Stop'
$testRoot = Join-Path ([IO.Path]::GetTempPath()) ("fuzukue enrollment test " + [Guid]::NewGuid())
try {
    $root = Join-Path $testRoot 'install'
    $programs = Join-Path $testRoot 'Programs'
    $startup = Join-Path $testRoot 'Startup'
    $state = Join-Path $root 'update-install'
    $kit = Join-Path $testRoot 'enrollment'
    $null = New-Item -ItemType Directory -Force -Path $state, $programs, $startup, $kit
    Set-Content -LiteralPath (Join-Path $state 'state.json') -Value '{}'
    Set-Content -LiteralPath (Join-Path $kit 'toryo.exe') -Value 'test bootstrap'
    Set-Content -LiteralPath (Join-Path $kit 'fuzukue-launcher.exe') -Value 'test launcher'
    $sourceIcon = Join-Path $PSScriptRoot '..\crates\fuzukue\assets\app-icon\windows\fuzukue.ico'
    Copy-Item -LiteralPath $sourceIcon -Destination $kit
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'dogfood-windows.ps1') -Destination $kit
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'install-managed-windows.ps1') -Destination $kit
    $registrar = Join-Path $kit 'install-managed-windows.ps1'
    $arguments = @{
        Root = $root
        ProgramsDirectory = $programs
        StartupDirectory = $startup
    }
    $managed = Join-Path $root 'update-bootstrap\managed'
    $launcher = Join-Path $managed 'fuzukue-launcher.exe'
    $icon = Join-Path $managed 'fuzukue.ico'
    $programLink = Join-Path $programs 'Fuzukue.lnk'
    $startupLink = Join-Path $startup 'Fuzukue.lnk'
    $shell = New-Object -ComObject WScript.Shell

    function Assert-ManagedShortcut([string]$Path) {
        if (!(Test-Path -LiteralPath $Path -PathType Leaf)) { throw "Shortcut missing: $Path" }
        $link = $shell.CreateShortcut($Path)
        if ($link.TargetPath -ne $launcher -or $link.WorkingDirectory -ne $root -or $link.Arguments) {
            throw "Shortcut does not start the managed launcher: $Path"
        }
        if ($link.IconLocation -notmatch ('^{0},\s*0$' -f [regex]::Escape($icon))) {
            throw "Shortcut does not use the installed ICO: $($link.IconLocation)"
        }
    }

    & $registrar @arguments | Out-Null
    Assert-ManagedShortcut $programLink
    if (Test-Path -LiteralPath $startupLink) { throw 'Default enrollment enabled autostart' }
    if (!(Test-Path -LiteralPath (Join-Path $managed 'toryo.exe'))) { throw 'Bootstrap missing' }
    if (!(Test-Path -LiteralPath $launcher)) { throw 'Managed launcher missing' }
    if (!(Test-Path -LiteralPath (Join-Path $root 'managed-dogfood-windows.ps1'))) { throw 'Fallback supervisor missing' }
    if ((Get-FileHash -LiteralPath $icon).Hash -ne (Get-FileHash -LiteralPath $sourceIcon).Hash) {
        throw 'Installed ICO differs from the canonical ICO'
    }

    & $registrar @arguments -AutoStart | Out-Null
    Assert-ManagedShortcut $startupLink

    # Simulate re-enrolling an install whose existing links still point to wscript.exe.
    $oldHost = Join-Path $env:SystemRoot 'System32\wscript.exe'
    foreach ($path in $programLink, $startupLink) {
        $link = $shell.CreateShortcut($path)
        $link.TargetPath = $oldHost
        $link.Arguments = '//B //NoLogo "{0}" "old-encoded-command"' -f (Join-Path $managed 'launch.js')
        $link.WorkingDirectory = $root
        $link.IconLocation = "$oldHost,0"
        $link.Save()
    }
    & $registrar @arguments | Out-Null
    Assert-ManagedShortcut $programLink
    Assert-ManagedShortcut $startupLink

    # A Startup shortcut belonging to a different install must survive enrollment.
    $other = $shell.CreateShortcut($startupLink)
    $other.TargetPath = $oldHost
    $other.WorkingDirectory = $testRoot
    $other.Save()
    & $registrar @arguments | Out-Null
    if ($shell.CreateShortcut($startupLink).TargetPath -ne $oldHost) {
        throw 'Default enrollment replaced the Startup shortcut for another installation'
    }

    $arguments.StartupDirectory = Join-Path $testRoot 'missing'
    & $registrar @arguments | Out-Null
    $failed = $false
    try { & $registrar @arguments -AutoStart | Out-Null } catch { $failed = $true }
    if (!$failed) { throw 'Opt-in accepted a missing Startup directory' }
    Write-Output 'PASS: enrollment inputs, default and opt-in shortcuts, ICO, legacy shortcut migration, directory validation'
} finally {
    if (Test-Path -LiteralPath $testRoot) { Remove-Item -LiteralPath $testRoot -Recurse -Force }
}
