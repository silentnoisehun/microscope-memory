# Local gatekeeper verification mirroring .github/workflows/ci.yml
param(
    [switch]$Release
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Push-Location $RepoRoot

try {
    Write-Host "=== 1. cargo fmt --all -- --check ==="
    cargo fmt --all -- --check
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Host "=== 2. cargo clippy --all-targets --locked -- -D warnings ==="
    cargo clippy --all-targets --locked -- -D warnings
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Host "=== 3. cargo check --locked --features embeddings --bin microscope-mem ==="
    cargo check --locked --features embeddings --bin microscope-mem
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Host "=== 4. cargo check --target wasm32-unknown-unknown --locked --no-default-features --features wasm ==="
    cargo check --target wasm32-unknown-unknown --locked --no-default-features --features wasm
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Host "=== 5. cargo test --lib --locked ==="
    cargo test --lib --locked
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Host "=== 6. cargo test --test integration --locked ==="
    cargo test --test integration --locked
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    if ($Release) {
        Write-Host "=== 7. cargo build --release --locked ==="
        cargo build --release --locked
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }

    Write-Host "=== GATEKEEPER ALL GREEN ==="
} finally {
    Pop-Location
}
