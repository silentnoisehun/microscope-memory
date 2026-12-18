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

    if (Get-Command python -ErrorAction SilentlyContinue) {
        Write-Host "=== 1b. check_mojibake.py & check_dependencies.py ==="
        python scripts/check_mojibake.py --worktree
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        python scripts/check_dependencies.py --quiet
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }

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

    $integrationSuites = @(
        "integration",
        "enforcement_gate",
        "consolidation_durability",
        "mcp_no_learn",
        "mcp_stdio",
        "spine_torn_read",
        "documented_commands",
        "rest_behaviour",
        "rest_contract",
        "relevance_benchmark",
        "ai_integration",
        "append_cache_liveness",
        "contains_ci",
        "find_natural_language",
        "index_corruption",
        "meta_writer_regression",
        "enforcement_executor_e2e"
    )
    Write-Host "=== 6. CI integration test suites ($($integrationSuites.Count) binaries) ==="
    foreach ($suite in $integrationSuites) {
        Write-Host "--- cargo test --test $suite --locked ---"
        cargo test --test $suite --locked
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }

    if ($Release) {
        Write-Host "=== 7. cargo build --release --locked ==="
        cargo build --release --locked
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }

    Write-Host "=== GATEKEEPER ALL GREEN ==="
} finally {
    Pop-Location
}
