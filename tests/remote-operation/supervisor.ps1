# Exercise the supervisor with native command substitutions under a disposable Windows root.
param([string]$Scratch = [IO.Path]::GetTempPath())

$ErrorActionPreference = 'Stop'
$supervisor = Join-Path $PSScriptRoot '..\..\scripts\dogfood-windows.ps1'
$fixture = Join-Path $Scratch ('fuzukue-remote-test-' + [guid]::NewGuid().ToString('N'))
$mockPath = Join-Path $fixture 'bin'
$null = New-Item -ItemType Directory -Path $mockPath -Force
$originalPath = $env:Path
try {
    $source = @'
using System;
using System.IO;

public static class FakeUpdater {
    public static int Main(string[] args) {
        string root = Environment.GetEnvironmentVariable("FUZUKUE_TEST_ROOT");
        string scenario = Environment.GetEnvironmentVariable("FUZUKUE_TEST_SCENARIO");
        bool wsl = Path.GetFileName(Environment.GetCommandLineArgs()[0]).Equals("wsl.exe", StringComparison.OrdinalIgnoreCase);
        bool peer = args[args.Length - 1] == "2:1:2";
        string operation = wsl ? (peer ? args[args.Length - 2] : args[args.Length - 1]) : args[1];
        File.AppendAllLines(Path.Combine(root, "commands.log"), new[] { (wsl ? "wsl:" : "win:") + operation });
        if (operation == "run") {
            int rootArg = Array.IndexOf(args, "-Root");
            if (rootArg < 0 || args[rootArg + 1] != root || Array.IndexOf(args, "-RemoteUpdateChild") < 0)
                return 14;
            try {
                using (File.Open(Path.Combine(root, "session.lock"), FileMode.Open, FileAccess.ReadWrite, FileShare.None)) {}
                return 10;
            } catch (IOException) {}
            string request = Path.Combine(root, "remote-update.request");
            string ran = Path.Combine(root, "fixture-ran");
            if (File.Exists(request)) return 11;
            if (File.Exists(ran)) {
                File.WriteAllText(Path.Combine(root, "stop-session"), "");
            } else {
                if (File.ReadAllText(Path.Combine(root, "remote-update-result.json")) != "\"interrupted\"")
                    return 12;
                File.WriteAllText(ran, "");
                File.WriteAllText(request, "");
                Console.Error.WriteLine("fixture drained");
            }
        } else if (operation == "protocol") {
            Console.WriteLine("2:1:2");
        } else if (operation == "update" || operation == "apply") {
            if (!peer) return 13;
            if (scenario == "busy" && !wsl) {
                Console.Error.WriteLine("Error: installation is busy; close the managed processes before updating");
                return 1;
            }
            if (scenario == "failed" && wsl) {
                Console.Error.WriteLine("Error: release signature verification failed");
                return 1;
            }
        }
        return 0;
    }
}
'@
    $mock = Join-Path $mockPath 'wsl.exe'
    Add-Type -TypeDefinition $source -OutputAssembly $mock -OutputType ConsoleApplication
    $env:Path = "$mockPath;$originalPath"
    if ((Get-Command wsl.exe -CommandType Application | Select-Object -First 1).Source -ne $mock) {
        throw 'Could not isolate the WSL command.'
    }
    foreach ($expected in 'completed', 'busy', 'failed') {
        $root = Join-Path $fixture "installation $expected"
        $null = New-Item -ItemType Directory -Path (Join-Path $root 'update-install'), (Join-Path $root 'update-bootstrap') -Force
        Copy-Item -LiteralPath $mock -Destination (Join-Path $root 'update-bootstrap\toryo.exe')
        [IO.File]::WriteAllText((Join-Path $root 'update-install\state.json'), '{}')
        [IO.File]::WriteAllText((Join-Path $root 'remote-update.request'), '')
        $env:FUZUKUE_TEST_ROOT = $root
        $env:FUZUKUE_TEST_SCENARIO = $expected
        try {
            & $supervisor -Root $root -NoClient -RemoteUpdate
        } catch {
            $log = Join-Path $root 'remote-update.log'
            if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log | Out-Host }
            throw
        }

        $status = Get-Content -LiteralPath (Join-Path $root 'remote-update-result.json') -Raw | ConvertFrom-Json
        if ($status -ne $expected) { throw "Expected $expected, got $status." }
        if (Test-Path -LiteralPath (Join-Path $root 'remote-update.request')) { throw 'Request was not consumed.' }
        $sequence = @('win:run', 'win:idle', 'wsl:idle', 'win:protocol', 'wsl:update')
        if ($expected -ne 'failed') { $sequence += @('wsl:protocol', 'win:apply') }
        $sequence += 'win:run'
        $commands = Get-Content -LiteralPath (Join-Path $root 'commands.log')
        if (($commands -join ',') -ne ($sequence -join ',')) {
            throw "Unexpected order for ${expected}: $($commands -join ', ')"
        }
        Write-Output "Verified $expected, request consumption, and managed restart."
    }
} finally {
    $env:Path = $originalPath
    Remove-Item Env:FUZUKUE_TEST_ROOT, Env:FUZUKUE_TEST_SCENARIO -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $fixture -Recurse -Force
}
