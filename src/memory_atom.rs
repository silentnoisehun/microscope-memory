//! Durable, stable memory atoms.
//!
//! The hierarchical binary index is excellent for fast retrieval, but an
//! index position is not a memory identity: every rebuild can reassign block
//! ids.  A memory atom adds the missing durable identity layer.
//!
//! An atom has a stable SHA-256 id, a semantic kind, an optional subject
//! key, source, confidence, creation time and an explicit relation to an
//! earlier atom.  When two different statements share a subject, the newer
//! atom records a `Contradicts` relation automatically; an explicit
//! `supersedes` id records a stronger `Supersedes` relation.  The old atom
//! remains in the ledger, so the history is auditable instead of silently
//! overwritten.
//!
//! Binary format: `output/memory_atoms.bin` (`MAT1`).  The file is
//! append-only; loading resolves repeated ids by taking the newest record.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::Path;

use sha2::{Digest, Sha256};

const MAGIC: &[u8; 4] = b"MAT1";
/// D9 (time) sidecar: validity-window events keyed by atom id.
/// MAT1 itself is unchanged, so existing homes need no migration and
/// older binaries simply ignore the sidecar.  Append-only events;
/// the newest event for an atom is its current window.
const VALIDITY_MAGIC: &[u8; 4] = b"VAL1";
pub const VALIDITY_FILE: &str = "memory_atom_validity.bin";
/// COR1 sidecar: correction attribution events (reason + actor), or an
/// explicit `legacy_unattributed` marker for corrections recorded
/// before attribution was forced.  Legacy markers never invent a
/// reason or actor retroactively; those corrections stay weaker /
/// contested on the D11 self axis until reconfirmed with attribution.
pub const CORRECTIONS_FILE: &str = "memory_corrections.bin";
const CORRECTIONS_MAGIC: &[u8; 4] = b"COR1";
// atom_id(16) flags(1) valid_from_ms(8) valid_until_ms(8) created_ms(8)
// source_id(8) reason(1)
const VALIDITY_RECORD: usize = 16 + 1 + 8 + 8 + 8 + 8 + 1;
// id(16) subject(16) content_hash(8) kind(1) reserved(1) relation(1)
// source_id(8) confidence(1) created_ms(8) relation_target(16) text_len(4)
const RECORD_HEADER: usize = 16 + 16 + 8 + 1 + 1 + 1 + 8 + 1 + 8 + 16 + 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AtomKind {
    Observation = 0,
    Fact = 1,
    Preference = 2,
    Decision = 3,
    Correction = 4,
    Task = 5,
    Episode = 6,
}

impl AtomKind {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "observation" => Some(Self::Observation),
            "fact" => Some(Self::Fact),
            "preference" => Some(Self::Preference),
            "decision" => Some(Self::Decision),
            "correction" => Some(Self::Correction),
            "task" => Some(Self::Task),
            "episode" => Some(Self::Episode),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Observation => "observation",
            Self::Fact => "fact",
            Self::Preference => "preference",
            Self::Decision => "decision",
            Self::Correction => "correction",
            Self::Task => "task",
            Self::Episode => "episode",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AtomRelation {
    None = 0,
    Supersedes = 1,
    Contradicts = 2,
    /// Explicit revocation: the target statement must no longer be
    /// presented as fact, and derivatives supported only by it follow.
    Revokes = 3,
    /// Claim-level support: this record's text is a derived statement
    /// (summary, crystal, single claim) and `relation_target` is one
    /// supporting atom.  One record per support, so a derivative with
    /// several supports survives revoking only one of them
    /// (over-redaction guard), while a derivative whose supports are
    /// all inactive becomes inactive itself (over-retention guard).
    DerivedFrom = 4,
}

impl AtomRelation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Supersedes => "supersedes",
            Self::Contradicts => "contradicts",
            Self::Revokes => "revokes",
            Self::DerivedFrom => "derived_from",
        }
    }
}

#[derive(Clone, Debug)]
pub struct MemoryAtom {
    pub id: [u8; 16],
    pub subject_id: [u8; 16],
    pub content_hash: u64,
    pub kind: AtomKind,
    pub source_id: u64,
    pub confidence: u8,
    pub created_ms: u64,
    pub relation: AtomRelation,
    pub relation_target: [u8; 16],
    pub text: String,
    /// D9: when the statement became true in the world, if known.
    /// Distinct from `created_ms` (when the system learned it).
    /// `None` = unknown, never invented.
    pub valid_from_ms: Option<u64>,
    /// D9: when the statement stopped being true, if known.
    /// `None` = open or unknown window.
    pub valid_until_ms: Option<u64>,
    /// COR1: declared reason for a correction/supersedes/revokes.
    pub correction_reason: Option<String>,
    /// COR1: declared actor who made the correction.  The explicit
    /// value "unknown" is a declaration, not a missing field.
    pub correction_actor: Option<String>,
    /// COR1: explicitly marked legacy correction with no attribution.
    pub legacy_marker: bool,
}

impl MemoryAtom {
    pub fn id_hex(&self) -> String {
        self.id.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn subject_hex(&self) -> String {
        self.subject_id.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// True when a validity window is known at all.
    pub fn validity_known(&self) -> bool {
        self.valid_from_ms.is_some() || self.valid_until_ms.is_some()
    }

    /// D9: was this statement true in the world at `t_ms`?
    /// Unknown bounds are open; an atom with no known window is
    /// treated as valid at every time (legacy behaviour, no invented
    /// dates).  The window is [valid_from, valid_until).
    pub fn is_valid_at(&self, t_ms: u64) -> bool {
        if let Some(from) = self.valid_from_ms {
            if t_ms < from {
                return false;
            }
        }
        if let Some(until) = self.valid_until_ms {
            if t_ms >= until {
                return false;
            }
        }
        true
    }

    /// Known-expired at `now_ms` (a declared window that has closed).
    pub fn is_expired_at(&self, now_ms: u64) -> bool {
        matches!(self.valid_until_ms, Some(until) if until <= now_ms)
    }

    pub fn is_correction_like(&self) -> bool {
        self.kind == AtomKind::Correction
            || matches!(
                self.relation,
                AtomRelation::Contradicts | AtomRelation::Supersedes | AtomRelation::Revokes
            )
    }

    /// Correction with no structural reason/actor: legacy, weaker and
    /// contested until reconfirmed.  Never back-filled by invention.
    pub fn legacy_unattributed(&self) -> bool {
        self.is_correction_like()
            && (self.legacy_marker
                || self.correction_reason.is_none()
                || self.correction_actor.is_none())
    }

    pub fn attribution_label(&self) -> String {
        if self.legacy_unattributed() {
            "legacy_unattributed (contested until reconfirmed)".to_string()
        } else {
            format!(
                "reason: {}; actor: {}",
                self.correction_reason.as_deref().unwrap_or("unknown"),
                self.correction_actor.as_deref().unwrap_or("unknown")
            )
        }
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn sha16(parts: &[&[u8]]) -> [u8; 16] {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    let hash = hasher.finalize();
    let mut out = [0u8; 16];
    out.copy_from_slice(&hash[..16]);
    out
}

fn source_hash(source: &str) -> u64 {
    let hash = Sha256::digest(source.trim().as_bytes());
    u64::from_le_bytes(hash[..8].try_into().unwrap_or([0; 8]))
}

/// Normalize a subject key.  Subject equality is explicit: two memories
/// conflict when the caller says they are about the same subject.
pub fn normalize_subject(subject: &str) -> String {
    let mut out = String::new();
    let mut space = true;
    for ch in subject.trim().chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            out.push(ch);
            space = false;
        } else if !space {
            out.push(' ');
            space = true;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Canonical text used to associate a persisted memory with a durable atom.
///
/// The MCP store path prefixes the appended memory with a session marker
/// (`[sid-1234] ...`) while the atom ledger keeps the original user text.
/// Comparing the two verbatim made contradiction and supersession filtering
/// miss the persisted row.  Session markers are transport metadata, not part
/// of the remembered statement, so remove them for identity comparisons.
pub fn canonical_memory_text(text: &str) -> String {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("[sid-") {
        if let Some((digits, tail)) = rest.split_once("] ") {
            if !digits.is_empty() && digits.chars().all(|ch| ch.is_ascii_digit()) {
                return tail.trim_start().to_string();
            }
        }
    }
    trimmed.to_string()
}

/// True when a possibly truncated core-memory view still represents the
/// atom's complete statement.
///
/// Core-memory snapshots cap displayed text at 500 characters, while the atom
/// ledger stores the full statement. Exact comparison therefore failed for
/// long corrections: the old atom was marked inactive, but its truncated copy
/// did not match and reappeared in the snapshot. A prefix match is safe here
/// because the candidate is a bounded prefix of the original statement, not
/// an arbitrary search excerpt.
pub fn atom_text_matches(candidate: &str, atom_text: &str) -> bool {
    let candidate = canonical_memory_text(candidate);
    let atom_text = canonical_memory_text(atom_text);
    if candidate == atom_text {
        return true;
    }
    // Prefix matching is only for a bounded core-memory snapshot: the
    // snapshot cap is 500 bytes, so a truncated candidate is near that
    // cap (a stripped `[sid-...]` marker can shave a few bytes more)
    // and the full atom is longer than the cap.  An arbitrary short
    // retrieved memory that merely happens to be a prefix of a longer
    // compound claim must NOT match it (GrapeShowerGel, 2026-12-22):
    // revoking the compound claim would otherwise silently hide the
    // still-active short fact.
    candidate.len() >= 480 && atom_text.len() > 500 && atom_text.starts_with(&candidate)
}

/// Build an atom id from project, subject and exact content.
pub fn atom_id(project_id: &[u8; 16], subject: &str, text: &str) -> [u8; 16] {
    let subject_key = normalize_subject(subject);
    sha16(&[project_id, subject_key.as_bytes(), text.trim().as_bytes()])
}

pub fn subject_id(subject: &str) -> [u8; 16] {
    let normalized = normalize_subject(subject);
    sha16(&[b"subject", normalized.as_bytes()])
}

/// Token spans (byte start, byte end, lowercased token) of alphanumeric
/// runs.  Matching on tokens makes redaction insensitive to case and
/// punctuation drift while never matching inside a longer word.
fn claim_tokens(text: &str) -> Vec<(usize, usize, String)> {
    let mut tokens = Vec::new();
    let mut start: Option<usize> = None;
    for (idx, ch) in text.char_indices() {
        if ch.is_alphanumeric() {
            if start.is_none() {
                start = Some(idx);
            }
        } else if let Some(begin) = start.take() {
            tokens.push((
                begin,
                idx,
                text[begin..idx]
                    .chars()
                    .flat_map(char::to_lowercase)
                    .collect(),
            ));
        }
    }
    if let Some(begin) = start {
        tokens.push((
            begin,
            text.len(),
            text[begin..].chars().flat_map(char::to_lowercase).collect(),
        ));
    }
    tokens
}

/// Replace every token-sequence occurrence of `claim` in `text` with
/// the visible marker.  Case and punctuation may drift between the
/// recorded claim and its embedded copy; word boundaries may not.
fn redact_claim_tokens(text: &str, claim: &str) -> String {
    let wanted: Vec<String> = claim_tokens(claim).into_iter().map(|(_, _, t)| t).collect();
    if wanted.is_empty() {
        return text.to_string();
    }
    // Single forward pass over the original tokens: inserted markers
    // are never rescanned, so a claim equal to the marker word
    // ("visszavonva") cannot match its own replacement forever
    // (GrapeShowerGel, 2026-12-22).
    let tokens = claim_tokens(text);
    if tokens.len() < wanted.len() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut window = 0usize;
    while window + wanted.len() <= tokens.len() {
        if tokens[window..window + wanted.len()]
            .iter()
            .map(|(_, _, t)| t)
            .eq(wanted.iter())
        {
            let begin = tokens[window].0;
            let end = tokens[window + wanted.len() - 1].1;
            out.push_str(&text[cursor..begin]);
            out.push_str("[visszavonva]");
            cursor = end;
            window += wanted.len();
        } else {
            window += 1;
        }
    }
    out.push_str(&text[cursor..]);
    out
}

/// A parsed atom ledger.
#[derive(Clone, Debug, Default)]
pub struct AtomLedger {
    atoms: Vec<MemoryAtom>,
}

impl AtomLedger {
    pub fn load(path: &Path) -> Self {
        let Ok(data) = fs::read(path) else {
            return Self::default();
        };
        if data.len() < 4 || &data[..4] != MAGIC {
            return Self::default();
        }
        let mut pos = 4;
        let mut latest: HashMap<[u8; 16], MemoryAtom> = HashMap::new();
        while pos + RECORD_HEADER <= data.len() {
            let mut id = [0u8; 16];
            id.copy_from_slice(&data[pos..pos + 16]);
            let mut subject = [0u8; 16];
            subject.copy_from_slice(&data[pos + 16..pos + 32]);
            let content_hash =
                u64::from_le_bytes(data[pos + 32..pos + 40].try_into().unwrap_or([0; 8]));
            let kind = match data[pos + 40] {
                0 => AtomKind::Observation,
                1 => AtomKind::Fact,
                2 => AtomKind::Preference,
                3 => AtomKind::Decision,
                4 => AtomKind::Correction,
                5 => AtomKind::Task,
                6 => AtomKind::Episode,
                _ => AtomKind::Observation,
            };
            let source_id =
                u64::from_le_bytes(data[pos + 43..pos + 51].try_into().unwrap_or([0; 8]));
            let confidence = data[pos + 51];
            let created_ms =
                u64::from_le_bytes(data[pos + 52..pos + 60].try_into().unwrap_or([0; 8]));
            let relation = match data[pos + 42] {
                1 => AtomRelation::Supersedes,
                2 => AtomRelation::Contradicts,
                3 => AtomRelation::Revokes,
                4 => AtomRelation::DerivedFrom,
                _ => AtomRelation::None,
            };
            let mut relation_target = [0u8; 16];
            relation_target.copy_from_slice(&data[pos + 60..pos + 76]);
            let text_len =
                u32::from_le_bytes(data[pos + 76..pos + 80].try_into().unwrap_or([0; 4])) as usize;
            pos += RECORD_HEADER;
            if pos + text_len > data.len() {
                break;
            }
            let text = String::from_utf8_lossy(&data[pos..pos + text_len]).to_string();
            pos += text_len;
            let atom = MemoryAtom {
                id,
                subject_id: subject,
                content_hash,
                kind,
                source_id,
                confidence,
                created_ms,
                relation,
                relation_target,
                text,
                valid_from_ms: None,
                valid_until_ms: None,
                correction_reason: None,
                correction_actor: None,
                legacy_marker: false,
            };
            let replace = latest
                .get(&id)
                .map(|old| atom.created_ms >= old.created_ms)
                .unwrap_or(true);
            if replace {
                latest.insert(id, atom);
            }
        }
        let mut atoms: Vec<_> = latest.into_values().collect();
        atoms.sort_by(|a, b| {
            a.created_ms
                .cmp(&b.created_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        // D9: merge validity windows from the sidecar next to the
        // ledger.  Absent sidecar = every window unknown = legacy.
        if let Some(dir) = path.parent() {
            let windows = load_validity_windows(dir);
            if !windows.is_empty() {
                for atom in &mut atoms {
                    if let Some((from, until)) = windows.get(&atom.id) {
                        atom.valid_from_ms = *from;
                        atom.valid_until_ms = *until;
                    }
                }
            }
        }
        if let Some(dir) = path.parent() {
            let events = load_correction_events(dir);
            if !events.is_empty() {
                for atom in &mut atoms {
                    if let Some(ev) = events.get(&atom.id) {
                        atom.correction_reason = ev.reason.clone();
                        atom.correction_actor = ev.actor.clone();
                        atom.legacy_marker = ev.legacy_unattributed;
                    }
                }
            }
        }
        Self { atoms }
    }

    pub fn atoms(&self) -> &[MemoryAtom] {
        &self.atoms
    }

    pub fn get(&self, id: &[u8; 16]) -> Option<&MemoryAtom> {
        self.atoms.iter().find(|atom| &atom.id == id)
    }

    /// Confidence of the newest atom whose canonical statement matches `text`.
    pub fn confidence_for_text(&self, text: &str) -> Option<u8> {
        self.atoms
            .iter()
            .filter(|atom| atom_text_matches(text, &atom.text))
            .max_by_key(|atom| atom.created_ms)
            .map(|atom| atom.confidence)
    }

    /// D9: atoms whose known validity window contains `t_ms`, plus
    /// atoms with no known window (legacy: unknown is open, never an
    /// invented date).  This answers "what was true then", regardless
    /// of when the system learned it.
    pub fn atoms_valid_at(&self, t_ms: u64) -> Vec<&MemoryAtom> {
        self.atoms
            .iter()
            .filter(|a| a.relation != AtomRelation::DerivedFrom && a.is_valid_at(t_ms))
            .collect()
    }

    /// D9: atoms the system *held* at `t_ms`: learned by then and not
    /// yet superseded/revoked/contradicted by a relation recorded by
    /// then.  Distinct from `atoms_valid_at`: a fact learned in 2026
    /// about 2023 was true in 2023 but not believed then.
    pub fn atoms_believed_at(&self, t_ms: u64) -> Vec<&MemoryAtom> {
        let mut closed: std::collections::HashSet<[u8; 16]> = Default::default();
        for atom in &self.atoms {
            if atom.created_ms > t_ms {
                continue;
            }
            if matches!(
                atom.relation,
                AtomRelation::Supersedes | AtomRelation::Revokes | AtomRelation::Contradicts
            ) && atom.relation_target != [0u8; 16]
            {
                if let Some(target) = self.get(&atom.relation_target) {
                    if atom.created_ms >= target.created_ms {
                        closed.insert(target.id);
                    }
                }
            }
        }
        self.atoms
            .iter()
            .filter(|a| {
                a.created_ms <= t_ms
                    && a.relation != AtomRelation::DerivedFrom
                    && a.relation != AtomRelation::Revokes
                    && !closed.contains(&a.id)
            })
            .collect()
    }

    /// Texts of atoms with a known window already closed at `now_ms`.
    /// The ranker deprioritises these; it never drops them silently.
    pub fn expired_texts(&self, now_ms: u64) -> std::collections::HashSet<String> {
        self.atoms
            .iter()
            .filter(|a| a.is_expired_at(now_ms))
            .map(|a| canonical_memory_text(&a.text))
            .collect()
    }

    /// History note for a correction hit: when `text` is an atom that
    /// contradicts/supersedes an earlier atom, name what it replaced.
    /// Miron probe 2026-12-23: on a neutral question the correction
    /// surfaced but the replaced original vanished, so the history was
    /// visible only when the question's false premise gave the
    /// correction a job. Recall must surface the conflict itself,
    /// independent of how the question is asked. The replaced claim is
    /// labelled history, never presented as current fact.
    pub fn history_note_for_text(&self, text: &str) -> Option<String> {
        if text.contains("[history:") {
            return None;
        }
        // 1. The hit is the correction itself: name what it replaced,
        //    with its attribution (or legacy_unattributed, contested).
        if let Some(atom) = self
            .atoms
            .iter()
            .filter(|a| {
                matches!(
                    a.relation,
                    AtomRelation::Contradicts | AtomRelation::Supersedes | AtomRelation::Revokes
                ) && a.relation_target != [0u8; 16]
                    && atom_text_matches(text, &a.text)
            })
            .max_by_key(|a| a.created_ms)
        {
            if let Some(target) = self.get(&atom.relation_target) {
                if canonical_memory_text(&target.text) != canonical_memory_text(text) {
                    let replaced: String = target.text.chars().take(240).collect();
                    return Some(format!(
                        "[history: this correction replaced an earlier claim: \"{replaced}\" | {}]",
                        atom.attribution_label()
                    ));
                }
            }
        }
        // 2. Silent-regression guard (2026-12-25): the hit is a summary
        //    block (D1/D2) or any larger text embedding a corrected,
        //    now-inactive claim.  The old value must never surface
        //    unmarked just because it rides inside a summary.
        let inactive_ids = self.inactive_ids();
        let canonical = canonical_memory_text(text);
        for atom in &self.atoms {
            if !inactive_ids.contains(&atom.id) || atom.relation == AtomRelation::DerivedFrom {
                continue;
            }
            let claim = canonical_memory_text(&atom.text);
            if claim.chars().count() < 24 || canonical == claim {
                // Exact inactive hit is case 3 below; short claims are
                // too ambiguous to flag inside other texts.
                if canonical != claim {
                    continue;
                }
            }
            let embedded =
                canonical.contains(&claim) || redact_claim_tokens(&canonical, &claim) != canonical;
            if !embedded {
                continue;
            }
            // Who corrected it?  Newest correction targeting this atom.
            let corrector = self
                .atoms
                .iter()
                .filter(|a| {
                    a.relation_target == atom.id
                        && matches!(
                            a.relation,
                            AtomRelation::Contradicts
                                | AtomRelation::Supersedes
                                | AtomRelation::Revokes
                        )
                })
                .max_by_key(|a| a.created_ms);
            let label = corrector
                .map(|a| a.attribution_label())
                .unwrap_or_else(|| "legacy_unattributed (contested until reconfirmed)".to_string());
            let shown: String = claim.chars().take(240).collect();
            return Some(format!(
                "[history: replaced claim embedded in this summary, not current fact: \"{shown}\" | {label}]"
            ));
        }
        None
    }

    /// Strict silent-regression check over surface texts (summary
    /// views, CLI hits): every text embedding a corrected inactive
    /// claim must carry a [history: flag (or [visszavonva] redaction).
    /// Returns the offending texts; empty = no corrected error
    /// surfaces unmarked.
    pub fn silent_regression_violations<'a>(&self, texts: &[&'a str]) -> Vec<&'a str> {
        texts
            .iter()
            .copied()
            .filter(|text| {
                !text.contains("[history:")
                    && !text.contains("[visszavonva]")
                    && self.history_note_for_text(text).is_some()
            })
            .collect()
    }

    pub fn legacy_unattributed_count(&self) -> usize {
        self.atoms
            .iter()
            .filter(|a| a.legacy_unattributed())
            .count()
    }

    /// True when this statement is superseded or contradicted by a newer atom.
    pub fn is_inactive_text(&self, text: &str) -> bool {
        let inactive = self.inactive_texts();
        inactive.contains(&canonical_memory_text(text))
            || self.atoms().iter().any(|atom| {
                atom_text_matches(text, &atom.text)
                    && inactive.contains(&canonical_memory_text(&atom.text))
            })
    }

    /// Ids revoked by an *effective* revocation.
    ///
    /// A revocation is effective when the revoking atom is not itself
    /// revoked by a later revocation, and when it is not older than
    /// the target's current version: re-asserting a value after it was
    /// revoked reuses the deterministic id with a newer `created_ms`,
    /// and the old revocation must not kill the new assertion.
    /// Processing newest-first makes revoking a revocation undo it.
    fn effectively_revoked_ids(&self) -> std::collections::HashSet<[u8; 16]> {
        let mut revoked: std::collections::HashSet<[u8; 16]> = std::collections::HashSet::new();
        let mut revocations: Vec<&MemoryAtom> = self
            .atoms
            .iter()
            .filter(|atom| atom.relation == AtomRelation::Revokes)
            .collect();
        revocations.sort_by(|a, b| {
            b.created_ms
                .cmp(&a.created_ms)
                .then_with(|| b.id.cmp(&a.id))
        });
        for atom in revocations {
            if revoked.contains(&atom.id) {
                continue;
            }
            if let Some(target) = self.get(&atom.relation_target) {
                if atom.created_ms >= target.created_ms {
                    revoked.insert(target.id);
                }
            }
        }
        revoked
    }

    pub fn latest_for_subject(&self, subject: &str) -> Option<&MemoryAtom> {
        let sid = subject_id(subject);
        let revoked = self.effectively_revoked_ids();
        self.atoms
            .iter()
            .filter(|atom| atom.subject_id == sid && !revoked.contains(&atom.id))
            .max_by(|a, b| {
                // Subject identity defines the current version.  Confidence is
                // a trust signal for choosing between different memories, not
                // a veto on a later correction: otherwise a newly observed
                // correction with a lower confidence silently leaves the old
                // value active and both facts remain visible.
                a.created_ms
                    .cmp(&b.created_ms)
                    .then_with(|| a.id.cmp(&b.id))
            })
    }

    /// Atom ids that are no longer active.
    ///
    /// Base cases: superseded, contradicted-by-newer-subject-value, and
    /// explicitly revoked targets.  Then revocation propagates through
    /// `DerivedFrom` support records to a fixpoint: a derived statement
    /// (summary, crystal, claim) becomes inactive only when *every*
    /// recorded support is inactive, so revoking one source does not
    /// delete content another active source still supports.
    pub fn inactive_ids(&self) -> std::collections::HashSet<[u8; 16]> {
        // Relations are dated, not timeless (GrapeShowerGel,
        // 2026-12-22): a revoked correction must not keep executing
        // its Contradicts, and an older Supersedes/Revokes must not
        // kill a newer re-assertion of the same deterministic id.
        let revoked = self.effectively_revoked_ids();
        let mut inactive: std::collections::HashSet<[u8; 16]> = revoked.clone();
        let mut latest_by_subject: HashMap<[u8; 16], &MemoryAtom> = HashMap::new();
        for atom in &self.atoms {
            if atom.relation == AtomRelation::DerivedFrom || revoked.contains(&atom.id) {
                continue;
            }
            let replace = latest_by_subject
                .get(&atom.subject_id)
                .map(|old| {
                    atom.created_ms > old.created_ms
                        || (atom.created_ms == old.created_ms && atom.id >= old.id)
                })
                .unwrap_or(true);
            if replace {
                latest_by_subject.insert(atom.subject_id, atom);
            }
        }
        for atom in &self.atoms {
            if revoked.contains(&atom.id) {
                // A revoked atom's relations no longer execute; in
                // particular revoking a mistaken correction revives
                // the original it contradicted.
                continue;
            }
            match atom.relation {
                AtomRelation::Supersedes => {
                    if let Some(target) = self.get(&atom.relation_target) {
                        if atom.created_ms >= target.created_ms {
                            inactive.insert(target.id);
                        }
                    }
                }
                AtomRelation::Revokes => {
                    // Already seeded from effectively_revoked_ids().
                }
                AtomRelation::Contradicts => {
                    if let Some(target) = self.get(&atom.relation_target) {
                        if atom.created_ms < target.created_ms {
                            continue;
                        }
                        if latest_by_subject
                            .get(&target.subject_id)
                            .map(|latest| latest.id != target.id)
                            .unwrap_or(false)
                        {
                            inactive.insert(target.id);
                        }
                    }
                }
                AtomRelation::None | AtomRelation::DerivedFrom => {}
            }
        }
        // Support groups keyed by the derived statement's canonical text.
        let mut supports: HashMap<String, Vec<[u8; 16]>> = HashMap::new();
        for atom in &self.atoms {
            if atom.relation == AtomRelation::DerivedFrom {
                supports
                    .entry(canonical_memory_text(&atom.text))
                    .or_default()
                    .push(atom.relation_target);
            }
        }
        loop {
            let mut changed = false;
            for (derived_text, support_ids) in &supports {
                if support_ids.is_empty() || !support_ids.iter().all(|id| inactive.contains(id)) {
                    continue;
                }
                for atom in &self.atoms {
                    if atom.relation != AtomRelation::DerivedFrom
                        && &canonical_memory_text(&atom.text) == derived_text
                        && inactive.insert(atom.id)
                    {
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        inactive
    }

    /// Atom texts that are no longer active for their subject.
    ///
    /// A superseded atom is inactive.  A contradicted atom is also hidden
    /// from the active core-memory view when a newer atom for the same
    /// subject exists, while both remain in the ledger for audit.
    /// Revoked atoms and derivatives left without any active support
    /// are inactive too (see `inactive_ids`).
    pub fn inactive_texts(&self) -> std::collections::HashSet<String> {
        let inactive_ids = self.inactive_ids();
        let mut inactive = std::collections::HashSet::new();
        for atom in &self.atoms {
            if inactive_ids.contains(&atom.id) {
                inactive.insert(canonical_memory_text(&atom.text));
            }
        }
        // A derived claim may exist only as support records (no atom of
        // its own); its text is still inactive once all supports are.
        let mut supports: HashMap<String, Vec<[u8; 16]>> = HashMap::new();
        for atom in &self.atoms {
            if atom.relation == AtomRelation::DerivedFrom {
                supports
                    .entry(canonical_memory_text(&atom.text))
                    .or_default()
                    .push(atom.relation_target);
            }
        }
        for (derived_text, support_ids) in supports {
            if !support_ids.is_empty() && support_ids.iter().all(|id| inactive_ids.contains(id)) {
                inactive.insert(derived_text);
            }
        }
        inactive
    }

    /// Replace inactive claim statements embedded in a larger text
    /// (e.g. a summary that still contains a revoked claim next to
    /// independent, still-supported content) with a visible marker.
    /// Whole-text inactivity is the caller's filter; this only redacts
    /// the embedded claim so the rest of the memory survives.
    pub fn redact_inactive_claims(&self, text: &str) -> String {
        // Which claims are eligible for redaction in *this* text?
        // When the text is a recorded derivative, only its own
        // recorded supports (DerivedFrom provenance) are eligible, so
        // a short revoked phrase cannot mangle an unrelated memory
        // (GrapeShowerGel, 2026-12-22).  Legacy texts without
        // provenance fall back to long inactive claims only.
        let canonical = canonical_memory_text(text);
        let inactive_ids = self.inactive_ids();
        let mut provenance_supports: Vec<[u8; 16]> = Vec::new();
        for atom in &self.atoms {
            if atom.relation == AtomRelation::DerivedFrom
                && (canonical_memory_text(&atom.text) == canonical
                    || atom_text_matches(&canonical, &atom.text))
            {
                provenance_supports.push(atom.relation_target);
            }
        }
        let mut claims: Vec<String> = if provenance_supports.is_empty() {
            self.inactive_texts()
                .into_iter()
                .filter(|claim| claim.chars().count() >= 24)
                .collect()
        } else {
            provenance_supports
                .iter()
                .filter(|id| inactive_ids.contains(*id))
                .filter_map(|id| self.get(id))
                .map(|atom| canonical_memory_text(&atom.text))
                .filter(|claim| claim.chars().count() >= 8)
                .collect()
        };
        claims.sort();
        claims.dedup();
        // Longest first so a short claim cannot partially eat a longer one.
        claims.sort_by_key(|claim| std::cmp::Reverse(claim.len()));
        let mut out = text.to_string();
        for claim in claims {
            if out.trim() == claim {
                continue;
            }
            out = redact_claim_tokens(&out, &claim);
        }
        out
    }

    /// Append one atom.  The file is append-only and receives the atom in a
    /// single append; a failed write leaves the previous ledger intact.
    pub fn append(&mut self, path: &Path, atom: MemoryAtom) -> Result<(), String> {
        let text_bytes = atom.text.as_bytes();
        if text_bytes.len() > u16::MAX as usize {
            return Err("memory atom text exceeds 65535 bytes".into());
        }
        let needs_magic =
            !path.exists() || fs::metadata(path).map(|m| m.len() == 0).unwrap_or(true);
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|e| format!("open memory atom ledger: {e}"))?;
        let mut record = Vec::with_capacity(RECORD_HEADER + text_bytes.len());
        record.extend_from_slice(&atom.id);
        record.extend_from_slice(&atom.subject_id);
        record.extend_from_slice(&atom.content_hash.to_le_bytes());
        record.push(atom.kind as u8);
        record.push(0); // reserved lifecycle byte
        record.push(atom.relation as u8);
        record.extend_from_slice(&atom.source_id.to_le_bytes());
        record.push(atom.confidence);
        record.extend_from_slice(&atom.created_ms.to_le_bytes());
        record.extend_from_slice(&atom.relation_target);
        record.extend_from_slice(&(text_bytes.len() as u32).to_le_bytes());
        record.extend_from_slice(text_bytes);
        if needs_magic {
            file.write_all(MAGIC)
                .map_err(|e| format!("write memory atom magic: {e}"))?;
        }
        file.write_all(&record)
            .map_err(|e| format!("write memory atom: {e}"))?;
        file.flush()
            .map_err(|e| format!("flush memory atom ledger: {e}"))?;
        drop(file);
        // D9: persist the validity window as a sidecar event.  The
        // MAT1 record above is byte-identical to the legacy format.
        if atom.validity_known() {
            if let Some(dir) = path.parent() {
                append_validity_event(
                    dir,
                    &atom.id,
                    atom.valid_from_ms,
                    atom.valid_until_ms,
                    atom.created_ms,
                    atom.source_id,
                    0,
                )?;
            }
        }

        if atom.is_correction_like()
            && (atom.correction_reason.is_some()
                || atom.correction_actor.is_some()
                || atom.legacy_marker)
        {
            if let Some(dir) = path.parent() {
                append_correction_event(
                    dir,
                    &atom.id,
                    &atom.relation_target,
                    atom.correction_reason.as_deref(),
                    atom.correction_actor.as_deref(),
                    atom.legacy_marker,
                    atom.created_ms,
                    atom.valid_from_ms,
                )?;
            }
        }

        if let Some(old) = self
            .atoms
            .iter_mut()
            .find(|candidate| candidate.id == atom.id)
        {
            *old = atom.clone();
        } else {
            self.atoms.push(atom.clone());
        }
        Ok(())
    }
}

/// Append one D9 validity event.  Reason: 0 = declared with the atom,
/// 1 = window closed by a superseding atom, 2 = declared later.
pub fn append_validity_event(
    output_dir: &Path,
    atom_id: &[u8; 16],
    valid_from_ms: Option<u64>,
    valid_until_ms: Option<u64>,
    created_ms: u64,
    source_id: u64,
    reason: u8,
) -> Result<(), String> {
    let path = output_dir.join(VALIDITY_FILE);
    let needs_magic = !path.exists() || fs::metadata(&path).map(|m| m.len() == 0).unwrap_or(true);
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("open validity sidecar: {e}"))?;
    if needs_magic {
        file.write_all(VALIDITY_MAGIC)
            .map_err(|e| format!("write validity magic: {e}"))?;
    }
    let flags = (valid_from_ms.is_some() as u8) | ((valid_until_ms.is_some() as u8) << 1);
    let mut record = Vec::with_capacity(VALIDITY_RECORD);
    record.extend_from_slice(atom_id);
    record.push(flags);
    record.extend_from_slice(&valid_from_ms.unwrap_or(0).to_le_bytes());
    record.extend_from_slice(&valid_until_ms.unwrap_or(0).to_le_bytes());
    record.extend_from_slice(&created_ms.to_le_bytes());
    record.extend_from_slice(&source_id.to_le_bytes());
    record.push(reason);
    file.write_all(&record)
        .map_err(|e| format!("write validity event: {e}"))?;
    file.flush()
        .map_err(|e| format!("flush validity sidecar: {e}"))?;
    drop(file);
    // D9 space dual-write: the window becomes one shared anchor in
    // time_space.bin, the atom one thin placement.  MAT1 unchanged.
    crate::spaces::mirror_validity(
        output_dir,
        *atom_id,
        valid_from_ms,
        valid_until_ms,
        "validity",
    )
}

/// Newest validity window per atom id from the sidecar (append order
/// wins).  Missing or malformed sidecar = no windows, never an error:
/// D9 must not break a legacy home.
pub fn load_validity_windows(output_dir: &Path) -> HashMap<[u8; 16], (Option<u64>, Option<u64>)> {
    let mut windows = HashMap::new();
    let Ok(data) = fs::read(output_dir.join(VALIDITY_FILE)) else {
        return windows;
    };
    if data.len() < 4 || &data[..4] != VALIDITY_MAGIC {
        return windows;
    }
    let mut pos = 4;
    while pos + VALIDITY_RECORD <= data.len() {
        let mut id = [0u8; 16];
        id.copy_from_slice(&data[pos..pos + 16]);
        let flags = data[pos + 16];
        let from = u64::from_le_bytes(data[pos + 17..pos + 25].try_into().unwrap_or([0; 8]));
        let until = u64::from_le_bytes(data[pos + 25..pos + 33].try_into().unwrap_or([0; 8]));
        windows.insert(
            id,
            (
                if flags & 1 != 0 { Some(from) } else { None },
                if flags & 2 != 0 { Some(until) } else { None },
            ),
        );
        pos += VALIDITY_RECORD;
    }
    windows
}

/// Close an atom's validity window at `until_ms` (D9 supersession).
/// The old atom stays in the ledger; only its window closes.  An
/// already-earlier close is kept — history is never extended
/// retroactively.  Returns true when an event was written.
pub fn close_validity(
    output_dir: &Path,
    atom_id: &[u8; 16],
    until_ms: u64,
    source: &str,
) -> Result<bool, String> {
    let windows = load_validity_windows(output_dir);
    let (from, until) = windows.get(atom_id).copied().unwrap_or((None, None));
    if let Some(existing) = until {
        if existing <= until_ms {
            return Ok(false);
        }
    }
    append_validity_event(
        output_dir,
        atom_id,
        from,
        Some(until_ms),
        now_ms(),
        source_hash(source),
        1,
    )?;
    Ok(true)
}

#[derive(Clone, Debug)]
pub struct CorrectionEvent {
    pub reason: Option<String>,
    pub actor: Option<String>,
    pub legacy_unattributed: bool,
}

/// Append one COR1 event: atom_id(16) target_id(16) flags(1)
/// created_ms(8) valid_from_ms(8, 0=unknown) reason_len(2) actor_len(2)
/// reason actor.  Flags: 1=legacy_unattributed, 2=has valid_from.
#[allow(clippy::too_many_arguments)]
pub fn append_correction_event(
    output_dir: &Path,
    atom_id: &[u8; 16],
    target_id: &[u8; 16],
    reason: Option<&str>,
    actor: Option<&str>,
    legacy_unattributed: bool,
    created_ms: u64,
    valid_from_ms: Option<u64>,
) -> Result<(), String> {
    let path = output_dir.join(CORRECTIONS_FILE);
    let needs_magic = !path.exists() || fs::metadata(&path).map(|m| m.len() == 0).unwrap_or(true);
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("open corrections sidecar: {e}"))?;
    if needs_magic {
        file.write_all(CORRECTIONS_MAGIC)
            .map_err(|e| format!("write corrections magic: {e}"))?;
    }
    let reason = reason.unwrap_or("");
    let actor = actor.unwrap_or("");
    let flags = (legacy_unattributed as u8) | ((valid_from_ms.is_some() as u8) << 1);
    let mut record = Vec::new();
    record.extend_from_slice(atom_id);
    record.extend_from_slice(target_id);
    record.push(flags);
    record.extend_from_slice(&created_ms.to_le_bytes());
    record.extend_from_slice(&valid_from_ms.unwrap_or(0).to_le_bytes());
    record.extend_from_slice(&(reason.len() as u16).to_le_bytes());
    record.extend_from_slice(&(actor.len() as u16).to_le_bytes());
    record.extend_from_slice(reason.as_bytes());
    record.extend_from_slice(actor.as_bytes());
    file.write_all(&record)
        .map_err(|e| format!("write correction event: {e}"))?;
    file.flush()
        .map_err(|e| format!("flush corrections sidecar: {e}"))?;
    Ok(())
}

pub fn load_correction_events(output_dir: &Path) -> HashMap<[u8; 16], CorrectionEvent> {
    let mut events = HashMap::new();
    let Ok(data) = fs::read(output_dir.join(CORRECTIONS_FILE)) else {
        return events;
    };
    if data.len() < 4 || &data[..4] != CORRECTIONS_MAGIC {
        return events;
    }
    let mut pos = 4usize;
    while pos + 53 <= data.len() {
        let mut id = [0u8; 16];
        id.copy_from_slice(&data[pos..pos + 16]);
        let flags = data[pos + 32];
        let reason_len =
            u16::from_le_bytes(data[pos + 49..pos + 51].try_into().unwrap_or([0; 2])) as usize;
        let actor_len =
            u16::from_le_bytes(data[pos + 51..pos + 53].try_into().unwrap_or([0; 2])) as usize;
        pos += 53;
        if pos + reason_len + actor_len > data.len() {
            break;
        }
        let reason = String::from_utf8_lossy(&data[pos..pos + reason_len]).to_string();
        pos += reason_len;
        let actor = String::from_utf8_lossy(&data[pos..pos + actor_len]).to_string();
        pos += actor_len;
        events.insert(
            id,
            CorrectionEvent {
                reason: if reason.is_empty() {
                    None
                } else {
                    Some(reason)
                },
                actor: if actor.is_empty() { None } else { Some(actor) },
                legacy_unattributed: flags & 1 != 0,
            },
        );
    }
    events
}

/// Fail-closed attribution gate for correction writes.  Reason must
/// be a real sentence fragment (>= 8 chars); actor must be declared
/// (the explicit value "unknown" counts as a declaration).
pub fn validate_correction_attribution(
    reason: Option<&str>,
    actor: Option<&str>,
) -> Result<(), String> {
    match reason.map(str::trim) {
        Some(r) if r.chars().count() >= 8 => {}
        _ => return Err(
            "correction requires --correction-reason (min 8 chars): why the earlier claim changed"
                .into(),
        ),
    }
    match actor.map(str::trim) {
        Some(a) if !a.is_empty() => Ok(()),
        _ => Err("correction requires a declared actor (or explicit \"unknown\")".into()),
    }
}

/// Would this store become a correction (explicit kind/supersedes, or
/// an inferred same-subject contradiction)?  CLI/MCP check this
/// before writing anything, so a rejected correction writes nothing.
pub fn would_be_correction(
    output_dir: &Path,
    text: &str,
    kind: AtomKind,
    subject: &str,
    supersedes: Option<[u8; 16]>,
) -> bool {
    if kind == AtomKind::Correction || supersedes.is_some() {
        return true;
    }
    let normalized = normalize_subject(subject);
    if normalized.is_empty() {
        return false;
    }
    let ledger = AtomLedger::load(&output_dir.join("memory_atoms.bin"));
    ledger
        .latest_for_subject(&normalized)
        .map(|old| old.content_hash != crate::epistemic::content_hash(text))
        .unwrap_or(false)
}

/// Mark every unattributed correction in the ledger explicitly
/// `legacy_unattributed` (idempotent).  No reason/actor is invented;
/// the marker only makes the absence structural and visible.
/// Returns how many markers were written.
pub fn mark_legacy_unattributed(output_dir: &Path) -> Result<usize, String> {
    let ledger = AtomLedger::load(&output_dir.join("memory_atoms.bin"));
    let mut written = 0;
    for atom in ledger.atoms() {
        if atom.legacy_unattributed() && !atom.legacy_marker {
            append_correction_event(
                output_dir,
                &atom.id,
                &atom.relation_target,
                None,
                None,
                true,
                atom.created_ms,
                atom.valid_from_ms,
            )?;
            written += 1;
        }
    }
    Ok(written)
}

/// Record an atom and infer a contradiction relation when the same subject
/// already has a different active statement.
#[allow(clippy::too_many_arguments)]
pub fn record_atom(
    output_dir: &Path,
    project_id: &[u8; 16],
    text: &str,
    kind: AtomKind,
    subject: &str,
    source: &str,
    confidence: u8,
    supersedes: Option<[u8; 16]>,
) -> Result<MemoryAtom, String> {
    record_atom_valid(
        output_dir, project_id, text, kind, subject, source, confidence, supersedes, None, None,
    )
}

/// D9: record an atom with a declared validity window (when it was
/// true in the world; either bound may be unknown).  When this atom
/// supersedes or contradicts an earlier one and its `valid_from_ms`
/// is known, the earlier atom's window closes at that moment — the
/// correction stands beside the original, and the original keeps its
/// history.  Unknown dates are never invented: without a known
/// `valid_from_ms` no window is closed.
#[allow(clippy::too_many_arguments)]
pub fn record_atom_valid(
    output_dir: &Path,
    project_id: &[u8; 16],
    text: &str,
    kind: AtomKind,
    subject: &str,
    source: &str,
    confidence: u8,
    supersedes: Option<[u8; 16]>,
    valid_from_ms: Option<u64>,
    valid_until_ms: Option<u64>,
) -> Result<MemoryAtom, String> {
    record_atom_valid_inner(
        output_dir,
        project_id,
        text,
        kind,
        subject,
        source,
        confidence,
        supersedes,
        valid_from_ms,
        valid_until_ms,
        None,
        None,
        false,
    )
}

/// Fail-closed correction write: if this store is a correction
/// (explicit kind/supersedes or inferred same-subject contradiction),
/// a declared reason and actor are mandatory and stored in COR1.
/// A rejected correction writes nothing.
#[allow(clippy::too_many_arguments)]
pub fn record_atom_valid_attributed(
    output_dir: &Path,
    project_id: &[u8; 16],
    text: &str,
    kind: AtomKind,
    subject: &str,
    source: &str,
    confidence: u8,
    supersedes: Option<[u8; 16]>,
    valid_from_ms: Option<u64>,
    valid_until_ms: Option<u64>,
    correction_reason: Option<&str>,
    correction_actor: Option<&str>,
) -> Result<MemoryAtom, String> {
    record_atom_valid_inner(
        output_dir,
        project_id,
        text,
        kind,
        subject,
        source,
        confidence,
        supersedes,
        valid_from_ms,
        valid_until_ms,
        correction_reason,
        correction_actor,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn record_atom_valid_inner(
    output_dir: &Path,
    project_id: &[u8; 16],
    text: &str,
    kind: AtomKind,
    subject: &str,
    source: &str,
    confidence: u8,
    supersedes: Option<[u8; 16]>,
    valid_from_ms: Option<u64>,
    valid_until_ms: Option<u64>,
    correction_reason: Option<&str>,
    correction_actor: Option<&str>,
    strict_attribution: bool,
) -> Result<MemoryAtom, String> {
    let path = output_dir.join("memory_atoms.bin");
    let mut ledger = AtomLedger::load(&path);
    let normalized_subject = normalize_subject(subject);
    let id = atom_id(project_id, &normalized_subject, text);
    let relation_target = if let Some(target) = supersedes {
        target
    } else if !normalized_subject.is_empty() {
        ledger
            .latest_for_subject(&normalized_subject)
            .filter(|old| old.content_hash != crate::epistemic::content_hash(text))
            .map(|old| old.id)
            .unwrap_or([0u8; 16])
    } else {
        [0u8; 16]
    };
    let relation = if relation_target == [0u8; 16] {
        AtomRelation::None
    } else if supersedes.is_some() {
        AtomRelation::Supersedes
    } else {
        AtomRelation::Contradicts
    };
    if strict_attribution
        && (kind == AtomKind::Correction
            || matches!(
                relation,
                AtomRelation::Contradicts | AtomRelation::Supersedes
            ))
    {
        validate_correction_attribution(correction_reason, correction_actor)?;
    }
    let subject_key = if normalized_subject.is_empty() {
        [0u8; 16]
    } else {
        subject_id(&normalized_subject)
    };
    // Keep ledger order strictly monotonic even when two stores happen in the
    // same millisecond.  Version selection relies on creation time; a tie
    // would otherwise be resolved by an unrelated hash id and could resurrect
    // the old value.
    let created_ms = ledger
        .atoms
        .iter()
        .map(|atom| atom.created_ms)
        .max()
        .map(|last| last.saturating_add(1))
        .unwrap_or_else(now_ms)
        .max(now_ms());
    let atom = MemoryAtom {
        id,
        subject_id: subject_key,
        content_hash: crate::epistemic::content_hash(text),
        kind,
        source_id: source_hash(source),
        confidence: confidence.clamp(0, 100),
        created_ms,
        relation,
        relation_target,
        text: text.to_string(),
        valid_from_ms,
        valid_until_ms,
        correction_reason: correction_reason.map(|r| r.trim().to_string()),
        correction_actor: correction_actor.map(|a| a.trim().to_string()),
        legacy_marker: false,
    };
    ledger.append(&path, atom.clone())?;
    // D9: a correction with a known start closes the replaced
    // atom's window there.  Declared supersession only — no model
    // decides this, and no date is invented when unknown.
    if relation_target != [0u8; 16] {
        if let Some(from) = valid_from_ms {
            close_validity(output_dir, &relation_target, from, source)?;
        }
    }
    Ok(atom)
}

fn next_created_ms(ledger: &AtomLedger) -> u64 {
    ledger
        .atoms
        .iter()
        .map(|atom| atom.created_ms)
        .max()
        .map(|last| last.saturating_add(1))
        .unwrap_or_else(now_ms)
        .max(now_ms())
}

/// Explicitly revoke a statement by atom id.  The target stays in the
/// ledger for audit but becomes inactive, and derivatives supported
/// only by it become inactive through `inactive_ids` propagation.
pub fn record_revocation(
    output_dir: &Path,
    project_id: &[u8; 16],
    target_id: [u8; 16],
    source: &str,
    reason: &str,
) -> Result<MemoryAtom, String> {
    record_revocation_inner(
        output_dir, project_id, target_id, source, reason, None, false,
    )
}

/// Fail-closed revocation: declared reason (>= 8 chars) and actor
/// are mandatory and stored in COR1.
pub fn record_revocation_attributed(
    output_dir: &Path,
    project_id: &[u8; 16],
    target_id: [u8; 16],
    source: &str,
    reason: &str,
    actor: Option<&str>,
) -> Result<MemoryAtom, String> {
    record_revocation_inner(
        output_dir, project_id, target_id, source, reason, actor, true,
    )
}

fn record_revocation_inner(
    output_dir: &Path,
    project_id: &[u8; 16],
    target_id: [u8; 16],
    source: &str,
    reason: &str,
    correction_actor: Option<&str>,
    strict_attribution: bool,
) -> Result<MemoryAtom, String> {
    if strict_attribution {
        validate_correction_attribution(Some(reason), correction_actor)?;
    }
    let path = output_dir.join("memory_atoms.bin");
    let mut ledger = AtomLedger::load(&path);
    if ledger.get(&target_id).is_none() {
        return Err("revocation target atom not found".into());
    }
    let text = if reason.trim().is_empty() {
        "revoked".to_string()
    } else {
        reason.trim().to_string()
    };
    let atom = MemoryAtom {
        id: sha16(&[project_id, b"revokes", &target_id, text.as_bytes()]),
        subject_id: [0u8; 16],
        content_hash: crate::epistemic::content_hash(&text),
        kind: AtomKind::Correction,
        source_id: source_hash(source),
        confidence: 100,
        created_ms: next_created_ms(&ledger),
        relation: AtomRelation::Revokes,
        relation_target: target_id,
        correction_reason: Some(text.clone()),
        text,
        valid_from_ms: None,
        valid_until_ms: None,
        correction_actor: correction_actor.map(|a| a.trim().to_string()),
        legacy_marker: correction_actor.is_none(),
    };
    ledger.append(&path, atom.clone())?;
    Ok(atom)
}

/// Record a derived statement (summary, crystal, or a single claim)
/// together with its claim-level supporting atoms: one `DerivedFrom`
/// support record per support.  This is the per-claim support the
/// revocation propagation needs; the writer source alone is not enough.
#[allow(clippy::too_many_arguments)]
pub fn record_derived(
    output_dir: &Path,
    project_id: &[u8; 16],
    text: &str,
    kind: AtomKind,
    subject: &str,
    source: &str,
    confidence: u8,
    supports: &[[u8; 16]],
) -> Result<MemoryAtom, String> {
    if supports.is_empty() {
        return Err("derived statement needs at least one supporting atom".into());
    }
    let path = output_dir.join("memory_atoms.bin");
    let ledger = AtomLedger::load(&path);
    for support in supports {
        if ledger.get(support).is_none() {
            return Err("supporting atom not found".into());
        }
    }
    let derived = record_atom(
        output_dir, project_id, text, kind, subject, source, confidence, None,
    )?;
    record_supports(output_dir, project_id, &derived, source, supports)?;
    Ok(derived)
}

/// Write `DerivedFrom` support records for an already-recorded derived
/// atom (e.g. the MCP store path, which records the atom itself).
pub fn record_supports(
    output_dir: &Path,
    project_id: &[u8; 16],
    derived: &MemoryAtom,
    source: &str,
    supports: &[[u8; 16]],
) -> Result<(), String> {
    if supports.is_empty() {
        return Err("derived statement needs at least one supporting atom".into());
    }
    let path = output_dir.join("memory_atoms.bin");
    let mut ledger = AtomLedger::load(&path);
    for support in supports {
        if ledger.get(support).is_none() {
            return Err("supporting atom not found".into());
        }
    }
    for support in supports {
        let record = MemoryAtom {
            id: sha16(&[project_id, b"derived-from", &derived.id, support]),
            subject_id: derived.subject_id,
            content_hash: derived.content_hash,
            kind: derived.kind,
            source_id: source_hash(source),
            confidence: derived.confidence,
            created_ms: next_created_ms(&ledger),
            relation: AtomRelation::DerivedFrom,
            relation_target: *support,
            text: derived.text.clone(),
            valid_from_ms: None,
            valid_until_ms: None,
            correction_reason: None,
            correction_actor: None,
            legacy_marker: false,
        };
        ledger.append(&path, record)?;
    }
    Ok(())
}

/// Parse a 32-character hexadecimal atom ID into its 16-byte representation.
pub fn parse_atom_id_hex(value: &str) -> Option<[u8; 16]> {
    if value.len() != 32 || !value.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut bytes = [0u8; 16];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(bytes)
}

/// Newest non-relation atom whose canonical statement equals `text`.
pub fn find_atom_id_for_text(output_dir: &Path, text: &str) -> Option<[u8; 16]> {
    let ledger = AtomLedger::load(&output_dir.join("memory_atoms.bin"));
    let canonical = canonical_memory_text(text);
    ledger
        .atoms()
        .iter()
        .filter(|atom| {
            atom.relation != AtomRelation::DerivedFrom
                && atom.relation != AtomRelation::Revokes
                && canonical_memory_text(&atom.text) == canonical
        })
        .max_by_key(|atom| atom.created_ms)
        .map(|atom| atom.id)
}

/// Atom id for a known parent statement, recording the parent as an
/// atom first when the ledger has never seen it.  Internal consolidation
/// parents (session entries) were stored as memories without atoms;
/// without this step their summaries could not carry claim-level
/// support, and revoking a parent could not propagate.
pub fn ensure_atom_for_text(
    output_dir: &Path,
    project_id: &[u8; 16],
    text: &str,
    kind: AtomKind,
    source: &str,
) -> Result<[u8; 16], String> {
    if let Some(id) = find_atom_id_for_text(output_dir, text) {
        return Ok(id);
    }
    let atom = record_atom(
        output_dir,
        project_id,
        &canonical_memory_text(text),
        kind,
        "",
        source,
        50,
        None,
    )?;
    Ok(atom.id)
}

/// `record_derived` for callers that know their parents as texts, not
/// atom ids (internal consolidation).  Each parent text is resolved to
/// an atom, recording it first when missing.
#[allow(clippy::too_many_arguments)]
pub fn record_derived_from_texts(
    output_dir: &Path,
    project_id: &[u8; 16],
    text: &str,
    kind: AtomKind,
    subject: &str,
    source: &str,
    confidence: u8,
    support_texts: &[String],
) -> Result<MemoryAtom, String> {
    let mut supports: Vec<[u8; 16]> = Vec::new();
    for support_text in support_texts {
        if support_text.trim().is_empty() {
            continue;
        }
        let id = ensure_atom_for_text(
            output_dir,
            project_id,
            support_text,
            AtomKind::Episode,
            source,
        )?;
        if !supports.contains(&id) {
            supports.push(id);
        }
    }
    record_derived(
        output_dir, project_id, text, kind, subject, source, confidence, &supports,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redaction_marker_word_itself_terminates() {
        // GrapeShowerGel 2026-12-22: inactive claim "visszavonva"
        // tokenizes back out of the "[visszavonva]" marker, so a
        // rescan-from-zero loop grows brackets forever.
        assert_eq!(
            redact_claim_tokens("Ez visszavonva lett.", "visszavonva"),
            "Ez [visszavonva] lett."
        );
        assert_eq!(
            redact_claim_tokens("visszavonva és visszavonva", "visszavonva"),
            "[visszavonva] és [visszavonva]"
        );
    }

    #[test]
    fn correction_hit_carries_history_note() {
        // Miron probe 2026-12-23: neutral recall surfaced the correction
        // but not what it replaced.
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        record_atom(
            dir.path(),
            &project.0,
            "The visitor credited the directory for finding us.",
            AtomKind::Fact,
            "visitor arrival",
            "test",
            80,
            None,
        )
        .unwrap();
        let corr = record_atom(
            dir.path(),
            &project.0,
            "Correction: the visitor saw a request to join the directory.",
            AtomKind::Correction,
            "visitor arrival",
            "test",
            80,
            None,
        )
        .unwrap();
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        let note = ledger
            .history_note_for_text(&corr.text)
            .expect("history note");
        assert!(note.contains("[history:"), "{note}");
        assert!(note.contains("credited the directory"), "{note}");
        assert!(ledger.history_note_for_text("unrelated text").is_none());
    }

    #[test]
    fn subject_normalization_is_stable() {
        assert_eq!(
            normalize_subject("  Project   Language "),
            "project language"
        );
        assert_eq!(normalize_subject("PROJECT-Language"), "project language");
    }

    #[test]
    fn session_tag_is_transport_metadata_not_memory_identity() {
        assert_eq!(
            canonical_memory_text("[sid-0042] A projekt nyelve Rust."),
            "A projekt nyelve Rust."
        );
        assert_eq!(
            canonical_memory_text("A projekt nyelve Rust."),
            "A projekt nyelve Rust."
        );
    }

    #[test]
    fn truncated_core_memory_still_matches_full_atom() {
        let full = format!("{} — további hosszú részlet", "A".repeat(600));
        let truncated = full.chars().take(500).collect::<String>();
        assert!(atom_text_matches(&truncated, &full));
        assert!(!atom_text_matches("másik emlék", &full));
    }

    #[test]
    fn same_subject_different_text_records_contradiction() {
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        let first = record_atom(
            dir.path(),
            &project.0,
            "A projekt nyelve Rust.",
            AtomKind::Fact,
            "project language",
            "test",
            80,
            None,
        )
        .unwrap();
        let second = record_atom(
            dir.path(),
            &project.0,
            "A projekt nyelve Python.",
            AtomKind::Correction,
            "project language",
            "test",
            90,
            None,
        )
        .unwrap();
        assert_eq!(second.relation, AtomRelation::Contradicts);
        assert_eq!(second.relation_target, first.id);
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        assert!(ledger.inactive_texts().contains("A projekt nyelve Rust."));
        assert!(!ledger.inactive_texts().contains("A projekt nyelve Python."));
    }

    #[test]
    fn explicit_supersede_wins_over_automatic_contradiction() {
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        let first = record_atom(
            dir.path(),
            &project.0,
            "old",
            AtomKind::Fact,
            "subject",
            "test",
            80,
            None,
        )
        .unwrap();
        let second = record_atom(
            dir.path(),
            &project.0,
            "new",
            AtomKind::Correction,
            "subject",
            "test",
            90,
            Some(first.id),
        )
        .unwrap();
        assert_eq!(second.relation, AtomRelation::Supersedes);
    }

    #[test]
    fn later_lower_confidence_correction_replaces_old_subject_value() {
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        let old = record_atom(
            dir.path(),
            &project.0,
            "A projekt nyelve Rust.",
            AtomKind::Fact,
            "project language",
            "test",
            90,
            None,
        )
        .unwrap();
        let correction = record_atom(
            dir.path(),
            &project.0,
            "A projekt nyelve Python.",
            AtomKind::Correction,
            "project language",
            "test",
            50,
            None,
        )
        .unwrap();

        assert_eq!(correction.relation, AtomRelation::Contradicts);
        assert_eq!(correction.relation_target, old.id);

        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        let inactive = ledger.inactive_texts();
        assert!(inactive.contains("A projekt nyelve Rust."));
        assert!(!inactive.contains("A projekt nyelve Python."));
    }

    #[test]
    fn inactive_text_matches_tagged_persisted_memory() {
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        record_atom(
            dir.path(),
            &project.0,
            "A projekt nyelve Rust.",
            AtomKind::Fact,
            "project language",
            "test",
            80,
            None,
        )
        .unwrap();
        record_atom(
            dir.path(),
            &project.0,
            "A projekt nyelve Python.",
            AtomKind::Correction,
            "project language",
            "test",
            90,
            None,
        )
        .unwrap();
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        let inactive = ledger.inactive_texts();
        assert!(inactive.contains("A projekt nyelve Rust."));
        assert!(inactive.contains(&canonical_memory_text("[sid-0042] A projekt nyelve Rust.")));
    }

    #[test]
    fn revocation_propagates_to_derivative_with_only_that_support() {
        // Over-retention case: a summary built only on a revoked fact
        // must not stay active, and neither must a crystal built on it.
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        let fact = record_atom(
            dir.path(),
            &project.0,
            "A raktár címe Régi utca 1.",
            AtomKind::Fact,
            "raktár címe",
            "test",
            80,
            None,
        )
        .unwrap();
        let summary = record_derived(
            dir.path(),
            &project.0,
            "Összefoglaló: a raktár címe Régi utca 1.",
            AtomKind::Observation,
            "raktár összefoglaló",
            "test",
            70,
            &[fact.id],
        )
        .unwrap();
        let crystal = record_derived(
            dir.path(),
            &project.0,
            "Kristály: a raktár a Régi utcában van.",
            AtomKind::Observation,
            "raktár kristály",
            "test",
            60,
            &[summary.id],
        )
        .unwrap();
        record_revocation(dir.path(), &project.0, fact.id, "test", "téves cím").unwrap();

        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        let inactive = ledger.inactive_texts();
        assert!(inactive.contains("A raktár címe Régi utca 1."));
        assert!(inactive.contains("Összefoglaló: a raktár címe Régi utca 1."));
        assert!(inactive.contains("Kristály: a raktár a Régi utcában van."));
        assert!(ledger.inactive_ids().contains(&crystal.id));
    }

    #[test]
    fn derivative_with_another_active_support_survives_revocation() {
        // Over-redaction case: revoking one of two supports must not
        // delete a derivative the other source still supports, and an
        // embedded revoked claim is redacted without losing the rest.
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        let wrong = record_atom(
            dir.path(),
            &project.0,
            "A nyitvatartás hétfőn 8 óra.",
            AtomKind::Fact,
            "nyitvatartás hétfő",
            "test",
            80,
            None,
        )
        .unwrap();
        let right = record_atom(
            dir.path(),
            &project.0,
            "A telephely Baján van.",
            AtomKind::Fact,
            "telephely",
            "test",
            90,
            None,
        )
        .unwrap();
        let summary_text = "Összefoglaló: A nyitvatartás hétfőn 8 óra. A telephely Baján van.";
        record_derived(
            dir.path(),
            &project.0,
            summary_text,
            AtomKind::Observation,
            "telephely összefoglaló",
            "test",
            70,
            &[wrong.id, right.id],
        )
        .unwrap();
        record_revocation(dir.path(), &project.0, wrong.id, "test", "téves idő").unwrap();

        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        assert!(!ledger.inactive_texts().contains(summary_text));
        assert!(!ledger.is_inactive_text(summary_text));
        let redacted = ledger.redact_inactive_claims(summary_text);
        assert!(!redacted.contains("8 óra"), "redacted: {redacted}");
        assert!(redacted.contains("A telephely Baján van."));
        assert!(redacted.contains("[visszavonva]"));
    }

    #[test]
    fn revocation_and_derived_reject_unknown_or_missing_support() {
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        assert!(record_revocation(dir.path(), &project.0, [7u8; 16], "test", "x").is_err());
        assert!(record_derived(
            dir.path(),
            &project.0,
            "támasz nélküli állítás",
            AtomKind::Fact,
            "téma",
            "test",
            50,
            &[],
        )
        .is_err());
        assert!(record_derived(
            dir.path(),
            &project.0,
            "ismeretlen támaszú állítás",
            AtomKind::Fact,
            "téma",
            "test",
            50,
            &[[9u8; 16]],
        )
        .is_err());
    }

    #[test]
    fn inactive_lookup_accepts_truncated_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        let old = format!("{} — régi hosszú állítás", "A".repeat(600));
        let new = "új rövid javítás".to_string();
        record_atom(
            dir.path(),
            &project.0,
            &old,
            AtomKind::Fact,
            "long subject",
            "test",
            80,
            None,
        )
        .unwrap();
        record_atom(
            dir.path(),
            &project.0,
            &new,
            AtomKind::Correction,
            "long subject",
            "test",
            95,
            None,
        )
        .unwrap();
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        let truncated = old.chars().take(500).collect::<String>();
        assert!(ledger.is_inactive_text(&truncated));
        assert!(!ledger.is_inactive_text(&new));
    }

    #[test]
    fn derived_from_texts_records_parents_and_revocation_propagates() {
        // Internal consolidation path: parents are known as texts and
        // have no atoms yet.  Recording the summary must create the
        // parent atoms and the DerivedFrom supports automatically, so
        // revoking the only parent inactivates the summary.
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        let summary = "[sid-1] CONSOLIDATED: 2 interactions. Topics: alfa | béta";
        record_derived_from_texts(
            dir.path(),
            &project.0,
            summary,
            AtomKind::Episode,
            "",
            "consolidation",
            50,
            &["alfa tény".to_string(), "béta tény".to_string()],
        )
        .unwrap();
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        assert!(!ledger.is_inactive_text(summary));
        let alfa = find_atom_id_for_text(dir.path(), "alfa tény").unwrap();
        let beta = find_atom_id_for_text(dir.path(), "béta tény").unwrap();

        // One live support remains: the summary survives (over-redaction
        // guard) even after the other parent is revoked.
        record_revocation(dir.path(), &project.0, alfa, "test", "visszavonva").unwrap();
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        assert!(!ledger.is_inactive_text(summary));

        // All supports revoked: the summary follows (over-retention guard).
        record_revocation(dir.path(), &project.0, beta, "test", "visszavonva").unwrap();
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        assert!(ledger.is_inactive_text(summary));
    }
    #[test]
    fn d9_window_roundtrip_and_supersession_closes_it() {
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        let t0 = 1_700_000_000_000u64;
        let day = 86_400_000u64;
        let old = record_atom_valid(
            dir.path(),
            &project.0,
            "Győrben laktunk.",
            AtomKind::Fact,
            "lakóhely",
            "test",
            90,
            None,
            Some(t0),
            None,
        )
        .unwrap();
        record_atom_valid(
            dir.path(),
            &project.0,
            "Rémen lakunk.",
            AtomKind::Fact,
            "lakóhely",
            "test",
            90,
            None,
            Some(t0 + 100 * day),
            None,
        )
        .unwrap();
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        let old_loaded = ledger.get(&old.id).unwrap();
        // Window closed by the correction, atom itself untouched.
        assert_eq!(old_loaded.valid_from_ms, Some(t0));
        assert_eq!(old_loaded.valid_until_ms, Some(t0 + 100 * day));
        assert!(old_loaded.is_valid_at(t0 + 50 * day));
        assert!(!old_loaded.is_valid_at(t0 + 150 * day));
        let then: Vec<&str> = ledger
            .atoms_valid_at(t0 + 50 * day)
            .iter()
            .map(|a| a.text.as_str())
            .collect();
        assert!(then.contains(&"Győrben laktunk."));
        assert!(!then.contains(&"Rémen lakunk."));
    }

    #[test]
    fn d9_unknown_dates_never_invented_and_legacy_home_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        record_atom(
            dir.path(),
            &project.0,
            "Régi tény.",
            AtomKind::Fact,
            "téma",
            "test",
            80,
            None,
        )
        .unwrap();
        record_atom(
            dir.path(),
            &project.0,
            "Új tény.",
            AtomKind::Correction,
            "téma",
            "test",
            80,
            None,
        )
        .unwrap();
        // No validity sidecar was created: legacy behaviour exactly.
        assert!(!dir.path().join(VALIDITY_FILE).exists());
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        assert!(ledger.atoms().iter().all(|a| !a.validity_known()));
        // Unknown window = valid at any asked time.
        assert_eq!(ledger.atoms_valid_at(1).len(), 2);
        assert!(ledger.expired_texts(u64::MAX - 1).is_empty());
    }

    #[test]
    fn d9_believed_at_differs_from_valid_at() {
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        // Learned now, true long ago.
        record_atom_valid(
            dir.path(),
            &project.0,
            "2023-ban Berlinben élt.",
            AtomKind::Fact,
            "lakóhely múlt",
            "test",
            90,
            None,
            Some(1_700_000_000_000),
            Some(1_760_000_000_000),
        )
        .unwrap();
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        // True in 2023 window, but not believed before it was learned.
        assert_eq!(ledger.atoms_valid_at(1_720_000_000_000).len(), 1);
        assert_eq!(ledger.atoms_believed_at(1_720_000_000_000).len(), 0);
    }

    #[test]
    fn grape_short_prefix_fact_survives_revoked_compound_claim() {
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        let active = record_atom(
            dir.path(),
            &project.0,
            "A telephely Baján van.",
            AtomKind::Fact,
            "telephely",
            "test",
            90,
            None,
        )
        .unwrap();
        let compound = record_atom(
            dir.path(),
            &project.0,
            "A telephely Baján van. A nyitvatartás hétfőn 8 óra.",
            AtomKind::Fact,
            "telephely nyitvatartás",
            "test",
            40,
            None,
        )
        .unwrap();
        record_revocation(dir.path(), &project.0, compound.id, "test", "téves").unwrap();
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        assert!(!ledger.is_inactive_text("A telephely Baján van."));
        assert_eq!(
            ledger.confidence_for_text("A telephely Baján van."),
            Some(active.confidence)
        );
    }

    #[test]
    fn grape_revoking_mistaken_correction_restores_original() {
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        let a = record_atom(
            dir.path(),
            &project.0,
            "Rust",
            AtomKind::Fact,
            "lang",
            "test",
            80,
            None,
        )
        .unwrap();
        let b = record_atom(
            dir.path(),
            &project.0,
            "Python",
            AtomKind::Correction,
            "lang",
            "test",
            80,
            None,
        )
        .unwrap();
        record_revocation(dir.path(), &project.0, b.id, "test", "téves korrekció").unwrap();
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        assert!(
            !ledger.inactive_ids().contains(&a.id),
            "original must revive"
        );
        assert!(ledger.inactive_ids().contains(&b.id));
        assert_eq!(ledger.latest_for_subject("lang").map(|x| x.id), Some(a.id));
    }

    #[test]
    fn grape_reasserted_value_survives_older_supersede_and_revocation() {
        // A -> B supersedes A -> A re-asserted
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        let a = record_atom(
            dir.path(),
            &project.0,
            "Rust",
            AtomKind::Fact,
            "lang",
            "test",
            80,
            None,
        )
        .unwrap();
        let b = record_atom(
            dir.path(),
            &project.0,
            "Python",
            AtomKind::Correction,
            "lang",
            "test",
            80,
            Some(a.id),
        )
        .unwrap();
        let a2 = record_atom(
            dir.path(),
            &project.0,
            "Rust",
            AtomKind::Correction,
            "lang",
            "test",
            85,
            None,
        )
        .unwrap();
        assert_eq!(a.id, a2.id);
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        assert!(
            !ledger.inactive_ids().contains(&a.id),
            "re-asserted A must live"
        );
        assert!(ledger.inactive_ids().contains(&b.id), "B must be inactive");

        // Revoke A -> A re-asserted
        let dir2 = tempfile::tempdir().unwrap();
        let a = record_atom(
            dir2.path(),
            &project.0,
            "Rust",
            AtomKind::Fact,
            "lang",
            "test",
            80,
            None,
        )
        .unwrap();
        record_revocation(dir2.path(), &project.0, a.id, "test", "téves").unwrap();
        record_atom(
            dir2.path(),
            &project.0,
            "Rust",
            AtomKind::Correction,
            "lang",
            "test",
            85,
            None,
        )
        .unwrap();
        let ledger = AtomLedger::load(&dir2.path().join("memory_atoms.bin"));
        assert!(
            !ledger.inactive_ids().contains(&a.id),
            "re-asserted after revocation must live"
        );
    }

    #[test]
    fn grape_redaction_handles_case_punctuation_drift_in_provenance_summary() {
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        let wrong = record_atom(
            dir.path(),
            &project.0,
            "A raktár címe Régi utca 1.",
            AtomKind::Fact,
            "raktár címe",
            "test",
            80,
            None,
        )
        .unwrap();
        let right = record_atom(
            dir.path(),
            &project.0,
            "A telephely Baján van.",
            AtomKind::Fact,
            "telephely",
            "test",
            90,
            None,
        )
        .unwrap();
        // Lowercase first letter, dropped final period on the embedded claim.
        let summary = "Összefoglaló: a raktár címe Régi utca 1 és a telephely Baján van.";
        record_derived(
            dir.path(),
            &project.0,
            summary,
            AtomKind::Observation,
            "összefoglaló",
            "test",
            70,
            &[wrong.id, right.id],
        )
        .unwrap();
        record_revocation(dir.path(), &project.0, wrong.id, "test", "téves cím").unwrap();
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        let redacted = ledger.redact_inactive_claims(summary);
        assert!(!redacted.contains("Régi utca"), "redacted: {redacted}");
        assert!(redacted.contains("[visszavonva]"));
        assert!(redacted.contains("telephely Baján van"));
    }

    #[test]
    fn grape_redaction_does_not_mangle_unrelated_memory() {
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        let wrong = record_atom(
            dir.path(),
            &project.0,
            "Nyitvatartás 8 óra",
            AtomKind::Fact,
            "nyitvatartás",
            "test",
            80,
            None,
        )
        .unwrap();
        record_revocation(dir.path(), &project.0, wrong.id, "test", "téves").unwrap();
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        // Unrelated memory merely containing the short phrase as substring
        // of a longer, different statement, with no provenance link.
        let unrelated = "A Nyitvatartás 8 órakor kezdődik a szomszéd boltban is.";
        assert_eq!(ledger.redact_inactive_claims(unrelated), unrelated);
        let unrelated2 = "Emlékeztető: Nyitvatartás 8 óra múlva zár a könyvtár.";
        assert_eq!(ledger.redact_inactive_claims(unrelated2), unrelated2);
    }

    #[test]
    fn silent_regression_20_cases_no_unmarked_corrected_error() {
        // Gatekeeper test (2026-12-25): before the fix, D1/D2 summary
        // blocks surfaced the corrected old value unmarked in 20/20
        // isolated cases.  Target: 0/20 unmarked, new value present,
        // history flagged with reason+actor on every summary surface.
        let project = crate::types::ProjectId::GLOBAL;
        let mut unmarked = 0;
        for i in 0..20 {
            let dir = tempfile::tempdir().unwrap();
            let subject = format!("zqx{i:02} probe");
            let old = format!("A ZQX{i:02} próba értéke régiérték{i}");
            let new = format!("A ZQX{i:02} próba értéke újérték{i}");
            record_atom(
                dir.path(),
                &project.0,
                &old,
                AtomKind::Fact,
                &subject,
                "test",
                80,
                None,
            )
            .unwrap();
            // Fail-closed: correction without reason/actor writes nothing.
            assert!(record_atom_valid_attributed(
                dir.path(),
                &project.0,
                &new,
                AtomKind::Correction,
                &subject,
                "test",
                90,
                None,
                None,
                None,
                None,
                None,
            )
            .is_err());
            assert!(record_atom_valid_attributed(
                dir.path(),
                &project.0,
                &new,
                AtomKind::Correction,
                &subject,
                "test",
                90,
                None,
                None,
                None,
                Some("measured again, old value was wrong"),
                None,
            )
            .is_err());
            let corr = record_atom_valid_attributed(
                dir.path(),
                &project.0,
                &new,
                AtomKind::Correction,
                &subject,
                "test",
                90,
                None,
                None,
                None,
                Some("measured again, old value was wrong"),
                Some("mira"),
            )
            .unwrap();
            assert_eq!(corr.correction_actor.as_deref(), Some("mira"));
            let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
            // Attribution survives reload from COR1.
            let loaded = ledger.get(&corr.id).unwrap();
            assert_eq!(loaded.correction_actor.as_deref(), Some("mira"));
            assert!(!loaded.legacy_unattributed());
            // D1/D2-style summary surfaces embedding the old value.
            let summaries = [
                format!("[long_term #0] {old}"),
                format!("[long_term] 1 elem. {old}"),
                old.clone(),
            ];
            for summary in &summaries {
                let note = ledger
                    .history_note_for_text(summary)
                    .unwrap_or_else(|| panic!("case {i}: no history flag for {summary}"));
                assert!(note.contains("[history:"), "{note}");
                assert!(note.contains("actor: mira"), "{note}");
                let marked = format!("{summary}\n{note}");
                if !ledger.silent_regression_violations(&[&marked]).is_empty() {
                    unmarked += 1;
                }
            }
            // Correction hit itself carries history + attribution.
            let note = ledger.history_note_for_text(&new).expect("correction note");
            assert!(note.contains("régiérték"), "{note}");
            assert!(note.contains("measured again"), "{note}");
        }
        assert_eq!(unmarked, 0, "corrected error surfaced unmarked");
    }

    #[test]
    fn legacy_corrections_marked_unattributed_never_invented() {
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        record_atom(
            dir.path(),
            &project.0,
            "A régi állítás szövege itt van.",
            AtomKind::Fact,
            "legacy subj",
            "test",
            80,
            None,
        )
        .unwrap();
        // Legacy write path (pre-COR1 style): no attribution.
        record_atom(
            dir.path(),
            &project.0,
            "A javított állítás szövege itt van.",
            AtomKind::Correction,
            "legacy subj",
            "test",
            90,
            None,
        )
        .unwrap();
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        assert_eq!(ledger.legacy_unattributed_count(), 1);
        let note = ledger
            .history_note_for_text("[long_term] 1 elem. A régi állítás szövege itt van.")
            .expect("legacy summary flag");
        assert!(note.contains("legacy_unattributed"), "{note}");
        assert!(note.contains("contested"), "{note}");
        // Explicit marker write is idempotent and invents nothing.
        assert_eq!(mark_legacy_unattributed(dir.path()).unwrap(), 1);
        assert_eq!(mark_legacy_unattributed(dir.path()).unwrap(), 0);
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        assert_eq!(ledger.legacy_unattributed_count(), 1);
        let corr = ledger
            .atoms()
            .iter()
            .find(|a| a.is_correction_like())
            .unwrap();
        assert!(corr.legacy_marker);
        assert!(corr.correction_reason.is_none());
        assert!(corr.correction_actor.is_none());
    }

    #[test]
    fn revocation_attributed_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let project = crate::types::ProjectId::GLOBAL;
        let atom = record_atom(
            dir.path(),
            &project.0,
            "Valami téves állítás hosszú szöveggel.",
            AtomKind::Fact,
            "rev subj",
            "test",
            80,
            None,
        )
        .unwrap();
        assert!(record_revocation_attributed(
            dir.path(),
            &project.0,
            atom.id,
            "test",
            "revoked",
            Some("mira")
        )
        .is_err());
        assert!(record_revocation_attributed(
            dir.path(),
            &project.0,
            atom.id,
            "test",
            "this was measured wrong",
            None
        )
        .is_err());
        let rev = record_revocation_attributed(
            dir.path(),
            &project.0,
            atom.id,
            "test",
            "this was measured wrong",
            Some("unknown"),
        )
        .unwrap();
        assert_eq!(rev.correction_actor.as_deref(), Some("unknown"));
        let ledger = AtomLedger::load(&dir.path().join("memory_atoms.bin"));
        assert!(!ledger.get(&rev.id).unwrap().legacy_unattributed());
    }
}
