param(
    [Parameter(Mandatory = $true)]
    [string]$Bootstrap,
    [string]$Root = (Join-Path $env:LOCALAPPDATA 'Fuzukue-Dogfood'),
    [string]$StartupDirectory = [Environment]::GetFolderPath([Environment+SpecialFolder]::Startup),
    [string]$ProgramsDirectory = [Environment]::GetFolderPath([Environment+SpecialFolder]::Programs)
)

$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath($Root)
if (!(Test-Path -LiteralPath (Join-Path $root 'update-install\state.json') -PathType Leaf)) {
    throw "Missing managed Fuzukue installation in $root."
}
foreach ($directory in $StartupDirectory, $ProgramsDirectory) {
    if (!$directory -or !(Test-Path -LiteralPath $directory -PathType Container)) {
        throw "Missing shortcut directory: $directory"
    }
}

$powerShell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
$bootstrapDirectory = Join-Path $root 'update-bootstrap\managed'
$null = New-Item -ItemType Directory -Force -Path $bootstrapDirectory
Copy-Item -LiteralPath $Bootstrap -Destination (Join-Path $bootstrapDirectory 'toryo.exe')
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'dogfood-windows.ps1') -Destination (Join-Path $root 'managed-dogfood-windows.ps1')

$command = '& .\update-bootstrap\managed\toryo.exe update start-windows .\update-install .\managed-dogfood-windows.ps1 -Root $PWD.Path -Tailscale *>> .\fuzukue-launch.log'
$encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($command))
$shell = New-Object -ComObject WScript.Shell
foreach ($directory in $StartupDirectory, $ProgramsDirectory) {
    $path = Join-Path $directory 'Fuzukue.lnk'
    $link = $shell.CreateShortcut($path)
    $link.TargetPath = $powerShell
    $link.Arguments = "-NoProfile -NonInteractive -WindowStyle Hidden -EncodedCommand $encoded"
    $link.WorkingDirectory = $root
    $link.Description = 'Open Fuzukue'
    $link.Save()
    Write-Output $path
}
