# Windows launcher and self-update enrollment

GitHub Releases からの新規導入は [v2 配布手順](v2-github-release.md) を参照してください。配布用 Install.ps1 は公開鍵とタグを固定し、初回に署名済み feed を取得します。検証済みの次版を別の場所に保管し、次の通常起動または「再起動して更新」で適用します。常駐サーバーや両方の Toryo が作業中のときは保留します。以下はローカル feed と既存ランチャーの説明です。

TODO #77 and TODO #76 use the same per-user installation. The stable Windows
GUI launcher lives under update-bootstrap. It derives the root from its
location, so the installer can select a different root without changing a
shortcut argument or a compiled path. The source installer uses state markers to resolve the default roots. It uses
`%LOCALAPPDATA%\fuzukue` and `~/.local/state/fuzukue` for new enrollments,
and falls back to the legacy self-update directories until they are migrated.

The installer enrolls Windows and WSL with the existing signed dogfood feed
and pinned public key. It installs the initial paired client, server and
Toryo payloads with the existing setup commands. The launcher runs the
existing supervisor hidden. Enrollment validation, administrator rejection,
session ownership and WSL supervision remain in PowerShell for this pass.

On a new session, the supervisor checks for a signed update before launching
the stack, using the existing paired update path and compatibility checks.
A failed feed check leaves the current release selected. If the new stack
fails its startup checks, the supervisor attempts rollback.
Existing in-app restart and rollback remain available. Publishing a new
signed release still requires the paired build. Launching consumes releases.

The Start Menu link and launcher-started client share an AppUserModelID.
The link targets the stable launcher path across versions. Existing taskbar
pins that target PowerShell or a versioned client should be replaced with a
pin from the updated Start Menu entry.

## Install on Windows x64 with WSL2

Run [Install.ps1](../dist/Install.ps1) from an ordinary Windows PowerShell
5.1 session. Verify the script with `Get-FileHash .\Install.ps1` against the
SHA-256 supplied independently by the distributor. Close Fuzukue first.
For a release with a pinned key and the signed `feed` folder beside the
script, the entire setup command is

```powershell
.\Install.ps1
```

The standalone script in this repository has no release key or payload.
Set `$key` to the release owner's trusted **raw Ed25519 public key** in hex
(64 digits). Obtain it independently of the feed. A SHA-256 fingerprint is
also 64 digits but cannot verify signatures. Supply the local feed directory
and public key when running this copy.

```powershell
.\Install.ps1 -Feed C:\FuzukueRelease\feed -PublicKeyHex $key
```

Add `-Distro Ubuntu` to choose a distribution. Setup uses the default WSL
distribution and user otherwise. Launch **Fuzukue Self Update** from Start.
Setup creates no Startup entry and starts no desktop session.

### Prerequisites

- Windows x64 with a signed-in Codex CLI (`codex.exe` on PATH) and loopback
  port 49964 free. Use local drive paths without percent signs.
- An existing x86_64 WSL2 distribution (`wsl -l -v`) with Windows interop,
  local drive mounts and a non-root default user in `/home/USER`. Distro and
  user names must start with a letter or digit and use ASCII letters, digits,
  dots, hyphens or underscores.
- In WSL, bash, jq, flock, wslpath, Python 3.9+ and python3-cryptography.
  Check the module with `python3 -I -c "import cryptography"`.
- A local signed paired dogfood release. The installer embeds its own
  setup helpers. The destination needs no Git, Rust, Visual Studio, checkout,
  signing material or build tasks.

### Release preparation on Linux or WSL

From the repository root, regenerate the standalone script with Python 3.9+.

```sh
python3 -B scripts/release/windows/package.py dist/Install.ps1
```

For a complete distribution, use a fresh output directory and install
python3-cryptography on the packaging host. Set `KEY_SHA256` to the
independently trusted lowercase SHA-256 of the 32-byte public key file.
This command creates `Install.ps1` with the verified public key pinned and
stages only the referenced release in the adjacent `feed` directory.

```sh
python3 -B scripts/release/windows/package.py dist/release/Install.ps1 \
  --feed /path/to/signed-feed --public-key /path/to/trusted-public-key \
  --key-sha256 "$KEY_SHA256"
```

Distribute those two items together and provide the printed script digest
independently. The packager verifies the channel signature, release digest,
protocol window, allowed paths, sizes and hashes. It needs the existing
`channels/dogfood/manifest.json`, the referenced `releases/REVISION/manifest.json`,
all ten native binaries and signed Windows enrollment assets
(`dogfood-windows.ps1`, `fuzukue-launcher.exe` and `fuzukue.ico`). Use a
release with the #76 launcher and a supervisor supporting bootstrap-v2.
See [the paired release format](release-seq9.md). The script performs no
network download, signing or publication.

### Enrollment and recovery

The script writes its helpers to a temporary per-user folder and removes
them on exit. WSL verifies the signed inputs before either updater runs.
Both native `toryo update init` commands verify the same release and record
their respective paths to the Windows `update-feed` directory. Setup uses the
signed launcher and supervisor and creates empty workspace directories.
On initial failure it cleans up only roots created by that attempt. A shortcut
failure leaves the enrollment intact for retry. Preserve both roots after
an interruption. Inspect partial installations separately before recovery.

For an upgrade, close the app and resident services, then rerun the script
with a newer feed, the same profile and the same key. Setup checks both
installation states and stages the verified revision before replacing the
shared channel pointer. The next Start menu launch uses the normal paired
compatibility checks and rollback. Reruns retain the bootstrap tools,
workspace data and user settings. Older source installations, legacy roots,
different profiles and migration journals require separate review.

### Verification

`python3 -B scripts/release/windows/test_bootstrap.py -v` passed seven
isolated tests covering the generated script and embedded helpers, staging,
prerequisites, native arguments, fresh installs, upgrades, downgrade refusal,
failed initialization and preservation of existing data. The suite simulates
successful signature verification and native initialization. It exercises
bad-signature rejection with the real verifier. Both configured Toryo
launcher tests also passed.

Windows PowerShell, the real binaries and a signed feed were unavailable
during Linux verification. Before distribution, exercise the script on
disposable Windows x64 with WSL2, including paths with spaces, repeated
setup, shortcut launch, both workers, upgrade and rollback. Compare both
`update-install/state.json` selections.

## Source enrollment and migration for release developers

Use an ordinary PowerShell session with Git for Windows, the Rust toolchain,
Visual C++ build tools, and Codex available. WSL and both source checkouts
must already exist. Pull the integrated revision into both checkouts and
close the installed app before running the installer. Pass the full current
origin/main SHA for a first publication or to refresh the bootstrap tools
from that exact revision.

```powershell
.\scripts\install-self-update-windows.ps1 -RequireCommit <full-origin-main-sha>
```

For an existing enrollment, pass the existing values for any customized
`-Root`, `-WslState`, `-Distro`, `-WslUser`, repository paths, port, or listener
settings. Installations already under `%LOCALAPPDATA%\fuzukue` can continue
there. Use `-LauncherExe` to supply a matching prebuilt launcher or
`-NoLaunch` to prepare the installation and launch manually.

The installer writes **Fuzukue Self Update** and refreshes matching legacy
links in the user's Start Menu and Startup folder. It preserves existing
Startup opt-in. Unpin an older entry and pin the updated Start Menu entry.
On Windows, check that there is no console flash, that the opened window
groups with this pin, and that a second click leaves only one stack running.

Publish a newer paired release and close the app. Launch from the same
pin and verify that the Windows and WSL install states select the same
signed sequence and the client connects. Check `fuzukue-launcher.log`,
`self-update-launcher.err`, and `remote-update.log` under the install
root when diagnosing startup. Once the signed release exists, activation
no longer requires the scheduled build task or an in-app restart. Keep
the paired publication workflow for producing new releases.
