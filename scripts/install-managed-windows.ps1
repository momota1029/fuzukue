param(
    [string]$Bootstrap = (Join-Path $PSScriptRoot 'toryo.exe'),
    [string]$Root = (Join-Path $env:LOCALAPPDATA 'fuzukue'),
    [string]$StartupDirectory = [Environment]::GetFolderPath([Environment+SpecialFolder]::Startup),
    [string]$ProgramsDirectory = [Environment]::GetFolderPath([Environment+SpecialFolder]::Programs),
    [switch]$AutoStart,
    [string]$TrustedPublicKey = (Join-Path $PSScriptRoot 'trusted-public-key')
)

$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath($Root)
$bootstrapPath = (Resolve-Path -LiteralPath $Bootstrap).ProviderPath
$install = Join-Path $root 'update-install'
if (!(Test-Path -LiteralPath (Join-Path $install 'state.json') -PathType Leaf)) {
    if (!(Test-Path -LiteralPath $TrustedPublicKey -PathType Leaf)) {
        throw 'The installer is missing its release verification key.'
    }
    & $bootstrapPath update init $install (Resolve-Path -LiteralPath $TrustedPublicKey).ProviderPath
    if ($LASTEXITCODE) { throw 'Could not initialize the signed Fuzukue release.' }
}
$launcherSource = Join-Path (Split-Path -Parent $bootstrapPath) 'fuzukue-launcher.exe'
$iconSource = Join-Path $PSScriptRoot 'fuzukue.ico'
if (!(Test-Path -LiteralPath $iconSource -PathType Leaf)) {
    $iconSource = Join-Path $PSScriptRoot '..\crates\fuzukue\assets\app-icon\windows\fuzukue.ico'
}
$supervisor = Join-Path $PSScriptRoot 'dogfood-windows.ps1'
foreach ($source in $bootstrapPath, $launcherSource, $iconSource, $supervisor) {
    if (!(Test-Path -LiteralPath $source -PathType Leaf)) {
        throw "Missing enrollment file: $source"
    }
}

$shortcutDirectories = @($ProgramsDirectory)
if ($AutoStart) { $shortcutDirectories += $StartupDirectory }
foreach ($directory in $shortcutDirectories) {
    if (!$directory -or !(Test-Path -LiteralPath $directory -PathType Container)) {
        throw "Missing shortcut directory: $directory"
    }
}

$bootstrapDirectory = Join-Path $root 'update-bootstrap\managed'
$launcherPath = Join-Path $bootstrapDirectory 'fuzukue-launcher.exe'
$iconPath = Join-Path $bootstrapDirectory 'fuzukue.ico'
$null = New-Item -ItemType Directory -Force -Path $bootstrapDirectory
Copy-Item -LiteralPath $bootstrapPath -Destination (Join-Path $bootstrapDirectory 'toryo.exe')
Copy-Item -LiteralPath $launcherSource -Destination $launcherPath
Copy-Item -LiteralPath $iconSource -Destination $iconPath
Copy-Item -LiteralPath $supervisor -Destination (Join-Path $root 'managed-dogfood-windows.ps1')
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'self-update-state.ps1') -Destination $root

$shell = New-Object -ComObject WScript.Shell
if (!$AutoStart -and $StartupDirectory) {
    $startupPath = Join-Path $StartupDirectory 'Fuzukue.lnk'
    if (Test-Path -LiteralPath $startupPath -PathType Leaf) {
        $startupLink = $shell.CreateShortcut($startupPath)
        $scriptHost = Join-Path $env:SystemRoot 'System32\wscript.exe'
        $legacyLauncher = '"' + (Join-Path $bootstrapDirectory 'launch.js') + '"'
        $legacyTarget = ($startupLink.TargetPath -eq $scriptHost) -and
            ($startupLink.Arguments -match [regex]::Escape($legacyLauncher))
        # Refresh an existing opt-in for this installation.
        if ($startupLink.WorkingDirectory -eq $root -and ($legacyTarget -or $startupLink.TargetPath -eq $launcherPath)) {
            $shortcutDirectories += $StartupDirectory
        }
    }
}

foreach ($directory in $shortcutDirectories) {
    $path = Join-Path $directory 'Fuzukue.lnk'
    $link = $shell.CreateShortcut($path)
    $link.TargetPath = $launcherPath
    $link.Arguments = ''
    $link.WorkingDirectory = $root
    $link.IconLocation = "$iconPath,0"
    $link.Description = 'Open Fuzukue'
    $link.Save()
    Write-Output $path
}
