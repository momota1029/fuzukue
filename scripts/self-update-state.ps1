function Resolve-SelfUpdateRoot {
    $current = Join-Path $env:LOCALAPPDATA 'fuzukue'
    $alternate = Join-Path $env:LOCALAPPDATA 'fuzukue-v2'
    if (!(Test-Path -LiteralPath (Join-Path $current 'self-update.json')) -and
        (Test-Path -LiteralPath (Join-Path $alternate 'bootstrap-v2') -PathType Leaf)) {
        return $alternate
    }
    $previous = Join-Path $env:LOCALAPPDATA 'Fuzukue-SelfUpdate'
    if (!(Test-Path -LiteralPath (Join-Path $current 'self-update.json') -PathType Leaf) -and (Test-Path -LiteralPath $previous -PathType Container)) {
        Write-Warning "Using $previous. Run scripts/migrate-state-root.ps1 with Fuzukue closed."
        return $previous
    }
    return $current
}

function Resolve-SelfUpdateWslState([string]$Distro, [string]$User) {
    $parent = "/home/$User/.local/state"
    & wsl.exe --distribution $Distro --user $User --exec /usr/bin/test -f "$parent/fuzukue/.self-update-state"
    if ($LASTEXITCODE -eq 1) {
        & wsl.exe --distribution $Distro --user $User --exec /usr/bin/test -f "$parent/fuzukue-v2/.self-update-state"
        if ($LASTEXITCODE -eq 0) { return "$parent/fuzukue-v2" }
        & wsl.exe --distribution $Distro --user $User --exec /usr/bin/test -d "$parent/fuzukue-self-update"
        if ($LASTEXITCODE -eq 0) {
            Write-Warning "Using $parent/fuzukue-self-update. Run scripts/migrate-state-root.sh with Fuzukue closed."
            return "$parent/fuzukue-self-update"
        }
    }
    return "$parent/fuzukue"
}
