# Refresh a Windows and WSL self-update installation

Close the Windows session and wait for its WSL worker to stop. In a normal Windows PowerShell session, run the installer from the updated Windows checkout. The default Windows install root is `%LOCALAPPDATA%\fuzukue`. Use the existing WSL distro, state directory, and listener settings.

```powershell
& "$env:USERPROFILE\fuzukue\scripts\install-self-update-windows.ps1" -NoLaunch
```

The defaults use `$env:USERPROFILE\fuzukue` for Windows builds and `~/fuzukue` for WSL builds. For an installation with other locations, pass `-Root`, `-Repository`, `-WindowsRepository`, and the existing connection settings as needed. Each source repository needs a local `main`. Both Toryos open the source in their own OS environment. The installer reuses the installation's signing key and updates the generated launchers and self-update skill.

## Move an existing Windows installation

Update the Windows and WSL checkouts to the revision containing the migration scripts. Close both installations and wait for their Toryo workers and release jobs to finish. In a non-administrator Windows PowerShell, run:

```powershell
& "$env:USERPROFILE\fuzukue\scripts\install-self-update-windows.ps1" -MigrateRootOnly
```

This moves the old `%LOCALAPPDATA%\fuzukue` to `fuzukue.retired-<UTC timestamp>`, then moves the dogfood installation from `%LOCALAPPDATA%\Fuzukue-SelfUpdate` to `%LOCALAPPDATA%\fuzukue`. It updates managed Windows and WSL paths, refreshes the installed self-update skill, and transfers matching launch registrations. Registrations pointing to the retired installation or its separate roaming and client directories are deactivated. Those separate directories stay available for recovery. The migration-only command finishes without building or launching Fuzukue. If it stops partway through, address the reported error and rerun the same command with Fuzukue closed.

The migration record is `%LOCALAPPDATA%\fuzukue.root-migration`. It contains the root paths, the timestamp, original Windows files under `files`, shortcut copies, task exports, and Run values. WSL originals are beside the changed files with the suffix `.root-migration-<UTC timestamp>`.

To reverse the move, first close Fuzukue and its workers. Use `plan.json` to identify the original root and the retired backup. Move the dogfood directory back to the original root, then move the retired backup back into its original location if present. Restore the saved Windows files into the dogfood directory, copy the saved shortcuts to their recorded paths, restore the original scheduled task actions and enabled states, and recreate the recorded Run values with their original types. Restore the matching WSL backups in place. Keep a copy of any edits made since the migration before restoring files. Archive the migration record outside its original path after rollback so a later migration can start with a fresh record.

## Publish an update

From the configured WSL checkout, pass the full current tip of `origin/main` to `scripts/self-update.sh --require-commit FULL_SHA --wait`. Verify it with `git ls-remote origin refs/heads/main`. Run from a terminal or scheduled task that stays alive until the command exits. If the launcher exits early, the Windows submitter can see stdin EOF and cancel its job. Use `scripts/self-update.sh --status RUN_ID` to check the release from another process.
