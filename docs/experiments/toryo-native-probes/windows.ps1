param(
    [switch] $CheckStandardUser,
    [switch] $RequireStandardUser
)

$ErrorActionPreference = 'Stop'
if ($CheckStandardUser -and $RequireStandardUser) {
    throw 'Choose a disposable standard-user sign-in or the current standard-user session'
}
if ($CheckStandardUser -and ($env:GITHUB_ACTIONS -ne 'true' -or
        $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows')) {
    throw 'The disposable account check is restricted to GitHub-hosted Windows runners'
}
$workBase = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { $env:LOCALAPPDATA }
$root = Join-Path $workBase ("toryo-probe-" + [guid]::NewGuid())
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vs) { throw 'Preinstalled Visual C++ tools were not found' }
$vcvars = Join-Path $vs 'VC\Auxiliary\Build\vcvars64.bat'
$system = [Environment]::SystemDirectory
$adminRoot = Join-Path $root ("host-" + [guid]::NewGuid())
$userRoot = Join-Path $root ("user-" + [guid]::NewGuid())
$probe = Join-Path $root 'probe.exe'
$log = Join-Path $userRoot 'standard-user.log'
$account = $null

function Grant-Access($path, $grant) {
    & "$system\icacls.exe" $path /grant $grant | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "Fixture ACL setup failed ($LASTEXITCODE)" }
}

function Invoke-StandardUserProbe {
    # Prevent inherited PowerShell tracing from exposing the generated password.
    Set-PSDebug -Trace 0
    # The hosted VM is disposable. Use a fresh local account and a loaded interactive logon.
    $name = 'toryo' + [guid]::NewGuid().ToString('N').Substring(0, 14)
    $password = ConvertTo-SecureString ("aB1!" + [guid]::NewGuid().ToString('N')) -AsPlainText -Force
    $script:account = New-LocalUser -Name $name -Password $password
    $users = Get-LocalGroup -SID 'S-1-5-32-545'
    $sid = $account.SID.Value
    if (-not (Get-LocalGroupMember -Group $users.Name | Where-Object { $_.SID.Value -eq $sid })) {
        Add-LocalGroupMember -Group $users.Name -Member $account
    }
    New-Item -ItemType Directory -Path $userRoot | Out-Null
    Grant-Access $root ("*{0}:RX" -f $sid)
    Grant-Access $userRoot ("*{0}:(OI)(CI)F" -f $sid)
    # The new user needs WRITE_DAC on both binaries to grant its AppContainer RX.
    Copy-Item -LiteralPath $probe,(Join-Path $root 'launch.exe') -Destination $userRoot

    $start = [Diagnostics.ProcessStartInfo]@{
        FileName = Join-Path $userRoot 'probe.exe'
        Arguments = 'probe "{0}" "{1}" "{2}"' -f $userRoot,$sid,$log
        WorkingDirectory = $userRoot
        UseShellExecute = $false
        UserName = $name
        Domain = '.'
        Password = $password
        LoadUserProfile = $true
    }
    $process = [Diagnostics.Process]::Start($start)
    try {
        $exited = $process.WaitForExit(90000)
        if (-not $exited) {
            $process.Kill()
            $process.WaitForExit()
        }
        if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log | Out-Host }
        if (-not $exited) { throw 'Standard-user probe timed out' }
        return $process.ExitCode
    } finally {
        $process.Dispose()
    }
}

New-Item -ItemType Directory -Path $root,$adminRoot | Out-Null
Push-Location $root
try {
    [Environment]::OSVersion.VersionString
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'windows.cpp'),(Join-Path $PSScriptRoot 'windows-launch.cpp') -Destination $root
    $compilerArgs = '/d /s /c ""{0}" && cl /nologo /W4 /std:c++17 /EHsc /MT windows.cpp /Fe:probe.exe && cl /nologo /W4 /GS- /Zl windows-launch.cpp /Fe:launch.exe /link /ENTRY:probe_entry /SUBSYSTEM:CONSOLE /NODEFAULTLIB kernel32.lib advapi32.lib"' -f $vcvars
    $compiler = [Diagnostics.Process]::Start([Diagnostics.ProcessStartInfo]@{
        FileName = "$system\cmd.exe"
        Arguments = $compilerArgs
        WorkingDirectory = $root
        UseShellExecute = $false
    })
    $compiler.WaitForExit()
    if ($compiler.ExitCode -ne 0) { throw "MSVC failed ($($compiler.ExitCode))" }

    $PSNativeCommandUseErrorActionPreference = $false
    $hostArgs = @('probe', $adminRoot)
    if ($RequireStandardUser) {
        Write-Host 'probe_context=current_standard_user'
        $currentLog = Join-Path $adminRoot 'standard-user.log'
        $hostArgs += @([Security.Principal.WindowsIdentity]::GetCurrent().User.Value, $currentLog)
    } else {
        Write-Host 'probe_context=host'
    }
    & $probe @hostArgs
    $hostExit = $LASTEXITCODE
    if ($RequireStandardUser -and (Test-Path -LiteralPath $currentLog)) {
        Get-Content -LiteralPath $currentLog
    }
    $userExit = 0
    if ($CheckStandardUser) {
        $principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
        if ($principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
            Write-Host 'probe_context=standard_user'
            $userExit = Invoke-StandardUserProbe
        } else {
            throw 'The hosted standard-user check requires an elevated launcher to create the disposable account'
        }
    }
    if ($hostExit -ne 0 -or $userExit -ne 0) {
        throw "Isolation probe failed (host=$hostExit standard_user=$userExit)"
    }
} finally {
    Pop-Location
    try {
        if ($account) {
            $sid = $account.SID.Value
            try {
                # Profile unload can lag process exit. Delete the profile before the account.
                for ($attempt = 0; $attempt -lt 20; $attempt++) {
                    $profile = Get-CimInstance -ClassName Win32_UserProfile -Filter "SID='$sid'"
                    if (-not $profile -or -not $profile.Loaded) { break }
                    Start-Sleep -Milliseconds 250
                }
                if ($profile) { Remove-CimInstance -InputObject $profile }
            } finally {
                Remove-LocalUser -SID $account.SID
            }
        }
    } finally {
        Remove-Item -LiteralPath $root -Recurse -Force
    }
}
