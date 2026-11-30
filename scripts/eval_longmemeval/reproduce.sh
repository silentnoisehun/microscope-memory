#!/usr/bin/env bash
# reproduce.sh — One-click LongMemEval-S benchmark reproduction
# Usage:
#   bash scripts/eval_longmemeval/reproduce.sh          # 60-question pilot
#   bash scripts/eval_longmemeval/reproduce.sh --full   # full 500 questions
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

# ── 2. Python deps ────────────────────────────────────────────────────────────
echo "[2/5] Installing Python dependencies..."
pip install -q faiss-cpu sentence-transformers numpy

# ── 3. Binary ─────────────────────────────────────────────────────────────────
if [ ! -f "$BIN" ]; then
  echo "[3/5] Downloading pre-built binary..."
  OS="$(uname -s)"
  if [[ "$OS" == "Linux" ]]; then
    curl -fsSL -o microscope-mem \
      https://github.com/silentnoisehun/microscope-memory/releases/latest/download/microscope-mem-linux-x86_64
    chmod +x microscope-mem
  elif [[ "$OS" == "Darwin" ]]; then
    echo "macOS binary not yet published — building from source..."
    cargo build --release --locked --features embeddings --bin microscope-mem
    BIN="./target/release/microscope-mem"
  else
    echo "Unknown OS: $OS — build from source or set BIN= env var"; exit 1
  fi
else
  echo "[3/5] Binary found: $BIN"
fi

# ── 4. Run ────────────────────────────────────────────────────────────────────
if [ $FULL -eq 1 ]; then
  ENG="eng500_repro.json"
  FA="fa500_repro.json"
  INPUT="$DATA"
  echo "[4/5] Running full 500-question eval (~1h with $WORKERS workers)..."
else
  ENG="eng60_repro.json"
  FA="fa60_repro.json"
  INPUT="sub60_repro.json"
  echo "[4/5] Creating 60-question subset..."
  python scripts/eval_longmemeval/make_sub.py "$DATA" "$INPUT"
fi

echo "      Running Microscope engine..."
PYTHONIOENCODING=utf-8 python scripts/eval_longmemeval/run_engine_parallel.py "$INPUT" "$ENG" --bin "$BIN" --workers "$WORKERS"

echo "      Running FAISS baseline..."
PYTHONIOENCODING=utf-8 python scripts/eval_longmemeval/run_faiss_parallel.py "$INPUT" "$FA" --workers "$WORKERS"

# ── 5. Score ──────────────────────────────────────────────────────────────────
echo "[5/5] Scoring..."
echo ""
PYTHONIOENCODING=utf-8 python scripts/eval_longmemeval/score.py "$ENG" "$FA"
echo ""
echo "Published (v1.4.9, pre-registered seed=123, 60q): ALL NDCG@10 62.4 vs FAISS 56.9 (+5.5)"
echo "Protocol: docs/eval/PROTOCOL.md"
