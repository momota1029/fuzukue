[CmdletBinding(SupportsShouldProcess)]
param(
    [Parameter(Mandatory)][string]$ReceiverExe,
    [Parameter(Mandatory)][ValidatePattern('^[0-9A-Fa-f]{64}$')][string]$ReceiverSha256,
    [Parameter(Mandatory)][string]$User,
    [Parameter(Mandatory)][string]$Root,
    [Parameter(Mandatory)][ValidatePattern('^100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\.[0-9]{1,3}\.[0-9]{1,3}:[0-9]{1,5}$')][string]$ReceiverEndpoint,
    [Parameter(Mandatory)][ValidatePattern('^[A-Za-z0-9-]{1,128}$')][string]$ReceiverNode,
    [Parameter(Mandatory)][ValidatePattern('^[A-Za-z0-9-]{1,128}$')][string]$SenderNode,
    [Parameter(Mandatory)][ValidatePattern('^[^"\s]{1,256}$')][string]$SenderLogin,
    [string]$TaskName = 'Fuzukue remote client'
)

$ErrorActionPreference = 'Stop'
$identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
if ($identity.Name -ine $User) {
    throw 'Run provisioning under the Windows account that will receive and run the client.'
}
if (-not [System.IO.Path]::IsPathRooted($Root) -or $Root.StartsWith('\')) {
    throw 'Root must be a local absolute Windows path.'
}

$exe = Get-Item -LiteralPath $ReceiverExe
if ($exe.PSIsContainer -or ($exe.Attributes -band [System.IO.FileAttributes]::ReparsePoint)) {
    throw 'ReceiverExe must be a regular file.'
}
if ((Get-FileHash -LiteralPath $exe.FullName -Algorithm SHA256).Hash -ine $ReceiverSha256) {
    throw 'Receiver binary SHA-256 does not match the trusted deployment artifact.'
}
$localRoot = [System.IO.Path]::GetFullPath($Root)
if ($localRoot -notmatch '^[A-Za-z]:\\.+$') {
    throw 'Root must be a dedicated directory on a local Windows drive.'
}
function Quote-TaskArgument([string]$Value) {
    if ($Value -match '["\x00-\x1f]') {
        throw 'Invalid task argument.'
    }
    # Escape trailing backslashes before the closing Windows command-line quote.
    return '"' + ($Value -replace '(\\+)$', '$1$1') + '"'
}

$arguments = (@('--interactive', $localRoot, $ReceiverEndpoint, $ReceiverNode, $SenderNode, $SenderLogin) |
    ForEach-Object { Quote-TaskArgument $_ }) -join ' '
$action = New-ScheduledTaskAction -Execute $exe.FullName -Argument $arguments -WorkingDirectory $exe.DirectoryName
$principal = New-ScheduledTaskPrincipal -UserId $identity.Name -LogonType Interactive -RunLevel Limited
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $identity.Name
$settings = New-ScheduledTaskSettingsSet -MultipleInstances IgnoreNew -ExecutionTimeLimit ([TimeSpan]::Zero) `
    -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)

if ($PSCmdlet.ShouldProcess($identity.Name, "Register task '$TaskName'")) {
    Register-ScheduledTask -TaskName $TaskName -Action $action -Principal $principal -Trigger $trigger -Settings $settings -Force | Out-Null
    $interactiveShell = Get-CimInstance Win32_Process -Filter "Name = 'explorer.exe' AND SessionId > 0" |
        Where-Object {
            (Invoke-CimMethod -InputObject $_ -MethodName GetOwnerSid).Sid -eq $identity.User.Value
        } | Select-Object -First 1
    if ($interactiveShell) {
        Start-ScheduledTask -TaskName $TaskName
    } else {
        Write-Output 'Receiver task registered. It will start at the next interactive logon.'
    }
}
