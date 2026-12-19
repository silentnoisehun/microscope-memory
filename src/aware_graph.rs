//! AwareGraph / HEH / Psi Router — előkészítés, nem az egész
//! architektúra egyszerre.
//!
//! Ez a modul a [`WaveField`](crate::wavefield::WaveField)-re épülő
//! gráf **alapja**: csomópontok, élek, egy ütemező-váz, a horizontok
//! konszenzusának váza és a psi-router váza. Egyik sem futtat még
//! valódi kognitív munkát — a döntés viszont már most valós, és már
//! most a mezőre van bízva (lásd [`WaveScheduler::next_module`] és
//! [`PsiRouter::route`]).
//!
//! # AwareGraph
//!
//! Csomópont-típusok (váz): `Trigger` (belépési pont),
//! `Fork` (szétágazás), `Merge` (összefolyás), `Conditional`
//! (feltételes pont — a feltétel kiértékelése később a mező
//! rezonanciájára épül, nem `if`-láncra), `Transform` (átalakítás).
//! Minden csomópont egy folyamaton belüli modulhoz (`ModuleId`) és
//! egy rezonancia-frekvenciához tartozik. Rokon:
//! `thought_graph.rs` (`ThoughtNode` / `ThoughtEdge` — a recall-
//! minták gráfja); ez a gráf nem a múltról, hanem a következő
//! lépésről szól.
//!
//! # HEH — horizontok konszenzusa (váz)
//!
//! 6 horizont, konszenzus-küszöb **4/6**. A horizontok értékelői még
//! nincsenek megépítve: a szavazatokat kívülről lehet rögzíteni
//! (`record_vote`), a konszenzus-számítás viszont már valós
//! (`consensus`). Egy horizont egy szavazata egy bit: egyetért vagy
//! nem — a 4/6-os küszöb arithmetika, nem vita.
//!
//! # Psi Router
//!
//! Egy [`Signal`](crate::wavefield::Signal) (frekvencia, fázis,
//! amplitúdó) érkezik, a router a hozzá rezonáló modult adja vissza.
//! A router **nem** indít subprocess-t és nem `exec`-el: a visszaadott
//! `ModuleId`-t a hívó folyamaton belül futtatja. A választás a
//! [`decide_by_resonance`](crate::wavefield::decide_by_resonance)
//! bio-bináris döntése: a legnagyobb rezonancia nyer.
//!
//! # Visszaállíthatóság
//!
//! A gráf változásai nem írják át a memóriát: a `thought_graph` és
//! az `autopoiesis` mintájára a mutációk itt is csak a gráf saját
//! állapotát érintik, és nincs tartós mellékhatásuk a recall-útra.

use crate::wavefield::{decide_by_resonance, resonance, Signal, WaveField};

// ─── Modul-azonosító ────────────────────────────────────────────

/// Folyamaton belül futtatható modul azonosítója. Nem elérési út,
/// nem parancs, nem subprocess-név: annak a függvénynek a neve,
/// amelyet a hívó a router döntése alapján meghív.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ModuleId(pub &'static str);

/// Recall-modul (a `rank_candidates` útvonal hívója).
pub const MODULE_RECALL: ModuleId = ModuleId("recall");
/// Store-modul.
pub const MODULE_STORE: ModuleId = ModuleId("store");
/// Álom-modul.
pub const MODULE_DREAM: ModuleId = ModuleId("dream");
/// Önreflexió-modul.
pub const MODULE_REFLECT: ModuleId = ModuleId("reflect");
/// Érzelem-modul (EMOTION 80 Hz).
pub const MODULE_EMOTION: ModuleId = ModuleId("emotion");
/// Logika-modul (LOGIC 45 Hz).
pub const MODULE_LOGIC: ModuleId = ModuleId("logic");

// ─── AwareGraph ────────────────────────────────────────────────

/// Egy tudatos gráf-csomópont típusa (váz).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AwareNodeKind {
    /// Belépési pont: itt érkezik a jel a gráfba.
    Trigger,
    /// Szétágazás: egy jel több ágon folytatódhat.
    Fork,
    /// Összefolyás: több ág egy csomópontban találkozik.
    Merge,
    /// Feltételes pont: a továbbhaladásról később a mező
    /// rezonanciája dönt, nem egy `if`-lánc.
    Conditional,
    /// Átalakítás: a jel áthalad, a tartalma változik.
    Transform,
}

/// Egy csomópont a tudatos gráfban.
#[derive(Clone, Copy, Debug)]
pub struct AwareNode {
    pub id: u32,
    pub kind: AwareNodeKind,
    pub module: ModuleId,
    /// A csomópont rezonancia-frekvenciája Hz-ben.
    pub resonance_freq_hz: f32,
    /// A csomópont fázisa radiánban.
    pub phase: f32,
}

/// Irányított él két csomópont között.
#[derive(Clone, Copy, Debug)]
pub struct AwareEdge {
    pub from: u32,
    pub to: u32,
    /// Az él súlya (0..1): mennyire vezeti át a jelet.
    pub weight: f32,
}

/// A WaveField-re épülő gráf alapja.
#[derive(Clone, Debug, Default)]
pub struct AwareGraph {
    nodes: Vec<AwareNode>,
    edges: Vec<AwareEdge>,
    next_id: u32,
}

impl AwareGraph {
    pub fn new() -> Self {
        Self::default()
    }

    /// Csomópont felvétele; a visszaadott azonosító egyedi a gráfon belül.
    pub fn add_node(
        &mut self,
        kind: AwareNodeKind,
        module: ModuleId,
        resonance_freq_hz: f32,
        phase: f32,
    ) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.nodes.push(AwareNode {
            id,
            kind,
            module,
            resonance_freq_hz: if resonance_freq_hz.is_finite() {
                resonance_freq_hz.max(0.0)
            } else {
                0.0
            },
            phase: if phase.is_finite() {
                phase.rem_euclid(std::f32::consts::TAU)
            } else {
                0.0
            },
        });
        id
    }

    /// Él felvétele; `false`, ha valamelyik végpont nem létezik.
    pub fn add_edge(&mut self, from: u32, to: u32, weight: f32) -> bool {
        if self.node(from).is_none() || self.node(to).is_none() {
            return false;
        }
        self.edges.push(AwareEdge {
            from,
            to,
            weight: if weight.is_finite() {
                weight.clamp(0.0, 1.0)
            } else {
                0.0
            },
        });
        true
    }

    pub fn node(&self, id: u32) -> Option<&AwareNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn nodes(&self) -> &[AwareNode] {
        &self.nodes
    }

    pub fn edges(&self) -> &[AwareEdge] {
        &self.edges
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    /// Minden csomópont rezonanciája egy jelre, legerősebb elöl.
    pub fn resonant_nodes(&self, signal: &Signal) -> Vec<(u32, f32)> {
        let mut out: Vec<(u32, f32)> = self
            .nodes
            .iter()
            .map(|n| (n.id, resonance(signal, n.resonance_freq_hz, n.phase)))
            .collect();
        out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        out
    }
}

// ─── WaveScheduler ─────────────────────────────────────────────

/// Ütemező-váz: a mezőt tickeli, és a következő modult a mező
/// rezonanciája alapján választja — nem menetrend, nem `if`-lánc.
pub struct WaveScheduler {
    pub field: WaveField,
    pub graph: AwareGraph,
}

impl WaveScheduler {
    pub fn new(field: WaveField, graph: AwareGraph) -> Self {
        Self { field, graph }
    }

    /// Egy tick a mezőn (a gráf csomópontjai nem tickelnek külön:
    /// a fázisuk a mező csatornáinak fázisa mellett rögzített érték).
    pub fn tick(&mut self, dt_secs: f32) {
        self.field.tick(dt_secs);
    }

    /// A következő modul: a jelre legerősebben rezonáló csomópont
    /// modulja. Üres gráfnál vagy néma jelnél `None`. A döntés a
    /// [`decide_by_resonance`] bio-bináris döntése.
    pub fn next_module(&self, signal: &Signal) -> Option<ModuleId> {
        let candidates: Vec<(ModuleId, f32, f32)> = self
            .graph
            .nodes()
            .iter()
            .map(|n| (n.module, n.resonance_freq_hz, n.phase))
            .collect();
        decide_by_resonance(signal, &candidates).copied()
    }
}

// ─── HEH: horizontok konszenzusa (váz) ─────────────────────────

/// A horizontok száma.
pub const HORIZON_COUNT: usize = 6;
/// Konszenzus-küszöb: ennyi horizont egyetértése kell a 6-ból.
pub const CONSENSUS_THRESHOLD: usize = 4;

/// Egy horizont szavazata: egyetért-e a javaslattal.
#[derive(Clone, Copy, Debug)]
pub struct HorizonVote {
    /// Horizont-index (0..6).
    pub horizon: u8,
    pub agrees: bool,
}

/// A 6 horizont konszenzusának váza. A horizontok értékelői még
/// nincsenek megépítve — a szavazatokat a hívó rögzíti —, de a
/// konszenzus-számítás már valós és **súlyozott**: minden horizontnak
/// van súlya (alapértelmezésben 1.0), és a konszenzus akkor áll fenn,
/// ha az egyetértő horizontok összsúlya eléri az összsúly 4/6-át.
/// Egyenlő súlyokkal ez pontosan a régi 4/6 darabszám-szabály; eltérő
/// súlyokkal 3 nehéz horizont is hozhat konszenzust, míg 4 könnyű
/// nem feltétlenül. A be nem érkezett szavazat nem egyetértés.
#[derive(Clone, Debug)]
pub struct HehConsensus {
    votes: [Option<bool>; HORIZON_COUNT],
    weights: [f32; HORIZON_COUNT],
}

impl Default for HehConsensus {
    fn default() -> Self {
        Self {
            votes: [None; HORIZON_COUNT],
            weights: [1.0; HORIZON_COUNT],
        }
    }
}

impl HehConsensus {
    pub fn new() -> Self {
        Self::default()
    }

    /// Egy horizont súlyának beállítása (negatív / nem-véges érték
    /// 0.0-ra esik). Érvénytelen horizont-index: `false`.
    pub fn set_weight(&mut self, horizon: u8, weight: f32) -> bool {
        let idx = horizon as usize;
        if idx >= HORIZON_COUNT {
            return false;
        }
        self.weights[idx] = if weight.is_finite() {
            weight.max(0.0)
        } else {
            0.0
        };
        true
    }

    /// Egy horizont súlya.
    pub fn weight(&self, horizon: u8) -> Option<f32> {
        self.weights.get(horizon as usize).copied()
    }

    /// Az összes horizont összsúlya.
    pub fn total_weight(&self) -> f32 {
        self.weights.iter().sum()
    }

    /// Az egyetértő horizontok összsúlya.
    pub fn weighted_agree(&self) -> f32 {
        self.votes
            .iter()
            .zip(self.weights.iter())
            .filter(|(v, _)| **v == Some(true))
            .map(|(_, w)| *w)
            .sum()
    }

    /// Az egyetértés súlyozott aránya (0..1, az összsúlyhoz mérve).
    pub fn weighted_agree_share(&self) -> f32 {
        let total = self.total_weight();
        if total <= 0.0 {
            0.0
        } else {
            self.weighted_agree() / total
        }
    }

    /// Szavazat rögzítése; `false`, ha a horizont-index 0..6-on kívül van.
    pub fn record_vote(&mut self, vote: HorizonVote) -> bool {
        let idx = vote.horizon as usize;
        if idx >= HORIZON_COUNT {
            return false;
        }
        self.votes[idx] = Some(vote.agrees);
        true
    }

    /// Hány szavazat érkezett be eddig.
    pub fn votes_cast(&self) -> usize {
        self.votes.iter().filter(|v| v.is_some()).count()
    }

    /// Hány horizont ért egyet eddig.
    pub fn agree_count(&self) -> usize {
        self.votes.iter().filter(|v| **v == Some(true)).count()
    }

    /// Konszenzus: az egyetértő horizontok összsúlya eléri az
    /// összsúly 4/6-át (egyenlő súlyokkal: legalább 4 horizont
    /// egyetért a 6-ból). A be nem érkezett szavazat nem egyetértés
    /// — a küszöb az összsúlyból számolódik, nem a beérkezettekből.
    pub fn consensus(&self) -> bool {
        self.weighted_agree_share() >= CONSENSUS_THRESHOLD as f32 / HORIZON_COUNT as f32
    }
}

// ─── Psi Router ────────────────────────────────────────────────

/// Psi-router váza: egy jelből (frekvencia, fázis, amplitúdó) a
/// rezonáló modult választja. A router csak választ — a modult a
/// hívó futtatja folyamaton belül; soha nem indít subprocess-t,
/// soha nem `exec`-el.
#[derive(Clone, Debug, Default)]
pub struct PsiRouter {
    routes: Vec<(ModuleId, f32, f32)>,
}

impl PsiRouter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Útvonal regisztrálása: egy modul rezonancia-frekvenciával és
    /// fázissal. Ugyanaz a modul többször is regisztrálható (több
    /// frekvencián) — a legerősebb rezonancia nyer.
    pub fn register(&mut self, module: ModuleId, resonance_freq_hz: f32, phase: f32) {
        self.routes.push((
            module,
            if resonance_freq_hz.is_finite() {
                resonance_freq_hz.max(0.0)
            } else {
                0.0
            },
            if phase.is_finite() {
                phase.rem_euclid(std::f32::consts::TAU)
            } else {
                0.0
            },
        ));
    }

    pub fn route_count(&self) -> usize {
        self.routes.len()
    }

    /// A jelre legerősebben rezonáló modul. Üres router vagy néma
    /// jel esetén `None`. A döntés a
    /// [`decide_by_resonance`] bio-bináris döntése.
    pub fn route(&self, signal: &Signal) -> Option<ModuleId> {
        decide_by_resonance(signal, &self.routes).copied()
    }
}

/// Real consolidation cycle metrics fed into [`HehConsensus`] and
/// [`PsiRouter`] so `aware_graph` operates on live runtime state instead
/// of remaining a standalone skeleton.
#[derive(Clone, Copy, Debug)]
pub struct ConsolidationSignals {
    pub replayed_fingerprints: u32,
    pub strengthened_pairs: u32,
    pub consolidated_patterns: u32,
    pub emerged_archetypes: u32,
    pub system_health: f32,
    pub frozen: bool,
}

/// Result of routing a consolidation cycle through [`HehConsensus`] and
/// [`PsiRouter`] against the live [`WaveField`].
#[derive(Clone, Copy, Debug)]
pub struct ConsolidationRouting {
    pub consensus_reached: bool,
    pub consensus_ratio: f32,
    pub next_module: Option<ModuleId>,
    pub field_ticks: u64,
}

/// Evaluate weighted 6-horizon consensus on a completed consolidation
/// cycle, advance the live [`WaveField`] by one tick, and pick the next
/// resonant module via [`PsiRouter`]. No threads are spawned and recall
/// ranking is untouched.
pub fn route_consolidation_cycle(
    field: &mut WaveField,
    signals: ConsolidationSignals,
) -> ConsolidationRouting {
    field.tick(1.0);

    let mut consensus = HehConsensus::new();
    for (horizon, agrees) in [
        signals.replayed_fingerprints > 0,
        signals.strengthened_pairs > 0,
        signals.consolidated_patterns > 0,
        signals.emerged_archetypes > 0,
        signals.system_health >= 0.5,
        !signals.frozen,
    ]
    .into_iter()
    .enumerate()
    {
        consensus.record_vote(HorizonVote {
            horizon: horizon as u8,
            agrees,
        });
    }

    let mut router = PsiRouter::new();
    router.register(MODULE_DREAM, crate::wavefield::EMOTION_FREQ_HZ, 0.0);
    router.register(MODULE_RECALL, crate::wavefield::LOGIC_FREQ_HZ, 0.0);
    router.register(MODULE_STORE, crate::wavefield::SECURITY_FREQ_HZ, 0.0);

    let probe = Signal {
        frequency_hz: if signals.frozen {
            crate::wavefield::SECURITY_FREQ_HZ
        } else if signals.emerged_archetypes > 0 || signals.consolidated_patterns > 0 {
            crate::wavefield::EMOTION_FREQ_HZ
        } else {
            crate::wavefield::LOGIC_FREQ_HZ
        },
        phase: 0.0,
        amplitude: signals.system_health.clamp(0.1, 1.0),
    };

    ConsolidationRouting {
        consensus_reached: consensus.consensus(),
        consensus_ratio: consensus.weighted_agree_share(),
        next_module: router.route(&probe),
        field_ticks: field.tick_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wavefield::{ChannelId, EMOTION_FREQ_HZ, LOGIC_FREQ_HZ};

    fn demo_graph() -> AwareGraph {
        let mut graph = AwareGraph::new();
        graph.add_node(AwareNodeKind::Trigger, MODULE_EMOTION, EMOTION_FREQ_HZ, 0.0);
        graph.add_node(AwareNodeKind::Transform, MODULE_LOGIC, LOGIC_FREQ_HZ, 0.0);
        graph.add_node(
            AwareNodeKind::Conditional,
            MODULE_RECALL,
            EMOTION_FREQ_HZ,
            std::f32::consts::PI,
        );
        graph
    }

    #[test]
    fn graph_holds_all_five_node_kinds() {
        let mut graph = AwareGraph::new();
        let kinds = [
            AwareNodeKind::Trigger,
            AwareNodeKind::Fork,
            AwareNodeKind::Merge,
            AwareNodeKind::Conditional,
            AwareNodeKind::Transform,
        ];
        for (i, kind) in kinds.iter().enumerate() {
            graph.add_node(*kind, MODULE_RECALL, 80.0, 0.0);
            assert_eq!(graph.nodes()[i].kind, *kind);
        }
        assert_eq!(graph.node_count(), 5);
        // Ismeretlen végpontú él nem kerül be.
        assert!(!graph.add_edge(0, 99, 0.5));
        assert_eq!(graph.edge_count(), 0);
        assert!(graph.add_edge(0, 1, 0.5));
        assert_eq!(graph.edge_count(), 1);
    }

    #[test]
    fn scheduler_picks_by_resonance_not_by_order() {
        let mut graph = AwareGraph::new();
        // A LOGIC csomópont van elöl a listában — a döntésnek akkor is
        // az EMOTION-ra kell esnie egy 80 Hz-es jelnél, mert a mező
        // dönt, nem a sorrend és nem egy `if`-lánc.
        graph.add_node(AwareNodeKind::Trigger, MODULE_LOGIC, LOGIC_FREQ_HZ, 0.0);
        graph.add_node(
            AwareNodeKind::Transform,
            MODULE_EMOTION,
            EMOTION_FREQ_HZ,
            0.0,
        );
        let scheduler = WaveScheduler::new(WaveField::new(), graph);
        let signal = Signal::new(80.0, 0.0, 1.0);
        assert_eq!(scheduler.next_module(&signal), Some(MODULE_EMOTION));
        let signal = Signal::new(45.0, 0.0, 1.0);
        assert_eq!(scheduler.next_module(&signal), Some(MODULE_LOGIC));
        // Néma jel: nincs döntés.
        let silent = Signal::new(80.0, 0.0, 0.0);
        assert_eq!(scheduler.next_module(&silent), None);
        // Üres gráf: nincs döntés.
        let empty = WaveScheduler::new(WaveField::new(), AwareGraph::new());
        assert_eq!(empty.next_module(&signal), None);
    }

    #[test]
    fn scheduler_ticks_the_field() {
        let mut scheduler = WaveScheduler::new(WaveField::new(), demo_graph());
        scheduler.tick(1.0 / 80.0);
        assert_eq!(scheduler.field.tick_count, 1);
        assert!(scheduler.field.channel(ChannelId::Emotion).phase.abs() < 1e-4);
    }

    #[test]
    fn resonant_nodes_are_sorted_by_strength() {
        let graph = demo_graph();
        let signal = Signal::new(80.0, 0.0, 1.0);
        let ranked = graph.resonant_nodes(&signal);
        assert_eq!(ranked.len(), 3);
        // A fázisban lévő EMOTION-csomópont a legerősebb, az ellenfázisú
        // (ugyanazon a frekvencián) a leggyengébb.
        assert_eq!(ranked[0].0, 0);
        assert_eq!(ranked[2].0, 2);
        assert!(ranked[0].1 > ranked[1].1);
        assert!(ranked[1].1 > ranked[2].1);
    }

    #[test]
    fn heh_consensus_needs_four_of_six() {
        let mut heh = HehConsensus::new();
        assert!(!heh.consensus());
        for h in 0..3 {
            assert!(heh.record_vote(HorizonVote {
                horizon: h,
                agrees: true
            }));
        }
        assert_eq!(heh.agree_count(), 3);
        assert!(!heh.consensus());
        // 3 igen + 1 nem: még mindig nincs 4/6.
        assert!(heh.record_vote(HorizonVote {
            horizon: 3,
            agrees: false
        }));
        assert!(!heh.consensus());
        // A 4. igen meghozza a konszenzust.
        assert!(heh.record_vote(HorizonVote {
            horizon: 4,
            agrees: true
        }));
        assert_eq!(heh.votes_cast(), 5);
        assert!(heh.consensus());
        // Érvénytelen horizont-index: nem rögzül.
        assert!(!heh.record_vote(HorizonVote {
            horizon: 6,
            agrees: true
        }));
        assert_eq!(heh.votes_cast(), 5);
    }

    #[test]
    fn heh_consensus_is_weighted() {
        // Alapértelmezett súlyok: a darabszám-szabály él (4/6).
        let heh = HehConsensus::new();
        assert!((heh.total_weight() - 6.0).abs() < 1e-6);
        // 3 nehéz horizont (súly 3, 3, 2 = 8/12 = 2/3) konszenzus,
        // pedig darabra csak 3.
        let mut heavy = HehConsensus::new();
        heavy.set_weight(0, 3.0);
        heavy.set_weight(1, 3.0);
        heavy.set_weight(2, 2.0);
        heavy.set_weight(3, 1.0);
        heavy.set_weight(4, 1.0);
        heavy.set_weight(5, 2.0);
        assert!((heavy.total_weight() - 12.0).abs() < 1e-6);
        for h in 0..3 {
            assert!(heavy.record_vote(HorizonVote {
                horizon: h,
                agrees: true
            }));
        }
        assert_eq!(heavy.agree_count(), 3);
        assert!((heavy.weighted_agree_share() - 8.0 / 12.0).abs() < 1e-6);
        assert!(heavy.consensus());
        // 4 könnyű horizont (súly 2+1+1+2 = 6/12) nem konszenzus,
        // pedig darabra 4.
        let mut light = HehConsensus::new();
        light.set_weight(0, 3.0);
        light.set_weight(1, 3.0);
        light.set_weight(2, 2.0);
        light.set_weight(3, 1.0);
        light.set_weight(4, 1.0);
        light.set_weight(5, 2.0);
        for h in 2..6 {
            assert!(light.record_vote(HorizonVote {
                horizon: h,
                agrees: true
            }));
        }
        assert_eq!(light.agree_count(), 4);
        assert!((light.weighted_agree_share() - 6.0 / 12.0).abs() < 1e-6);
        assert!(!light.consensus());
        // Érvénytelen súly-beállítás: nem rögzül.
        assert!(!light.set_weight(6, 5.0));
        assert_eq!(light.weight(6), None);
        assert_eq!(light.weight(0), Some(3.0));
    }

    #[test]
    fn psi_router_routes_by_resonance_without_spawning() {
        let mut router = PsiRouter::new();
        router.register(MODULE_LOGIC, LOGIC_FREQ_HZ, 0.0);
        router.register(MODULE_EMOTION, EMOTION_FREQ_HZ, 0.0);
        router.register(MODULE_DREAM, 0.5, 0.0);
        assert_eq!(router.route_count(), 3);
        assert_eq!(
            router.route(&Signal::new(80.0, 0.0, 1.0)),
            Some(MODULE_EMOTION)
        );
        assert_eq!(
            router.route(&Signal::new(45.0, 0.0, 1.0)),
            Some(MODULE_LOGIC)
        );
        assert_eq!(
            router.route(&Signal::new(0.5, 0.0, 1.0)),
            Some(MODULE_DREAM)
        );
        assert_eq!(router.route(&Signal::new(80.0, 0.0, 0.0)), None);
        assert_eq!(PsiRouter::new().route(&Signal::new(80.0, 0.0, 1.0)), None);
    }

    #[test]
    fn route_consolidation_cycle_ticks_field_and_reaches_consensus() {
        let mut field = WaveField::new();
        let out = route_consolidation_cycle(
            &mut field,
            ConsolidationSignals {
                replayed_fingerprints: 5,
                strengthened_pairs: 2,
                consolidated_patterns: 1,
                emerged_archetypes: 1,
                system_health: 0.9,
                frozen: false,
            },
        );
        assert!(out.consensus_reached);
        assert_eq!(out.field_ticks, 1);
        assert_eq!(out.next_module, Some(MODULE_DREAM));

        let quiet = route_consolidation_cycle(
            &mut field,
            ConsolidationSignals {
                replayed_fingerprints: 0,
                strengthened_pairs: 0,
                consolidated_patterns: 0,
                emerged_archetypes: 0,
                system_health: 0.9,
                frozen: true,
            },
        );
        assert!(!quiet.consensus_reached);
        assert_eq!(quiet.field_ticks, 2);
        assert_eq!(quiet.next_module, Some(MODULE_STORE));
    }
}
