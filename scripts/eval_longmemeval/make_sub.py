import json
import sys
from pathlib import Path

SRC = Path(sys.argv[1]) if len(sys.argv) > 1 else Path("longmemeval_s_cleaned.json")
DST = Path(sys.argv[2]) if len(sys.argv) > 2 else Path("sub60.json")

data = json.loads(SRC.read_text(encoding="utf-8"))
non_abs = [q for q in data if not str(q["question_id"]).endswith("_abs")]

by_type = {}
for q in non_abs:
    by_type.setdefault(q["question_type"], []).append(q)

sub = []
for qtype in sorted(by_type):
    sub.extend(by_type[qtype][:10])

DST.write_text(json.dumps(sub, ensure_ascii=False), encoding="utf-8")
gold_turns = sum(1 for q in sub for s in q["haystack_sessions"] for t in s if t.get("has_answer"))
print(f"Wrote {len(sub)} questions to {DST} ({gold_turns} gold turns)")
