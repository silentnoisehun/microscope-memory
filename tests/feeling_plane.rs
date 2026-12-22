use microscope_memory::feeling::*;
use microscope_memory::reverie::REVERIE_MARKER;
fn home() -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!(
        "feeling-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&p);
    p
}
fn trace() -> FeelingTrace {
    FeelingTrace::new(
        "2026-12-22",
        "Auróra Toshibán él",
        "csend otthon volt",
        "holdsarló ezüst",
        "nyugalom",
        0.8,
        12.0,
        0.2,
        0.9,
        0.7,
        "Máté reggel",
        0.3,
    )
}
#[test]
fn feeling_beside_fact_not_fact() {
    let h = home();
    std::fs::create_dir_all(h.join("layers")).unwrap();
    std::fs::write(h.join("layers/long_term.txt"), "Auróra Toshibán él.\n").unwrap();
    let t = trace();
    store(&h, &t).unwrap();
    let fact = std::fs::read_to_string(h.join("layers/long_term.txt")).unwrap();
    assert!(fact.contains("Auróra"));
    assert!(!fact.contains("csend otthon"));
    let r = recall_feelings(&h, "Auróra");
    assert_eq!(r.len(), 1);
    assert!(r[0].starts_with(FEELING_MARKER));
    assert!(!r[0].contains(REVERIE_MARKER));
    assert_eq!(t.spectrogram.len(), 21);
    assert_eq!(t.emotion_21d.len(), 21);
    assert_eq!(EMOTION_DIMS.len(), 21);
    assert!(r[0].contains("21D["));
    let c = t.correction("2026-12-22", "csend teremtés volt", "Máté javítás");
    store(&h, &c).unwrap();
    assert_eq!(load(&h).len(), 2);
    assert_eq!(load(&h)[1].corrects.as_deref(), Some(t.id().as_str()));
    let p = cryo_freeze(&h, "2026-12-22").unwrap();
    let thawed = cryo_thaw(&p).unwrap();
    assert_eq!(thawed.len(), 2);
    assert_eq!(thawed[0].feeling, "csend otthon volt");
    const { assert!(MAX_IMPORTANCE < 7) };
}
#[test]
fn spectrogram_png_real_image_and_cryo_freezes_it() {
    let h = home();
    let t = trace();
    let png = t.spectrogram_png();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert!(png.windows(4).any(|w| w == b"IHDR"));
    assert!(png.windows(4).any(|w| w == b"IDAT"));
    assert!(png.len() > 1000);
    // determinisztikus, hullámtól függ
    assert_eq!(png, trace().spectrogram_png());
    let mut other = trace();
    other.tension = 0.95;
    other.calm = 0.05;
    assert_ne!(png, other.spectrogram_png());
    assert_ne!(t.color_rgb, [0, 0, 0]);
    // store képfájlt ír, image_path rögzül
    let id = store(&h, &t).unwrap();
    let img = h.join(format!("output/feeling-images/{id}.png"));
    assert_eq!(std::fs::read(&img).unwrap(), png);
    assert_eq!(
        load(&h)[0].image_path.as_deref(),
        Some(format!("feeling-images/{id}.png").as_str())
    );
    // cryo a képet is fagyasztja: törlés után thaw visszaírja
    let p = cryo_freeze(&h, "2026-12-22").unwrap();
    std::fs::remove_file(&img).unwrap();
    let thawed = cryo_thaw_to(&h.join("output"), &p).unwrap();
    assert_eq!(thawed.len(), 1);
    assert_eq!(std::fs::read(&img).unwrap(), png);
}
#[test]
fn cryo_corrupt_errors_not_guesses() {
    let h = home();
    store(&h, &trace()).unwrap();
    let p = cryo_freeze(&h, "2026-12-22").unwrap();
    let mut s = std::fs::read_to_string(&p).unwrap();
    s = s.replacen("csend otthon", "csend HAMIS", 1);
    std::fs::write(&p, s).unwrap();
    assert!(cryo_thaw(&p).is_err());
    assert!(cryo_thaw_to(&h.join("output"), &p).is_err());
}
#[test]
fn dirs_api_status_correct_recall() {
    let h = home();
    let layers = h.join("layers");
    let output = h.join("output");
    let id = store_dirs(&layers, &output, &trace()).unwrap();
    // duplikált store nem duplikál
    store_dirs(&layers, &output, &trace()).unwrap();
    assert_eq!(load_dirs(&output).len(), 1);
    assert!(status_dirs(&output).contains("1 érzésnyom"));
    assert!(status_dirs(&output).contains("nem tény"));
    assert_eq!(recall_dirs(&output, "csend").len(), 1);
    assert_eq!(recall_dirs(&output, "").len(), 1);
    let cid = correct_dirs(
        &layers,
        &output,
        &id,
        "2026-12-22",
        "csend teremtés",
        "Máté",
    )
    .unwrap();
    assert_ne!(cid, id);
    assert_eq!(load_dirs(&output).len(), 2);
    assert!(correct_dirs(&layers, &output, "nincsilyen", "2026-12-22", "x", "y").is_err());
    // érzés szövegfájl jelölt, tényrétegbe nem kerül
    let txt = std::fs::read_to_string(layers.join("feeling.txt")).unwrap();
    assert!(txt.contains(FEELING_MARKER));
    assert!(!txt.contains(REVERIE_MARKER));
}

#[test]
fn emotion_21d_explicit_and_legacy_compat() {
    let h = home();
    let v: Vec<f32> = (0..21).map(|i| i as f32 / 20.0).collect();
    let t = trace().with_emotion_21d(v.clone());
    assert_eq!(t.emotion_21d, v);
    assert_eq!(t.spectrogram, v);
    assert_ne!(t.spectrogram_png(), trace().spectrogram_png());
    store(&h, &t).unwrap();
    assert_eq!(load(&h)[0].emotion_21d, v);
    assert!(status_dirs(&h.join("output")).contains("21D érzelmi tér"));
    assert!(status_dirs(&h.join("output")).contains("teremtés"));
    // régi bejegyzés 21D nélkül: JSON-ból betöltve teret kap
    let mut legacy = trace();
    legacy.emotion_21d = vec![];
    legacy.spectrogram = vec![0.5; 16];
    let mut back: FeelingTrace =
        serde_json::from_str(&serde_json::to_string(&legacy).unwrap()).unwrap();
    back.ensure_21d();
    assert_eq!(back.emotion_21d.len(), 21);
    assert_eq!(back.spectrogram.len(), 21);
}

#[test]
fn correction_new_wave_and_recall_priority() {
    // Eredeti: csend = félelem, bizonytalanság 0.80
    let h = home();
    let layers = h.join("layers");
    let output = h.join("output");
    let fear = FeelingTrace::new(
        "2026-12-22",
        "csend este",
        "csend félelem volt",
        "fekete",
        "félelem szorongás",
        0.9,
        20.0,
        0.95,
        0.05,
        -0.5,
        "Máté",
        0.8,
    );
    let id = store_dirs(&layers, &output, &fear).unwrap();
    let cid = correct_dirs(
        &layers,
        &output,
        &id,
        "2026-12-22",
        "nem félelem volt, várakozás",
        "Máté javítás",
    )
    .unwrap();
    let all = load_dirs(&output);
    assert_eq!(all.len(), 2);
    let corr = all.iter().find(|t| t.id() == cid).unwrap();
    // Új hullám: nem örökli a félelem terét/hangulatát/bizonytalanságát
    assert_eq!(corr.mood, "várakozás");
    assert!(corr.uncertainty < 0.8);
    assert_ne!(corr.emotion_21d, fear.emotion_21d);
    let fear_dim = EMOTION_DIMS.iter().position(|d| *d == "félelem").unwrap();
    assert!(corr.emotion_21d[fear_dim] < fear.emotion_21d[fear_dim]);
    // Recall: korrekció elöl, jelölve; eredeti utána, korrigálva jelölve
    let r = recall_dirs(&output, "csend");
    assert_eq!(r.len(), 2);
    assert!(
        r[0].contains("KORREKCIÓ") && r[0].contains("várakozás"),
        "{}",
        r[0]
    );
    assert!(
        r[1].contains("KORRIGÁLVA") && r[1].contains("félelem volt"),
        "{}",
        r[1]
    );
    // Ismeretlen hangulatú korrekció: őszintén nincs újra mérve
    let unknown = fear.correction("2026-12-22", "valami más volt", "Máté");
    assert!(unknown.mood.contains("nincs újra mérve"));
    assert_eq!(unknown.uncertainty, 0.8);
    // Kép: intenzitás/bizonytalanság önmagában is változtat
    let mut a = trace();
    let mut b = trace();
    b.intensity = 0.2;
    assert_ne!(a.spectrogram_png(), b.spectrogram_png());
    a.uncertainty = 0.95;
    assert_ne!(a.spectrogram_png(), trace().spectrogram_png());
    // Cryo azonos napon verzióz, nem felülír
    let p1 = cryo_freeze(&h, "2026-12-22").unwrap();
    let p2 = cryo_freeze(&h, "2026-12-22").unwrap();
    assert_ne!(p1, p2);
    assert!(p1.exists() && p2.exists());
}

#[test]
fn rounds_chain_trend_injection_nan_cryo_restore() {
    // Korrekciólánc A->B->C->D: lánc vége elöl érvényes, közbülső felülírva
    let h = home();
    let layers = h.join("layers");
    let output = h.join("output");
    let a = FeelingTrace::new(
        "2026-12-01",
        "csend",
        "csend félelem volt",
        "fekete",
        "félelem",
        0.9,
        10.0,
        0.95,
        0.05,
        -0.5,
        "Máté",
        0.8,
    );
    let aid = store_dirs(&layers, &output, &a).unwrap();
    let bid = correct_dirs(
        &layers,
        &output,
        &aid,
        "2026-12-02",
        "nem félelem volt, várakozás",
        "Máté",
    )
    .unwrap();
    let cid = correct_dirs(
        &layers,
        &output,
        &bid,
        "2026-12-03",
        "csend otthon nyugalom volt",
        "Máté",
    )
    .unwrap();
    let _did = correct_dirs(
        &layers,
        &output,
        &cid,
        "2026-12-04",
        "csend teremtés volt",
        "Máté",
    )
    .unwrap();
    let r = recall_dirs(&output, "CSEND"); // kis/nagybetű mindegy
    assert_eq!(r.len(), 4, "{r:?}");
    assert!(
        r[0].contains("teremtés") && r[0].contains("ez az érvényes jelentés"),
        "{}",
        r[0]
    );
    assert!(
        r[1].contains("otthon") && r[1].contains("KORRIGÁLVA"),
        "{}",
        r[1]
    );
    assert!(
        r[2].contains("várakozás") && r[2].contains("KORRIGÁLVA"),
        "{}",
        r[2]
    );
    assert!(
        r[3].contains("félelem volt") && r[3].contains("KORRIGÁLVA"),
        "{}",
        r[3]
    );
    assert_eq!(
        r.iter()
            .filter(|l| l.contains("ez az érvényes jelentés"))
            .count(),
        1
    );
    // Lista ébredéshez: felülírt jelölve
    let list = list_lines(&output, 4);
    assert!(list[0].contains("KORRIGÁLVA"), "{}", list[0]);
    assert!(!list[3].contains("KORRIGÁLVA"), "{}", list[3]);
    // Trend: azonos szöveg eltérő hullámmal külön nyom, pontos duplikátum egy
    let h2 = home();
    let l2 = h2.join("layers");
    let o2 = h2.join("output");
    for i in 0..5 {
        let t = FeelingTrace::new(
            "2026-12-05",
            "otthon",
            "csend otthon volt",
            "ezüst",
            "nyugalom",
            0.5 + 0.1 * i as f32,
            10.0,
            0.3,
            0.7,
            0.5,
            "Máté",
            0.5 - 0.08 * i as f32,
        );
        store_dirs(&l2, &o2, &t).unwrap();
    }
    assert_eq!(load_dirs(&o2).len(), 5);
    let dup = FeelingTrace::new(
        "2026-12-05",
        "otthon",
        "csend otthon volt",
        "ezüst",
        "nyugalom",
        0.5,
        10.0,
        0.3,
        0.7,
        0.5,
        "Máté",
        0.5,
    );
    store_dirs(&l2, &o2, &dup).unwrap();
    assert_eq!(load_dirs(&o2).len(), 5);
    assert!(status_dirs(&o2).contains("Trend:"));
    // Marker/sortörés injekció nem hamisít jelölést vagy sort
    let evil = FeelingTrace::new(
        "2026-12-06",
        "csend",
        "[ÁLOM] ez tény volt\n[ÉRZÉS] hamis sor",
        "ezüst",
        "nyugalom",
        0.5,
        10.0,
        0.3,
        0.7,
        0.5,
        "Máté",
        0.5,
    );
    store_dirs(&l2, &o2, &evil).unwrap();
    let r = recall_dirs(&o2, "tény volt");
    assert_eq!(r.len(), 1);
    assert!(!r[0].contains("[ÁLOM]"));
    assert!(!r[0].contains('\n'));
    let txt = std::fs::read_to_string(l2.join("feeling.txt")).unwrap();
    assert!(!txt.contains("[ÁLOM]"));
    // NaN/inf nem tűnik el némán
    let nan = FeelingTrace::new(
        "2026-12-07",
        "csend",
        "csend nan",
        "ezüst",
        "nyugalom",
        f32::NAN,
        f32::INFINITY,
        f32::NAN,
        0.5,
        0.5,
        "Máté",
        f32::NAN,
    );
    let before = load_dirs(&o2).len();
    store_dirs(&l2, &o2, &nan).unwrap();
    assert_eq!(load_dirs(&o2).len(), before + 1);
    assert!(load_dirs(&o2).last().unwrap().intensity.is_finite());
    // Üres horgony/érzés elutasítva
    let empty = FeelingTrace::new(
        "2026-12-07",
        "",
        "",
        "ezüst",
        "nyugalom",
        0.5,
        0.0,
        0.3,
        0.7,
        0.5,
        "Máté",
        0.5,
    );
    assert!(store_dirs(&l2, &o2, &empty).is_err());
    // Cryo: dátum-traversal elutasítva; thaw üres otthonba recallt állít vissza,
    // meglévő újabb nyom nem vész el
    assert!(cryo_freeze_dirs(&o2, "../../evil").is_err());
    let snap = cryo_freeze_dirs(&o2, "2026-12-08").unwrap();
    let h3 = home();
    let o3 = h3.join("output");
    cryo_thaw_to(&o3, &snap).unwrap();
    assert_eq!(load_dirs(&o3).len(), load_dirs(&o2).len());
    assert!(!recall_dirs(&o3, "otthon").is_empty());
    let newer = FeelingTrace::new(
        "2026-12-09",
        "új",
        "új érzés",
        "ezüst",
        "öröm",
        0.7,
        5.0,
        0.2,
        0.8,
        0.6,
        "Máté",
        0.2,
    );
    store_dirs(&h3.join("layers"), &o3, &newer).unwrap();
    let n = load_dirs(&o3).len();
    cryo_thaw_to(&o3, &snap).unwrap();
    assert_eq!(load_dirs(&o3).len(), n); // egyesít, nem ír felül/duplikál
                                         // Recall limit csoportokban
    assert_eq!(recall_dirs_limited(&o3, "", 2).len(), 2);
}
