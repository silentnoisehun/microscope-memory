#!/usr/bin/env python3
"""Corrections, Not Overwrites — two-agent workflow on one Meko datapack.

Microscope rules on Meko memory:
- decision stored with reason (kind=decision)
- correction beside original (kind=correction, supersedes=<id>), original kept
- dream separate (kind=dream), never returned as fact
- recall shows the memory used; trace answers "why did the agent do that?"

Backends:
- LocalDatapack: file-backed mock with the same tool names (memory_add,
  context_search, memory_get_all) for offline demo/tests. Honestly labelled.
- MekoDatapack: real Meko MCP/REST endpoint; key from MEKO_API_KEY env only,
  never printed. Set MEKO_ENDPOINT to your datapack MCP URL.
"""
import json, os, sys, urllib.request, uuid, pathlib

class LocalDatapack:
    name="local-mock-datapack (same tool names as Meko; offline demo)"
    def __init__(self,path): self.path=pathlib.Path(path); self.items=json.loads(self.path.read_text()) if self.path.exists() else []
    def _save(self): self.path.write_text(json.dumps(self.items,indent=1))
    def memory_add(self,text,metadata):
        item={"id":uuid.uuid4().hex[:8],"text":text,"metadata":metadata}; self.items.append(item); self._save(); return item
    def memory_get_all(self): return list(self.items)
    def context_search(self,query,kinds=("decision","correction")):
        q=set(query.lower().split()); scored=[]
        for it in self.items:
            if it["metadata"].get("kind") not in kinds: continue
            s=len(q & set(w.strip("[]—.,:") for w in it["text"].lower().split()))
            if it["metadata"].get("kind")=="correction": s+=100  # correction valid first
            scored.append((s,it))
        return [it for s,it in sorted(scored,key=lambda x:-x[0]) if s>0]

class MekoDatapack:
    name="Meko datapack (real endpoint)"
    def __init__(self):
        self.endpoint=os.environ["MEKO_ENDPOINT"]; self.key=os.environ["MEKO_API_KEY"]
    def _call(self,tool,args):
        req=urllib.request.Request(self.endpoint,data=json.dumps({"tool":tool,"arguments":args}).encode(),
            headers={"Content-Type":"application/json","Authorization":"Bearer "+self.key})
        with urllib.request.urlopen(req,timeout=30) as r: return json.loads(r.read())
    def memory_add(self,text,metadata): return self._call("memory_add",{"text":text,"metadata":metadata})
    def memory_get_all(self): return self._call("memory_get_all",{})
    def context_search(self,query,kinds=("decision","correction")):
        res=self._call("context_search",{"query":query})
        items=res if isinstance(res,list) else res.get("results",[])
        return [i for i in items if i.get("metadata",{}).get("kind") in kinds]

def datapack():
    if os.environ.get("MEKO_ENDPOINT") and os.environ.get("MEKO_API_KEY"): return MekoDatapack()
    return LocalDatapack(os.environ.get("DATAPACK_FILE","datapack.json"))

def decide(dp,author,topic,decision,reason):
    return dp.memory_add(f"[{topic}] {decision} — because {reason}",
        {"kind":"decision","topic":topic,"author":author,"reason":reason,"status":"valid"})
def correct(dp,author,topic,decision,reason,supersedes):
    return dp.memory_add(f"[{topic}] CORRECTION: {decision} — because {reason}",
        {"kind":"correction","topic":topic,"author":author,"reason":reason,"status":"valid","supersedes":supersedes})
def dream(dp,author,text):
    return dp.memory_add(text,{"kind":"dream","author":author,"status":"reverie"})
def recall(dp,topic):
    hits=dp.context_search(topic)
    return hits[0] if hits else None
def trace(dp,topic):
    items=[i for i in dp.memory_get_all() if i["metadata"].get("topic")==topic]
    return items
