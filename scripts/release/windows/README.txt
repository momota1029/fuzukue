Fuzukue v2 for Windows x64 with existing WSL2

Use an ordinary Windows PowerShell 5.1 session. Close Fuzukue. Check the
script SHA-256 against the value from the trusted distributor before running
it. For a release with a pinned key and adjacent feed directory, run

    .\Install.ps1

For the standalone script, set $key to the trusted release owner's 64 hex
digits (the raw Ed25519 public key, not its fingerprint) and run

    .\Install.ps1 -Feed C:\FuzukueRelease\feed -PublicKeyHex $key

Add -Distro Ubuntu to select a different WSL2 distribution. Open Fuzukue
Self Update from Start after setup. Rerun with a newer signed feed to stage
an upgrade, then launch the app to apply the paired update.

Prerequisites
- Windows x64, codex.exe signed in and on PATH, loopback port 49964 free.
- Existing x86_64 WSL2, Windows interop, local drive mounts, non-root default
  user in /home/USER, bash, jq, flock, wslpath, Python 3.9+ and python3-cryptography.
- Trusted local signed dogfood feed for both platforms. No build tools needed.

Preserve existing roots if setup reports an installation or migration conflict.
See docs/windows-launcher.md for release preparation, verification and recovery.
