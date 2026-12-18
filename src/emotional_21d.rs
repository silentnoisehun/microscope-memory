//! 21D Emotional State  wave-based emotional bias for search coordinates.
//!
//! Provides a persistent 21D emotional state vector and a bias function
//! that warps search coordinates based on the current emotional state.

use std::fs;
use std::path::Path;

const MAGIC: &[u8; 4] = b"E21D";
const STATE_SIZE: usize = 4 + 21 * 4; // magic + 21 f32 values

/// Persistent 21D emotional state.
pub struct EmotionalState21D {
    pub vector: [f32; 21],
}

impl EmotionalState21D {
    /// Load from file or create default (neutral).
    pub fn load_or_init(path: &Path) -> Self {
        if path.exists() {
            if let Ok(data) = fs::read(path) {
                if data.len() >= STATE_SIZE && &data[0..4] == MAGIC {
                    let mut vector = [0.0f32; 21];
                    for (i, v) in vector.iter_mut().enumerate() {
                        let off = 4 + i * 4;
                        *v = f32::from_le_bytes(data[off..off + 4].try_into().unwrap_or([0u8; 4]));
                    }
                    // Sanitize: replace any NaN with 0.0 to prevent NaN propagation
                    for v in &mut vector {
                        if v.is_nan() || v.is_infinite() {
                            *v = 0.0;
                        }
                    }
                    return Self { vector };
                }
            }
        }
        Self {
            vector: [0.0f32; 21],
        }
    }

    /// Save to file.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let mut buf = Vec::with_capacity(STATE_SIZE);
        buf.extend_from_slice(MAGIC);
        for &v in &self.vector {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        let tmp_path = path.with_extension("bin.tmp");
        fs::write(&tmp_path, &buf).map_err(|e| format!("write emotion_21d.bin: {}", e))?;
        fs::rename(&tmp_path, path).map_err(|e| format!("rename emotion_21d.bin: {}", e))
    }

    /// Rebuild the persistent 21D state from an episode store and save it.
    ///
    /// This is the step that was missing: `emotion_21d.bin` was loaded on
    /// every recall but nothing ever wrote it, so it stayed `[0.0; 21]`
    /// forever. Callers must call this only when a new episode was actually
    /// created (structural trigger, confidence >= 0.55) — never on a plain
    /// store — so a neutral store cannot zero out a live mood.
    ///
    /// The state is the store's aggregate over active (non-decayed)
    /// episodes (`EpisodeStore::aggregate_21d`): gate-passed episodes count
    /// fully, gate-failed ones at 30%. When every episode has decayed the
    /// aggregate is zero and the mood correctly returns to neutral.
    /// Returns the vector that was saved.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn sync_from_store(
        store: &crate::emotional_episode::EpisodeStore,
        path: &Path,
    ) -> Result<[f32; 21], String> {
        let mut vector = store.aggregate_21d();
        for v in &mut vector {
            if v.is_nan() || v.is_infinite() {
                *v = 0.0;
            }
            *v = v.clamp(-1.0, 1.0);
        }
        let state = Self { vector };
        state.save(path)?;
        Ok(vector)
    }
}

/// Effective 21D warp weight: `MICROSCOPE_EMOTION_21D_WEIGHT` (0.0–1.0)
/// overrides the configured weight when set, so A/B measurement does not
/// need a config edit. Unset or unparsable falls back to `config_weight`.
pub fn effective_weight(config_weight: f32) -> f32 {
    std::env::var("MICROSCOPE_EMOTION_21D_WEIGHT")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .unwrap_or(config_weight)
        .clamp(0.0, 1.0)
}

/// L2 magnitude of the 21D state (0.0 = neutral). Used as the real
/// `emotional_intensity` attention signal where the ring is unavailable.
pub fn intensity(state: &EmotionalState21D) -> f32 {
    state
        .vector
        .iter()
        .map(|x| x * x)
        .sum::<f32>()
        .sqrt()
        .min(2.0)
}

/// Compute a 3D bias vector from the 21D emotional state.
///
/// All 21 dimensions are used, projected onto three axes by fixed groups
/// (each dimension contributes to exactly one axis, so nothing is silently
/// dropped):
///
/// - X — primary affect, dims 0–6 (joy, sadness, anger, fear, surprise,
///   disgust, trust): the Plutchik-basic group.
/// - Y — social/self-conscious affect, dims 7–13 (anticipation, love,
///   gratitude, curiosity, confusion, pride, shame).
/// - Z — regulatory affect, dims 14–20 (anxiety, calm, excitement,
///   boredom, hope, regret, empathy).
///
/// Each axis is the group mean, in [-1, 1]. The caller multiplies by the
/// configured `emotion_21d_weight` (default 0.3), so a typical state
/// (group mean ~0.1) shifts a query coordinate by ~0.03 — the same order
/// as the spatial term in ranking — while a saturated state can shift up
/// to 0.3. The old version used only the first 3 components, multiplied by
/// the L2 intensity and a further 0.1, which capped the whole warp at 0.1
/// and ignored 18 of 21 dimensions.
pub fn emotion_21d_bias(state: &EmotionalState21D) -> (f32, f32, f32) {
    let mean = |range: std::ops::Range<usize>| -> f32 {
        let vals = &state.vector[range];
        let sum: f32 = vals.iter().map(|v| v.clamp(-1.0, 1.0)).sum();
        (sum / vals.len() as f32).clamp(-1.0, 1.0)
    };
    let (dx, dy, dz) = (mean(0..7), mean(7..14), mean(14..21));
    if dx.is_nan() || dy.is_nan() || dz.is_nan() {
        return (0.0, 0.0, 0.0);
    }
    (dx, dy, dz)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emotional_episode::{EmotionalEpisode, EpisodeStore, PadState};
    use epistemic_core::gate::GateConfig;

    #[test]
    fn bias_neutral_is_zero() {
        let state = EmotionalState21D { vector: [0.0; 21] };
        assert_eq!(emotion_21d_bias(&state), (0.0, 0.0, 0.0));
    }

    #[test]
    fn bias_uses_all_21_dimensions() {
        // Only dim 20 (empathy, Z group) is set: the old first-3-only
        // version returned (0,0,0) for this state.
        let mut vector = [0.0f32; 21];
        vector[20] = 0.7;
        let state = EmotionalState21D { vector };
        let (_, _, dz) = emotion_21d_bias(&state);
        assert!(dz > 0.05, "dim 20 must reach the Z axis, got dz={dz}");
        // And a dim in the Y group (12 = pride) must move Y, not X/Z.
        let mut vector = [0.0f32; 21];
        vector[12] = 0.7;
        let state = EmotionalState21D { vector };
        let (dx, dy, dz) = emotion_21d_bias(&state);
        assert!(dy > 0.05, "dim 12 must move Y, got dy={dy}");
        assert!(dx.abs() < 1e-6 && dz.abs() < 1e-6);
    }

    #[test]
    fn bias_anger_and_fear_differ() {
        // Same valence/arousal, different dominance: the PAD→21D split
        // must survive the projection onto the 3 axes.
        let angry = PadState::new(-0.8, 0.9, 0.8).to_21d();
        let afraid = PadState::new(-0.8, 0.9, 0.1).to_21d();
        let (ax, _, _) = emotion_21d_bias(&EmotionalState21D { vector: angry });
        let (fx, _, _) = emotion_21d_bias(&EmotionalState21D { vector: afraid });
        assert!(
            ax < fx,
            "anger (high dominance) must sit below fear on X: ax={ax} fx={fx}"
        );
    }

    #[test]
    fn bias_joy_is_positive_x() {
        let joy = PadState::new(0.8, 0.7, 0.6).to_21d();
        let (dx, _, _) = emotion_21d_bias(&EmotionalState21D { vector: joy });
        assert!(dx > 0.05, "joy must push X positive, got {dx}");
    }

    #[test]
    fn sync_from_store_writes_e21d_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = EpisodeStore::new();
        let gate_config = GateConfig::default();
        store.add(EmotionalEpisode::new(
            1,
            100,
            PadState::new(0.8, 0.7, 0.6),
            "milestone completed",
            0.90,
            true,
            vec![],
            &gate_config,
        ));
        let path = dir.path().join("emotion_21d.bin");
        let saved = EmotionalState21D::sync_from_store(&store, &path).unwrap();
        assert!(
            saved[0] > 0.0,
            "joy must survive the sync, got {}",
            saved[0]
        );
        // Round-trip: the file the next recall loads carries the state.
        let loaded = EmotionalState21D::load_or_init(&path);
        assert_eq!(loaded.vector, saved);
        // Magic header intact.
        let raw = std::fs::read(&path).unwrap();
        assert_eq!(&raw[0..4], b"E21D");
    }

    #[test]
    fn sync_from_empty_store_is_neutral_not_nan() {
        let dir = tempfile::tempdir().unwrap();
        let store = EpisodeStore::new();
        let path = dir.path().join("emotion_21d.bin");
        let saved = EmotionalState21D::sync_from_store(&store, &path).unwrap();
        assert!(saved.iter().all(|&v| v == 0.0));
    }
}
