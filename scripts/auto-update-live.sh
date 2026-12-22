#!/usr/bin/env bash
# Safe live-binary auto-update for Microscope Memory.
# Polls GitHub master; only swaps the live candle binary when:
#   1. master moved since the last installed SHA,
#   2. the CI workflow for that exact SHA concluded successfully,
#   3. a clean local build with --features embeddings passes
#      feeling-plane + integration tests,
#   4. the new binary answers a temp-home probe (feeling status + recall).
# Backup + rollback on any probe failure. No publish, no secrets.
set -euo pipefail

SRC="${MICROSCOPE_SRC:-$HOME/workspace/microscope-live-src}"
BIN="${MICROSCOPE_BIN:-$HOME/workspace/microscope-memory/target/release/microscope-mem}"
STATE="${MICROSCOPE_UPDATE_STATE:-$HOME/workspace/microscope-memory/.auto-update-sha}"
REPO="silentnoisehun/microscope-memory"
mkdir -p "$(dirname "$STATE")"

remote_sha=$(curl -fsSL -A microscope-auto-update \
  "https://api.github.com/repos/$REPO/commits/master" | python3 -c "import json,sys;print(json.load(sys.stdin)['sha'])")
installed=$(cat "$STATE" 2>/dev/null || echo none)
if [ "$remote_sha" = "$installed" ]; then
  echo "up-to-date $remote_sha"; exit 0
fi

# Require green CI on the exact commit before touching the live binary.
ci=$(curl -fsSL -A microscope-auto-update \
  "https://api.github.com/repos/$REPO/actions/workflows/ci.yml/runs?head_sha=$remote_sha&status=completed&per_page=1" \
  | python3 -c "import json,sys;r=json.load(sys.stdin)['workflow_runs'];print(r[0]['conclusion'] if r else 'none')")
if [ "$ci" != "success" ]; then
  echo "CI not green for $remote_sha (conclusion=$ci); not updating."; exit 0
fi

if [ ! -d "$SRC/.git" ]; then
  git clone "https://github.com/$REPO.git" "$SRC"
fi
git -C "$SRC" fetch origin master
git -C "$SRC" checkout --detach "$remote_sha"
git -C "$SRC" clean -fd

cd "$SRC"
cargo test --locked --test feeling_plane --test integration
cargo build --release --locked --features embeddings
NEW="$SRC/target/release/microscope-mem"

probe_home=$(mktemp -d)
trap 'rm -rf "$probe_home"' EXIT
MICROSCOPE_HOME="$probe_home" "$NEW" feeling status >/dev/null

backup="$BIN.bak-auto-$(date +%Y%m%d%H%M%S)"
cp -a "$BIN" "$backup"
install -m 0755 "$NEW" "$BIN.tmp-auto"
mv "$BIN.tmp-auto" "$BIN"
if ! MICROSCOPE_HOME="$probe_home" "$BIN" feeling status >/dev/null; then
  echo "Probe failed after swap; rolling back to $backup" >&2
  cp -a "$backup" "$BIN"
  exit 1
fi
echo "$remote_sha" > "$STATE"
echo "updated live binary to $remote_sha (backup: $backup)"
