# Windows updater handoff: stage 1 design

This document specifies a proposed boundary. Stage 1 does not invoke an updater
or change the existing launcher, shortcut, server startup, or update path.

The server owns feed selection, signature and protocol validation, staging,
worker lifecycle, routes, listeners, draining, and update coordination. A
short-lived updater performs only the stopped-server transaction: verify the
installation and durable journal under its locks, wait for the specified
processes, recheck signatures and hashes, switch state and shortcut, start the
server, verify its nonce-bound readiness, and commit or recover. It must not
download, choose a feed, register workspaces, or run as a supervisor. Its
executable must be immutable and versioned, and its previous version retained.

The proposed version 1 handoff is a UTF-8 JSON object with exactly
`version` (integer 1), `transaction_id`, and `restart_nonce` (strings).
The response has those same fields plus `outcome`: `committed`,
`rolled_back`, or `recovery_required`. The two identifiers must match the
durable journal and response; version, identifiers, journal identity, and caller
authorization must be checked before any operation. The journal rather than the
message supplies trusted paths, selected digest, sequence, and process identity.
The transport, bounds and syntax of identifiers, caller authentication, timeout,
and durable Windows/WSL journal layout remain to be established before use.
An unknown version, unknown field, mismatch, stale nonce, or absent journal must
fail closed. A response is never sufficient evidence of readiness without the
matching server and worker checks. Schema 1 state stays readable by the old
updater; new journal data belongs in a separate file.

The existing manifest permits only `fuzukue-launcher.exe` and `fuzukue.ico`
in Windows enrollment, and the existing launcher is itself used by enrollment.
The stage 1 spec reserves this compatible carrier for the existing GUI EXE,
not a separate executable named as a new updater. The existing file must retain
its current behavior. Delivery of a distinct updater requires a compatible
carrier and verification against the previous installer and feed before it can
be claimed as supported. No signing key or live installation is needed for that
proof.
