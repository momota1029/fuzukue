# No shortcut, WSL process, enrollment or network access. Fake Cargo and relay.
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ("dev-launch-test-" + [guid]::NewGuid())
$null = New-Item -ItemType Directory -Path $root
$utf8 = New-Object Text.UTF8Encoding($false)
Push-Location $root
try {
    $test = @'
use std::io::Read;
#[link(name = "kernel32")]
extern "system" { fn GetConsoleWindow() -> isize; }
#[link(name = "user32")]
extern "system" { fn IsWindowVisible(hwnd: isize) -> i32; }
fn main() {
    assert_eq!(unsafe { IsWindowVisible(GetConsoleWindow()) }, 0);
    if std::env::args().nth(1).as_deref() == Some("fixture-startup") {
        assert_eq!(std::env::var("WSLENV").unwrap(), "LOCALAPPDATA/u");
        std::fs::write("started", "hidden").unwrap();
        return;
    }
    let mut data = String::new();
    std::io::stdin().read_to_string(&mut data).unwrap();
    assert_eq!(data.trim_start_matches('\u{feff}'), "fixture");
    println!("{}", std::env::args().skip(1).collect::<Vec<_>>().join(" "));
}
'@
    [IO.File]::WriteAllText("$root\fixture.rs", $test, $utf8)
    [IO.File]::WriteAllText("$root\entry.txt", "fixture-startup", $utf8)
    [IO.File]::WriteAllText("$root\cargo.txt", "$root\fixture.exe", $utf8)
    Copy-Item -LiteralPath "$PSScriptRoot\dev-launcher.rs" -Destination launcher.rs
    & rustc.exe --edition=2021 fixture.rs
    if ($LASTEXITCODE) { throw 'Could not build fixture' }
    & rustc.exe --edition=2021 launcher.rs
    if ($LASTEXITCODE) { throw 'Could not build launcher' }
    $pe = [IO.File]::ReadAllBytes("$root\launcher.exe")
    $opt = [BitConverter]::ToInt32($pe, 60) + 24
    if ([BitConverter]::ToInt16($pe, $opt + 68) -ne 2) { throw 'Expected a GUI executable' }
    $id = 'a' * 32
    $null = New-Item -ItemType Directory -Path "$root\$id", "$root\control-test", "$root\System32"
    Copy-Item fixture.exe "$root\System32\wsl.exe"
    Copy-Item fixture.exe "$root\control-test\$id-fuzukue-dev-relay.exe"
    function Test-LauncherProcess($directory, $arguments, $expected) {
        $info = New-Object Diagnostics.ProcessStartInfo
        $info.FileName = "$root\launcher.exe"
        $info.Arguments = $arguments
        $info.WorkingDirectory = "$root\$directory"
        $info.UseShellExecute = $false
        $info.RedirectStandardInput = $true
        $info.RedirectStandardOutput = $true
        if ($arguments -eq 'fixture-startup') { $info.EnvironmentVariables['SystemRoot'] = $root }
        $proc = [Diagnostics.Process]::Start($info)
        try {
            $proc.StandardInput.Write('fixture')
            $proc.StandardInput.Close()
            if (!$proc.WaitForExit(10000)) { $proc.Kill(); throw 'Timed out' }
            $output = $proc.StandardOutput.ReadToEnd().Trim()
            if ($null -eq $expected) {
                if ($proc.ExitCode -eq 0) { throw "Unexpected command accepted" }
            } elseif ($proc.ExitCode -or $output -cne $expected) {
                throw "Unexpected child result for $arguments ($output)"
            }
        } finally { $proc.Dispose() }
    }
    Test-LauncherProcess 'control-test' 'fixture-startup' ''
    if ([IO.File]::ReadAllText("$root\control-test\started") -ne 'hidden') { throw 'Startup failed' }
    Test-LauncherProcess $id '--cargo' 'build --locked --release --manifest-path crates/fuzukue/Cargo.toml --features dev-relay --bin fuzukue-client --bin fuzukue-dev-relay --target-dir dev-target'
    Test-LauncherProcess 'control-test' "--relay $id run" 'run'
    Test-LauncherProcess 'control-test' "--relay $id --build-id --dev-head" '--build-id --dev-head'
    Test-LauncherProcess 'control-test' "--relay $id revoke" $null
    Test-LauncherProcess $id '--cargo --config other' $null
    Test-LauncherProcess $id '--exec other' $null
    Write-Output 'GUI subsystem, hidden children, inherited pipes and argument restrictions passed'
} finally {
    Pop-Location
    for ($attempt = 0; (Test-Path -LiteralPath $root); $attempt++) {
        try { Remove-Item -LiteralPath $root -Recurse -Force }
        catch {
            if ($attempt -gt 30) { throw }
            Start-Sleep -Milliseconds 200
        }
    }
}
