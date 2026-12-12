//! WaveField — teljes 1 s-es tick-kör, perzisztencia, LLM-mentesség.
//!
//! A három kért teszt:
//! - `test_wavefield_persist_restart_continue`: mentés → újratöltés →
//!   továbbtickelés; az állapot bit-azonos azzal, mintha meg sem
//!   szakadt volna.
//! - `test_wavefield_works_without_llm`: a teljes tick-kör (spine
//!   sync, 6 emergens szabály, mentés) LLM / embedding / hálózat
//!   nélkül működik — a mező csak számokat mozgat.
//! - `test_wavefield_no_nan_no_inf`: szélsőséges, nem-véges bemenetek
//!   (NaN / ±Inf arousal, security, mutation, dt) után is minden
//!   érték véges, az amplitúdók [0, 1]-ben vannak.

use microscope_memory::spine_bus::SpineBus;
use microscope_memory::wavefield::{ChannelId, WaveField, WAVE_STORE_FILE_NAME};

fn ticked_field(arousal: f32, ticks: u64) -> WaveField {
    let mut bus = SpineBus::new();
    bus.set_arousal(arousal);
    let mut field = WaveField::new();
    for _ in 0..ticks {
        field.tick_cycle(&mut bus);
    }
    field
}

#[test]
fn test_wavefield_persist_restart_continue() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let output_dir = tmp.path().join("data");
    std::fs::create_dir_all(&output_dir).unwrap();

    // 10 tick kaotikus közeli arousal-lal, SECURITY-fenyegetéssel.
    let mut bus = SpineBus::new();
    bus.set_arousal(0.9);
    let mut field = WaveField::load_or_init(&output_dir);
    field.set_security_target(0.8);
    field.set_voice_target(0.7);
    for _ in 0..10 {
        field.tick_cycle(&mut bus);
    }
    field.save(&output_dir).unwrap();
    assert!(output_dir.join(WAVE_STORE_FILE_NAME).exists());

    // "Újraindítás": új mező ugyanabból a fájlból, továbbtickelés.
    let mut restarted = WaveField::load_or_init(&output_dir);
    assert_eq!(restarted.tick_count, 10);
    assert!(
        restarted.system_health() < 1.0,
        "SECURITY 0.8-nál az egészség csökken"
    );
    for _ in 0..10 {
        restarted.tick_cycle(&mut bus);
    }

    // Kontroll: ugyanaz a 20 tick megszakítás nélkül.
    let control = ticked_field(0.9, 20);
    // A kontroll SECURITY-célja alapértelmezett (0,2), ezért az
    // egészségben eltér — a csatorna-állapotnak viszont bit-azonosnak
    // kell lennie az EMOTION / LOGIC / DREAM csatornákon.
    assert_eq!(restarted.tick_count, control.tick_count);
    for id in [ChannelId::Dream, ChannelId::Emotion, ChannelId::Logic] {
        assert_eq!(
            restarted.channel(id).phase.to_bits(),
            control.channel(id).phase.to_bits(),
            "phase {id:?}"
        );
        assert_eq!(
            restarted.channel(id).amplitude.to_bits(),
            control.channel(id).amplitude.to_bits(),
            "amplitude {id:?}"
        );
    }
    // A mentett állapot túléli a kört: a második mentés után is ugyanaz.
    restarted.save(&output_dir).unwrap();
    let reloaded = WaveField::load_or_init(&output_dir);
    assert_eq!(reloaded.tick_count, 20);
    assert_eq!(
        reloaded.system_health().to_bits(),
        restarted.system_health().to_bits()
    );
    assert_eq!(reloaded.heartbeat_pulses(), restarted.heartbeat_pulses());
}

#[test]
fn test_wavefield_works_without_llm() {
    // Nincs embedding, nincs modell, nincs hálózat ebben a tesztben:
    // csak a SpineBus + WaveField + fájl. A tick-kör mégis végigmegy:
    // sync_from_spine → tick → sync_to_spine, mind a 6 emergens
    // szabály ellenőrizhető állapotot hagy.
    let tmp = tempfile::tempdir().expect("create temp dir");
    let output_dir = tmp.path().join("data");
    std::fs::create_dir_all(&output_dir).unwrap();

    let mut bus = SpineBus::new();
    bus.set_arousal(0.9);
    let mut field = WaveField::load_or_init(&output_dir);
    field.set_security_target(0.9);
    field.set_voice_target(0.8);
    field.set_mutation_level(0.85);
    field.tick_cycle(&mut bus);
    // 3. szabály: MUTATION 0,85 > 0,7 → FREEZE már az első tickben.
    assert!(field.is_frozen());
    // Kiolvasztás: a mutáció leesik, a mező újra él.
    field.set_mutation_level(0.1);
    for _ in 0..10 {
        field.tick_cycle(&mut bus);
    }
    assert!(!field.is_frozen());
    // 1. szabály: kaotikus érzelem → LOGIC csillapodik.
    assert!(field.logic_damping > 0.0);
    assert!(field.channel(ChannelId::Logic).amplitude < 0.2);
    // 2. szabály: SECURITY 0,9 → system_health 0-ra esik (2 tick alatt).
    assert_eq!(field.system_health(), 0.0);
    // 5. szabály: a VOICE elnémult a fenyegetettség alatt (a 0,8-as
    // cél ellenére 0,6 alatt marad: a relaxálás és a csillapítás
    // egyensúlya ~0,5 körül van).
    assert!(field.channel(ChannelId::Voice).amplitude < 0.6);
    // A buszra visszaíródott a tension / coherence.
    assert!(bus.tension() > 0.7);
    assert!(bus.coherence() < 1.0);
    // Perzisztencia LLM nélkül is megy.
    field.save(&output_dir).unwrap();
    let back = WaveField::load_or_init(&output_dir);
    assert_eq!(back.tick_count, field.tick_count);
    assert_eq!(
        back.system_health().to_bits(),
        field.system_health().to_bits()
    );
}

#[test]
fn test_wavefield_no_nan_no_inf() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let output_dir = tmp.path().join("data");
    std::fs::create_dir_all(&output_dir).unwrap();

    let mut bus = SpineBus::new();
    let mut field = WaveField::new();
    // Szélsőséges bemenetek sorozata: NaN / ±Inf arousal, security,
    // voice, mutation, és érvénytelen / óriási dt.
    let nasties: &[f32] = &[f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e30, -1e30, 0.0];
    for (i, &v) in nasties.iter().enumerate() {
        bus.set_arousal(v);
        field.set_security_target(v);
        field.set_voice_target(v);
        field.set_mutation_level(v);
        field.tick_cycle(&mut bus);
        field.tick(f32::NAN);
        field.tick(-1.0);
        field.tick(1e30);
        field.tick(0.0);
        // Minden lépés után minden érték véges.
        for ch in field.channels.iter() {
            assert!(ch.phase.is_finite(), "tick {i}: phase NaN/Inf");
            assert!(ch.amplitude.is_finite(), "tick {i}: amplitude NaN/Inf");
            assert!(ch.amplitude_target.is_finite(), "tick {i}: target NaN/Inf");
            assert!(ch.energy.is_finite(), "tick {i}: energy NaN/Inf");
            assert!(
                (0.0..=1.0).contains(&ch.amplitude),
                "tick {i}: amp {}",
                ch.amplitude
            );
        }
        assert!(field.coherence().is_finite());
        assert!((0.0..=1.0).contains(&field.system_health()));
        assert!(field.logic_damping.is_finite());
    }
    // Mentés + visszatöltés után is tiszta marad.
    field.save(&output_dir).unwrap();
    let back = WaveField::load_or_init(&output_dir);
    for ch in back.channels.iter() {
        assert!(ch.phase.is_finite());
        assert!(ch.amplitude.is_finite());
        assert!((0.0..=1.0).contains(&ch.amplitude));
    }
    assert!((0.0..=1.0).contains(&back.system_health()));
}
