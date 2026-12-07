# Dogfood sequence 9 release procedure

This is a preparation procedure. Signing, publication and Git push require a separate approval. Do not expose or copy the private key. The release revision is the reviewed integration commit, and both platform packages must be built from exactly that revision. The native update protocol window comes from that commit: current 3, minimum 1, maximum 3. Protocol 3 is required for the seq8 client-push capability.

## Build on Windows

From an ordinary Windows PowerShell session, using the supplied pinned `E:\fuzukue-release-seq9\source.bundle` and installed Rust and Visual C++ x64 tools:

```powershell
$root = 'E:\fuzukue-release-seq9'
$repo = Join-Path $root 'source'
git.exe clone --branch integration/v10-seq9 (Join-Path $root 'source.bundle') $repo
if ($LASTEXITCODE) { throw 'Source bundle clone failed' }
$revision = (& git.exe -C $repo rev-parse HEAD).Trim()
if ($LASTEXITCODE) { throw 'Revision lookup failed' }
git.exe -C $repo branch main $revision
if ($LASTEXITCODE) { throw 'Cannot create isolated local main' }
& (Join-Path $repo 'scripts\build-update-windows.ps1') -Repository $repo -Revision $revision -BuildRoot (Join-Path $root 'build')
if ($LASTEXITCODE) { throw 'Build failed' }
```

Use a fresh directory. The build is offline and requires the locked Cargo dependencies and Windows SDK to be available. The build script sets `FUZUKUE_CLIENT_BUILD_ID` to the full commit, checks the packaged executable's embedded bytes and redirected `--build-id` output against it, and checks the PE GUI subsystem. Verify `manifest.json` contains `windows_launcher` for `dogfood-windows.ps1` and `windows_enrollment` entries for `fuzukue-launcher.exe` and `fuzukue.ico`; compare each file's size and SHA-256 with its entry, including the files in `enrollment` before handing them out. The installer defaults to a Start menu shortcut; `-AutoStart` opts in to login startup. Run `scripts\test-install-managed-windows.ps1` on Windows for the enrollment regression test.

For a separate package recheck in the same PowerShell session:

```powershell
$package = Join-Path $root "build\windows-x64-$revision"
$manifest = Get-Content -Raw -LiteralPath (Join-Path $package 'manifest.json') | ConvertFrom-Json
if ($manifest.revision -cne $revision -or $manifest.protocol.current -ne 3 -or $manifest.protocol.min -ne 1 -or $manifest.protocol.max -ne 3) { throw 'Revision or protocol mismatch' }
if ($manifest.windows_launcher.file -cne 'dogfood-windows.ps1' -or @($manifest.windows_enrollment).Count -ne 2 -or @($manifest.windows_enrollment | Where-Object file -CEQ 'fuzukue-launcher.exe').Count -ne 1 -or @($manifest.windows_enrollment | Where-Object file -CEQ 'fuzukue.ico').Count -ne 1) { throw 'Missing signed Windows support metadata' }
foreach ($artifact in (@($manifest.artifacts) + @($manifest.windows_launcher) + @($manifest.windows_enrollment))) {
    $path = Join-Path $package ("artifacts\{0}\windows-x64\{1}" -f $artifact.role, $artifact.file)
    if ((Get-Item -LiteralPath $path).Length -ne $artifact.size -or (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ine $artifact.sha256) { throw "Artifact mismatch: $path" }
    if ($artifact.file -in @('dogfood-windows.ps1', 'fuzukue-launcher.exe', 'fuzukue.ico')) {
        $kit = Join-Path $package ("enrollment\{0}" -f $artifact.file)
        if ((Get-FileHash -LiteralPath $kit -Algorithm SHA256).Hash -ine $artifact.sha256) { throw "Enrollment mismatch: $kit" }
    }
}
$client = Join-Path $package 'artifacts\client\windows-x64\fuzukue-client.exe'
if (-not [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($client)).Contains($revision)) { throw 'Embedded client build ID mismatch' }
```

The build helper additionally executes the GUI binary with redirected `--build-id` and requires the exact revision. The hash check above checks an unsigned package; only the signed channel and release manifest authenticate the later publication.

Build the Linux package for the same commit with `scripts/build-update-linux.sh`, in an isolated repository whose local `main` first-parent history includes the revision. Both build helpers deliberately enforce that promotion check. The packaged Linux client must return the full revision from `--build-id` and contain its bytes.

## After explicit approval: sign and publish

1. Verify the signed seq8 channel and release on the canonical feed and both mirrors. The known seq8 channel SHA-256 is `9d5b32fb1ff4c62f267c5605c6dcf008ac6ecf2709c5084784272946899f0f4f`. Preserve and verify backups; check for competing writers and sequence advancement. Confirm the two unsigned packages share the reviewed revision and protocol 3:1:3 and every file's size and SHA-256 matches its manifest.
2. Use Toryo built from the seq9 revision for `toryo update publish REPOSITORY FEED LINUX_PACKAGE WINDOWS_PACKAGE dogfood 9 PRIVATE`. Substitute the actual isolated promoted repository, canonical feed, package paths and existing private-key path locally. An older Toryo publisher can discard optional manifest fields, as happened in seq8. Never generate, copy, print or transmit the private key as part of this procedure.
3. Before touching mirror pointers, verify the seq9 Ed25519 channel signature with the trusted public key, sequence and revision, release-manifest digest, protocol window, and all artifact sizes and hashes. Specifically require the signed release to contain the PowerShell launcher, native launcher, and ICO. Abort if any are absent or mismatched.
4. Copy and verify release and history to each mirror first; atomically switch each channel pointer last. Reverify every mirror's signature, metadata, hashes and pointer against the canonical feed. Record results and preserve backups. Coordinate installation rollout separately; per-install rollback or a newly signed higher sequence is needed after an install records seq9. Push remains a separate authorized action.
