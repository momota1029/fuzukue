# Re-enroll a disposable Windows and WSL self-update installation

Close the disposable Windows session and let its WSL worker stop. Use the
Windows root of the disposable installation. The command reads the distro,
user, WSL state directory, port, and listener settings from that root's
existing profile. The destination must be a named Git branch with its tracked
changes committed and available to the existing Windows clone.

From a normal Windows PowerShell session, run the installer script from the
checkout containing the re-enrollment change. For the v11-to-dev transition,
replace the script directory and disposable root as appropriate. The example
root belongs to the enrollment verification fixture, which has no signed feed:

```powershell
$scripts = '\\wsl.localhost\Ubuntu-26.04\home\momota1029\fuzukue\.worktrees\dev-reenrollment\scripts'
$root = 'C:\Users\momot\AppData\Local\Fuzukue-Dev-Reenrollment-Check'
& (Join-Path $scripts 'install-self-update-windows.ps1') `
    -Root $root `
    -ReenrollFrom /home/momota1029/fuzukue-integration-v11 `
    -Repository /home/momota1029/fuzukue
```

The enrollment uses the existing release coordinator and the disposable
installation's signed update configuration. It fetches the destination's
committed HEAD into the private Windows clone and regenerates both copies of
the personal skill. It does not run an update, import old application data, or
build the bootstrap tools.

## Recover an interrupted transition

Keep the disposable stack stopped. Correct the reported failure, then run the
same command again with the same root, source, and destination. The launcher
checks `self-update-reenrollment.pending` and refuses to start while the
transition is pending. The installer replaces the profile after the checkout,
workspace selection, and skills all point to the destination, then clears that
marker. A retry also works if the profile was already replaced.

The old WSL Toryo store remains on disk. v11 and dev share a Git common
directory, and Toryo allows one registration per repository in a store. On
the next start, the WSL runner uses a fresh store for the new root and
registers it through its normal workspace registration. The Windows clone
stays at the same path, so its native Toryo workspace can keep its ID. Existing
jobs in the old WSL store stay in that store.

## Verify the runtime inputs before the rehearsal

| Input | Consumer and expected value |
| --- | --- |
| Windows `self-update.json` | `start-self-update-windows.ps1` passes `repository` as `-WslWorkspace` to the supervisor. For this transition it must be `/home/momota1029/fuzukue`. |
| `target/self-update/enrolled-ref` and `dogfood.toml` in the destination | `scripts/self-update.sh` checks `refs/heads/dev` and takes the committed HEAD. The release coordinator reads the repository, private Windows root and feed, WSL state, and channel from the TOML. The Windows supervisor also reads the ref for `integration_checkout_branch` in its WSL route. |
| Windows `server/skills` and `server/.agents/skills` | Both generated `fuzukue-local-self-update/SKILL.md` files invoke the destination's `scripts/self-update.sh` for builds and status. |
| WSL `workspace-id` and Toryo registration | The release coordinator submits to this ID through the disposable state's socket. Check the ID against the running worker's fresh `ready.json` and query its registered root with `get_workspace`. The ID can have the same spelling in the old and new store. |
| Windows clone and `windows/workspace-id` | The Windows submitter uses the workspace registered at `workspace-windows`. Its `dogfood` and `dogfood-work` refs should resolve to the same commit as WSL dev. |

Start only the disposable stack. In PowerShell, check the native Toryo and
clone. The CLI authenticates against the disposable runtime using its owner
file path.

```powershell
$profile = Get-Content -LiteralPath (Join-Path $root 'self-update.json') -Raw | ConvertFrom-Json
$profile.repository
$clone = Join-Path $root 'workspace-windows'
git.exe -C $clone rev-parse HEAD refs/heads/dogfood refs/heads/dogfood-work
$workspace = (Get-Content -LiteralPath (Join-Path $root 'windows\workspace-id') -Raw).Trim()
@{ op = 'get_workspace'; workspace = $workspace } | ConvertTo-Json -Compress |
    & (Join-Path $root 'update-bootstrap\toryo.exe') (Join-Path $root 'windows\toryo') (Join-Path $root 'windows\owner-key') owner |
    ConvertFrom-Json | ForEach-Object { $_.value.state; -join ($_.value.root | ForEach-Object { [char]$_ }) }
```

In WSL, use the disposable state reported by the Windows profile. The worker
must report `Open` at the exact dev checkout path.

```bash
repo=/home/momota1029/fuzukue
state=/home/momota1029/.local/state/fuzukue-dev-reenrollment-check
git -C "$repo" symbolic-ref HEAD
git -C "$repo" rev-parse HEAD
workspace=$(jq -er .workspace "$state/ready.json")
test "$workspace" = "$(<"$state/workspace-id")" &&
    jq -nc --arg workspace "$workspace" '{op:"get_workspace",workspace:$workspace}' |
    "$state/bin/toryo" "$state/socket" "$state/owner-key" owner |
    jq -er '.value | [.state, (.root | implode)] | @tsv'
```

Check both generated skills and confirm that the TOML's `feed` points to
the disposable Windows root. The release entry point rejects staged and
unstaged changes to tracked files. Untracked files are left out of the build.
Begin the update rehearsal once the runtime checks agree, the enrolled HEAD
matches the expected commit, and the disposable signed installation and feed
are ready.
