# LongMemEval-S Retrieval Evaluation Harness

Reproducible, zero-cost, retrieval-only benchmark comparing `microscope-mem` against `FAISS IndexFlatIP` on LongMemEval-S.

- Zero LLM calls — pure retrieval metrics
- Same `all-MiniLM-L6-v2` embeddings on both sides
- Pre-registered protocol: [`docs/eval/PROTOCOL.md`](../../docs/eval/PROTOCOL.md)
- Results (`n=470` non-abstention, full 500-question set):
  - `v2.0.0` (2026-12-01, commit `0a2dbb2`): ALL NDCG@10 **53.68** vs FAISS **52.20** (+1.49, 95% CI [-0.35, +3.29], includes zero)
  - 2026-12-18 pre-fix re-run: **49.2 vs 52.2** (-3.02, 95% CI [-5.34, -0.71])
  - `21bd383` (2026-12-19, explicit present-state gate): **58.16 vs 52.20** (**+5.97**, 95% CI **[+4.11, +7.81]**, T_R@10 **79.8%** vs 72.7%, ahead in all 6 categories)
  - End-to-end LLM QA check (`eval_qa_llm.py`, `subq/subq-savant-latest`, `n=60` pilot, `seed=42`, `21bd383`): `top_k=3` **45.00% vs 35.00%** (**+10.00 pp**, 95% CI **[+3.33, +18.33]**); `top_k=10` **56.67% vs 56.67%** (`0.00 pp`, 95% CI `[-8.33, +8.33]`) — directional pilot, not held-out.
  - Second embedding model check (`BAAI/bge-small-en-v1.5`, `n=60` pilot, `seed=42`, zero LLM, `7e90927` post-fix re-measurement on the same pilot): **64.1 vs 56.8** (**+7.27**, 95% CI **[+1.49, +12.95]**, `T_R@3` **65.7% vs 52.7%**, `T_R@10` **83.3% vs 74.4%**; directional signal pending a held-out seed or 500q run).
  - The 62.4 vs 56.9 figure sometimes quoted is the v1.4.9 seed=123 60-question pilot, not the full set.

---

## <a name="one-click-reproduce"></a>One-click Reproduce

### Linux / macOS

```bash
git clone https://github.com/silentnoisehun/microscope-memory
cd microscope-memory
bash scripts/eval_longmemeval/reproduce.sh
```

### Windows (PowerShell)

```powershell
git clone https://github.com/silentnoisehun/microscope-memory
cd microscope-memory
.\scripts\eval_longmemeval\reproduce.ps1
```

Both scripts:
1. Download `longmemeval_s_cleaned.json` from Hugging Face
2. Download the pre-built `microscope-mem` binary (or build from source)
3. Install Python deps (`faiss-cpu`, `sentence-transformers`, `numpy`)
4. Run the 60-question pilot (`seed=42`, same as published)
5. Run FAISS baseline
6. Print the score table

Expected output (60-question pilot, seed=42):
```
ALL (n=60) | NDCG@10: ~54.x vs ~51.x | ...
```

For the full 500-question run (about an hour with 4 workers):
```bash
bash scripts/eval_longmemeval/reproduce.sh --full
```

Set `WORKERS` to change the concurrency (default `4`). The per-question embed
build is the bottleneck; running the questions in parallel does not change a
single measured number — the same index build, the same `recall` call, the same
`score.py` — it only changes the order in which the questions are processed.

---

## Manual Step-by-Step

### 1. Dataset

```bash
pip install huggingface-hub
python -c "
from huggingface_hub import hf_hub_download
hf_hub_download('xiaowu0162/longmemeval-cleaned',
    filename='longmemeval_s_cleaned.json',
    repo_type='dataset', local_dir='.')
"
```

### 2. Dependencies

```bash
pip install faiss-cpu sentence-transformers numpy
```

### 3. Binary

**Option A — Download pre-built** (fastest):
```bash
# Linux
curl -L -o microscope-mem \
  https://github.com/silentnoisehun/microscope-memory/releases/latest/download/microscope-mem-linux-x86_64
chmod +x microscope-mem

# Windows
curl -L -o microscope-mem.exe \
  https://github.com/silentnoisehun/microscope-memory/releases/latest/download/microscope-mem.exe
```

**Option B — Build from source**:
```bash
cargo build --release --locked --features embeddings --bin microscope-mem
# Binary: ./target/release/microscope-mem
```

### 4. Run (60-question pilot)

```bash
# Create 60-question subset (10 per type, seed=42)
python scripts/eval_longmemeval/make_sub.py longmemeval_s_cleaned.json sub60.json

# Run Microscope engine
python scripts/eval_longmemeval/run_engine_parallel.py sub60.json eng60.json \
  --bin ./microscope-mem --workers 4  # or ./target/release/microscope-mem

# Run FAISS baseline
python scripts/eval_longmemeval/run_faiss_parallel.py sub60.json fa60.json --workers 4

# Score
python scripts/eval_longmemeval/score.py eng60.json fa60.json
```

`run_engine.py` and `run_faiss.py` (the serial versions) are kept and produce
exactly the same output; the `*_parallel.py` variants only change how many
questions are in flight at once.

### 5. Full 500-question run

```bash
python scripts/eval_longmemeval/run_engine_parallel.py longmemeval_s_cleaned.json eng500.json \
  --bin ./microscope-mem --workers 4
python scripts/eval_longmemeval/run_faiss_parallel.py longmemeval_s_cleaned.json fa500.json --workers 4
python scripts/eval_longmemeval/score.py eng500.json fa500.json
```

> **Note:** The full run takes about an hour with 4 workers. The runner saves after
> every question — safe to interrupt and resume.

---

## Script Reference

| Script | Purpose |
|---|---|
| `make_sub.py` | Sample N questions per type from the full dataset (deterministic: the first N per category, in file order) |
| `run_engine.py` | Run `microscope-mem` on every question, save JSON results (serial) |
| `run_engine_parallel.py` | Same measurement, several questions in flight (the one the reproduce scripts use) |
| `run_faiss.py` | Run FAISS `IndexFlatIP` baseline (serial) |
| `run_faiss_parallel.py` | Same baseline, parallel |
| `score.py` | Compute NDCG@10, T_R@1/3/5/10, S_any@10 by category |
| `published_results.json` | The published table (the source of truth for the README numbers) |
| `verify_published.py` | Compare a fresh run with `published_results.json`; prints `REPRODUCED` or `MISMATCH` and exits non-zero on a mismatch |

### The reproducibility contract

The one-click scripts do not only print numbers, they **check** them:

1. the dataset is verified against its published SHA-256 (`d6f21ea9d60a0d56f34a05b609c79c88a451d2ae03597821ea3d5a9678c3a442`) — a different dataset means a different measurement, so a mismatch is fatal;
2. the downloaded binary is verified against the release's `SHA256SUMS` — so it is provably the artifact the published table was measured with;
3. the fresh run is compared with `published_results.json` (the same file the README table is generated from, so they cannot drift apart).

The 60-question pilot is the first ten questions per category of the same 500-question file, so the pilot and the full run are two views of one measurement: the pilot numbers are the full-run numbers restricted to those sixty questions.

---

## Flags & Environment

| Variable | Default | Effect |
|---|---|---|
| `MICROSCOPE_NO_LEARN=1` | required | Disables memory consolidation during eval |
| `MICROSCOPE_CONFIG` | auto | Path to per-question config.toml |
| `--bin` | `microscope-mem` | Path to the binary |

---

## Published Numbers

| Version | Sample | ALL NDCG@10 | FAISS | Δ | Protocol |
|---|---|---|---|---|---|
| v1.4.9 | seed=123 unseen 60q | **62.4** | 56.9 | **+5.5** | pre-registered |
| v1.4.9 | 500q (full) | *pending* | 52.2 | *TBD* | — |
| v1.4.8 | 500q (full) | 53.2 | 52.2 | +1.0 | confirmed |
| v1.4.8 | pilot 60q | 54.8 | 51.4 | +3.4 | — |
