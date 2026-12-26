$ErrorActionPreference = 'Stop'
$stage = $PSScriptRoot
try {
    $job = Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $stage 'job.json') | ConvertFrom-Json
    # All cooperating windows and launchers share one shutdown deadline.
    $timer = [Diagnostics.Stopwatch]::StartNew()
    foreach ($id in @($job.gui, $job.supervisor) + $job.other_pids) {
        if ($id -le 0 -or $id -gt [int]::MaxValue) { throw 'Invalid update PID.' }
        try { $p = [Diagnostics.Process]::GetProcessById($id) }
        catch [ArgumentException] { continue } # Already exited
        try {
            $remaining = [Math]::Max(0, 30000 - [int]$timer.ElapsedMilliseconds)
            if (!$p.WaitForExit($remaining)) { throw "Fuzukue is still running (PID $id)." }
        } finally {
            $p.Dispose()
        }
    }
    if (Test-Path -LiteralPath $job.off) { return }
    if ((Get-FileHash -LiteralPath $job.current -Algorithm SHA256).Hash -ne $job.incumbent) {
        throw 'Installation has changed.'
    }
    $env:FUZUKUE_VERIFIED_ARCHIVE = Join-Path $stage 'payload'
    & (Join-Path $stage 'apply.ps1') -NoPath -ShortcutDirectory '' *>&1 |
        Out-File -LiteralPath $job.log -Encoding utf8
} catch {
    if ($job.log) { $_ | Out-File -LiteralPath $job.log -Append -Encoding utf8 }
    exit 1
} finally {
    foreach ($name in 'payload', 'apply.ps1', 'job.json', 'wait.ps1') {
        [IO.File]::Delete((Join-Path $stage $name))
    }
    [IO.Directory]::Delete($stage)
}
