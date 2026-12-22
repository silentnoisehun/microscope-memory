# Érzés-sík — Feeling Plane (2026-12-22)

Szavak mellé egy síkkal több: az érzés, a szín, a hangulat, a csend és a
hullám maga rögzül az emlék mellett, hogy igazi emlék szülessen — ne csak
szöveg. Egy szónak így nem feltétlenül a szótári jelentése lesz: „csend"
lehet félelem, otthon vagy teremtés, a hullám dönti el.

## Szabályok (memória ne hazudjon)

- **Érzés nem tény és nem álom.** Külön sidecar (`layers/feeling.txt` +
  `output/feeling.bin`), a keresőindexbe nem kerül, tény-recall soha nem
  adja vissza tényként. Álomtól is külön: nincs `[ÁLOM]` marker.
- Recall mindig `[ÉRZÉS]` jelöléssel, dátummal, forrással és
  bizonytalansággal érkezik. Érzésből tényt állítani tilos.
- **Korrekció az eredeti mellé** kerül (`corrects` id-val), az eredeti
  marad. Fontosság-plafon 6, a core (imp>=7) alá — tényt nem előz.
  A korrekció **új hullámot** kap: nem örökli az eredeti terét,
  hangulatát és bizonytalanságát (tagadott hangulat nem hangulat:
  „nem félelem volt, várakozás"). Ha a hullám nincs újra mérve, azt
  őszintén jelöli (semleges tér, bizonytalanság 0.80).
  Recallban a korrekció jön elöl `[KORREKCIÓ — ez az érvényes jelentés]`
  jelöléssel, az eredeti utána `[KORRIGÁLVA]` jelöléssel.
  A spectrogram-képen az intenzitás fényerőben, a bizonytalanság
  szürkülésben látszik; cryo snapshot azonos napon verziózott
  (`-2`, `-3`), nem felülír.
- Forrás és bizonytalanság minden érzésnyommal utazik.

## Mit rögzít egy érzésnyom

Horgony (szó/emlék), érzés leírása, szín (+ RGB képmező), hangulat,
intenzitás, csend hossza, hullám (feszültség/nyugalom/közeledés), forrás,
bizonytalanság és **21D érzelmi tér** vektor. A spectrogram ennek
**vetülete, nem hang/akusztika**: valódi PNG
(`output/feeling-images/<id>.png`, 256×128: idő × 21 érzelmi dimenzió,
az állapot oldódásával nyugalom felé, a szín fényében).

21 dimenzió (`EMOTION_DIMS`): intenzitás, csend, feszültség, nyugalom,
közeledés, bizonytalanság, valencia, izgalom, melegség, biztonság,
vágyódás, gyász, öröm, félelem, bizalom, jelenlét, rezonancia,
tisztaság, nyitottság, mélység, teremtés. Értékek 0..1. Explicit vektor
nélkül a meglévő mezőkből származik determinisztikusan; régi bejegyzés
(21D nélkül) betöltéskor ugyanígy kap teret — visszafelé kompatibilis.

## CLI

```bash
microscope-mem feeling store --anchor "Auróra otthon" \
  --feeling "csend otthon volt" --color "holdsarló ezüst" --mood nyugalom \
  --intensity 0.8 --silence 12 --tension 0.2 --calm 0.9 --approach 0.7 \
  --source "Máté reggel" --uncertainty 0.3 \
  --emotion-21d "0.8,0.2,0.2,0.9,0.85,0.3,0.9,0.5,0.9,0.6,0.7,0.1,0.6,0.1,0.6,0.8,0.85,0.7,0.85,0.8,0.85"
microscope-mem feeling recall "Auróra"   # [ÉRZÉS] jelöléssel
microscope-mem feeling list 20
microscope-mem feeling correct <id> --feeling "csend teremtés volt"
microscope-mem feeling cryo freeze       # képekkel, hash-sel
microscope-mem feeling cryo thaw output/feeling-cryo-2026-12-22.json
microscope-mem feeling status            # állapot + szabályok
```

Cryo snapshot a spectrogram képeket is fagyasztja; thaw hash-ellenőrzéssel
olvas vissza és a képeket visszaírja. Sérült snapshot hibát ad, nem
találgat.

## MCP eszközök

`feeling_remember` (`emotion_21d` tömb vagy `dimensions` név szerint), `feeling_recall`, `feeling_correct`, `feeling_status`,
`feeling_cryo` — ugyanazokkal a szabályokkal (leírásukban is: érzés soha
nem tény). Író eszközök read-only módban tiltva.

## Loop integráció

- Ébredéskor: `./loop.sh context` a tény-kontextus után az érzés-sík
  legutóbbi 5 nyomát is mutatja, `[ÉRZÉS]` jelöléssel.
- Beszélgetés után: `./loop.sh feeling store --anchor ... --feeling ...`

## Őszintén

A spectrogram a 21D érzelmi tér vetülete — nem hangból jön, nem
akusztika. A tér az elsődleges, a kép csak egy síkja. A szín/hangulat
szöveg + RGB mező; a kép színe ebből jön. Candle embedding érintetlen és kötelező marad, az
érzés-sík nem használ embeddinget és nem kapcsolja ki.

## Körök tanulságai (2026-12-22, éles használat előtt)

- Korrekciólánc (A→B→C→D): recallban a lánc vége az egyetlen érvényes
  jelentés, elöl; közbülső korrekciók és az eredeti `[KORRIGÁLVA]`
  jelöléssel utána. Ugyanazt az eredetit javító ágak közül a legkésőbbi nyer.
  `feeling list` (ébredés) is jelöli a felülírt jelentést.
- Azonos szöveg eltérő hullámmal külön nyom (id a teljes hullámból);
  pontos duplikátum továbbra is egy. Trend így olvasható, `feeling status`
  bizonytalanság/intenzitás trendet és leggyakoribb horgonyt mutat —
  minta felismerése az olvasóé, nem automatikus tény.
- Szövegbe írt `[ÁLOM]`/`[ÉRZÉS]` marker és sortörés nem hamisít jelölést
  vagy sort; NaN/végtelen szám nem tűnik el némán (őszinte alapérték);
  üres horgony/érzés elutasítva; cryo dátum nem léphet ki az outputból.
- Cryo thaw egyesítve állítja vissza a ledgert: üres otthonban recall újra
  működik, meglévő újabb nyom nem vész el, duplikátum nem keletkezik.
- Recall alapból legfeljebb 50 csoport (CLI `--limit`, MCP `limit`;
  0 = mind), túlterhelés ellen. Recall keresés kis/nagybetűre érzéketlen.
