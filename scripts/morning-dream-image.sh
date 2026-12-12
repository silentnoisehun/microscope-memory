#!/usr/bin/env bash
# Reggeli álomkép pipeline — Mira álma, Microscope Memory reverie.
#
# Sorban:
#   1. daydream 3 lépéssel (a merengés reverie-be kerül, álomként
#      jelölve — soha nem a közös narrative.bin-be, soha nem tényként)
#   2. a legutóbbi reverie-bejegyzés promptjából Pollinations kép,
#      ingyenes, kulcs nélkül, flux modell, 512x512, napi 1 kép
#      (limit: 1 kép / 45 másodperc / IP — ezért csak napi 1)
#   3. a kép alsó 10%-ának levágása ffmpeg-gel (vízjel eltávolítása,
#      regisztráció nélkül)
#   4. dream-image register — a kép + jelentés a reverie ledgerbe,
#      álomként jelölve, soha nem tényként
#
# Használat: ./scripts/morning-dream-image.sh [YYYY-MM-DD]
# A dátum alapértelmezése a mai nap. A szkript nem ír tényt a
# Microscope-ba, nem futtat álom-konszolidációt, nem commitol.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="$REPO/target/release/microscope-mem"
export MICROSCOPE_CONFIG="$REPO/config.toml"
export HF_HOME="${HF_HOME:-$HOME/.cache/huggingface}"
DATE="${1:-$(date +%F)}"
SEED="$(date -d "$DATE" +%s 2>/dev/null || date +%s)"

cd "$REPO"

echo "== 1. daydream (Mira merengése, reverie-be) =="
"$BIN" daydream "" 3 || true

echo "== 2. prompt kiolvasása a legutóbbi reverie-bejegyzésből =="
PROMPT="$(python3 - "$REPO/output/reverie.bin" <<'PYEOF'
import json, struct, sys
path = sys.argv[1]
try:
    data = open(path, 'rb').read()
except FileNotFoundError:
    print("dreamlike meeting of two memories, soft light")
    sys.exit(0)
if len(data) < 8 or data[:4] != b'RVR1':
    print("dreamlike meeting of two memories, soft light")
    sys.exit(0)
count = struct.unpack('<I', data[4:8])[0]
off = 8
last = None
for _ in range(count):
    ln = struct.unpack('<I', data[off:off+4])[0]; off += 4
    last = json.loads(data[off:off+ln]); off += ln
print(last.get('prompt') or 'dreamlike meeting of two memories, soft light')
PYEOF
)"
echo "   prompt: $PROMPT"

echo "== 3. Pollinations kép (flux, 512x512, kulcs nélkül) =="
TMP_RAW="$(mktemp /tmp/dream-raw-XXXXXX.jpg)"
TMP_CROP="$(mktemp /tmp/dream-crop-XXXXXX.jpg)"
ENCODED="$(python3 -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1]))' "$PROMPT")"
URL="https://image.pollinations.ai/prompt/${ENCODED}?width=512&height=512&model=flux&seed=${SEED}&nologo=true"
# A megosztott IP limitje 1 kép / 45 mp: legfeljebb 3 próbálkozás, 50 mp várakozással.
for attempt in 1 2 3; do
  HTTP="$(curl -s -o "$TMP_RAW" -w '%{http_code}' "$URL" || echo 000)"
  if [ "$HTTP" = "200" ]; then break; fi
  echo "   Pollinations $HTTP (próba $attempt/3), várakozás 50 mp…"
  sleep 50
done
if [ "$HTTP" != "200" ]; then echo "ERROR: Pollinations nem adott képet ($HTTP)"; exit 1; fi
file "$TMP_RAW"

echo "== 4. alsó 10% levágása (vízjel), ffmpeg =="
# 512x512 -> 512x461 (alsó 51 sor levágva)
ffmpeg -y -v error -i "$TMP_RAW" -vf "crop=512:461:0:0" "$TMP_CROP"
file "$TMP_CROP"

echo "== 5. dream-image register =="
MEANING="$(python3 - "$REPO/output/reverie.bin" <<'PYEOF'
import json, struct, sys
data = open(sys.argv[1], 'rb').read()
count = struct.unpack('<I', data[4:8])[0]
off = 8; last = None
for _ in range(count):
    ln = struct.unpack('<I', data[off:off+4])[0]; off += 4
    last = json.loads(data[off:off+ln]); off += ln
print(last.get('meaning', ''))
PYEOF
)"
"$BIN" dream-image-register "$TMP_CROP" --prompt "$PROMPT" --meaning "$MEANING" --date "$DATE" --generator "pollinations/flux"
rm -f "$TMP_RAW" "$TMP_CROP"
echo "KÉSZ: Mira álmának képe ($DATE) regisztrálva a reverie-be (álom, nem tény)."
