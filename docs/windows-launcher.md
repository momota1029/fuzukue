# Windows launcher and self-update enrollment

TODO #77 and TODO #76 use the same per-user installation. The stable Windows
GUI launcher lives under update-bootstrap. It derives the root from its
location, so the installer can select a different root without changing a
shortcut argument or a compiled path. The installer uses the state markers to resolve the default roots. It uses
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

The first installer uses the existing source enrollment tooling. A
redistributable bootstrap ZIP, channel selection beyond the enrolled
dogfood channel and native supervision are follow-up work.

## Install or migrate on Windows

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
