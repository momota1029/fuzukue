# Automation should open the Start menu shortcut through the unelevated Explorer
# shell, so the supervisor and server run in the user's normal Windows session.
param(
    [switch]$InstallShortcut,
    [switch]$Tailscale,
    [string]$Root = (Join-Path $env:LOCALAPPDATA 'Fuzukue-Dogfood')
)

$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath($Root)
$port = 49964
$listenAddress = if ($Tailscale) { '100.94.101.24' } else { '127.0.0.1' }
$address = "${listenAddress}:$port"
$bin = Join-Path $root 'bin'
$clientExe = Join-Path $bin 'fuzukue-client.exe'
$serverExe = Join-Path $bin 'fuzukue-server.exe'
$updateInstall = Join-Path $root 'update-install'
$updateToryo = Join-Path $root 'update-bootstrap\toryo.exe'
$managed = Test-Path -LiteralPath (Join-Path $updateInstall 'state.json') -PathType Leaf
$supervisor = Join-Path $root 'dogfood-windows.ps1'
$launcher = Join-Path $root 'start-dogfood-windows.ps1'
$powerShell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
$logPath = Join-Path $root 'start-menu.log'
$sessionLock = Join-Path $root 'session.lock'
$stopPath = Join-Path $root 'stop-session'

function Write-LaunchLog([string]$Message) {
    Add-Content -LiteralPath $logPath -Value ('{0:o} {1}' -f [DateTime]::UtcNow, $Message)
}

function Open-Lock([string]$Path) {
    try {
        [IO.File]::Open($Path, 'OpenOrCreate', 'ReadWrite', 'None')
    } catch [IO.IOException] {
        if (($_.Exception.HResult -band 0xffff) -ne 32) { throw }
    }
}

function Invoke-Dogfood([hashtable]$Request) {
    $tcp = [Net.Sockets.TcpClient]::new()
    try {
        if (!$tcp.ConnectAsync($listenAddress, $port).Wait(1000)) {
            throw 'The Dogfood server did not accept the connection.'
        }
        $stream = $tcp.GetStream()
        $stream.ReadTimeout = 3000
        $stream.WriteTimeout = 3000
        $data = [Text.Encoding]::UTF8.GetBytes((ConvertTo-Json $Request -Compress) + [char]10)
        $stream.Write($data, 0, $data.Length)
        $reader = [IO.StreamReader]::new($stream)
        try { ConvertFrom-Json -InputObject $reader.ReadLine() }
        finally { $reader.Dispose() }
    } finally {
        $tcp.Dispose()
    }
}

function Get-ProcessImagePath([int]$ProcessId) {
    # Process.Path can be empty when an unelevated launcher inspects an elevated server.
    if (!('DogfoodProcessImage' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class DogfoodProcessImage {
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr OpenProcess(uint access, bool inherit, int processId);
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern bool QueryFullProcessImageName(IntPtr process, int flags, StringBuilder path, ref int size);
    [DllImport("kernel32.dll")]
    private static extern bool CloseHandle(IntPtr handle);

    public static string GetPath(int processId) {
        IntPtr process = OpenProcess(0x1000, false, processId);
        if (process == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error());
        try {
            var path = new StringBuilder(32768);
            int size = path.Capacity;
            if (!QueryFullProcessImageName(process, 0, path, ref size))
                throw new Win32Exception(Marshal.GetLastWin32Error());
            return path.ToString();
        } finally { CloseHandle(process); }
    }
}
'@
    }
    [DogfoodProcessImage]::GetPath($ProcessId)
}

function Get-ReadyServer {
    $listeners = @(Get-NetTCPConnection -LocalAddress $listenAddress -LocalPort $port -State Listen -ErrorAction SilentlyContinue)
    if (!$listeners.Count) { throw "Waiting for fuzukue-server on $address." }
    $server = Get-Process -Id $listeners[0].OwningProcess
    $expected = if ($managed) {
        $image = & $updateToryo update server-path $updateInstall
        if ($LASTEXITCODE -ne 0) { throw 'Cannot resolve the managed server executable.' }
        $image
    } else { $serverExe }
    if ((Get-ProcessImagePath $server.Id) -ne $expected) { throw "Port $port is owned by a different process (PID $($server.Id))." }

    $reply = Invoke-Dogfood @{ op = 'list_document_roots' }
    foreach ($hostId in 'dogfood-wsl', 'dogfood-windows') {
        if ($reply.type -ne 'document_roots' -or $hostId -notin $reply.roots.toryo_id) {
            throw "The Dogfood server has not configured $hostId."
        }
        $files = Invoke-Dogfood @{ op = 'list_files'; toryo_id = $hostId; relative_path = '' }
        if ($files.type -ne 'file_entries' -or $files.toryo_id -ne $hostId) {
            throw "The $hostId workspace did not respond to a file list request ($($files.type), $($files.code))."
        }
    }
    if ($server.HasExited -or (Test-Path -LiteralPath $stopPath)) {
        throw 'The Dogfood supervisor is stopping.'
    }
    $server
}

$clientLauncher = if ($managed) { $updateToryo } else { $clientExe }
foreach ($path in $supervisor, $clientLauncher) {
    if (!(Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing $path." }
}

if ($InstallShortcut) {
    if ($PSCommandPath -ne $launcher) { Copy-Item -LiteralPath $PSCommandPath -Destination $launcher }
    $programs = [Environment]::GetFolderPath([Environment+SpecialFolder]::Programs)
    $linkPath = Join-Path $programs 'Fuzukue Dogfood.lnk'
    $shell = New-Object -ComObject WScript.Shell
    $link = $shell.CreateShortcut($linkPath)
    $link.TargetPath = $powerShell
    $link.Arguments = '-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File "{0}" -Root "{1}"' -f $launcher, $root
    if ($Tailscale) { $link.Arguments += ' -Tailscale' }
    $link.WorkingDirectory = $root
    $managedIcon = Join-Path $root 'update-bootstrap\managed\fuzukue.ico'
    $icon = if ($managed -and (Test-Path -LiteralPath $managedIcon -PathType Leaf)) { $managedIcon } else { $clientExe }
    $link.IconLocation = "$icon,0"
    $link.Description = 'Open Fuzukue Dogfood'
    $link.Save()
    Write-Output $linkPath
    return
}

$launchLock = $null
try {
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    do {
        $launchLock = Open-Lock (Join-Path $root 'start-menu.lock')
        if (!$launchLock) { Start-Sleep -Milliseconds 250 }
    } until ($launchLock -or $deadline.Elapsed.TotalSeconds -ge 120)
    if (!$launchLock) { throw 'Another Start menu launch is still waiting for Dogfood.' }

    $started = $null
    $server = $null
    $lastProblem = 'Waiting for the Dogfood supervisor.'
    $deadline.Restart()
    do {
        $available = Open-Lock $sessionLock
        if ($available) {
            $available.Dispose()
            if (!$started) {
                $arguments = '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "{0}" -Root "{1}" -EnableGitWatch -DeskAdapter claude' -f $supervisor, $root
                if ($Tailscale) { $arguments += ' -Tailscale' }
                if (!$managed) { $arguments += ' -NoClient' }
                $started = Start-Process $powerShell -ArgumentList $arguments -WorkingDirectory $root -WindowStyle Hidden -PassThru -RedirectStandardOutput (Join-Path $root 'start-menu-supervisor.log') -RedirectStandardError (Join-Path $root 'start-menu-supervisor.err')
                Write-LaunchLog "Requested Dogfood supervisor PID $($started.Id)."
            } elseif ($started.HasExited) {
                throw "The Dogfood supervisor exited ($($started.ExitCode)). See start-menu-supervisor.err."
            }
        } elseif (!(Test-Path -LiteralPath $stopPath) -and
                  !(Test-Path -LiteralPath (Join-Path $root 'drain-server'))) {
            try { $server = Get-ReadyServer }
            catch { $lastProblem = $_.Exception.Message }
            if ($server) { break }
        }
        Start-Sleep -Milliseconds 500
    } while ($deadline.Elapsed.TotalSeconds -lt 120)
    if (!$server) { throw "Dogfood did not become ready. $lastProblem" }

    $mode = if ($started) { 'Started' } else { 'Reused' }
    Write-LaunchLog "$mode fuzukue-server PID $($server.Id); both Toryo workspaces listed."
    if (!$managed) {
        $client = Start-Process $clientLauncher -ArgumentList $address -WorkingDirectory $root -PassThru
        Write-LaunchLog "Started the client launcher (PID $($client.Id))."
    }
} catch {
    Write-LaunchLog "Launch failed. $($_.Exception.Message)"
    Add-Type -AssemblyName System.Windows.Forms
    $null = [Windows.Forms.MessageBox]::Show("$($_.Exception.Message)" + [Environment]::NewLine + $logPath, 'Fuzukue Dogfood')
    exit 1
} finally {
    if ($launchLock) { $launchLock.Dispose() }
}
