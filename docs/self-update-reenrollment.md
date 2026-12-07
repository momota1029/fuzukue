# Refresh a Windows and WSL self-update installation

Close the Windows session and wait for its WSL worker to stop. In a normal Windows PowerShell session, run the installer from the updated Windows checkout. Use the installation's existing Windows root, WSL distro and state directory, and listener settings.

```powershell
& "$env:USERPROFILE\fuzukue\scripts\install-self-update-windows.ps1" -NoLaunch
```

The defaults use `$env:USERPROFILE\fuzukue` for Windows builds and `~/fuzukue` for WSL builds. For an installation with other locations, pass `-Root`, `-Repository`, `-WindowsRepository`, and the existing connection settings as needed. Each source repository needs a local `main`. Both Toryos open the source in their own OS environment. The installer reuses the installation's signing key and updates the generated launchers and self-update skill.

To build a particular revision from WSL, run `scripts/self-update.sh --require-commit FULL_SHA` from the configured WSL checkout. The coordinator verifies the SHA against local main, reads each OS's copy of the committed tree, and publishes when both Toryo builds succeed. Use `scripts/self-update.sh --status RUN_ID` to check the release.
