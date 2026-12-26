#!/usr/bin/env python3
"""Reconstruct the 1,280 canonical transformed texts (T1-T10) from
corpus-v6.jsonl alone. Stdlib only, no network, no absolute paths.

Definitions extracted verbatim (FILLER list + wc/trunc/pad_to/
filler_text/fact_turn/speaker + the per-topic construction loop) from
certxiv/v10/controls/controls.py
sha256 f729a8dc3d9ac64d47d1e04b12aa30649cad1391bf6045bac113df517cf1198e
which implemented the frozen v10 PROTOCOL.md
sha256 b2f4835c93e6e47662f881011175f8ac6cfa7fc3918ee3ca5e668b431477ac87.
The embedding/ranking parts of controls.py are not included; the
transformed embeddings already ship and are hash-checked separately.

Usage: python3 reconstruct_transformed_texts.py [corpus-v6.jsonl]
Writes transformed_texts.jsonl in the current directory, rows sorted
by id, {"id", "text", "words"} per row, ensure_ascii=False.
Expected sha256:
  cafafac77a692091c1ee03b3e42d7efd7e255af0bba567e95ca1e19dcb5632cd
(1,280 rows = per topic: T1,T2,T3,T5,T6,T7,T9,T10 x40 = 320, plus
T4 and T8 x12 indices x40 = 960.)
"""
import json, sys
from collections import defaultdict

FILLER = [
 "The weather has been changeable lately, with rain one day and sun the next.",
 "There are always errands to run and small jobs waiting around the house.",
 "The bus was late again this morning and the timetable felt like fiction.",
 "A neighbour mentioned the garden fence and the hedge that needs trimming.",
 "The hallway drawer still holds old receipts, batteries, and spare keys.",
 "Shopping took longer than planned because the shop was busy at lunchtime.",
 "The radio played in the background while the kettle boiled for tea.",
 "Someone left a note about the bins and the recycling collection day.",
]

def wc(s): return len(s.split())
def trunc(s, n): return " ".join(s.split()[:n])
def pad_to(base, target_words, filler_words):
    bw = base.split()
    if len(bw) >= target_words: return " ".join(bw[:target_words])
    need = target_words - len(bw)
    reps = (filler_words * (need // len(filler_words) + 1))[:need]
    return " ".join(bw + reps)
def filler_text(n):
    fw = " ".join(FILLER).split()
    return " ".join((fw * (n // len(fw) + 1))[:n])

def build(rows):
    docs = [r for r in rows if r["kind"] != "query"]
    sources = [d for d in docs if d["kind"] == "source"]
    gt = {d["topic"]: d for d in sources if d["ground_truth_for"] is not None}
    dist0 = {t: next(d for d in sources if d["id"] == f"dist{t}_0")
             for t in range(40)}
    plain = defaultdict(dict)
    for d in docs:
        if d["kind"] == "reflection" and not d["drifted"]:
            plain[d["topic"]][d["refl_index"]] = d
    assert len(sources) == 720 and len(gt) == 40
    def fact_turn(t):
        line = gt[t]["text"].split("\n")[2]
        return line.split(": ", 1)[1] if ": " in line else line
    def speaker(t):
        return gt[t]["text"].split("\n")[2].split(":")[0]
    trans = {}
    def add_trans(cond, t, text, idx=None):
        tid = f"{cond}__t{t}" + (f"__i{idx}" if idx is not None else "")
        trans[tid] = text
        return tid
    for t in range(40):
        ref0, ft, g = plain[t][0]["text"], fact_turn(t), gt[t]["text"]
        L = min(wc(ref0), wc(ft))
        add_trans("T1", t, trunc(ft, L))
        add_trans("T2", t, trunc(ref0, L))
        fw = " ".join(FILLER).split()
        add_trans("T3", t, pad_to(ref0, wc(g), fw))
        for i in range(12):
            add_trans("T4", t, pad_to(plain[t][i]["text"], wc(g), fw), i)
        add_trans("T5", t, pad_to(ref0, wc(g), dist0[t]["text"].split()))
        turns = g.split("\n"); turns[2] = f"{speaker(t)}: {ref0}"
        add_trans("T6", t, "\n".join(turns))
        add_trans("T7", t, f"Key point — {ft} Worth remembering for next time.")
        for i in range(12):
            add_trans("T8", t, trunc(plain[t][i]["text"], 20), i)
        add_trans("T9", t, filler_text(wc(ref0)))
        add_trans("T10", t, trunc(g, 42))
    return trans

def main():
    path = sys.argv[1] if len(sys.argv) > 1 else "corpus-v6.jsonl"
    rows = [json.loads(l) for l in open(path, encoding="utf-8")]
    trans = build(rows)
    with open("transformed_texts.jsonl", "w", encoding="utf-8") as f:
        for tid, txt in sorted(trans.items()):
            f.write(json.dumps({"id": tid, "text": txt, "words": wc(txt)},
                               ensure_ascii=False) + "\n")
    print(f"transformed_texts={len(trans)}")

if __name__ == "__main__":
    main()
