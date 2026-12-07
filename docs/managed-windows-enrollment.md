# Managed Windows enrollment

After initializing the signed update channel, run `install-managed-windows.ps1`
from the Windows package's `enrollment` directory. Keep `toryo.exe`,
`fuzukue-launcher.exe`, `fuzukue.ico`, and `dogfood-windows.ps1` beside it.
Use `-Root` if the installation uses a custom location. For enrollment from a
source checkout, pass `-Bootstrap` pointing to the Windows build's
`toryo.exe`, with `fuzukue-launcher.exe` next to it.

The registrar copies the bootstrap, launcher, and icon to
`update-bootstrap\managed` and saves the fallback supervisor in the installation
root. The Start menu shortcut uses this launcher and icon. Toryo supervises the
selected release as usual, and launch output goes to `fuzukue-launcher.log`.
The signed channel manages release files while enrollment installs the
per-user bootstrap and shortcut.

Login autostart is off by default. Add `-AutoStart` to create the Startup
shortcut. To refresh shortcuts from an earlier enrollment, close Fuzukue and
run the registrar again. Re-enrollment also refreshes a Startup shortcut
previously registered for this installation. Remove that shortcut to disable
an earlier opt-in.
