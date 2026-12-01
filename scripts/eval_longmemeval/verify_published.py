"""Compare a fresh reproduction run against the published numbers.

The published table lives in `published_results.json` next to this file, so
the table in the README and the check that the reproduction matches it come
from the same source and cannot drift apart.

Usage:
  python verify_published.py <engine_json> <faiss_json> [--mode full|pilot]

Exit code 0 when the reproduction matches, 1 when it does not.
"""
import importlib.util
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent

spec = importlib.util.spec_from_file_location("score", REPO / "scripts/eval_longmemeval/score.py")
score = importlib.util.module_from_spec(spec)
spec.loader.exec_module(score)

TOLERANCE = 0.05  # NDCG points; the run is deterministic, this only absorbs float noise

args = [a for a in sys.argv[1:] if not a.startswith("--")]
mode = "full"
for a in sys.argv[1:]:
    if a.startswith("--mode="):
        mode = a.split("=", 1)[1]

eng_path = Path(args[0])
fa_path = Path(args[1])
published = json.loads((HERE / "published_results.json").read_text(encoding="utf-8"))


def drop_abstentions(data):
    return {k: v for k, v in data.items() if not v.get("is_abstention")}


eng = drop_abstentions(json.loads(eng_path.read_text(encoding="utf-8")))
fa = drop_abstentions(json.loads(fa_path.read_text(encoding="utf-8")))

# The pilot is the first ten questions per category of the same file, so the
# full run and the pilot run are two views of the same measurement.
if mode == "pilot":
    ids = set()
    by_type = {}
    for q in json.loads((REPO / "longmemeval_s_cleaned.json").read_text(encoding="utf-8")):
        if str(q["question_id"]).endswith("_abs"):
            continue
        by_type.setdefault(q["question_type"], []).append(q["question_id"])
    for qt in sorted(by_type):
        ids.update(by_type[qt][:10])
    eng = {k: v for k, v in eng.items() if k in ids}
    fa = {k: v for k, v in fa.items() if k in ids}

paired = sorted(set(eng) & set(fa))
eng = {k: eng[k] for k in paired}
fa = {k: fa[k] for k in paired}
eng_scores = score.score_system(eng)
fa_scores = score.score_system(fa)

expected = published["pilot_60" if mode == "pilot" else "full_500"]
print(f"mode={mode}  paired questions={len(paired)}  published version={published['version']}")
print()
hdr = (f"{'metric':26s} {'published':>10s} {'reproduced':>11s} {'engine':>8s} {'faiss':>8s} "
       f"{'delta':>7s} {'':>4s}")
print(hdr)
print("-" * len(hdr))

problems = []


def check(label, want, got):
    delta = got - want
    ok = abs(delta) <= TOLERANCE
    if not ok:
        problems.append(f"{label}: published {want:.2f}, reproduced {got:.2f} (delta {delta:+.2f})")
    return ok


rows = [
    ("ALL NDCG@10", expected["all"]["ndcg10"], eng_scores["ALL"]["ndcg10"]),
    ("ALL turn recall@10", expected["all"]["t_rec@10"], eng_scores["ALL"]["t_rec@10"]),
]
for cat, exp in expected.get("categories", {}).items():
    if cat in eng_scores:
        rows.append((f"{cat} NDCG@10", exp["ndcg10"], eng_scores[cat]["ndcg10"]))

for label, want, got in rows:
    mark = "OK" if abs(got - want) <= TOLERANCE else "DIFF"
    print(f"{label:26s} {want:10.2f} {got:11.2f} {eng_scores['ALL']['ndcg10']:8.2f} "
          f"{fa_scores['ALL']['ndcg10']:8.2f} {got - want:+7.2f} {mark:>4s}")

print()
print(f"reproduced ALL NDCG@10 {eng_scores['ALL']['ndcg10']:.2f} vs FAISS "
      f"{fa_scores['ALL']['ndcg10']:.2f} ({eng_scores['ALL']['ndcg10'] - fa_scores['ALL']['ndcg10']:+.2f})")
print(f"reproduced ALL turn recall@10 {eng_scores['ALL']['t_rec@10']:.2f}% vs FAISS "
      f"{fa_scores['ALL']['t_rec@10']:.2f}% "
      f"({eng_scores['ALL']['t_rec@10'] - fa_scores['ALL']['t_rec@10']:+.2f})")

if problems:
    print()
    print("MISMATCH — the reproduction does not match the published numbers:")
    for p in problems:
        print(f"  - {p}")
    sys.exit(1)

print()
print("REPRODUCED — the fresh run matches the published numbers.")
sys.exit(0)
