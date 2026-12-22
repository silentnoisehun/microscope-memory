#!/usr/bin/env python3
import os, sys, tempfile
sys.path.insert(0, os.path.dirname(__file__))
os.environ.setdefault("DATAPACK_FILE", os.path.join(tempfile.mkdtemp(),"datapack.json"))
from bridge import datapack, decide, correct, dream, recall, trace

dp=datapack(); print("Backend:",dp.name)
print("\nAgent A (session 1) decides:")
d=decide(dp,"agent-a","release day","Ship workshop build Friday","venue demo Saturday, Friday leaves buffer")
print(" stored:",d["text"])
print("\nAgent B (fresh session) recalls, shows memory used:")
r=recall(dp,"release day"); print(" used:",r["text"])
print("\nDecision changes — correction beside original, never overwrite:")
c=correct(dp,"agent-a","release day","Ship workshop build Monday","venue moved demo to Tuesday, Monday keeps buffer",d["id"])
print(" stored:",c["text"])
print("\nAgent B recalls again:")
r=recall(dp,"release day"); print(" used:",r["text"]); assert "Monday" in r["text"]
print("\nDecision trace — why did the agent do that?")
for it in trace(dp,"release day"): print(f" {it['metadata']['kind']}: {it['text']}")
print("\nDream stored separately, never fact:")
dream(dp,"agent-b","[release day] dreamed the build shipped itself")
r=recall(dp,"release day"); assert "dreamed" not in r["text"]; print(" fact recall still:",r["text"])
# measurement: full-context dump vs context_search result size (chars/4 ~ tokens)
all_text=" ".join(i["text"] for i in dp.memory_get_all())
print(f"\nMeasurement (this mock run): full context ~{len(all_text)//4} tokens vs search result ~{len(r['text'])//4} tokens")
print("\nDEMO OK")
