# Refresh a Windows and WSL self-update installation

Close the Windows session and wait for its WSL worker to stop. In a normal Windows PowerShell session, run the installer from the updated Windows checkout. The default Windows install root is `%LOCALAPPDATA%\fuzukue`. Use the existing WSL distro, state directory, and listener settings.

```powershell
& "$env:USERPROFILE\fuzukue\scripts\install-self-update-windows.ps1" -NoLaunch
```

The defaults use `$env:USERPROFILE\fuzukue` for Windows builds and `~/fuzukue` for WSL builds. For an installation with other locations, pass `-Root`, `-Repository`, `-WindowsRepository`, and the existing connection settings as needed. Each source repository needs a local `main`. Both Toryos open the source in their own OS environment. The installer reuses the installation's signing key and updates the generated launchers and self-update skill.

## Move the existing Windows and WSL state directories

Update both checkouts to the revision containing these scripts. Close Fuzukue on both hosts and wait for the desk, Toryo workers, and release jobs to finish. If the WSL user service is running, stop it with `systemctl --user stop fuzukue.service`. Keep Fuzukue closed until both steps finish.

1. In a normal Windows PowerShell, review the Windows move and apply it.

   ```powershell
   & "$env:USERPROFILE\fuzukue\scripts\migrate-state-root.ps1" -DryRun
   & "$env:USERPROFILE\fuzukue\scripts\migrate-state-root.ps1"
   ```

   The Windows step moves `%LOCALAPPDATA%\Fuzukue-SelfUpdate` to `%LOCALAPPDATA%\fuzukue` and updates matching Start Menu shortcuts, scheduled task actions, Run entries, and enrolled paths. It archives the previous ordinary Windows installation as `fuzukue.retired-<UTC timestamp>` and deactivates its launch registrations. The installer's `-MigrateRootOnly` option invokes the same Windows step.

2. In the enrolled WSL distribution, review the WSL move and apply it.

   ```bash
   cd ~/fuzukue
   bash scripts/migrate-state-root.sh --dry-run
   bash scripts/migrate-state-root.sh
   ```

   If `~/.local/state/fuzukue` is absent, the script renames the legacy directory. If it already contains server state, the script moves each top-level entry from `~/.local/state/fuzukue-self-update` into it. Both dry-run and apply list and refuse all top-level name collisions. The apply step rewrites embedded paths in the moved state and enrolled configuration, then writes `.self-update-state` in the destination.

While the legacy directory exists, the default WSL resolver continues to use it until the destination has `.self-update-state`. The Windows resolver recognizes the destination by its installed `self-update.json` profile.

After both commands succeed, launch Fuzukue from the Start Menu. The Windows journal is `%LOCALAPPDATA%\fuzukue.root-migration`. The WSL journal is `~/.local/state/fuzukue.wsl-root-migration`. Retain both until the new installation has been verified.

To reverse the migration, close Fuzukue and all workers again. Run `bash scripts/migrate-state-root.sh --rollback` in the WSL checkout if the WSL step created a journal, then run `& "$env:USERPROFILE\fuzukue\scripts\migrate-state-root.ps1" -Rollback` in Windows PowerShell. For a WSL merge, rollback removes the marker, moves the journaled entries back, and preserves pre-existing destination entries. Keep a copy of any edits made since the migration before restoring files.

## Publish an update

From the configured WSL checkout, pass the full current tip of `origin/main` to `scripts/self-update.sh --require-commit FULL_SHA --wait`. Verify it with `git ls-remote origin refs/heads/main`. Run from a terminal or scheduled task that stays alive until the command exits. If the launcher exits early, the Windows submitter can see stdin EOF and cancel its job. Use `scripts/self-update.sh --status RUN_ID` to check the release from another process.

To recover from a publish failure after the Windows launcher moved to its own crate, integrate and push the coordinator refresh fix to `main`, update the configured WSL checkout to that tip, and retry with the new full SHA. The first run for that SHA builds and caches its WSL coordinator automatically. The enrolled Windows submitter can dispatch the job with the existing paired publication policy, and the Windows job builds its packager from the selected snapshot. Existing enrollments need no installer rerun or manual bootstrap replacement.

### Recover from a quoted Windows cache path error

If the installed Windows Toryo fails with `filesystem path … must be absolute` and the path contains literal quotes, close Fuzukue and wait for both Toryo workers to stop. Update the Windows and WSL checkouts to the fixed revision on `origin/main`. From the updated Windows checkout, run the installer with the existing enrollment settings and the full SHA of that revision.

```powershell
& "$env:USERPROFILE\fuzukue\scripts\install-self-update-windows.ps1" -BootstrapRelease -RequireCommit FULL_SHA -NoLaunch
```

The installer builds the bootstrap tools from the selected revision and uses temporary Toryo workers to publish through the existing signed release pipeline. On the next launch, the managed installation can apply that release.
