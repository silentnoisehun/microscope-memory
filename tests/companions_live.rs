//! Élő társ-kapcsolat, végponttól végpontig — a CLI által használt
//! pontos sorrendben, csak könyvtári szinten (a CLI-parancsok ugyanezt
//! a sorrendet hívják; a shell-szintű élő próbát lásd
//! `docs/COMPANIONS.md` „Élő próba" szakaszában).
//!
//! A lánc: register → heartbeat (munka közben) → Mira `show`-val
//! olvas → `direct` (átírás) → a társ következő heartbeatje
//! megkapja és nyugtázza a direktívát → `state-bus tick` (a
//! WaveField COMPANION-csatornája átveszi az aktív társak számát) →
//! a társ `done`-nal zár, a mező elcsendesedik.

use microscope_memory::companions as comp;
use microscope_memory::spine_bus::SpineBus;
use microscope_memory::wavefield::{decide_by_resonance, ChannelId, Signal, WaveField};

fn tmpdir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(name);
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::remove_file(dir.join("companions.json"));
    let _ = std::fs::remove_file(dir.join("state_bus.bin"));
    dir
}

#[test]
fn live_cycle_register_heartbeat_direct_ack_done() {
    let dir = tmpdir("microscope-companions-live-test");
    let bus_path = dir.join("state_bus.bin");

    // 1. A társ regisztrál, majd dolgozik — Mira még nem szólt bele.
    let mut ledger = comp::load_ledger(&dir);
    let slot = comp::register(&mut ledger, "kutato-1", "gyűjtsd össze a hibákat", 1_000).unwrap();
    assert_eq!(slot, 2);
    comp::save_ledger(&dir, &mut ledger).unwrap();
    comp::sync_to_bus(&ledger, &bus_path).unwrap();

    let d = comp::heartbeat(
        &mut ledger,
        "kutato-1",
        comp::CompanionStatus::Working,
        0.30,
        Some("az 1. hiba: rossz dátumformátum"),
        None,
        2_000,
    )
    .unwrap();
    assert!(d.is_none(), "no directive yet");
    comp::save_ledger(&dir, &mut ledger).unwrap();
    comp::sync_to_bus(&ledger, &bus_path).unwrap();

    // 2. Mira elolvassa (show-helyett ledger + busz): dolgozik, 30%.
    let seen = comp::load_ledger(&dir);
    let c = seen.find("kutato-1").unwrap();
    assert_eq!(c.status, comp::CompanionStatus::Working);
    assert!((c.progress - 0.30).abs() < 1e-6);
    assert_eq!(c.findings.len(), 1);
    let bus = SpineBus::thaw(&bus_path).unwrap();
    let slots = comp::read_bus_slots(&bus);
    assert_eq!(slots.len(), 1);
    assert_eq!(slots[0].1, 1); // working
    assert!((slots[0].2 - 0.30).abs() < 1e-6);

    // 3. Mira beleszól: átírja a feladatot, mielőtt a társ végez.
    let mut ledger = comp::load_ledger(&dir);
    let seq = comp::direct(
        &mut ledger,
        "kutato-1",
        "redirect",
        "a dátumhibát hagyd, a duplikátumokat gyűjtsd",
        3_000,
    )
    .unwrap();
    assert_eq!(seq, 1);
    comp::save_ledger(&dir, &mut ledger).unwrap();
    comp::sync_to_bus(&ledger, &bus_path).unwrap();
    // A direktíva a buszon is látszik, de még nyugtázatlan:
    let bus = SpineBus::thaw(&bus_path).unwrap();
    let slots = comp::read_bus_slots(&bus);
    assert_eq!(slots[0].6, 1); // directive_seq
    assert_eq!(slots[0].7, 0); // acked_seq — a társ még nem olvasta

    // 4. A társ következő heartbeatje megkapja és nyugtázza.
    let mut ledger = comp::load_ledger(&dir);
    let delivered = comp::heartbeat(
        &mut ledger,
        "kutato-1",
        comp::CompanionStatus::Working,
        0.55,
        Some("átálltam duplikátumokra: 3 találat"),
        Some("a 2. duplikátum kézzel ellenőrizendő"),
        4_000,
    )
    .unwrap()
    .expect("directive must arrive on the next heartbeat");
    assert_eq!(
        delivered.text,
        "a dátumhibát hagyd, a duplikátumokat gyűjtsd"
    );
    comp::save_ledger(&dir, &mut ledger).unwrap();
    comp::sync_to_bus(&ledger, &bus_path).unwrap();
    let bus = SpineBus::thaw(&bus_path).unwrap();
    let slots = comp::read_bus_slots(&bus);
    assert_eq!(slots[0].6, 1);
    assert_eq!(slots[0].7, 1); // nyugtázva
    assert_eq!(slots[0].4, 2); // 2 találat
    assert_eq!(slots[0].5, 1); // 1 hiba

    // 5. `state-bus tick`: a WaveField COMPANION-csatornája átveszi
    // az 1 aktív társat (cél 1/8), és a mező rezonancia-döntése a
    // társat választja ki figyelmet igénylő pontnak.
    let mut bus = SpineBus::thaw(&bus_path).unwrap();
    let mut field = WaveField::load_or_init(&dir);
    field.tick_cycle(&mut bus);
    assert!(
        (field.channel(ChannelId::Companion).amplitude_target - 0.125).abs() < 1e-6,
        "companion target={}",
        field.channel(ChannelId::Companion).amplitude_target
    );
    let signal = Signal::new(12.0, field.channel(ChannelId::Companion).phase, 1.0);
    let candidates = [
        ("LOGIC", 45.0f32, 0.0f32),
        (
            "COMPANION",
            12.0f32,
            field.channel(ChannelId::Companion).phase,
        ),
    ];
    assert_eq!(
        decide_by_resonance(&signal, &candidates),
        Some(&"COMPANION")
    );

    // 6. A társ készre jelenti magát; a mező elcsendesedik.
    let mut ledger = comp::load_ledger(&dir);
    comp::heartbeat(
        &mut ledger,
        "kutato-1",
        comp::CompanionStatus::Done,
        1.0,
        Some("kész: 3 duplikátum, 1 kézi ellenőrzés maradt"),
        None,
        5_000,
    )
    .unwrap();
    comp::save_ledger(&dir, &mut ledger).unwrap();
    comp::sync_to_bus(&ledger, &bus_path).unwrap();
    let bus = SpineBus::thaw(&bus_path).unwrap();
    let mut field = WaveField::new();
    let mut bus2 = bus.clone();
    field.sync_from_spine(&bus2);
    assert_eq!(field.channel(ChannelId::Companion).amplitude_target, 0.0);
    assert_eq!(bus2.tick_count(), bus.tick_count()); // a sync nem tickel
    let _ = field;
    let _ = bus2;
}

#[test]
fn stale_companion_is_visible_before_prune_and_kept_after() {
    let dir = tmpdir("microscope-companions-stale-test");
    let bus_path = dir.join("state_bus.bin");
    let mut ledger = comp::load_ledger(&dir);
    comp::register(&mut ledger, "neuma", "várj valamire", 1_000).unwrap();
    comp::heartbeat(
        &mut ledger,
        "neuma",
        comp::CompanionStatus::Working,
        0.1,
        Some("elindultam"),
        None,
        1_000,
    )
    .unwrap();
    comp::save_ledger(&dir, &mut ledger).unwrap();
    comp::sync_to_bus(&ledger, &bus_path).unwrap();

    // 16 perc heartbeat nélkül: Mira látja, hogy stale — még prune előtt.
    let now = 1_000 + 16 * 60 * 1000;
    let seen = comp::load_ledger(&dir);
    assert!(seen
        .find("neuma")
        .unwrap()
        .is_stale(now, comp::STALE_AFTER_MS));
    let marked = comp::prune_stale(&mut ledger, now, comp::STALE_AFTER_MS);
    assert_eq!(marked, vec!["neuma".to_string()]);
    comp::save_ledger(&dir, &mut ledger).unwrap();
    comp::sync_to_bus(&ledger, &bus_path).unwrap();
    // A stale-jelölés után is megvan a találat — nem törlődött semmi.
    let seen = comp::load_ledger(&dir);
    assert_eq!(seen.find("neuma").unwrap().findings, vec!["elindultam"]);
    let bus = SpineBus::thaw(&bus_path).unwrap();
    assert_eq!(comp::read_bus_slots(&bus)[0].1, 5); // stale a buszon is
}
