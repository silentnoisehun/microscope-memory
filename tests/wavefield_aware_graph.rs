//! WaveField + AwareGraph + HEH + Psi Router: élő próba.
//!
//! Egy 1 s-es tick-kör a spine-busszal, kaotikus érzelem → LOGIC-
//! csillapítás, `wave_store.bin` mentés/visszatöltés, majd a
//! bio-bináris döntés: a következő modult a mező rezonanciája
//! választja (ütemező és psi-router), és a 6 horizont 4/6-os
//! konszenzusa.
//!
//! A recall top-8-at ez a teszt nem méri: azt a
//! `tests/emotional_contagion_block.rs` méri a `rank_candidates`
//! úton — a WaveField a recall / rank logikát nem érinti, ezért a
//! top-8-nak bit-azonosnak kell maradnia előtte/utána.

use std::fs;

use microscope_memory::aware_graph::{
    AwareGraph, AwareNodeKind, HehConsensus, HorizonVote, ModuleId, PsiRouter, WaveScheduler,
    MODULE_DREAM, MODULE_EMOTION, MODULE_LOGIC, MODULE_RECALL,
};
use microscope_memory::spine_bus::SpineBus;
use microscope_memory::wavefield::{
    ChannelId, Signal, WaveField, EMOTION_FREQ_HZ, LOGIC_FREQ_HZ, WAVE_STORE_FILE_NAME,
};

#[test]
fn wavefield_aware_graph_live_probe() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let output_dir = tmp.path().join("data");
    fs::create_dir_all(&output_dir).unwrap();

    // ── 1 s-es tick-kör a spine-busszal ──
    let mut bus = SpineBus::new();
    bus.set_arousal(0.9); // erős, kaotikus közeli érzelem
    let mut field = WaveField::load_or_init(&output_dir);
    field.tick_cycle(&mut bus);
    // Egy tick után az EMOTION amplitúdó 0,2-ről 0,55-re húzódott
    // (cél 0,9, húzás 0,5/s): még nem kaotikus, nincs csillapítás.
    assert_eq!(field.tick_count, 1);
    assert!((field.channel(ChannelId::Emotion).amplitude - 0.55).abs() < 1e-6);
    assert_eq!(field.logic_damping, 0.0);
    assert_eq!(bus.tension(), field.channel(ChannelId::Emotion).amplitude);
    assert_eq!(bus.coherence(), 1.0);

    // További tickek: az érzelem 0,7 fölé megy → LOGIC csillapodik.
    for _ in 0..10 {
        field.tick_cycle(&mut bus);
    }
    let emotion_amp = field.channel(ChannelId::Emotion).amplitude;
    let logic_amp = field.channel(ChannelId::Logic).amplitude;
    assert!(emotion_amp > 0.7, "emotion_amp={emotion_amp}");
    assert!(field.logic_damping > 0.0, "damping={}", field.logic_damping);
    assert!(logic_amp < 0.15, "logic_amp={logic_amp}");
    assert!(bus.coherence() < 1.0);
    assert!(bus.tension() > 0.7);

    // ── Perzisztencia: wave_store.bin ──
    field.save(&output_dir).unwrap();
    assert!(output_dir.join(WAVE_STORE_FILE_NAME).exists());
    let back = WaveField::load_or_init(&output_dir);
    assert_eq!(back.tick_count, field.tick_count);
    assert_eq!(
        back.channel(ChannelId::Emotion).amplitude.to_bits(),
        field.channel(ChannelId::Emotion).amplitude.to_bits()
    );

    // ── Gráf + ütemező: a mező dönt, nem a sorrend ──
    let mut graph = AwareGraph::new();
    // Szándékosan a LOGIC van elöl: a döntésnek akkor is EMOTION-nak
    // kell lennie egy 80 Hz-es jelnél.
    graph.add_node(AwareNodeKind::Trigger, MODULE_LOGIC, LOGIC_FREQ_HZ, 0.0);
    graph.add_node(
        AwareNodeKind::Transform,
        MODULE_EMOTION,
        EMOTION_FREQ_HZ,
        0.0,
    );
    // A Conditional-csomópont ugyanazon a frekvencián, de ellenfázisban:
    // a döntetlent a fázis dönti el, nem a sorrend.
    graph.add_node(
        AwareNodeKind::Conditional,
        MODULE_RECALL,
        EMOTION_FREQ_HZ,
        std::f32::consts::PI,
    );
    let scheduler = WaveScheduler::new(field, graph);
    let signal = Signal::new(80.0, 0.0, 1.0);
    assert_eq!(scheduler.next_module(&signal), Some(MODULE_EMOTION));
    assert_eq!(
        scheduler.next_module(&Signal::new(45.0, 0.0, 1.0)),
        Some(MODULE_LOGIC)
    );

    // ── Psi router: ugyanaz a döntés, subprocess nélkül ──
    let mut router = PsiRouter::new();
    router.register(MODULE_LOGIC, LOGIC_FREQ_HZ, 0.0);
    router.register(MODULE_EMOTION, EMOTION_FREQ_HZ, 0.0);
    router.register(MODULE_DREAM, 0.5, 0.0);
    assert_eq!(router.route(&signal), Some(MODULE_EMOTION));
    // A router csak azonosítót ad vissza: a hívó futtatja a modult
    // folyamaton belül — itt a visszaadott azonosító maga a bizonyíték.
    let routed: ModuleId = router.route(&signal).unwrap();
    assert_eq!(routed.0, "emotion");

    // ── HEH: 4/6 konszenzus ──
    let mut heh = HehConsensus::new();
    for h in 0..4 {
        heh.record_vote(HorizonVote {
            horizon: h,
            agrees: true,
        });
    }
    assert!(heh.consensus());
    assert_eq!(heh.agree_count(), 4);
}
