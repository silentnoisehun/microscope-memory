#!/usr/bin/env python3
"""Microscope Memory — automatikus turn-végi mentés szűrője.

Nem LLM, hanem determinisztikus szabály-szűrő (stdlib only): egy turn
átiratából (MÁTÉ: / MIRA: sorok, vagy sima szöveg) kiválasztja, ami
tartós, és besorolja réteg + fontosság szerint. A tárolást nem ez
végzi: JSON-t ad, a `loop.sh auto-store` hívja rá a binárist.

Szabályok (magyarul + angolul):
  * TARTÓS: döntés, ígéret, tény/identitás, vágy/cél, felismerés,
    explicit "jegyezd meg / emlékezz" kérés, projekt/kód-tanulság.
  * NEM TARTÓS: köszönés, "ok / rendben / köszi", puszta kérdés,
    rövid nyugtázás, csevegés — ezeket eldobja.
  * Duplikátum: ami már benne van a layers/*.txt-ben (6-szavas
    átfedés), azt nem menti újra.

Használat:
  python3 scripts/auto_store.py filter [átirat-fájl|-] [--dry-run]
  python3 scripts/auto_store.py summarize [átirat-fájl|-]
  python3 scripts/auto_store.py consolidate [--dry-run]
  python3 scripts/auto_store.py --self-test

A filter/summarize bemenete fájl vagy stdin ("-" vagy ha nincs fájl).
A consolidate a layers/session.txt bejegyzéseit nézi végig, és azt
ajánlja fel long_term-be, ami tartós, de még nincs a tartós rétegekben
— ez futhat cronból is, emberi beavatkozás nélkül.
"""

import hashlib
import json
import re
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
LAYERS_DIR = REPO / "layers"
DURABLE_LAYERS = ("long_term", "identity", "reflections", "relational", "code")

# --- pontozás ---------------------------------------------------------------

# (minta, pont) — a minták alsó-kisbetűsített szövegen futnak, ékezet-érzékenyen
# és ékezet nélkül is (a normalizálás mindkettőt adja).
SCORE_RULES = [
    # döntés
    (r"\bdont", 3), (r"eldont", 3), (r"dontes", 3), (r"\bvalaszt", 2),
    (r"megallapod", 3), (r"megegyez", 3), (r"\blegyen\b", 2),
    # ígéret / vállalás
    (r"iger", 3), (r"igeret", 3), (r"\bvallal", 3), (r"\bfogom\b", 2),
    (r"megcsinalom", 3), (r"\bmegteszem\b", 2),
    # tény / identitás
    (r"\blakik\b", 3), (r"\blakom\b", 3), (r"\bdolgoz", 2), (r"\bvagyok\b", 2),
    (r"\bnevem\b", 3), (r"anna", 2), (r"\brem\b", 2), (r"\blang\b", 2),
    (r"\bszulet", 2), (r"kuldetes", 2), (r"microscope", 2),
    # vágy / cél / terv
    (r"szeretnek", 3), (r"szeretnem", 3), (r"\bakar", 2), (r"\bvagy", 2),
    (r"\bcel", 2), (r"\bterv", 2), (r"\balm", 2),
    # fontosság-jelölő
    (r"\bfontos\b", 2), (r"\bsosem\b", 2), (r"\bsoha\b", 2), (r"\bmindig\b", 2),
    (r"ne felejtsd", 3), (r"jegyezd meg", 3), (r"\bemlekezz\b", 3),
    (r"\borokre\b", 2), (r"\bsose\b", 2),
    # felismerés / tanulság
    (r"rajott", 3), (r"felismer", 2), (r"\btanulsag\b", 3), (r"megtanultam", 3),
    (r"\bkiderult\b", 2), (r"megertettem", 2),
    # projekt / kód
    (r"\bhiba\b", 1), (r"javit", 2), (r"\bbug\b", 2), (r"commit", 1),
    (r"\bteszt", 1), (r"partslink", 2), (r"build", 1),
    # érzelem
    (r"\borul", 1), (r"szomoru", 2), (r"\bfelek\b", 2), (r"\bboldog\b", 2),
    (r"\bduhos\b", 2), (r"\bszeret", 1),
]

CHATTER = [
    r"^szia\b", r"^hello\b", r"^jo reggelt", r"^jo estet", r"^koszonom",
    r"^koszi", r"^ok\b", r"^oke\b", r"^rendben\b", r"^persze\b", r"^igen\b$",
    r"^nem\b$", r"^majd\b", r"^ertem\b", r"^aha\b$", r"^erdekes\b$",
]

IDENTITY_WORDS = ["lakik", "lakom", "vagyok", "nevem", "kuldetes", "rem", "anna"]
INSIGHT_WORDS = ["rajott", "felismer", "tanulsag", "megtanultam", "kiderult", "megertettem"]
EMOTION_WORDS = ["orul", "szomoru", "felek", "boldog", "duhos", "szeret"]
CODE_WORDS = ["hiba", "javit", "bug", "commit", "teszt", "build", "partslink", "microscope"]

THRESHOLD = 3  # ennyi ponttól tartós egy mondat
MAX_LEN = 500  # egy emlék legfeljebb ennyi karakter

ACCENTS = str.maketrans("áéíóöőúüű", "aeiooouuu")


def normalize(text: str) -> str:
    """Kisbetű + ékezet-levétel + írásjel/space tömörítés."""
    text = text.lower().translate(ACCENTS)
    text = re.sub(r"[^a-z0-9 ]+", " ", text)
    return re.sub(r"\s+", " ", text).strip()


def split_transcript(text: str):
    """(beszélő, mondat) párok. Beszélő: MÁTÉ / MIRA / ?"""
    utterances = []
    for line in text.splitlines():
        line = line.strip()
        if not line:
            continue
        m = re.match(r"^(MÁTÉ|MATE|RÓBERT|ROBERT|USER|MIRA|ASSISTANT)\s*:\s*(.*)$",
                     line, re.IGNORECASE)
        if m:
            speaker = "MÁTÉ" if m.group(1).upper() in (
                "MÁTÉ", "MATE", "RÓBERT", "ROBERT", "USER") else "MIRA"
            utterances.append((speaker, m.group(2).strip()))
        else:
            utterances.append(("?", line))
    sentences = []
    for speaker, utt in utterances:
        for part in re.split(r"(?<=[.!?])\s+", utt):
            part = part.strip()
            if part:
                sentences.append((speaker, part))
    return sentences


def score_sentence(sentence: str) -> int:
    norm = normalize(sentence)
    score = 0
    for pattern, pts in SCORE_RULES:
        if re.search(pattern, norm):
            score += pts
    if len(sentence) < 30:
        score -= 3
    if sentence.rstrip().endswith("?"):
        score -= 3  # puszta kérdés önmagában nem emlék
    for pat in CHATTER:
        if re.search(pat, norm):
            score -= 4
    return score


def classify(speaker: str, sentence: str, score: int):
    """(réteg, fontosság)."""
    norm = normalize(sentence)
    has = lambda words: any(re.search(r"\b" + re.escape(w), norm) for w in words)
    imp = 6
    if has(IDENTITY_WORDS) and speaker == "MÁTÉ":
        layer = "identity"
        imp = 7
        if "kuldetes" in norm or "orokre" in norm:
            imp = 8
    elif re.search(r"\bdont|eldont|iger|vallal|megcsinalom|megteszem", norm):
        # döntés / ígéret / vállalás: long_term, akkor is, ha a mondat
        # projekt-szót (pl. "microscope") is tartalmaz
        layer, imp = "long_term", 6
    elif has(INSIGHT_WORDS):
        layer, imp = "reflections", 6
    elif has(EMOTION_WORDS):
        layer, imp = "emotional", 5
    elif has(CODE_WORDS):
        layer, imp = "code", 6
    else:
        layer, imp = "long_term", 6
    if re.search(r"fontos|sosem|soha|mindig|ne felejtsd|jegyezd meg|emlekezz", norm):
        imp = max(imp, 7)
    if re.search(r"dont|iger|vallal|megcsinalom", norm):
        imp = max(imp, 6)
    return layer, min(imp, 8)


def shingles(text: str, n: int = 6):
    words = normalize(text).split()
    return {" ".join(words[i:i + n]) for i in range(len(words) - n + 1)}


def load_layer_shingles():
    """A már tárolt rétegek 6-szavas darabjai — duplikátum-szűréshez."""
    known = set()
    for path in LAYERS_DIR.glob("*.txt"):
        try:
            known |= shingles(path.read_text(encoding="utf-8", errors="ignore"))
        except OSError:
            pass
    return known


def is_duplicate(sentence: str, known) -> bool:
    mine = shingles(sentence)
    return bool(mine & known) if mine else False


def candidates_from(text: str, known=None, dedupe=True):
    """Szűrt, besorolt jelöltek + eldobottak (indoklással)."""
    if known is None:
        known = load_layer_shingles()
    kept, dropped = [], []
    seen = set()
    for speaker, sentence in split_transcript(text):
        sentence = sentence[:MAX_LEN].strip()
        if len(sentence) < 10:
            continue
        key = normalize(sentence)
        if key in seen:
            continue
        seen.add(key)
        score = score_sentence(sentence)
        if score < THRESHOLD:
            dropped.append({"text": sentence, "score": score,
                            "reason": "nem tartós (pontszám < 3)"})
            continue
        if dedupe and is_duplicate(sentence, known):
            dropped.append({"text": sentence, "score": score,
                            "reason": "duplikátum — már a rétegekben van"})
            continue
        layer, imp = classify(speaker, sentence, score)
        kept.append({"text": sentence, "speaker": speaker, "score": score,
                     "layer": layer, "importance": imp})
    return kept, dropped


def parent_id(sentence: str) -> str:
    """Szülő-mondat stabil azonosítója: SHA-256 első 12 hex jegye."""
    return hashlib.sha256(sentence.encode("utf-8")).hexdigest()[:12]


def summarize(text: str, known=None, max_sentences: int = 5) -> str:
    """Turn-végi összegzés: a legmagasabb pontszámú tartós mondatok,
    egy bekezdésbe fűzve — ez megy long_term-be, imp=7-tel.

    A beolvasztott sor magával viszi az eredetét (2026-12-15):
    a szülő-mondatok azonosítói, az előjövési helyzet és a cáfolat
    belekerülnek magába a tárolt szövegbe, mert később kereséssel
    nem lehet visszahozni, amit az összevonás eldobott. A szülők
    szövege változatlanul az összegzésben áll, így az azonosító
    visszaellenőrizhető."""
    kept, _ = candidates_from(text, known, dedupe=False)
    kept.sort(key=lambda c: -c["score"])
    top = kept[:max_sentences]
    # eredeti sorrend visszaállítása, hogy olvasható legyen
    order = {c["text"]: i for i, c in enumerate(kept)}
    top.sort(key=lambda c: order[c["text"]])
    if not top:
        return ""
    body = " ".join(c["text"] for c in top)
    parents = ",".join(parent_id(c["text"]) for c in top)
    speakers = ",".join(sorted({c["speaker"] for c in top}))
    provenance = (
        f" [eredet: session-összegzés, szülők={parents}, beszélők={speakers}; "
        f"előjön, ha a szülő-mondatok témája kerül elő; "
        f"cáfolja, ha egy szülő-mondatról kiderül, hogy nem hangzott el "
        f"vagy visszavonták]"
    )
    return body + provenance


def read_input(path_arg):
    if path_arg is None or path_arg == "-":
        return sys.stdin.read()
    return Path(path_arg).read_text(encoding="utf-8")


def main(argv):
    if "--self-test" in argv:
        return self_test()
    cmd = argv[1] if len(argv) > 1 else "filter"
    args = [a for a in argv[2:] if not a.startswith("--")]
    dry = "--dry-run" in argv
    if cmd == "filter":
        text = read_input(args[0] if args else None)
        kept, dropped = candidates_from(text)
        print(json.dumps({"candidates": kept, "dropped": dropped,
                          "dry_run": dry}, ensure_ascii=False, indent=2))
        return 0
    if cmd == "summarize":
        text = read_input(args[0] if args else None)
        summary = summarize(text)
        print(json.dumps({"summary": summary, "dry_run": dry},
                         ensure_ascii=False, indent=2))
        return 0
    if cmd == "consolidate":
        # session.txt bejegyzései -> tartós jelöltek, amik még nincsenek
        # a tartós rétegekben (a duplikátum-szűrés a long_term/identity/
        # reflections/relational/code rétegeket nézi).
        known = set()
        for name in DURABLE_LAYERS:
            p = LAYERS_DIR / f"{name}.txt"
            if p.exists():
                known |= shingles(p.read_text(encoding="utf-8", errors="ignore"))
        session = LAYERS_DIR / "session.txt"
        text = session.read_text(encoding="utf-8", errors="ignore") if session.exists() else ""
        kept, dropped = candidates_from(text, known)
        print(json.dumps({"candidates": kept, "dropped": dropped,
                          "dry_run": dry}, ensure_ascii=False, indent=2))
        return 0
    print(f"Ismeretlen parancs: {cmd}", file=sys.stderr)
    return 2


# --- önteszt ---------------------------------------------------------------

def self_test():
    cases = [
        # (mondat, elvárt: mentendő-e)
        ("Szia, hogy vagy?", False),
        ("Ok, rendben, köszi.", False),
        ("Máté, mit gondolsz erről?", False),
        ("Eldöntöttem, hogy a Microscope automatikusan mentsen turn végén.", True),
        ("Megígérem, hogy holnap megcsinálom a PartsLink panelt.", True),
        ("Kisvárosban lakom, folyó mellett, Annával.", True),
        ("Fontos: a vezérlés nálam láncos, ne felejtsd el.", True),
        ("Rájöttem, hogy a távolságok 0,91 körül csoportosulnak, ezért top-8 kell.", True),
        ("Szeretnék egy olyan memóriát, ami tényleg emlékszik rám.", True),
        ("Aha, értem.", False),
        ("Jegyezd meg: a Microscope a valódi memória, a cetli csak a MEMORY.md.", True),
    ]
    failed = 0
    for sentence, want in cases:
        kept, _ = candidates_from(f"MÁTÉ: {sentence}", known=set())
        got = bool(kept)
        mark = "OK " if got == want else "HIBA"
        if got != want:
            failed += 1
        print(f"{mark} want={want} got={got} score="
              f"{score_sentence(sentence)} :: {sentence}")
    # duplikátum-szűrés
    known = shingles("Eldöntöttem, hogy a Microscope automatikusan mentsen turn végén.")
    kept, dropped = candidates_from(
        "MÁTÉ: Eldöntöttem, hogy a Microscope automatikusan mentsen turn végén.",
        known=known)
    ok = not kept and dropped and "duplikátum" in dropped[0]["reason"]
    print(f"{'OK ' if ok else 'HIBA'} duplikátum-szűrés")
    failed += 0 if ok else 1
    # összegzés: csak tartós mondat kerül bele
    summary = summarize(
        "MÁTÉ: Szia!\nMIRA: Szia, Máté!\n"
        "MÁTÉ: Eldöntöttem, hogy a Microscope automatikusan mentsen turn végén.\n"
        "MÁTÉ: Ok, köszi.", known=set())
    ok = "Eldöntöttem" in summary and "Szia" not in summary
    print(f"{'OK ' if ok else 'HIBA'} összegzés :: {summary!r}")
    failed += 0 if ok else 1
    # beolvasztott sor eredete: szülő-azonosító, helyzet, cáfolat
    parent = "Eldöntöttem, hogy a Microscope automatikusan mentsen turn végén."
    ok = (f"szülők={parent_id(parent)}" in summary
          and "előjön, ha" in summary and "cáfolja, ha" in summary)
    print(f"{'OK ' if ok else 'HIBA'} összegzés-eredet :: {summary!r}")
    failed += 0 if ok else 1
    print(f"Önteszt: {len(cases) + 3 - failed}/{len(cases) + 3} OK")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
