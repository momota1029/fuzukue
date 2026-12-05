"""Probe the Windows-owned WSL process channel; --local tests only the protocol."""
import hashlib
import hmac
import os
import secrets
import subprocess
import sys

child = r"""
import hashlib, hmac, sys
key = bytes.fromhex(sys.stdin.readline().strip())
challenge = bytes.fromhex(sys.stdin.readline().strip())
print(hmac.new(key, challenge, hashlib.sha256).hexdigest(), flush=True)
"""
local = sys.argv[1:] == ["--local"]
if sys.argv[1:] and not local:
    raise SystemExit("usage: python fuzukue-server-wsl-probe.py [--local]")
command = [sys.executable, "-c", child] if local else ["wsl.exe", "--exec", "python3", "-c", child]
key, challenge = secrets.token_bytes(32), secrets.token_bytes(32)
expected = hmac.new(key, challenge, hashlib.sha256).hexdigest()
try:
    result = subprocess.run(command, input=key.hex() + "\n" + challenge.hex() + "\n",
                            text=True, capture_output=True, timeout=15, check=True)
except (OSError, subprocess.SubprocessError) as exc:
    raise SystemExit("probe failed: " + str(exc))
if not hmac.compare_digest(result.stdout.strip(), expected):
    raise SystemExit("probe failed: response did not authenticate")
print("local protocol only: OK" if local else "Windows-to-WSL inherited-pipe probe: OK")
