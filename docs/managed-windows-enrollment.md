# Managed Windows enrollment

Run `install-managed-windows.ps1` with `-Bootstrap` pointing to the staged
`toryo.exe`, keeping `dogfood-windows.ps1` beside the registrar. Enrollment
copies the managed launcher and registers Fuzukue in the current user's Start
menu. Start Fuzukue from that shortcut to run the managed supervisor.

Login autostart is off by default. Add `-AutoStart` to enrollment only if a
Startup-folder shortcut is wanted. Running enrollment without the switch does
not remove any existing Startup shortcut; remove that shortcut separately to
disable an earlier opt-in.
