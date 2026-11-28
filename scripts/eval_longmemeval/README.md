# LongMemEval-S Retrieval Evaluation Harness

Reproducible, zero-cost, retrieval-only benchmark comparing `microscope-mem` against `FAISS IndexFlatIP` on LongMemEval-S (`all-MiniLM-L6-v2`, `max_depth=3`, `MICROSCOPE_NO_LEARN=1`).

## Quick Start

1. Download `longmemeval_s_cleaned.json` from Hugging Face (`xiaowu0162/longmemeval-cleaned`):
   ```bash
   curl -L -o longmemeval_s_cleaned.json \
     https://huggingface.co/datasets/xiaowu0162/longmemeval-cleaned/resolve/main/longmemeval_s_cleaned.json
   ```
2. Install Python dependencies for the FAISS baseline and scoring:
   ```bash
   pip install faiss-cpu sentence-transformers numpy
   ```
3. Build or download `microscope-mem` (`--features embeddings`):
   ```bash
   cargo build --release --locked --features embeddings --bin microscope-mem
   ```
4. Run the 60-question pilot (10 non-abstention questions per type) or the full 500-question set:
   ```bash
   python scripts/eval_longmemeval/make_sub.py longmemeval_s_cleaned.json sub60.json
   python scripts/eval_longmemeval/run_engine.py sub60.json eng60.json --bin ./target/release/microscope-mem
   python scripts/eval_longmemeval/run_faiss.py sub60.json fa60.json
   python scripts/eval_longmemeval/score.py eng60.json fa60.json
   ```
   For the full 500-question set, pass `longmemeval_s_cleaned.json` directly to `run_engine.py` and `run_faiss.py`. Abstention questions (`*_abs`) are tracked separately by `score.py`.
