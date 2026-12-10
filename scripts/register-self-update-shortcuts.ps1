function Register-SelfUpdateShortcuts([string]$Root, [string]$Launcher, [string]$Primary, [string]$StartupDirectory) {
    $shell = New-Object -ComObject WScript.Shell
    $scriptPath = Join-Path $Root 'start-self-update-windows.ps1'
    $programs = Split-Path -Parent $Primary
    $directories = @($programs, $StartupDirectory) | Where-Object { $_ } | Select-Object -Unique
    $links = @($Primary)
    foreach ($directory in $directories) {
        foreach ($name in 'Fuzukue.lnk', 'Fuzukue Self Update.lnk') {
            $path = Join-Path $directory $name
            if ($path -eq $Primary -or !(Test-Path -LiteralPath $path -PathType Leaf)) { continue }
            $link = $shell.CreateShortcut($path)
            if ($link.TargetPath -eq $Launcher -or
                ((Split-Path -Leaf $link.TargetPath) -eq 'powershell.exe' -and
                 $link.Arguments -match [regex]::Escape('"' + $scriptPath + '"'))) {
                $links += $path
            }
        }
    }
    foreach ($path in $links) {
        $temporary = Join-Path (Split-Path -Parent $path) ('.fuzukue-' + [guid]::NewGuid() + '.lnk')
        try {
            $process = Start-Process -FilePath $Launcher -ArgumentList ('--write-shortcut "{0}"' -f $temporary) -Wait -PassThru
            if ($process.ExitCode -ne 0) { throw "Cannot write shortcut $path ($($process.ExitCode))." }
            if ([IO.File]::Exists($path)) {
                [IO.File]::Replace($temporary, $path, [NullString]::Value)
            } else {
                [IO.File]::Move($temporary, $path)
            }
        } finally {
            if ([IO.File]::Exists($temporary)) { [IO.File]::Delete($temporary) }
        }
    }
}
