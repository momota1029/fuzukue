# Refresh a Windows and WSL self-update installation

Close the Windows session and wait for its WSL worker to stop. In a normal Windows PowerShell session, run the installer from the updated Windows checkout. The default Windows install root is `%LOCALAPPDATA%\fuzukue`. Use the existing WSL distro, state directory, and listener settings.

```powershell
& "$env:USERPROFILE\fuzukue\scripts\install-self-update-windows.ps1" -NoLaunch
```

The defaults use `$env:USERPROFILE\fuzukue` for Windows builds and `~/fuzukue` for WSL builds. For an installation with other locations, pass `-Root`, `-Repository`, `-WindowsRepository`, and the existing connection settings as needed. Each source repository needs a local `main`. Both Toryos open the source in their own OS environment. The installer reuses the installation's signing key and updates the generated launchers and self-update skill.

## Move the existing Windows and WSL state directories

Update both checkouts to the revision containing these scripts. Wait for desk work and self-update jobs to finish. If the resident server is enabled in Fuzukue’s global settings, turn it off, then close Fuzukue on both hosts. If you also run the WSL user service, stop it with `systemctl --user stop fuzukue.service`. Keep Fuzukue closed until both moves finish.

1. Preview the Windows move in a normal Windows PowerShell.

   ```powershell
   & "$env:USERPROFILE\fuzukue\scripts\migrate-state-root.ps1" -DryRun
   ```

   The preview lists the rename, path rewrites on both hosts, and changes to matching shortcuts, scheduled tasks, and Run entries. If the ordinary Windows install already occupies `%LOCALAPPDATA%\fuzukue`, the move archives it as `fuzukue.retired-<UTC timestamp>` and deactivates its launch registrations.

2. Preview the WSL move in the enrolled distribution.

   ```bash
   cd ~/fuzukue
   bash scripts/migrate-state-root.sh --dry-run
   ```

   If `~/.local/state/fuzukue` is absent, the script renames the legacy directory. If it already contains server state, the script moves each top-level entry from `~/.local/state/fuzukue-self-update` into it with same-filesystem renames. The preview and apply refuse top-level name collisions.

3. Apply the Windows move in PowerShell.

   ```powershell
   & "$env:USERPROFILE\fuzukue\scripts\migrate-state-root.ps1"
   ```

4. Apply the WSL move from `~/fuzukue`.

   ```bash
   bash scripts/migrate-state-root.sh
   ```

After both commands succeed, launch Fuzukue from the Start Menu. The journals are `%LOCALAPPDATA%\fuzukue.root-migration` and `~/.local/state/fuzukue.wsl-root-migration`. Keep them until you have verified the new installation.

To roll back, close Fuzukue and stop the workers again. Back up any changes made after migration because rollback restores the original versions of rewritten files. If the WSL journal exists, roll back WSL first.

```bash
cd ~/fuzukue
bash scripts/migrate-state-root.sh --rollback
```

Then roll back Windows in PowerShell.

```powershell
& "$env:USERPROFILE\fuzukue\scripts\migrate-state-root.ps1" -Rollback
```

## Publish an update

From the configured WSL checkout, pass the full current tip of `origin/main` to `scripts/self-update.sh --require-commit FULL_SHA --wait`. Verify it with `git ls-remote origin refs/heads/main`. Run from a terminal or scheduled task that stays alive until the command exits. If the launcher exits early, the Windows submitter can see stdin EOF and cancel its job. Use `scripts/self-update.sh --status RUN_ID` to check the release from another process.

To recover from a publish failure after the Windows launcher moved to its own crate, integrate and push the coordinator refresh fix to `main`, update the configured WSL checkout to that tip, and retry with the new full SHA. The first run for that SHA builds and caches its WSL coordinator automatically. The enrolled Windows submitter can dispatch the job with the existing paired publication policy, and the Windows job builds its packager from the selected snapshot. Existing enrollments need no installer rerun or manual bootstrap replacement.

### Recover from a quoted Windows cache path error

If the installed Windows Toryo fails with `filesystem path … must be absolute` and the path contains literal quotes, close Fuzukue and wait for both Toryo workers to stop. Update the Windows and WSL checkouts to the fixed revision on `origin/main`. From the updated Windows checkout, run the installer with the existing enrollment settings and the full SHA of that revision.

```powershell
& "$env:USERPROFILE\fuzukue\scripts\install-self-update-windows.ps1" -BootstrapRelease -RequireCommit FULL_SHA -NoLaunch
```

The installer builds the bootstrap tools from the selected revision and uses temporary Toryo workers to publish through the existing signed release pipeline. On the next launch, the managed installation can apply that release.
