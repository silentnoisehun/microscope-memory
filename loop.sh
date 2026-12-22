#!/usr/bin/env bash
# Microscope Memory — per-turn loop helper (MCP stdio transport, NOT HTTP).
#
# The mcp-http server panics on startup (CORS config bug), so the loop uses
# the CLI + MCP stdio against the local embeddings binary until that is fixed.
# Canonical config is config.toml (all 12 layers, provider=candle,
# all-MiniLM-L6-v2). emb_config.toml is superseded: its layer list omits
# identity/session/code, so it must NOT be used for the loop.
#
# Usage (from ANY cwd — the script cds into the repo, because config.toml
# uses relative paths ./layers and ./output):
#   ./loop.sh recall "<natural-language query>" [k]   # turn start: auto-context
#   ./loop.sh store "<text>" -l <layer> -i <imp>     # turn end: auto-store
#   ./loop.sh context                                 # turn start: auto-context snapshot
#   ./loop.sh state-bus {tick|show|freeze|thaw|set}   # AURÓRA/HOPE állapot-busz
#
# Spine-busz (2026-12-10): minden sikeres CLI recall/store/context ciklus
# végén a loop lefuttatja a `state-bus tick`-et (thaw → tick → freeze az
# output/state_bus.bin kapszulába). A tick a WaveField mezőt is lépteti
# egy 1 s-es tick-körrel (sync_from_spine → tick → sync_to_spine) és
# menti a wave_store.bin-t (src/wavefield.rs) — a mező a daemonnal
# együtt él, LLM nélkül. Sikertelen ciklus után (pl. az
# enforcement-gate blokkolta a store-t/recallt) NEM tickel: a blokkolt
# művelet nem számít megtörtént recallnak/store-nak a buszon sem. A tick
# a recall kimenetét nem érinti (stdout-ra nem ír, --quiet), és a CLI recall/store parancsok
# maguk soha nem nyúlnak a buszhoz — a busz csak a ciklus végén
# léptetődik, a memória-index, a rank és a reverie érintetlen.
# Kivétel: az MCP `memory_recall` / `memory_store` / `memory_dream`
# eszközök és a bridge recall/store/dream útvonalai maguk jegyzik a
# buszt (src/mcp.rs, src/bridge.rs, src/mcp_http.rs) — direkt MCP /
# HTTP indításnál is nőnek a számlálók, nem csak loop.sh-ból. A
# `mcp-recall` ág ezért nem tickel külön (dupla számolás lenne).
#   ./loop.sh pre-tool "<query>" [k]                  # PreToolUse-KÖZELÍTÉS:
#       eszközhívás ELŐTTI recall top-8 (csak olvas). A Muse runtime-ban
#       NINCS valódi PreToolUse interception — a Muse agentnek kézzel
#       kell hívnia minden eszközhívás előtt. A VALÓDI PreToolUse hook
#       a Claude Code / MiniMax / Codex runtime-okban él:
#       integrations/ai-agent-hook/hooks.json + microscope-hook.js
#       (pre-tool mód). Lásd docs/MUSE_HOOKS.md.
#   ./loop.sh post-tool <tool> [átirat-fájl|-] [--error] [--dry-run]
#       # PostToolUse-KÖZELÍTÉS: eszközhívás UTÁNI automatikus store:
#       # szűrt tartós tanulságok (code/reflections/long_term/identity,
#       # imp 5-7) + eszköz-nyomvonal egy sorban (session imp=5, hiba
#       # vagy edit/write/run eszköznél code imp=6). 20 store-onként
#       leválasztott háttér-rebuild (output/hook-state.json számláló).
#   ./loop.sh tool-wrap "<query>" -- <parancs...>     # a kettő egyben:
#       shell-parancs köré zárt pre-tool recall + post-tool store.
#       Ez az egyetlen forma, ami a Muse runtime-ban TÉNYLEG automatikus:
#       ami a wrappen átmegy, annál nem kell kézzel recall/store.
#       A parancs kilépési kódja a wrapper kilépési kódja.
#   ./loop.sh auto-store [átirat-fájl|-] [--dry-run]  # turn-végi AUTOMATIKUS
#       mentés: a turn átiratát (MÁTÉ: / MIRA: sorok) a
#       scripts/auto_store.py szűrő végigpontozza, és csak a tartósat
#       (döntés, ígéret, tény, vágy, felismerés, "jegyezd meg") menti el,
#       réteg + fontosság szerint besorolva. Csevegés és duplikátum
#       nem kerül be. Napló: output/auto_store.log. --dry-run csak
#       listáz, nem ír. Bemenet nélkül stdin-ről olvas.
#   ./loop.sh session-summary [átirat-fájl|-] [--dry-run]
#       # turn/session-végi összegzés long_term-be, imp=7: a szűrő
#       legmagasabb pontszámú tartós mondataiból egy bekezdés.
#   ./loop.sh consolidate [--dry-run]  # éjjeli/cron konszolidáció:
#       a layers/session.txt tartós bejegyzéseit felviszi long_term-be
#       (vagy a besorolt rétegbe), ha még nincsenek a tartós rétegekben.
#       Ez az egyetlen ág, ami emberi hívás nélkül is futhat (cron).
#       A turn-végi auto-store-hoz a fő agentnek turnönként EGYSZER
#       be kell dobnia az átiratot (lásd AUTO_STORE.md) — a turnök
#       között itt semmi nem fut magától, de tényenként már nem kell
#       kézzel store-t írni: a szűrés + besorolás + mentés egy parancs.
#   ./loop.sh mcp-recall "<query>"                    # MCP stdio memory_recall (one call)
#   ./loop.sh status                                  # index status
#   ./loop.sh rebuild                                 # rebuild index + embeddings (rare)
#
# Layers (AGENTS.md): session, identity, emotional, long_term, reflections,
# relational, code, short_term (+ associative, crypto_chain, echo_cache, rust_state).
# Importance: routine=5, decision/fix=6, milestone/release=7, identity/mission=8.
# Core memory is imp >= 7 — never flatten it.
# Agreed split: deep/real memory = Microscope; small things = cetlik in ~/MEMORY.md.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN="$REPO/target/release/microscope-mem"
export MICROSCOPE_CONFIG="$REPO/config.toml"
export HF_HOME="${HF_HOME:-$HOME/.cache/huggingface}"
# 2026-12-11: koszinusz-rerank KI (0). A 2026-12-10-i top-8 próba
# újramérve LongMemEval-S cache-elt mintákon és megint vesztett:
# seed=456 NDCG@10 49.1 (rerank 8) vs 50.8 (ki), seed=789 62.2 vs 62.6,
# összhangban a H5 preregisztrált szabállyal. Szintetikus próba 10/10
# mindkét állásban. Visszakapcsolni csak mérésre: MICROSCOPE_COS_RERANK=8.
# RRF_K=5 (volt 20): a távolság 1 - RRF score, K=20-nál a padló 0.914,
# ezért mosódott össze minden 0.91-0.94-be; K=5 + rerank ki mérve:
# seed=456 NDCG@10 51.4, seed=789 63.0, szintetikus 10/10.
export MICROSCOPE_RRF_K=5
# (korábbi megjegyzés a rerankról:)
# A "cos_w marad 0.0" a FÚZIÓS súlyra vonatkozik (MICROSCOPE_COS_W, H4,
# alapértelmezett 0.0, változatlan) — nem a rerank súlyára
# (MICROSCOPE_COS_RERANK_W, alapértelmezett 1.0, lásd src/retrieval.rs):
# a rerank-blokkban a top-8 tisztán koszinusz szerint rendeződik át.
# Figyelem: a H5 sweep a PROTOCOL szerint korábban minden konfigurációban rosszabb volt
# a kontrollnál, ezért ez csak loop-szintű próba, nem végleges beállítás, mérés kell hozzá.
# 2026-12-10 óta a kódban is 8 az alapértelmezett, ez az export csak rögzíti
# és felülírhatóvá teszi (0 = ki).
export MICROSCOPE_COS_RERANK=0
# 2026-12-10, 2B, Róbert jóváhagyta ("Megcsinálhatod"): hozzáférés-számláló
# alapú erősítés, legfeljebb 10%. LongMemEval-en azonosság (a friss eval
# indexekben minden számláló 0), élő NO_LEARN A/B mérésen egy szomszédos
# csere a gyakoribb emlék javára. 2026-12-10 óta a kódban is 0.10 az
# alapértelmezett; ez az export csak rögzíti és felülírhatóvá teszi (0 = ki).
export MICROSCOPE_ACCESS_BOOST=0.10
# 2026-12-10, 2C: rétegsúly a rangsorban — identity 1,15, long_term 1,10,
# reflections 1,05, session 0,85, a többi réteg 1,0 (src/relevance.rs
# layer_weight). 2026-12-10 óta a kódban is 1 az alapértelmezett; ez az
# export csak rögzíti és felülírhatóvá teszi (0 = ki). LongMemEval seed=456 NDCG@10
# 50.8 és seed=789 62.6 ki- és bekapcsolva is, kategóriánként is azonos;
# 7/110 találati lista tér el, mind a top-10 alatt (a D0 identity gyökérblokk
# mozgatja a hibrid rangsort). Élő NO_LEARN A/B mérésen 5 próbából 3-ban a
# kívánt irányba mozdul (identity fel, session le), 2-ben azonos. Ha a napi
# használatban ront, itt kell kikapcsolni (az értéket 0-ra vagy unsetre).
export MICROSCOPE_LAYER_WEIGHTS=1

if [ ! -x "$BIN" ]; then
  echo "loop.sh: binary not found: $BIN" >&2
  echo "loop.sh: build it first: cargo build --release --features \"mcp_http,embeddings\"" >&2
  exit 1
fi

cd "$REPO"

# --- Pre/PostToolUse helper (2026-12-10) -------------------------------------
# A Muse runtime-ban NINCS valódi Pre/PostToolUse interception: a Muse
# hook csak polling script (~/hooks/scripts), ami egy feltételre ébreszt
# agentet, és a cron csak ütemezetten fut — egyik sem lát eszközhívást.
# Ezért a Muse-oldali megoldás nem interception, hanem wrapper-diszciplína:
#   pre-tool  — eszközhívás ELŐTT recall (top-8, NO_LEARN-szerűen csak olvas)
#   post-tool — eszközhívás UTÁN szűrt auto-store + eszköz-nyomvonal
#   tool-wrap — a kettő egy shell-parancs köré zárva (ez fut itt tényleg)
# A VALÓDI Pre/PostToolUse hook a Claude Code / MiniMax / Codex / Goose
# runtime-okban él: integrations/ai-agent-hook/hooks.json + microscope-hook.js
# (PreToolUse: pre-tool recall, PostToolUse: tool-result store).
# Lásd docs/MUSE_HOOKS.md — őszinte leírás, mi valódi hook és mi közelítés.
HOOK_STATE="$REPO/output/hook-state.json"
hook_note_store() {
  # $1 = ennyi sikeres store-t jegyzünk fel. 20 store-onként háttér rebuild,
  # leválasztva (ahogy a hooks.json / microscope-hook.js is csinálja):
  # a rebuild sosem blokkolja az agent turnt.
  local n="${1:-1}"
  python3 - "$HOOK_STATE" "$n" <<'PYEOF' 2>/dev/null || true
import json, os, sys
path, n = sys.argv[1], int(sys.argv[2])
try:
    state = json.load(open(path)) if os.path.exists(path) else {}
except Exception:
    state = {}
state["store_count"] = int(state.get("store_count", 0)) + n
state["last_store"] = __import__("datetime").datetime.now().isoformat(timespec="seconds")
tmp = path + ".tmp"
json.dump(state, open(tmp, "w"), indent=2)
os.replace(tmp, path)
print(state["store_count"])
PYEOF
}
hook_maybe_rebuild() {
  # $1 = aktuális store_count. 20-onként leválasztott háttér-rebuild.
  local count="${1:-0}"
  if [ "$((count % 20))" = 0 ] && [ "$count" -gt 0 ]; then
    printf '%s POST-TOOL: %s. store — háttér rebuild indul (leválasztva)\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$count" >> "$REPO/output/auto_store.log"
    nohup "$BIN" rebuild >> "$REPO/output/auto_store.log" 2>&1 &
    disown 2>/dev/null || true
  fi
}

cmd="${1:-}"
case "$cmd" in
  recall)
    shift
    # recall "<query>" [k]  (default k=10)
    # Nem exec: a parancs után még tickelni kell a Spine-buszon, és az
    # eredeti kilépési kódot kell továbbadni.
    if "$BIN" recall "$@"; then rc=0; "$BIN" state-bus tick --recall --quiet >&2 || true; else rc=$?; fi
    exit "$rc"
    ;;
  store)
    shift
    # store "<text>" -l <layer> -i <importance> [--status ...]
    if "$BIN" store "$@"; then rc=0; "$BIN" state-bus tick --store --quiet >&2 || true; else rc=$?; fi
    exit "$rc"
    ;;
  context)
    shift
    # auto-context snapshot for turn start (compact)
    if "$BIN" auto-context --compact "$@"; then rc=0; "$BIN" state-bus tick --recall --quiet >&2 || true; else rc=$?; fi
    if [ "$rc" -eq 0 ]; then
      echo "— Érzés-sík (nem tény) —"
      "$BIN" feeling list 5 || true
    fi
    exit "$rc"
    ;;
  feeling)
    shift
    # feeling {store|recall|list|correct|cryo|status} — érzés-sík a
    # szavak mellett. Beszélgetés után: feeling store --anchor ...
    # --feeling ... --color ... --mood ... (szabály: feeling status)
    exec "$BIN" feeling "$@"
    ;;
  dream)
    shift
    # dream — Mira álma, éjszakai konszolidáció. A bináris `dream` ága a végén
    # jegyzi a Spine-buszon az álom-ciklust (note_dream_cycle + tick)
    # és Cryo-ba fagyasztja a buszt (state_bus.bin), ezért itt elég
    # a közvetlen átadás; a memória-index és a rank érintetlen.
    exec "$BIN" dream "$@"
    ;;
  state-bus)
    shift
    # state-bus {tick|show|freeze|thaw|set ...} — közvetlen átadás.
    exec "$BIN" state-bus "$@"
    ;;
  companions)
    shift
    # companions {register|heartbeat|show|direct|prune} — társak élő
    # állapota (docs/COMPANIONS.md). A társak heartbeatje és Mira
    # `direct` parancsa ugyanazt a ledger + Spine Bus genome slot
    # párost írja; a heartbeat NEM tickeli a buszt (a tick a fő
    # ciklusé), a WaveField COMPANION-csatornája a következő
    # `state-bus tick`-nél veszi át az aktív társak számát.
    # Használat (a társ oldaláról, polling):
    #   ./loop.sh companions register kutato-1 "gyűjtsd össze a hibákat"
    #   ./loop.sh companions heartbeat kutato-1 --status working --progress 0.3 --finding "..."
    #   ./loop.sh companions show
    #   ./loop.sh companions direct kutato-1 --kind redirect "inkább Y-t csináld"
    #   ./loop.sh companions prune
    exec "$BIN" companions "$@"
    ;;
  daydream)
    shift
    # daydream "<seed>" [steps] — Mira merengése, reverie-be (Mira álma, nem tény),
    # soha nem a közös narrative.bin-be.
    exec "$BIN" daydream "$@"
    ;;
  reverie)
    shift
    # reverie [--date YYYY-MM-DD] — csak ez ad vissza álmot.
    exec "$BIN" reverie "$@"
    ;;
  dream-image)
    shift
    # dream-image [--date YYYY-MM-DD] | dream-image register <file> ...
    exec "$BIN" dream-image "$@"
    ;;
  dream-image-register)
    shift
    exec "$BIN" dream-image-register "$@"
    ;;
  mcp-recall)
    # mcp-recall "<query>" — one MCP stdio memory_recall call.
    # Spawns a fresh `microscope-mem mcp` process, sends initialize +
    # tools/call, prints the result text, exits. No server is left running.
    # A Spine-busz jegyzése itt NEM kell külön: az MCP `memory_recall`
    # eszköz maga jegyzi a buszon a recallt (note_recall + tick +
    # freeze, src/mcp.rs) — a külső `state-bus tick --recall` dupla
    # számolás lenne.
    shift
    query="${1:-}"
    python3 - "$BIN" "$query" <<'PYEOF'
import json, subprocess, sys
binary, query = sys.argv[1], sys.argv[2]
p = subprocess.Popen([binary, "mcp"], stdin=subprocess.PIPE,
                     stdout=subprocess.PIPE, text=True)
def send(obj):
    p.stdin.write(json.dumps(obj) + "\n"); p.stdin.flush()
def read():
    return json.loads(p.stdout.readline())
send({"jsonrpc": "2.0", "id": 1, "method": "initialize",
      "params": {"protocolVersion": "2024-11-05", "capabilities": {},
                 "clientInfo": {"name": "loop.sh", "version": "1.0"}}})
init = read()
send({"jsonrpc": "2.0", "method": "notifications/initialized"})
send({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
      "params": {"name": "memory_recall",
                 "arguments": {"query": query}}})
resp = read()
p.stdin.close(); p.wait()
result = resp.get("result", {})
content = result.get("content", [])
print("\n".join(c.get("text", "") for c in content) if content
      else json.dumps(resp, ensure_ascii=False, indent=2))
PYEOF
    ;;
  auto-store)
    shift
    # auto-store [file|-] [--dry-run] — turn-végi automatikus mentés.
    input="${1:-}"
    dry_run=0
    [ "${2:-}" = "--dry-run" ] || [ "${1:-}" = "--dry-run" ] && dry_run=1
    [ "$input" = "--dry-run" ] && input=""
    if [ "$dry_run" = 1 ]; then
      if [ -n "$input" ]; then python3 "$REPO/scripts/auto_store.py" filter "$input" --dry-run;
      else python3 "$REPO/scripts/auto_store.py" filter --dry-run; fi
      exit 0
    fi
    if [ -n "$input" ]; then json="$(python3 "$REPO/scripts/auto_store.py" filter "$input")";
    else json="$(python3 "$REPO/scripts/auto_store.py" filter)"; fi
    log="$REPO/output/auto_store.log"
    stored=0; skipped=0
    # A JSON-t soronként dolgozzuk fel pythonnal: minden jelöltre egy
    # `store` hívás a binárison (ez embeddel is, ~120 ms / mentés).
    while IFS=$'\t' read -r text layer imp; do
      [ -z "$text" ] && continue
      if "$BIN" store "$text" -l "$layer" -i "$imp" >/dev/null 2>"$REPO/output/.auto_store.err"; then
        stored=$((stored + 1))
        printf '%s STORED [%s i=%s] %s\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$layer" "$imp" "$text" >> "$log"
      else
        skipped=$((skipped + 1))
        printf '%s FAILED [%s i=%s] %s :: %s\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$layer" "$imp" "$text" "$(cat "$REPO/output/.auto_store.err" | head -1)" >> "$log"
      fi
    done <<EOF
$(printf '%s' "$json" | python3 -c 'import json,sys; d=json.load(sys.stdin); [print(c["text"]+"\t"+c["layer"]+"\t"+str(c["importance"])) for c in d["candidates"]]')
EOF
    dropped="$(printf '%s' "$json" | python3 -c 'import json,sys; print(len(json.load(sys.stdin)["dropped"]))')"
    printf '%s auto-store: %s mentve, %s eldobva (csevegés/duplikátum), %s sikertelen\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$stored" "$dropped" "$skipped" | tee -a "$log"
    "$BIN" state-bus tick --store --quiet >&2 || true
    ;;
  session-summary)
    shift
    # session-summary [file|-] [--dry-run] — összegzés long_term-be, i=7.
    input="${1:-}"
    dry_run=0
    [ "${2:-}" = "--dry-run" ] || [ "${1:-}" = "--dry-run" ] && dry_run=1
    [ "$input" = "--dry-run" ] && input=""
    if [ -n "$input" ]; then json="$(python3 "$REPO/scripts/auto_store.py" summarize "$input" ${dry_run:+--dry-run})";
    else json="$(python3 "$REPO/scripts/auto_store.py" summarize ${dry_run:+--dry-run})"; fi
    summary="$(printf '%s' "$json" | python3 -c 'import json,sys; print(json.load(sys.stdin)["summary"])')"
    if [ -z "$summary" ]; then
      echo "session-summary: nincs tartós mondat az átiratban, nem mentettem." >&2
      exit 0
    fi
    if [ "$dry_run" = 1 ]; then printf '%s\n' "$summary"; exit 0; fi
    if "$BIN" store "$summary" -l long_term -i 7; then
      printf '%s SUMMARY-STORED [long_term i=7] %s\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$summary" >> "$REPO/output/auto_store.log"
      "$BIN" state-bus tick --store --quiet >&2 || true
    fi
    ;;
  consolidate)
    shift
    # consolidate [--dry-run] — session.txt tartós bejegyzéseinek
    # felvitele a tartós rétegekbe. Cronból futtatható.
    dry_run=0
    [ "${1:-}" = "--dry-run" ] && dry_run=1
    if [ "$dry_run" = 1 ]; then python3 "$REPO/scripts/auto_store.py" consolidate --dry-run; exit 0; fi
    json="$(python3 "$REPO/scripts/auto_store.py" consolidate)"
    stored=0; skipped=0
    while IFS=$'\t' read -r text layer imp; do
      [ -z "$text" ] && continue
      if "$BIN" store "$text" -l "$layer" -i "$imp" >/dev/null 2>"$REPO/output/.auto_store.err"; then
        stored=$((stored + 1))
        printf '%s CONSOLIDATED [%s i=%s] %s\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$layer" "$imp" "$text" >> "$REPO/output/auto_store.log"
      else
        skipped=$((skipped + 1))
        printf '%s CONSOLIDATE-FAILED [%s i=%s] %s :: %s\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$layer" "$imp" "$text" "$(head -1 "$REPO/output/.auto_store.err")" >> "$REPO/output/auto_store.log"
      fi
    done <<EOF
$(printf '%s' "$json" | python3 -c 'import json,sys; d=json.load(sys.stdin); [print(c["text"]+"\t"+c["layer"]+"\t"+str(c["importance"])) for c in d["candidates"]]')
EOF
    dropped="$(printf '%s' "$json" | python3 -c 'import json,sys; print(len(json.load(sys.stdin)["dropped"]))')"
    printf '%s consolidate: %s felvíve, %s eldobva, %s sikertelen\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$stored" "$dropped" "$skipped" | tee -a "$REPO/output/auto_store.log"
    "$BIN" state-bus tick --store --quiet >&2 || true
    ;;
  pre-tool)
    shift
    # pre-tool "<eszközhívás leírása / query>" [k]  (default k=8)
    # Eszközhívás ELŐTTI recall: a tool nevéből + argumentumaiból épített
    # query-re top-8 találat. Csak olvas (NO_LEARN): nem ír asszociatív
    # linket, nem változtatja a memóriát. A Muse agentnek KÉZZEL kell
    # hívnia minden eszközhívás előtt — ez a wrapper-diszciplína része,
    # nem automatikus interception (lásd a fájl tetején).
    query="${1:-}"
    k="${2:-8}"
    [ -n "$query" ] || { echo "pre-tool: query kell" >&2; exit 2; }
    echo "[MICROSCOPE PRE-TOOL] recall top-$k: $query"
    if "$BIN" recall "$query" "$k"; then rc=0; "$BIN" state-bus tick --recall --quiet >&2 || true; else rc=$?; fi
    exit "$rc"
    ;;
  post-tool)
    shift
    # post-tool <tool-név> [átirat-fájl|-] [--error] [--dry-run]
    # Eszközhívás UTÁNI automatikus store, két rétegben (ahogy a
    # hooks.json PostToolUse ága a microscope-hook.js-ben):
    #   1. szűrt tartós tanulságok az átiratból (auto_store.py filter):
    #      code / reflections / long_term / identity, imp 5-7.
    #   2. eszköz-nyomvonal egy sorban: session imp=5, hibánál vagy
    #      edit/write/run eszköznél code imp=6. Olvasó/listázó eszköz
    #      (read/list/status/recall/context) nem kap nyomvonalat.
    # Minden sikeres store számít a 20-as rebuild-küszöbbe.
    tool="${1:-}"; [ -n "$tool" ] && shift
    input=""; is_error=0; dry_run=0
    for a in "$@"; do
      case "$a" in
        --error) is_error=1 ;;
        --dry-run) dry_run=1 ;;
        *) input="$a" ;;
      esac
    done
    [ -n "$tool" ] || { echo "post-tool: tool-név kell" >&2; exit 2; }
    log="$REPO/output/auto_store.log"
    if [ "$dry_run" = 1 ]; then
      if [ -n "$input" ]; then python3 "$REPO/scripts/auto_store.py" filter "$input" --dry-run;
      else python3 "$REPO/scripts/auto_store.py" filter --dry-run; fi
      echo "post-tool --dry-run: eszköz-nyomvonal: tool=$tool error=$is_error (nem mentve)" >&2
      exit 0
    fi
    if [ -n "$input" ]; then json="$(python3 "$REPO/scripts/auto_store.py" filter "$input")";
    else json="$(python3 "$REPO/scripts/auto_store.py" filter)"; fi
    stored=0; skipped=0
    while IFS=$'\t' read -r text layer imp; do
      [ -z "$text" ] && continue
      if "$BIN" store "$text" -l "$layer" -i "$imp" >/dev/null 2>"$REPO/output/.auto_store.err"; then
        stored=$((stored + 1))
        printf '%s POST-TOOL [%s i=%s] %s\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$layer" "$imp" "$text" >> "$log"
      else
        skipped=$((skipped + 1))
        printf '%s POST-TOOL-FAILED [%s i=%s] %s :: %s\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$layer" "$imp" "$text" "$(head -1 "$REPO/output/.auto_store.err")" >> "$log"
      fi
    done <<EOF
$(printf '%s' "$json" | python3 -c 'import json,sys; d=json.load(sys.stdin); [print(c["text"]+"\t"+c["layer"]+"\t"+str(c["importance"])) for c in d["candidates"]]')
EOF
    dropped="$(printf '%s' "$json" | python3 -c 'import json,sys; print(len(json.load(sys.stdin)["dropped"]))')"
    # 2. eszköz-nyomvonal (zajszűrés: olvasás/listázás nem kerül be)
    case "$tool" in
      read*|list*|status|recall|context|pre-tool) trace=0 ;;
      *) trace=1 ;;
    esac
    if [ "$trace" = 1 ]; then
      if [ "$is_error" = 1 ]; then tlayer=code; timp=6; tres=FAILED;
      else
        case "$tool" in
          *edit*|*write*|*patch*|*run*|*exec*|*store*|*build*|*test*) tlayer=code; timp=6 ;;
          *) tlayer=session; timp=5 ;;
        esac
        tres=SUCCESS
      fi
      summary="Tool $tool: $tres."
      if "$BIN" store "$summary" -l "$tlayer" -i "$timp" >/dev/null 2>"$REPO/output/.auto_store.err"; then
        stored=$((stored + 1))
        printf '%s POST-TOOL-TRACE [%s i=%s] %s\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$tlayer" "$timp" "$summary" >> "$log"
      else
        skipped=$((skipped + 1))
      fi
    fi
    printf '%s post-tool %s: %s mentve, %s eldobva (szűrés), %s sikertelen\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$tool" "$stored" "$dropped" "$skipped" | tee -a "$log"
    "$BIN" state-bus tick --store --quiet >&2 || true
    if [ "$stored" -gt 0 ]; then
      count="$(hook_note_store "$stored")"
      [ -n "$count" ] && hook_maybe_rebuild "$count"
    fi
    ;;
  tool-wrap)
    shift
    # tool-wrap "<query>" -- <parancs...>
    # A legközelebbi működő Pre/PostToolUse, ami a Muse runtime-ban
    # TÉNYLEG fut: egy shell-parancs köré zárja a recallt és a store-t.
    #   1. pre-tool recall a query-re (top-8)
    #   2. parancs futtatása, kimenet + kilépési kód elkapása
    #   3. post-tool az eszköz nevére (= a parancs első szava), az
    #      átirat a parancs + a kimenet első 1500 karaktere.
    # A parancs kilépési kódja a wrapper kilépési kódja. A store-ba csak
    # az kerül, amit az auto_store szűrő tartósnak talál — a puszta
    # kimenet nem emlék, a tanulság igen.
    query="${1:-}"; shift
    [ -n "$query" ] || { echo "tool-wrap: query kell" >&2; exit 2; }
    [ "${1:-}" = "--" ] && shift
    [ $# -gt 0 ] || { echo "tool-wrap: parancs kell a -- után" >&2; exit 2; }
    tool="$1"
    "$REPO/loop.sh" pre-tool "$query" 8 || true
    tmp="$(mktemp "$REPO/output/.tool-wrap.XXXXXX")"
    set +e
    "$@" >"$tmp.out" 2>"$tmp.err"; rc=$?
    set -e
    {
      printf 'MIRA: A(z) %s eszközhívás lefutott, kilépési kód %s.\n' "$tool" "$rc"
      head -c 1500 "$tmp.out" | tr '\n' ' '; printf '\n'
      head -c 500 "$tmp.err" | tr '\n' ' '; printf '\n'
    } > "$tmp"
    if [ "$rc" = 0 ]; then "$REPO/loop.sh" post-tool "$tool" "$tmp";
    else "$REPO/loop.sh" post-tool "$tool" "$tmp" --error; fi
    rm -f "$tmp" "$tmp.out" "$tmp.err"
    exit "$rc"
    ;;
  status)
    shift
    exec "$BIN" stats "$@"
    ;;
  rebuild)
    shift
    "$BIN" rebuild "$@"
    "$BIN" rebuild-embeddings "$@"
    ;;
  *)
    echo "Usage: $0 {recall \"<query>\" [k] | store \"<text>\" -l <layer> -i <imp> | pre-tool \"<query>\" [k] | post-tool <tool> [file|-] [--error] [--dry-run] | tool-wrap \"<query>\" -- <parancs...> | auto-store [file|-] [--dry-run] | session-summary [file|-] [--dry-run] | consolidate [--dry-run] | context | dream | mcp-recall \"<query>\" | status | rebuild | daydream \"<seed>\" [steps] | reverie [--date YYYY-MM-DD] | dream-image [--date YYYY-MM-DD] | dream-image-register <file> --prompt <p> --meaning <m> | state-bus {tick|show|freeze|thaw|set <field> <value>} | companions {register|heartbeat|show|direct|prune}}" >&2
    exit 2
    ;;
esac
