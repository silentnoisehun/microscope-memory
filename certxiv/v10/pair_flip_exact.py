#!/usr/bin/env python3
"""Exact pair-flip recomputation (certXiv v9 points 1+2). Stdlib only.

Grid (v8 synthetic, exact decimals): d=-1.50..2.85 step 0.05 (88 values),
L=-0.06..0.28 step 0.02 (18 values), 1584 points, w=1.10.
  old(d,L) = (1.10*d if d<0 else d/1.10) + L
  new(d,L) = (d+1.5)/1.10 + L
Exact integers: d=D/20, L=M/50; scores x2200:
  old-neg 121D+44M; old-pos 100D+44M; new 100D+3000+44M.
Also reproduces the v8 floating-point count to show where 1,949 came from.
Writes outputs/pair_flip.json and prints a summary. No tuning, no corpus claim:
grid frequency is NOT a corpus frequency.
"""
import json
from collections import Counter
from fractions import Fraction
from pathlib import Path

OUT = Path(__file__).parent / "outputs" / "pair_flip.json"


def main():
    pts = [(D, M) for D in range(-30, 58) for M in range(-3, 15)]
    assert len(pts) == 1584

    def old_num(D, M):
        return (121 * D + 44 * M) if D < 0 else (100 * D + 44 * M)

    def new_num(D, M):
        return 100 * D + 3000 + 44 * M

    c = Counter()
    for i, (D1, M1) in enumerate(pts):
        o1, n1 = old_num(D1, M1), new_num(D1, M1)
        for D2, M2 in pts[i + 1:]:
            o, n = o1 - old_num(D2, M2), n1 - new_num(D2, M2)
            cls = ("neg-neg" if D1 < 0 and D2 < 0
                   else "pos-pos" if D1 >= 0 and D2 >= 0 else "neg-pos")
            c["total"] += 1
            c[cls] += 1
            if o == 0:
                c["old_tie"] += 1; c[cls + "_old_tie"] += 1
            if n == 0:
                c["new_tie"] += 1; c[cls + "_new_tie"] += 1
            if o == 0 and n == 0:
                c["both_tie"] += 1
            if o == 0 or n == 0:
                c["any_tie"] += 1; c[cls + "_any_tie"] += 1
            if o * n < 0:
                c["strict_reversal"] += 1; c[cls + "_reversal"] += 1

    # Formula check, neg-neg: d_i<d_j<0, Delta=d_j-d_i, a=L_i-L_j.
    # Strict reversal iff Delta/1.10 < a < 1.10*Delta.
    w = Fraction(11, 10)
    f, max_delta, max_a = 0, Fraction(0), Fraction(0)
    neg = [(Fraction(D, 20), Fraction(M, 50))
           for D in range(-30, 0) for M in range(-3, 15)]
    for d1, L1 in neg:
        for d2, L2 in neg:
            if d1 < d2:
                delta, a = d2 - d1, L1 - L2
                if delta / w < a < w * delta:
                    f += 1
                    max_delta, max_a = max(max_delta, delta), max(max_a, a)

    # v8 float reproduction (float grid, ties skipped) + exact-vs-float audit.
    wf = 1.10
    ptsf = [(d, L) for d in (-1.5 + i * 0.05 for i in range(88))
            for L in (-0.06 + j * 0.02 for j in range(18))]
    assert len(ptsf) == 1584

    def oldf(d, L):
        return (d * wf if d < 0 else d / wf) + L

    def newf(d, L):
        return (d + 1.5) / wf + L

    cf, audit = Counter(), Counter()
    for i, (d1, L1) in enumerate(ptsf):
        D1, M1 = pts[i]
        o1e, n1e = old_num(D1, M1), new_num(D1, M1)
        for j in range(i + 1, len(ptsf)):
            d2, L2 = ptsf[j]
            D2, M2 = pts[j]
            oe, ne = o1e - old_num(D2, M2), n1e - new_num(D2, M2)
            o, n = oldf(d1, L1) - oldf(d2, L2), newf(d1, L1) - newf(d2, L2)
            cls = ("neg-neg" if d1 < 0 and d2 < 0
                   else "pos-pos" if d1 >= 0 and d2 >= 0 else "neg-pos")
            cf["total"] += 1
            exact = ("tie" if oe == 0 or ne == 0
                     else "reversal" if oe * ne < 0 else "same")
            if o == 0 or n == 0:
                cf["any_tie"] += 1
                fl = "tie"
            else:
                cf["non_tie"] += 1
                fl = "reversal" if (o < 0) != (n < 0) else "same"
                if fl == "reversal":
                    cf["flips"] += 1; cf[cls + "_flips"] += 1
            audit[f"exact_{exact}__float_{fl}"] += 1

    res = {
        "grid": {"points": 1584, "d": "-1.50..2.85 step 0.05 (88)",
                 "L": "-0.06..0.28 step 0.02 (18)", "w": 1.10},
        "exact": dict(sorted(c.items())),
        "non_tie_pairs": c["total"] - c["any_tie"],
        "strict_reversal_share_all": float(Fraction(c["strict_reversal"], c["total"])),
        "negneg_reversal_share_negneg": float(Fraction(c["neg-neg_reversal"], c["neg-neg"])),
        "formula_negneg_strict": f,
        "formula_matches_direct": f == c["neg-neg_reversal"],
        "max_Delta_among_negneg_reversals": float(max_delta),
        "max_a_among_negneg_reversals": float(max_a),
        "coeff_change_w_minus_1_over_w": float(w - 1 / w),          # 21/110
        "coeff_change_times_L_range_0.34": float((w - 1 / w) * Fraction(34, 100)),
        "Delta_strict_upper_bound": float(w * Fraction(34, 100)),   # 0.374, not 0.065
        "float_v8_reproduction": dict(sorted(cf.items())),
        "exact_vs_float_audit": dict(sorted(audit.items())),
        "note": "0.0649 is max change of normalised gap contribution, NOT a bound on Delta. "
                "Grid frequency is not corpus frequency.",
    }
    OUT.parent.mkdir(exist_ok=True)
    OUT.write_text(json.dumps(res, indent=1) + "\n")
    print(json.dumps(res, indent=1))


if __name__ == "__main__":
    main()
