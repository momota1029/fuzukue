$ErrorActionPreference = 'Stop'
$stage = $PSScriptRoot
$job = Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $stage 'job.json') | ConvertFrom-Json
try {
    foreach ($role in 'gui', 'supervisor') {
        $id = $job.$role
        $p = Get-Process -Id $id -ErrorAction SilentlyContinue
        if ($p -and !$p.WaitForExit(30000)) { throw "Fuzukue is still running ($role, PID $id)." }
    }
    if (Test-Path -LiteralPath $job.off) { return }
    if ((Get-FileHash -LiteralPath $job.current -Algorithm SHA256).Hash -ne $job.incumbent) {
        throw 'Installation has changed.'
    }
    $env:FUZUKUE_VERIFIED_ARCHIVE = Join-Path $stage 'payload'
    & (Join-Path $stage 'apply.ps1') -NoPath -ShortcutDirectory '' *>&1 |
        Out-File -LiteralPath $job.log -Encoding utf8
} catch {
    $_ | Out-File -LiteralPath $job.log -Append -Encoding utf8
    exit 1
} finally {
    foreach ($name in 'payload', 'apply.ps1', 'job.json', 'wait.ps1') {
        [IO.File]::Delete((Join-Path $stage $name))
    }
    [IO.Directory]::Delete($stage)
}
