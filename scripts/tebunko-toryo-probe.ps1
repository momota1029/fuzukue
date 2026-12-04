param(
    [Parameter(Mandatory=$true)][string]$Server,
    [Parameter(Mandatory=$true)][string]$Socket,
    [Parameter(Mandatory=$true)][string]$OwnerKeyFile
)
$ErrorActionPreference = 'Stop'
# Process.StandardInput uses Console.InputEncoding on Windows PowerShell 5.1.
# Its default UTF-8 preamble would precede even writes to BaseStream.
[Console]::InputEncoding = New-Object System.Text.UTF8Encoding($false)

# Read the key into memory through WSL; do not put it in arguments or output.
$key = (& wsl.exe --exec /bin/cat $OwnerKeyFile | Out-String).Trim()
if ($LASTEXITCODE -ne 0 -or !$key) { throw 'Could not read owner key' }

function Read-Frame($Reader) {
    $pending = $Reader.ReadLineAsync()
    if (!$pending.Wait(15000)) { throw 'Timed out waiting for Toryo' }
    if ($null -eq $pending.Result) { throw 'Bridge closed before a response' }
    return $pending.Result | ConvertFrom-Json
}

function Invoke-Probe([string]$Credential, [string]$Expected) {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = 'wsl.exe'
    $info.Arguments = "--exec `"$Server`" --bridge `"$Socket`""
    $info.UseShellExecute = $false
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $process = [System.Diagnostics.Process]::Start($info)
    try {
        $greeting = Read-Frame $process.StandardOutput
        if ($greeting.type -ne 'authenticated') { throw 'Missing local peer greeting' }
        $request = @{
            op = 'owner_command'
            owner_key = $Credential
            command = @{ op = 'get_workspace'; workspace = 'probe-missing-workspace' }
        } | ConvertTo-Json -Compress
        $bytes = [System.Text.Encoding]::UTF8.GetBytes($request + "`n")
        $process.StandardInput.BaseStream.Write($bytes, 0, $bytes.Length)
        $process.StandardInput.BaseStream.Flush()
        $reply = Read-Frame $process.StandardOutput
        if ($reply.type -ne 'error' -or $reply.value -ne $Expected) {
            $kind = if ($reply.type -eq 'error' -and $reply.value -in @('InvalidInput','NotFound','Forbidden','Unavailable')) { $reply.value } else { 'other' }
            throw "Unexpected server response for $Expected (category: $kind)"
        }
        if (!$process.WaitForExit(15000) -or $process.ExitCode -ne 0) {
            throw 'Bridge did not exit successfully'
        }
    } finally {
        if (!$process.HasExited) { $process.Kill() }
        $process.Dispose()
    }
}

Invoke-Probe $key 'NotFound'
Invoke-Probe 'invalid-probe-key' 'Forbidden'
Write-Output 'Windows-to-WSL Toryo probe: valid key accepted (NotFound); invalid key rejected (Forbidden)'
