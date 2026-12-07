param(
    [Parameter(Mandatory = $true)]
    [string]$Bootstrap,
    [string]$Root = (Join-Path $env:LOCALAPPDATA 'Fuzukue-Dogfood'),
    [string]$StartupDirectory = [Environment]::GetFolderPath([Environment+SpecialFolder]::Startup),
    [string]$ProgramsDirectory = [Environment]::GetFolderPath([Environment+SpecialFolder]::Programs),
    [switch]$AutoStart
)

$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath($Root)
if (!(Test-Path -LiteralPath (Join-Path $root 'update-install\state.json') -PathType Leaf)) {
    throw "Missing managed Fuzukue installation in $root."
}
$shortcutDirectories = @($ProgramsDirectory)
if ($AutoStart) { $shortcutDirectories += $StartupDirectory }
foreach ($directory in $shortcutDirectories) {
    if (!$directory -or !(Test-Path -LiteralPath $directory -PathType Container)) {
        throw "Missing shortcut directory: $directory"
    }
}

$bootstrapDirectory = Join-Path $root 'update-bootstrap\managed'
$null = New-Item -ItemType Directory -Force -Path $bootstrapDirectory
Copy-Item -LiteralPath $Bootstrap -Destination (Join-Path $bootstrapDirectory 'toryo.exe')
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'dogfood-windows.ps1') -Destination (Join-Path $root 'managed-dogfood-windows.ps1')

$command = '& .\update-bootstrap\managed\toryo.exe update start-windows .\update-install .\managed-dogfood-windows.ps1 -Root $PWD.Path -Tailscale *>> .\fuzukue-launch.log'
$encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($command))
$launcher = Join-Path $bootstrapDirectory 'launch.js'
$scriptHost = Join-Path $env:SystemRoot 'System32\wscript.exe'
# Explorer starts a GUI host, which launches PowerShell hidden from its first frame.
Set-Content -LiteralPath $launcher -Encoding Ascii -Value @'
var shell = new ActiveXObject("WScript.Shell");
var powerShell = shell.ExpandEnvironmentStrings("%SystemRoot%\\System32\\WindowsPowerShell\\v1.0\\powershell.exe");
shell.Run('"' + powerShell + '" -NoProfile -NonInteractive -WindowStyle Hidden -EncodedCommand ' + WScript.Arguments(0), 0, false);
'@
$shell = New-Object -ComObject WScript.Shell
foreach ($directory in $shortcutDirectories) {
    $path = Join-Path $directory 'Fuzukue.lnk'
    $link = $shell.CreateShortcut($path)
    $link.TargetPath = $scriptHost
    $link.Arguments = '//B //NoLogo "{0}" "{1}"' -f $launcher, $encoded
    $link.WorkingDirectory = $root
    $link.Description = 'Open Fuzukue'
    $link.Save()
    Write-Output $path
}
