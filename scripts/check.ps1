$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    cargo test --locked
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    cargo check --locked --manifest-path crates/fuzukue/Cargo.toml --all-targets
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}
