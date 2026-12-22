#!/usr/bin/env python3
"""certXiv v2 verify: arithmetic + public synthetic self-echo benchmark.
Stdlib only, no network, no private memory. Deterministic (seed 42).

Synthetic design (mechanism demonstration, NOT a Microscope measurement):
40 topics. Per topic query = 4 topic terms. Corpus per topic:
 1 ground-truth source (topic terms once + 12 noise tokens: messy record),
 12 reflections (topic terms repeated, dense query-shaped commentary),
 plus shared distractors. Ranking by token-vector cosine (pure-cosine
ablation) vs hybrid (cosine + layer/access/time boosts favouring
reflections, mirroring live-loop style boosts). Fix: widened pool
max(10k,k+40), reflection cap 2 applied last.
Metrics vs ground-truth source: Recall@10, MRR, NDCG@10, reflection share.
"""
import math, random
from collections import Counter

# --- arithmetic from v1 (unchanged claims) ---
table=[(5,5,5,True),(8,2,8,False),(9,2,10,False),(8,2,8,False),(9,2,9,False),
       (8,2,8,False),(8,8,8,True),(9,2,9,False),(10,2,10,False)]
for before,after,control,exempt in table:
    if not exempt: assert 8<=before<=10 and after==2
assert max(10*10,10+40)==100
assert abs((58.16-52.20)-5.96)<0.02 and 4.11<5.97<7.81
# corrected category claim: NOT ahead in all six
assert 94.6 < 98.2  # single-session-assistant turn recall: FAISS ahead

# --- synthetic benchmark ---
rng=random.Random(42)
TOPICS=40; K=10
def vec(tokens): return Counter(tokens)
def cosine(a,b):
    dot=sum(a[t]*b.get(t,0) for t in a)
    na=math.sqrt(sum(v*v for v in a.values())); nb=math.sqrt(sum(v*v for v in b.values()))
    return dot/(na*nb) if na and nb else 0.0

docs=[]  # (id, kind, topic, vector, access, age_days)
for t in range(TOPICS):
    terms=[f"t{t}w{i}" for i in range(4)]
    noise=[f"noise{rng.randrange(500)}" for _ in range(12)]
    docs.append((f"src{t}","source",t,vec(terms+noise),0.2,300))
    for r in range(12):
        docs.append((f"ref{t}_{r}","reflection",t,vec(terms*3+[f"meta{r}"]),0.9,10))
    for d in range(20):  # related non-ground-truth sources sharing 2 terms
        docs.append((f"rel{t}_{d}","source",-1,vec(terms[:2]+[f"y{t}_{d}_{i}" for i in range(10)]),0.2,300))

def rank(query_terms, hybrid):
    q=vec(query_terms); scored=[]
    for did,kind,topic,v,access,age in docs:
        s=cosine(q,v)
        if hybrid:  # layer + access + recency boosts (ablation turns these off)
            s += (0.05 if kind=="reflection" else 0.0) + 0.10*access*0.1 + 0.02*math.exp(-age/365)
        if cosine(q,v)>0:  # candidate pool: positive-similarity only, as in ANN retrieval
            scored.append((s,did,kind,topic))
    scored.sort(reverse=True)
    return scored

def capped(scored,k=K,cap=2):
    pool=scored[:max(10*k,k+40)]; out=[]; refs=0
    for item in pool:
        if item[2]=="reflection" and refs>=cap: continue
        out.append(item); refs+= item[2]=="reflection"
        if len(out)==k: break
    if len(out)<k:  # overflow only if pool lacks non-reflections
        for item in pool:
            if item not in out: out.append(item)
            if len(out)==k: break
    return out

def metrics(select, hybrid):
    rec=mrr=ndcg=refshare=0.0
    for t in range(TOPICS):
        top=select(rank([f"t{t}w{i}" for i in range(4)],hybrid))
        ids=[d for _,d,_,_ in top]
        refshare+=sum(1 for _,_,kind,_ in top if kind=="reflection")/K
        if f"src{t}" in ids:
            r=ids.index(f"src{t}")+1; rec+=1; mrr+=1/r; ndcg+=1/math.log2(r+1)
    n=TOPICS
    return rec/n,mrr/n,ndcg/n,refshare/n

conds={
 "pure-cosine, no cap":      metrics(lambda s:s[:K],False),
 "hybrid boosts, no cap":    metrics(lambda s:s[:K],True),
 "pure-cosine, cap=2 widened":metrics(capped,False),
 "hybrid, cap=2 widened":    metrics(capped,True),
}
for name,(r,m,nd,rs) in conds.items():
    print(f"{name:28s} Recall@10={r:.3f} MRR={m:.3f} NDCG@10={nd:.3f} reflection_share={rs:.3f}")
# mechanism assertions: dominance before, bounded after, source recovered
assert conds["pure-cosine, no cap"][3]>=0.8
assert conds["pure-cosine, cap=2 widened"][3]<=0.2+1e-9
assert conds["pure-cosine, cap=2 widened"][0] > conds["pure-cosine, no cap"][0]
print("VERIFIED v2 arithmetic, corrected category claim, synthetic self-echo benchmark (seed 42, no private data)")
