param(
    [ValidateSet('Install', 'Remove')]
    [string]$Action = 'Install',
    [string]$Root = (Join-Path $env:LOCALAPPDATA 'Fuzukue-Dogfood'),
    [ValidateSet('codex', 'claude')]
    [string]$DeskAdapter = 'codex',
    [ValidatePattern('^[0-9A-Fa-f:.]+$')]
    [string]$RemoteUpdateAddress = '127.0.0.1',
    [ValidateRange(1024, 65535)]
    [int]$RemoteUpdatePort = 49965,
    [switch]$KeepToryo,
    [switch]$EnableGitWatch
)

$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath($Root)
$startup = [Environment]::GetFolderPath([Environment+SpecialFolder]::Startup)
if (!$startup) { throw 'Cannot locate the current user Startup folder.' }
$linkPath = Join-Path $startup 'Fuzukue Dogfood Server.lnk'
if ($Action -eq 'Remove') {
    if (Test-Path -LiteralPath $linkPath) { Remove-Item -LiteralPath $linkPath }
    Write-Output "Removed $linkPath"
    return
}

$supervisor = Join-Path $root 'dogfood-windows.ps1'
if (!(Test-Path -LiteralPath $supervisor -PathType Leaf)) { throw "Missing $supervisor" }
$powerShell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
if (!(Test-Path -LiteralPath $powerShell -PathType Leaf)) { throw "Missing $powerShell" }
# Windows filenames cannot contain a double quote, so each path can be quoted as one argument.
$arguments = '-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File "{0}" -Root "{1}" -NoClient -DeskAdapter {2} -RemoteUpdate -RemoteUpdateAddress {3} -RemoteUpdatePort {4}' -f
    $supervisor, $root, $DeskAdapter, $RemoteUpdateAddress, $RemoteUpdatePort
if ($KeepToryo) { $arguments += ' -KeepToryo' }
if ($EnableGitWatch) { $arguments += ' -EnableGitWatch' }
$shell = New-Object -ComObject WScript.Shell
$link = $shell.CreateShortcut($linkPath)
$link.TargetPath = $powerShell
$link.Arguments = $arguments
$link.WorkingDirectory = $root
$link.Description = 'Start the Fuzukue Dogfood server for this user'
$link.Save()
Write-Output "Installed $linkPath"
