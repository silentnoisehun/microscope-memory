# Automatic updates

One version bump publishes everywhere. Bump the version in all three places
in the same commit, merge to `master`, and the rest is automatic:

1. `Cargo.toml` — `version`
2. `server.json` — `version`
3. `server.json` — `packages[0].version`

## What runs automatically

| Surface | Mechanism |
|---|---|
| Gate | `.github/workflows/auto-publish.yml`: fmt, clippy, lib/integration/feeling-plane/audit tests, candle (`embeddings`) compile, `cargo publish --dry-run`, `server.json` validation. Any red stops publishing. |
| crates.io | Same workflow, only if that exact version is not already on crates.io (idempotent). Uses the existing `Crates.io` environment secret `TOKEN`. |
| MCP Registry | Same workflow, only if that version is not already listed. Keyless GitHub OIDC (`mcp-publisher login github-oidc`, `id-token: write`) — no stored secret. |
| GitHub Release binaries | Workflow creates tag `v<version>` and dispatches `release.yml` (Windows/Linux/WASM assets, candle build). |
| Glama | Syncs the GitHub repo automatically (hourly after recent pushes, then daily/weekly) and re-runs its analysis on new commits. `glama.json` declares the maintainer. Nothing to trigger. |
| mcpservers.org / awesome-mcp-servers | Static listings pointing at the repo; no per-version update exists or is needed. Description changes still need a manual form/PR edit. |
| Hermes catalog pin | If `integrations/hermes/**` changes, the workflow updates the pin in the `silentnoisehun/hermes-agent` fork and opens/refreshes the PR to `NousResearch/hermes-agent` — but only when the `HERMES_PR_TOKEN` secret is set (a fine-grained PAT scoped to the fork + PR creation; `GITHUB_TOKEN` cannot write to another repo). Without it, the workflow opens one tracking issue in this repo with the exact new SHA/version instead of failing silently. |
| Live candle binary (home) | `scripts/auto-update-live.sh`, run on a schedule (e.g. every 30 min). Swaps only when master moved **and** CI is green on that exact SHA **and** local feeling-plane/integration tests pass **and** the new binary answers a temp-home probe. Backup kept, rollback on probe failure. |

## Safety rules

- Ordinary master pushes without a version bump publish nothing.
- Re-running the workflow is safe: crates.io and MCP Registry steps check
  whether the version already exists and skip.
- Manual `workflow_dispatch` runs are dry-run by default (gate only).
- No secret is printed; crates token stays in the `Crates.io` environment.
  Optional hardening: enable crates.io Trusted Publishing for this workflow
  file and drop the long-lived token.
- A version, once published, is immutable on crates.io and the MCP Registry:
  a bad release is fixed by bumping again, never by re-publishing.
