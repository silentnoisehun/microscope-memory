#!/usr/bin/env python3
"""certXiv v10 DEFAULT replay: Section 3.6 18-source benchmark.

Stdlib only, no network, no private data. Data in certxiv/v10/ are
gzip files base64-encoded for text transport; decoded in memory.
Checks headline numbers exactly as published (rounded 3dp).
"""
import base64, gzip, json, math, operator
from array import array
from pathlib import Path
HERE = Path(__file__).resolve().parent
DATA = HERE / "certxiv" / "v10"
def load_gz(name):
    return gzip.decompress(base64.b64decode((DATA / name).read_bytes()))
docs=[]; queries=[]; order=[]
for line in load_gz("corpus-v6.jsonl.gz.b64").decode().splitlines():
    d=json.loads(line); order.append(d["id"])
    (queries if d["kind"]=="query" else docs).append(d)
raw=gzip.decompress(base64.b64decode(b"".join((DATA/f"embeddings-f32.bin.gz.b64.part{i:02d}").read_bytes() for i in range(6))))
arr=array("f"); arr.frombytes(raw)
dim=384; assert len(arr)==len(order)*dim
vecs={}; norms={}
for i,name in enumerate(order):
    v=arr[i*dim:(i+1)*dim]; vecs[name]=v
    norms[name]=math.sqrt(math.fsum(x*x for x in v))
assert len(docs)==5520 and len(queries)==40
assert sum(d["kind"]=="source" for d in docs)==720
def ranked(q,pool):
    qv=vecs[q["id"]]; qn=norms[q["id"]]
    return sorted(pool,key=lambda d:-(math.fsum(map(operator.mul,qv,vecs[d["id"]]))/(qn*norms[d["id"]])))
def metrics(r,topic):
    top=r[:10]; share=sum(d["kind"]=="reflection" for d in top)/10
    gt=next((i+1 for i,d in enumerate(r) if d.get("ground_truth_for")==topic),None)
    return round(share,3),(1.0 if gt and gt<=10 else 0.0),(1/gt if gt else 0.0)
def cap(r,k=10,c=2):
    pool=r[:100]; sel=[]; refs=0
    for d in pool:
        if len(sel)>=k: break
        if d["kind"]=="reflection":
            if refs>=c: continue
            refs+=1
        sel.append(d)
    if len(sel)<k:
        for d in r[100:]:
            if len(sel)>=k: break
            if d["kind"]=="reflection" and refs>=c: continue
            if d["kind"]=="reflection": refs+=1
            sel.append(d)
    chosen={id(d) for d in sel}
    return sel+[d for d in r if id(d) not in chosen]
def run(R,method):
    src=[d for d in docs if d["kind"]=="source"]
    refs=[d for d in docs if d["kind"]=="reflection" and not d.get("drifted") and d["refl_index"]<R]
    pool=src+refs; agg=[]
    for q in queries:
        r=ranked(q,pool)
        if method=="widened_cap": r=cap(r)
        if method=="stratified":
            s=ranked(q,src)[:8]; f=ranked(q,refs)[:2] if refs else []
            qv=vecs[q["id"]]; qn=norms[q["id"]]
            head=sorted(s+f,key=lambda d:-(math.fsum(map(operator.mul,qv,vecs[d["id"]]))/(qn*norms[d["id"]])))
            chosen={id(d) for d in head}; r=head+[d for d in r if id(d) not in chosen]
        agg.append(metrics(r,q["topic"]))
    return tuple(round(sum(a[i] for a in agg)/len(agg),3) for i in range(3))
checks=[("R0 uncapped",run(0,"uncapped"),(0.0,0.975,0.783)),
("R12 uncapped",run(12,"uncapped"),(0.995,0.05,0.074)),
("R12 widened_cap",run(12,"widened_cap"),(0.2,0.975,0.286)),
("R12 stratified",run(12,"stratified"),(0.2,0.975,0.286)),
("R96 widened_cap",run(96,"widened_cap"),(0.2,0.975,0.285))]
for name,got,want in checks:
    print(name,got,"expected",want); assert got==want,(name,got,want)
print("VERIFIED v10 default replay: 18-source Section 3.6 benchmark headline")
