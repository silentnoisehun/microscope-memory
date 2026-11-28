import json
import math
import sys
from pathlib import Path


def dcg(rels, k):
    return sum((1.0 if r else 0.0) / math.log2(i + 2) for i, r in enumerate(rels[:k]))


def score_system(data: dict):
    by_type = {}
    for rec in data.values():
        by_type.setdefault(rec["question_type"], []).append(rec)

    def agg(records):
        n = len(records)
        if n == 0:
            return {}
        ndcg10 = []
        t_rec = {k: [] for k in (1, 3, 5, 10)}
        t_any = {k: [] for k in (1, 3, 5, 10)}
        s_any = {k: [] for k in (1, 3, 5, 10)}
        s_all = {k: [] for k in (1, 3, 5, 10)}

        for rec in records:
            gold_turns = set(rec["gold_turns"])
            gold_sess = set(rec["answer_session_ids"])
            hits = rec["hits"]

            seen_t = set()
            rels = []
            for h in hits:
                tk = h.get("turn_key")
                if tk is not None:
                    if tk in seen_t:
                        continue
                    seen_t.add(tk)
                    rels.append(tk in gold_turns)
                else:
                    rels.append(False)

            idcg = dcg([True] * min(len(gold_turns), 10), 10)
            ndcg10.append((dcg(rels, 10) / idcg * 100.0) if idcg > 0 else 0.0)

            for k in (1, 3, 5, 10):
                found_t = sum(1 for r in rels[:k] if r)
                t_rec[k].append((found_t / len(gold_turns) * 100.0) if gold_turns else 0.0)
                t_any[k].append(100.0 if found_t > 0 else 0.0)

                seen_s = []
                for h in hits[:k]:
                    sid = h.get("session_id")
                    if sid and sid not in seen_s:
                        seen_s.append(sid)
                s_any[k].append(100.0 if (set(seen_s) & gold_sess) else 0.0)
                s_all[k].append(100.0 if gold_sess and gold_sess.issubset(set(seen_s)) else 0.0)

        out = {"n": n, "ndcg10": sum(ndcg10) / n}
        for k in (1, 3, 5, 10):
            out[f"t_rec@{k}"] = sum(t_rec[k]) / n
            out[f"t_any@{k}"] = sum(t_any[k]) / n
            out[f"s_any@{k}"] = sum(s_any[k]) / n
            out[f"s_all@{k}"] = sum(s_all[k]) / n
        return out

    res = {"ALL": agg(list(data.values()))}
    for t in sorted(by_type):
        res[t] = agg(by_type[t])
    return res


def main():
    eng_raw = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
    fa_raw = json.loads(Path(sys.argv[2]).read_text(encoding="utf-8")) if len(sys.argv) > 2 else None

    eng_na = {k: v for k, v in eng_raw.items() if not v.get("is_abstention")}
    fa_na = {k: v for k, v in fa_raw.items() if not v.get("is_abstention")} if fa_raw else None
    eng = score_system(eng_na)
    fa = score_system(fa_na) if fa_na else None

    for key, e in eng.items():
        if fa and key in fa:
            f = fa[key]
            print(
                f"{key:26s} (n={e['n']:3d}) | NDCG@10: {e['ndcg10']:5.1f} vs {f['ndcg10']:5.1f} | "
                f"T_R@1/3/5/10: {e['t_rec@1']:4.1f}/{e['t_rec@3']:4.1f}/{e['t_rec@5']:4.1f}/{e['t_rec@10']:4.1f} "
                f"vs {f['t_rec@1']:4.1f}/{f['t_rec@3']:4.1f}/{f['t_rec@5']:4.1f}/{f['t_rec@10']:4.1f} | "
                f"S_any@10: {e['s_any@10']:5.1f} vs {f['s_any@10']:5.1f}"
            )
        else:
            print(
                f"{key:26s} (n={e['n']:3d}) | NDCG@10: {e['ndcg10']:5.1f} | "
                f"T_R@1/3/5/10: {e['t_rec@1']:4.1f}/{e['t_rec@3']:4.1f}/{e['t_rec@5']:4.1f}/{e['t_rec@10']:4.1f} | "
                f"S_any@10: {e['s_any@10']:5.1f} | S_all@10: {e['s_all@10']:5.1f}"
            )

    abs_e = [v for v in eng_raw.values() if v.get("is_abstention")]
    if abs_e:
        print(f"Abstention (n={len(abs_e)}): evaluated separately (gold_turns=0)")


if __name__ == "__main__":
    main()
