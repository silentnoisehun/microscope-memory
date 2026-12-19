"""End-to-end QA accuracy comparison over saved LongMemEval-S retrieval hit lists.

Feeds the exact same reader LLM and judge LLM with top-k retrieved snippets
from Microscope and FAISS on a stratified non-abstention sample.
"""

import argparse
import json
import os
import random
import time
from collections import defaultdict
from openai import OpenAI


def load_turn_text(item, turn_key):
    try:
        s_idx_s, t_idx_s = turn_key.split(":")
        s_idx, t_idx = int(s_idx_s), int(t_idx_s)
        turn = item["haystack_sessions"][s_idx][t_idx]
        date = item["haystack_dates"][s_idx] if s_idx < len(item["haystack_dates"]) else ""
        role = turn.get("role", "unknown")
        content = turn.get("content", "")
        if len(content) > 1200:
            content = content[:1200] + " ...[truncated]"
        return f"[{date}] {role}: {content}"
    except Exception:
        return None


def build_context(item, hits, top_k=3):
    lines = []
    seen = set()
    for h in hits:
        tk = h.get("turn_key")
        if not tk or tk in seen:
            continue
        seen.add(tk)
        txt = load_turn_text(item, tk)
        if txt:
            lines.append(f"{len(lines) + 1}. {txt}")
        if len(lines) >= top_k:
            break
    return "\n".join(lines)


def call_chat(client, model, system_prompt, user_prompt, max_tokens=256):
    for attempt in range(5):
        try:
            resp = client.chat.completions.create(
                model=model,
                messages=[
                    {"role": "system", "content": system_prompt},
                    {"role": "user", "content": user_prompt},
                ],
                temperature=0.0,
                max_tokens=max_tokens,
            )
            return (resp.choices[0].message.content or "").strip()
        except Exception as e:
            wait = min(30, 2 ** attempt)
            print(f"  [retry {attempt+1}] {str(e)[:100]} -> sleep {wait}s", flush=True)
            time.sleep(wait)
    return ""


def reader_answer(client, model, question, q_date, context):
    sys_p = (
        "You are a helpful assistant answering a user's question based ONLY on the "
        "retrieved conversation snippets below. Be concise and direct. "
        "If the snippets do not contain enough information, say 'I do not know.'"
    )
    usr_p = (
        f"Question date: {q_date}\n"
        f"Question: {question}\n\n"
        f"Retrieved conversation snippets:\n{context}\n\n"
        f"Answer:"
    )
    return call_chat(client, model, sys_p, usr_p, max_tokens=256)


def judge_answer(client, model, question, gold_answer, pred_answer):
    sys_p = (
        "You are an impartial evaluator. Compare the predicted answer to the gold reference answer. "
        "Reply with ONLY 'YES' if the predicted answer correctly captures the gold answer (equivalent facts/numbers/names), "
        "or 'NO' if it is wrong, incomplete on the key fact, or says it does not know."
    )
    usr_p = (
        f"Question: {question}\n"
        f"Gold answer: {gold_answer}\n"
        f"Predicted answer: {pred_answer}\n\n"
        f"Verdict (YES or NO):"
    )
    out = call_chat(client, model, sys_p, usr_p, max_tokens=128).upper()
    return 1 if "YES" in out and "NO" not in out[:4] else 0


def bootstrap_ci(diffs, n_boot=10000, seed=42):
    rng = random.Random(seed)
    n = len(diffs)
    means = []
    for _ in range(n_boot):
        s = sum(diffs[rng.randrange(n)] for _ in range(n))
        means.append(s / n)
    means.sort()
    return means[int(0.025 * n_boot)], means[int(0.975 * n_boot)]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--dataset", required=True, help="Path to longmemeval_s_cleaned.json")
    ap.add_argument("--faiss", required=True, help="Path to FAISS 500q hit JSON")
    ap.add_argument("--engine", required=True, help="Path to Microscope 500q hit JSON")
    ap.add_argument("--out", required=True, help="Output JSON path")
    ap.add_argument("--per-cat", type=int, default=10)
    ap.add_argument("--top-k", type=int, default=3)
    ap.add_argument("--model", required=True, help="OpenAI-compatible model ID")
    ap.add_argument("--base-url", default="https://api.openai.com/v1")
    ap.add_argument("--api-key-env", default="OPENAI_API_KEY")
    ap.add_argument("--seed", type=int, default=42)
    args = ap.parse_args()

    api_key = "local" if args.api_key_env == "LOCAL_ROUTER" else os.environ.get(args.api_key_env)
    if not api_key:
        raise SystemExit(f"Missing env var: {args.api_key_env}")
    client = OpenAI(base_url=args.base_url, api_key=api_key, timeout=45)

    ds = json.load(open(args.dataset, encoding="utf-8"))
    fa = json.load(open(args.faiss, encoding="utf-8"))
    eng = json.load(open(args.engine, encoding="utf-8"))

    by_id = {x["question_id"]: x for x in ds}
    by_cat = defaultdict(list)
    for qid, rec in sorted(eng.items()):
        if rec.get("is_abstention", False):
            continue
        if qid in fa and qid in by_id:
            by_cat[rec["question_type"]].append(qid)

    rng = random.Random(args.seed)
    selected = []
    for cat in sorted(by_cat):
        pool = list(by_cat[cat])
        rng.shuffle(pool)
        selected.extend(pool[: args.per_cat])

    results = {}
    if os.path.exists(args.out):
        try:
            results = json.load(open(args.out, encoding="utf-8")).get("per_question", {})
        except Exception:
            results = {}

    for idx, qid in enumerate(selected, 1):
        if qid in results:
            continue
        item = by_id[qid]
        q = item["question"]
        q_date = item.get("question_date", "")
        gold = str(item["answer"])
        cat = eng[qid]["question_type"]

        fa_ctx = build_context(item, fa[qid]["hits"], top_k=args.top_k)
        eng_ctx = build_context(item, eng[qid]["hits"], top_k=args.top_k)

        fa_pred = reader_answer(client, args.model, q, q_date, fa_ctx)
        eng_pred = reader_answer(client, args.model, q, q_date, eng_ctx)

        fa_ok = judge_answer(client, args.model, q, gold, fa_pred)
        eng_ok = judge_answer(client, args.model, q, gold, eng_pred)

        results[qid] = {
            "question_type": cat,
            "question": q,
            "gold": gold,
            "faiss_pred": fa_pred,
            "engine_pred": eng_pred,
            "faiss_ok": fa_ok,
            "engine_ok": eng_ok,
        }
        if idx % 5 == 0 or idx == len(selected):
            fa_acc = sum(r["faiss_ok"] for r in results.values()) / len(results) * 100
            eng_acc = sum(r["engine_ok"] for r in results.values()) / len(results) * 100
            print(f"[{idx}/{len(selected)}] done | running QA acc: Engine={eng_acc:.1f}% vs FAISS={fa_acc:.1f}%", flush=True)
            with open(args.out, "w", encoding="utf-8") as f:
                json.dump({"per_question": results}, f, ensure_ascii=False, indent=2)

    n = len(results)
    fa_acc = sum(r["faiss_ok"] for r in results.values()) / n * 100
    eng_acc = sum(r["engine_ok"] for r in results.values()) / n * 100
    diffs = [(r["engine_ok"] - r["faiss_ok"]) * 100.0 for r in results.values()]
    lo, hi = bootstrap_ci(diffs)

    cat_summary = {}
    for cat in sorted(by_cat):
        sub = [r for r in results.values() if r["question_type"] == cat]
        if sub:
            cat_summary[cat] = {
                "n": len(sub),
                "engine_acc": round(sum(r["engine_ok"] for r in sub) / len(sub) * 100, 2),
                "faiss_acc": round(sum(r["faiss_ok"] for r in sub) / len(sub) * 100, 2),
            }

    summary = {
        "model": args.model,
        "top_k": args.top_k,
        "n": n,
        "engine_acc": round(eng_acc, 2),
        "faiss_acc": round(fa_acc, 2),
        "diff_pp": round(eng_acc - fa_acc, 2),
        "ci_95_pp": [round(lo, 2), round(hi, 2)],
        "by_category": cat_summary,
        "per_question": results,
    }
    with open(args.out, "w", encoding="utf-8") as f:
        json.dump(summary, f, ensure_ascii=False, indent=2)
    print(json.dumps({k: v for k, v in summary.items() if k != "per_question"}, indent=2))


if __name__ == "__main__":
    main()
