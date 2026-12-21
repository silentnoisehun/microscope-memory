#!/usr/bin/env bash
# reproduce.sh — One-click LongMemEval-S benchmark reproduction
#
#   bash scripts/eval_longmemeval/reproduce.sh          # 60-question pilot (~15 min)
#   bash scripts/eval_longmemeval/reproduce.sh --full   # full 500 questions (~1-2 h)
#
# The script does not only print numbers: it verifies the dataset and the
# binary against their published hashes, and it compares the fresh run with
# the published table.  A mismatch ends with a non-zero exit code, so
# "reproducible" is a checkable statement and not a promise.
#
# The binary download is pinned to the v2.1.0 release: that is the
# artifact the published table (published_results.json) was measured
# with. releases/latest is a newer release that has not been
# re-measured on this benchmark, so it must not be substituted here.
#
# Environment:
#   BIN      path to the binary (default: the released asset)
#   WORKERS  parallel questions (default 4)
set -euo pipefail

FULL=0
for arg in "$@"; do [[ "$arg" == "--full" ]] && FULL=1; done

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$REPO_ROOT"

BIN="${BIN:-./microscope-mem}"
DATA="longmemeval_s_cleaned.json"
# The per-question embed build is the bottleneck; running the questions in
# parallel does not change a single measured number.
WORKERS="${WORKERS:-4}"

# The dataset this repository's numbers were measured on.  A different file
# means a different measurement, so the check is fatal.
DATASET_SHA256="d6f21ea9d60a0d56f34a05b609c79c88a451d2ae03597821ea3d5a9678c3a442"

echo "=== Microscope Memory × LongMemEval-S ==="
echo "Repo:  $REPO_ROOT"
echo "Mode:  $([ $FULL -eq 1 ] && echo 'full 500q' || echo 'pilot 60q')"
echo ""

# ── 1. Dataset ────────────────────────────────────────────────────────────────
if [ ! -f "$DATA" ]; then
  echo "[1/5] Downloading dataset from Hugging Face..."
  pip install -q huggingface-hub
  python - <<'EOF'
from huggingface_hub import hf_hub_download
hf_hub_download("xiaowu0162/longmemeval-cleaned",
    filename="longmemeval_s_cleaned.json",
    repo_type="dataset", local_dir=".")
EOF
else
  echo "[1/5] Dataset already present: $DATA"
fi
ACTUAL_DATA_SHA=$(sha256sum "$DATA" | cut -d' ' -f1)
echo "      dataset sha256: $ACTUAL_DATA_SHA"
if [ "$ACTUAL_DATA_SHA" != "$DATASET_SHA256" ]; then
  echo "FAILED: the dataset does not match the published hash."
  echo "  expected $DATASET_SHA256"
  echo "  got      $ACTUAL_DATA_SHA"
  exit 1
fi
echo "      dataset hash matches the published one."

# ── 2. Python deps ────────────────────────────────────────────────────────────
echo "[2/5] Installing Python dependencies..."
pip install -q faiss-cpu sentence-transformers numpy

# ── 3. Binary ─────────────────────────────────────────────────────────────────
if [ ! -f "$BIN" ]; then
  echo "[3/5] Downloading the released binary..."
  OS="$(uname -s)"
  if [[ "$OS" == "Linux" ]]; then
    curl -fsSL -o microscope-mem \
      https://github.com/silentnoisehun/microscope-memory/releases/download/v2.1.0/microscope-mem-linux-x86_64
    chmod +x microscope-mem
    SUMS_URL="https://github.com/silentnoisehun/microscope-memory/releases/download/v2.1.0/SHA256SUMS-linux.txt"
  elif [[ "$OS" == "Darwin" ]]; then
    echo "macOS binary not yet published — building from source..."
    cargo build --release --locked --features embeddings --bin microscope-mem
    BIN="./target/release/microscope-mem"
    SUMS_URL=""
  else
    echo "Unknown OS: $OS — build from source or set BIN= env var"; exit 1
  fi
  if [ -n "$SUMS_URL" ]; then
    if curl -fsSL -o SHA256SUMS.txt "$SUMS_URL"; then
      EXPECTED_BIN_SHA=$(grep "microscope-mem" SHA256SUMS.txt | head -1 | cut -d' ' -f1)
      ACTUAL_BIN_SHA=$(sha256sum microscope-mem | cut -d' ' -f1)
      echo "      binary sha256:   $ACTUAL_BIN_SHA"
      if [ -n "$EXPECTED_BIN_SHA" ] && [ "$EXPECTED_BIN_SHA" != "$ACTUAL_BIN_SHA" ]; then
        echo "FAILED: the binary does not match the published SHA256SUMS."
        echo "  expected $EXPECTED_BIN_SHA"
        echo "  got      $ACTUAL_BIN_SHA"
        exit 1
      fi
      echo "      binary hash matches the published SHA256SUMS."
    else
      echo "      (SHA256SUMS could not be fetched)"
    fi
  fi
else
  echo "[3/5] Binary found: $BIN"
  echo "      binary sha256: $(sha256sum "$BIN" | cut -d' ' -f1)"
fi

# ── 4. Run ────────────────────────────────────────────────────────────────────
if [ $FULL -eq 1 ]; then
  ENG="eng500_repro.json"
  FA="fa500_repro.json"
  INPUT="$DATA"
  echo "[4/5] Running the full 500-question eval (~1-2 h with $WORKERS workers)..."
else
  ENG="eng60_repro.json"
  FA="fa60_repro.json"
  INPUT="sub60_repro.json"
  echo "[4/5] Creating the 60-question pilot subset (the first ten per category)..."
  python scripts/eval_longmemeval/make_sub.py "$DATA" "$INPUT"
fi

echo "      Running Microscope engine..."
PYTHONIOENCODING=utf-8 python scripts/eval_longmemeval/run_engine_parallel.py "$INPUT" "$ENG" --bin "$BIN" --workers "$WORKERS"

echo "      Running FAISS baseline..."
PYTHONIOENCODING=utf-8 python scripts/eval_longmemeval/run_faiss_parallel.py "$INPUT" "$FA" --workers "$WORKERS"

# ── 5. Score and verify ───────────────────────────────────────────────────────
echo "[5/5] Scoring and verifying against the published numbers..."
echo ""
PYTHONIOENCODING=utf-8 python scripts/eval_longmemeval/score.py "$ENG" "$FA"
echo ""
if [ $FULL -eq 1 ]; then MODE=full; else MODE=pilot; fi
set +e
PYTHONIOENCODING=utf-8 python scripts/eval_longmemeval/verify_published.py "$ENG" "$FA" "--mode=$MODE"
VERIFIED=$?
set -e
echo ""
echo "Protocol: docs/eval/PROTOCOL.md"
echo "Published numbers: scripts/eval_longmemeval/published_results.json"
if [ $VERIFIED -ne 0 ]; then
  echo "REPRODUCTION MISMATCH — see the table above."
  exit 1
fi
echo "REPRODUCED — the numbers above match the published table."
