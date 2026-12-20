$ErrorActionPreference = 'Stop'
$stage = Split-Path -Parent $env:FUZUKUE_VERIFIED_ARCHIVE
try {
    foreach ($id in @($env:FUZUKUE_GUI_PID, $env:FUZUKUE_WAIT_PID)) {
        $p = Get-Process -Id $id -ErrorAction SilentlyContinue
        if ($p -and !$p.WaitForExit(30000)) { throw 'Fuzukue is still running.' }
    }
    if (Test-Path -LiteralPath $env:FUZUKUE_UPDATE_OFF) { exit 0 }
    if ((Get-FileHash -LiteralPath $env:FUZUKUE_CURRENT -Algorithm SHA256).Hash -ne $env:FUZUKUE_INCUMBENT) {
        throw 'Installation has changed.'
    }
    & (Join-Path $stage 'apply.ps1') -NoPath -ShortcutDirectory ''
} finally {
    [IO.Directory]::Delete($stage, $true)
}
