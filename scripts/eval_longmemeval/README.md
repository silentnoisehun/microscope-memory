# LongMemEval-S Retrieval Evaluation Harness

Reproducible, zero-cost, retrieval-only benchmark comparing `microscope-mem` against `FAISS IndexFlatIP` on LongMemEval-S.

- Zero LLM calls — pure retrieval metrics
- Same `all-MiniLM-L6-v2` embeddings on both sides
- Pre-registered protocol: [`docs/eval/PROTOCOL.md`](../../docs/eval/PROTOCOL.md)
- Results: ALL NDCG@10 **62.4** vs FAISS **56.9** (+5.5), wins all 6 categories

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

For the full 500-question run (takes ~3-4 hours on a modern CPU):
```bash
bash scripts/eval_longmemeval/reproduce.sh --full
```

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
python scripts/eval_longmemeval/run_engine.py sub60.json eng60.json \
  --bin ./microscope-mem  # or ./target/release/microscope-mem

# Run FAISS baseline
python scripts/eval_longmemeval/run_faiss.py sub60.json fa60.json

# Score
python scripts/eval_longmemeval/score.py eng60.json fa60.json
```

### 5. Full 500-question run

```bash
python scripts/eval_longmemeval/run_engine.py longmemeval_s_cleaned.json eng500.json \
  --bin ./microscope-mem
python scripts/eval_longmemeval/run_faiss.py longmemeval_s_cleaned.json fa500.json
python scripts/eval_longmemeval/score.py eng500.json fa500.json
```

> **Note:** The full run takes ~3-4 hours. `run_engine.py` saves after every question — safe to interrupt and resume.

---

## Script Reference

| Script | Purpose |
|---|---|
| `make_sub.py` | Sample N questions per type from the full dataset |
| `run_engine.py` | Run `microscope-mem` on every question, save JSON results |
| `run_faiss.py` | Run FAISS `IndexFlatIP` baseline |
| `score.py` | Compute NDCG@10, T_R@1/3/5/10, S_any@10 by category |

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
