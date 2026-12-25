//! Shared lexical-spatial ranking for every natural-language recall surface.
//!
//! The legacy ranker subtracted a fixed keyword boost from squared spatial
//! distance and clamped the result at zero.  On real memories this collapsed
//! many distinct candidates to the same score, making traversal order decide
//! the final ranking.  This module keeps the score continuous and normalizes
//! lexical evidence by query coverage.

/// Parsed query reused while scoring all candidate memories.
#[derive(Clone, Debug)]
pub struct RelevanceQuery {
    normalized: String,
    tokens: Vec<String>,
}

impl RelevanceQuery {
    pub fn new(query: &str) -> Self {
        let normalized = normalize(query);
        let mut tokens = Vec::new();
        for token in normalized
            .split_whitespace()
            // Character count, not byte count: a 2-character Hungarian token
            // is 3 bytes in UTF-8 and would pass a byte filter, then never
            // match anything while still weighting the IDF denominator.
            .filter(|token| token.chars().count() > 2)
        {
            if !tokens.iter().any(|existing| existing == token) {
                tokens.push(token.to_string());
            }
        }
        Self { normalized, tokens }
    }

    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    /// The normalized query tokens (length > 2, deduplicated). Used by the
    /// inverted text index to prefilter blocks before lexical scoring.
    pub fn tokens(&self) -> &[String] {
        &self.tokens
    }

    /// Lexical relevance in `[0, 1]`.
    ///
    /// Exact query-token coverage is dominant.  A conservative prefix match
    /// helps inflected English and Hungarian words without allowing short,
    /// noisy fragments to dominate.  Contiguous phrase matches break ties.
    pub fn lexical_score(&self, text: &str) -> f32 {
        self.score_with_weights(text, None)
    }

    /// IDF-weighted lexical relevance in `[0, 1]`.
    /// Falls back to uniform weights when `weights.len() != self.tokens.len()`.
    pub fn lexical_score_weighted(&self, text: &str, weights: &[f32]) -> f32 {
        if weights.len() == self.tokens.len() {
            self.score_with_weights(text, Some(weights))
        } else {
            self.score_with_weights(text, None)
        }
    }

    fn score_with_weights(&self, text: &str, weights: Option<&[f32]>) -> f32 {
        if self.tokens.is_empty() {
            return 0.0;
        }

        let lowercase_text = text.to_lowercase();
        if lowercase_text.is_empty() {
            return 0.0;
        }

        let words: Vec<&str> = lowercase_text
            .split(|ch: char| !ch.is_alphanumeric())
            .filter(|token| !token.is_empty())
            .collect();

        let mut matched = 0.0f32;
        let mut total_w = 0.0f32;
        for (idx, query_token) in self.tokens.iter().enumerate() {
            let w = weights.map(|ws| ws[idx].max(0.0)).unwrap_or(1.0);
            let best = words
                .iter()
                .map(|text_token| token_similarity(query_token, text_token))
                .fold(0.0f32, f32::max);
            matched += best * w;
            total_w += w;
        }

        if total_w <= 0.0 {
            return 0.0;
        }
        let coverage = matched / total_w;
        let phrase =
            (!self.normalized.is_empty() && lowercase_text.contains(&self.normalized)) as u8 as f32;
        (coverage * 0.95 + phrase * 0.05).clamp(0.0, 1.0)
    }

    /// Continuous lower-is-better rank distance.
    ///
    /// Lexical coverage owns most of the rank, spatial distance resolves
    /// semantically comparable candidates, and importance is deliberately a
    /// small prior so it cannot rescue an unrelated memory.
    pub fn rank_distance(
        &self,
        text: &str,
        spatial_dist_sq: f32,
        keyword_boost: f32,
        importance: u8,
    ) -> f32 {
        let lexical = self.lexical_score(text);
        rank_distance_from_score(lexical, spatial_dist_sq, keyword_boost, importance)
    }
}

/// Lower-is-better rank distance for a lexical score already computed during
/// candidate filtering.  Keeping this separate prevents normalizing every
/// candidate twice on the hot recall path.
#[inline]
pub fn rank_distance_from_score(
    lexical_score: f32,
    spatial_dist_sq: f32,
    keyword_boost: f32,
    importance: u8,
) -> f32 {
    let lexical_weight = 0.8 + keyword_boost.clamp(0.0, 2.0);
    let lexical_penalty = (1.0 - lexical_score.clamp(0.0, 1.0)) * lexical_weight;
    let spatial_component = spatial_dist_sq.max(0.0) * 0.20;
    let importance_prior = 1.0 + (importance.min(10) as f32 * 0.015);
    (lexical_penalty + spatial_component) / importance_prior
}

/// Apply a positive cognitive boost without collapsing distinct ranks to zero.
///
/// The hybrid distance can go negative — the semantic term subtracts from
/// a near-zero lexical/spatial base — and plain `distance / (1 + boost)`
/// would then move a boosted hit *toward* zero, i.e. rank it worse
/// (certXiv v3 referee, 2026-12-23: the often-recalled memory was pushed
/// back, not forward). So a negative distance is multiplied instead,
/// mirroring `apply_layer_weight`: -0.5 with boost 0.5 becomes -0.75,
/// still better. Positive distances keep the shipped formula exactly,
/// zero stays zero, and a uniform boost is monotone across the sign
/// boundary, so a uniformly boosted corpus keeps its order.
#[inline]
pub fn apply_boost(distance: f32, boost: f32) -> f32 {
    let factor = 1.0 + boost.max(0.0);
    if distance >= 0.0 {
        distance / factor
    } else {
        distance * factor
    }
}

/// Apply the predictive-cache and thought-pattern boosts to ranked
/// results `(distance, block_idx, is_main)`.
///
/// Both boosts come from the same evidence: a prediction's blocks are
/// copied from a crystallized pattern's `result_blocks`, and
/// `pattern_boost` boosts those same blocks when the trail matches.
/// Applying both sequentially counted that one pattern twice (live
/// 2026-12-15: the predicted set sat in the top-8 with a 0.47 distance
/// gap after it, unrelated blocks included). A block therefore gets
/// the larger of the two boosts, once — never their product. Blocks
/// only in one set keep that set's boost unchanged.
pub fn apply_predict_pattern_boosts(
    results: &mut [(f32, usize, bool)],
    predict: Option<(&std::collections::HashSet<u32>, f32)>,
    pattern_boosts: &std::collections::HashMap<u32, f32>,
    pattern_scale: f32,
) {
    for (dist, idx, is_main) in results.iter_mut() {
        if !*is_main {
            continue;
        }
        let idx32 = *idx as u32;
        let predict_boost = match predict {
            Some((cached, boost)) if cached.contains(&idx32) => boost,
            _ => 0.0,
        };
        let pattern_boost = pattern_boosts
            .get(&idx32)
            .map(|b| b * pattern_scale)
            .unwrap_or(0.0);
        let boost = predict_boost.max(pattern_boost);
        if boost > 0.0 {
            *dist = apply_boost(*dist, boost);
        }
    }
}

/// Apply an evidence-confidence boost to the rank distance.
///
/// `confidence` is 0..100 (0 = no evidence). The boost is subtracted from
/// the divisor, so higher confidence means lower distance (better rank).
/// A confidence of 50 reduces the distance by ~5%; 100 by ~10%.
///
/// The boost is gentle — it cannot dominate lexical or spatial distance,
/// it only orders memories with the same content by how much evidence
/// stands behind them. C1: recall frequency never affects this.
#[inline]
pub fn apply_confidence_boost(distance: f32, confidence: u8) -> f32 {
    // Through apply_boost so a negative hybrid distance improves too
    // instead of being divided toward zero.
    apply_boost(distance, confidence as f32 * 0.001)
}

/// Apply a recall-frequency boost to the rank distance.
///
/// `count` is how many times this block has been returned in a top-k
/// recall (the Hebbian `activation_count`, incremented once per recall in
/// which the block was a hit). The boost is logarithmic and capped, so
/// frequency can order near-ties but can never rescue an unrelated memory
/// or outrank the semantic and lexical signals:
///
/// `boost = max_boost * ln(1 + count) / ln(6)`, capped at `max_boost`.
///
/// With the shipped cap `max_boost = 0.10`: count 0 -> no change,
/// count 1 -> distance / 1.039, count 5 -> distance / 1.10, count >= 5 ->
/// distance / 1.10 (the full 10% at most, never more). A missing count is
/// not a negative signal: count 0 keeps the distance exactly.
#[inline]
pub fn apply_access_boost(distance: f32, count: u32, max_boost: f32) -> f32 {
    let cap = max_boost.clamp(0.0, 0.10);
    if cap <= 0.0 || count == 0 {
        return distance;
    }
    let boost = cap * ((1.0 + count as f32).ln() / 6.0f32.ln()).min(1.0);
    // Through apply_boost so a negative hybrid distance improves too
    // instead of being divided toward zero (the referee's exact case:
    // the often-recalled memory must move forward, never back).
    apply_boost(distance, boost)
}

/// Length prior for ranking (2026-12-14, weekly-report diagnosis).
///
/// Lexical coverage alone rewards length: a 900-character self-reflection
/// contains some query word by chance and its embedding sits near any
/// question about the same person, so it outranked the 40-character fact
/// that actually answers (the residence fact was #6, the workplace fact
/// #5, both behind long reflections). This is the classic IR length
/// normalisation problem (BM25's `b` term): evidence density, not raw
/// coverage, is the signal. The prior is additive on the hybrid distance
/// (which can be negative after the semantic term, so a multiplicative
/// factor would invert), logarithmic in length, and capped both ways so
/// it reorders near-ties without rescuing an unrelated short fragment or
/// exiling a genuinely relevant long memory:
///
/// - 40 chars (short fact): -0.06 (the cap)
/// - 160 chars (reference): 0
/// - 900 chars (long reflection): +0.24
/// - 4000 chars: +0.28 (the cap)
#[inline]
pub fn apply_length_prior(distance: f32, text_chars: usize) -> f32 {
    let ratio = (text_chars.max(1) as f32) / 160.0;
    let penalty = (0.14 * ratio.ln()).clamp(-0.06, 0.28);
    distance + penalty
}

/// Layer prior for ranking (2C, 2026-12-10).
///
/// Layer ids are the positions in `crate::LAYER_NAMES` (`src/lib.rs`):
/// 0 identity, 1 long_term, 6 reflections, 11 session. Identity and
/// long_term carry durable facts, reflections carry insights, session is
/// only the current conversation — so the prior lifts the fact layers
/// and pushes session down. Reflections were lifted too (1.05) until
/// 2026-12-14, when the weekly measurement showed long self-reflections
/// crowding short facts out of the top ranks on factual questions; an
/// insight layer must not outrank the fact layers on a fact question, so
/// reflections now sit slightly below neutral (0.95) — still reachable,
/// no longer advantaged. Associative is also pushed down (2026-12-11,
/// measured): its LINK atoms are derived pointers that quote the query
/// verbatim, so at neutral weight they took 4 of 8 top slots on
/// "mi az a Microscope Memory", including links to early test probes;
/// at 0.85 they take 2, the probe links drop out, and the other six
/// fixed probe queries rank identically. Every other layer is 1.0: the
/// prior must not invent an opinion about layers it has no evidence
/// for. An unknown id is also 1.0, never a penalty.
pub fn layer_weight(layer_id: u8) -> f32 {
    match crate::LAYER_NAMES
        .get(layer_id as usize)
        .copied()
        .unwrap_or("?")
    {
        "identity" => 1.15,
        "long_term" => 1.10,
        "reflections" => 0.95,
        "session" => 0.85,
        "associative" => 0.85,
        _ => 1.0,
    }
}

/// Apply the layer prior to a lower-is-better hybrid distance.
///
/// For a non-negative distance this is the plain `distance / weight`:
/// identity 1.15 cuts ~13%, session 0.85 adds ~18%. The hybrid distance
/// can go negative — the semantic term subtracts up to
/// `semantic_rank_gain` from a near-zero lexical/spatial base — and plain
/// division would invert the prior there (dividing -0.5 by 1.15 moves it
/// toward zero, i.e. makes the identity hit rank *worse*, and dividing a
/// negative session distance by 0.85 would make it rank *better*). So a
/// negative distance is multiplied instead: -0.5 * 1.15 = -0.575, still
/// better; -0.5 * 0.85 = -0.425, still worse. Both branches move the
/// distance in the intended direction, and with one weight for every hit
/// the transform is monotone, so a single-layer corpus ranks identically
/// with the prior on or off.
#[inline]
pub fn apply_layer_weight(distance: f32, layer_id: u8) -> f32 {
    let weight = layer_weight(layer_id);
    if distance >= 0.0 {
        distance / weight
    } else {
        distance * weight
    }
}

fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut previous_was_space = true;
    for ch in text.chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            out.push(ch);
            previous_was_space = false;
        } else if !previous_was_space {
            out.push(' ');
            previous_was_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn token_similarity(query: &str, text: &str) -> f32 {
    if query == text {
        return 1.0;
    }
    let common_prefix = query
        .chars()
        .zip(text.chars())
        .take_while(|(left, right)| left == right)
        .count();
    let shorter = query.chars().count().min(text.chars().count());
    if shorter >= 5 && common_prefix >= 5 {
        common_prefix as f32 / query.chars().count().max(text.chars().count()) as f32 * 0.72
    } else {
        0.0
    }
}

/// Okapi BM25 score of `text` for the query tokens (2026-12-25).
///
/// The lexical coverage score above answers "how much of the query is
/// present", normalised to [0, 1]; it cannot tell a rare exact code
/// (`0747KP`, a name, a number) from a common word, and it saturates.
/// BM25 is the missing channel every serious memory system runs beside
/// the vector channel: term frequency with saturation (k1 = 1.2),
/// document-length normalisation (b = 0.75), and IDF from the inverted
/// index, so a rare exact token outweighs many common ones. Exact token
/// match only — prefix similarity stays the coverage channel's job, so
/// the two lexical signals measure different things and can be fused by
/// rank (RRF) in `retrieval`.
///
/// `df` is the document frequency per query token (same order); a token
/// with df = 0 carries no evidence and contributes 0, matching
/// `TextIndex::idf_weights`. `n_docs` is the corpus size, `avgdl` the
/// mean document length in tokens. Returns 0.0 when nothing matches.
pub fn bm25_score(tokens: &[String], text: &str, df: &[usize], n_docs: usize, avgdl: f32) -> f32 {
    const K1: f32 = 1.2;
    const B: f32 = 0.75;
    if tokens.is_empty() || df.len() != tokens.len() || n_docs == 0 {
        return 0.0;
    }
    let lowercase = text.to_lowercase();
    let words: Vec<&str> = lowercase
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect();
    if words.is_empty() {
        return 0.0;
    }
    let dl = words.len() as f32;
    let avgdl = if avgdl.is_finite() && avgdl > 0.0 {
        avgdl
    } else {
        dl
    };
    let n = n_docs as f32;
    let mut score = 0.0f32;
    for (token, &doc_freq) in tokens.iter().zip(df.iter()) {
        if doc_freq == 0 {
            continue;
        }
        let tf = words.iter().filter(|w| **w == token.as_str()).count() as f32;
        if tf == 0.0 {
            continue;
        }
        let df = doc_freq.min(n_docs).max(1) as f32;
        let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
        let tf_norm = tf * (K1 + 1.0) / (tf + K1 * (1.0 - B + B * dl / avgdl));
        score += idf * tf_norm;
    }
    score
}

/// Token count of a text under the same split `bm25_score` uses, for
/// computing `avgdl` over a candidate set.
pub fn token_count(text: &str) -> usize {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The original `lexical_score`, kept verbatim as a reference oracle.
    ///
    /// The rewrite tokenises a block once instead of once per query token. That
    /// is only legitimate if it produces the same number, and "it obviously
    /// does" is exactly the kind of claim that should not be believed on a hot
    /// path that decides ranking, so the old formulation lives here and the new
    /// one is checked against it.
    fn lexical_score_reference(q: &RelevanceQuery, text: &str) -> f32 {
        if q.tokens.is_empty() {
            return 0.0;
        }
        let lowercase_text = text.to_lowercase();
        if lowercase_text.is_empty() {
            return 0.0;
        }
        let mut matched = 0.0f32;
        for query_token in &q.tokens {
            let best = lowercase_text
                .split(|ch: char| !ch.is_alphanumeric())
                .filter(|token| !token.is_empty())
                .map(|text_token| token_similarity(query_token, text_token))
                .fold(0.0f32, f32::max);
            matched += best;
        }
        let coverage = matched / q.tokens.len() as f32;
        let phrase =
            (!q.normalized.is_empty() && lowercase_text.contains(&q.normalized)) as u8 as f32;
        (coverage * 0.95 + phrase * 0.05).clamp(0.0, 1.0)
    }

    #[test]
    fn split_once_per_block_matches_the_per_token_split() {
        // Deliberately awkward inputs: empty text, text with no word characters
        // at all, repeated punctuation, accented characters, a query token that
        // appears twice, and a phrase that does and does not occur.
        let texts = [
            "",
            "   ",
            "!!! ??? ---",
            "the user has a cat named Bella",
            "Bella, bella, BELLA; the-user/has\ta\tcat",
            "visszakeresési minőség",
            "A visszakeresési-minőség mérhető.",
            "aBc DeF 123 x9  456",
            "rebuild rollback rollback rollback",
            "Transactional rebuild uses a rollback snapshot",
        ];
        let queries = [
            "",
            "cat",
            "the user has a cat named Bella",
            "rebuild rollback",
            "visszakeresési minőség",
            "123 x9",
            "a",
        ];
        for q in &queries {
            let query = RelevanceQuery::new(q);
            for t in &texts {
                let got = query.lexical_score(t);
                let want = lexical_score_reference(&query, t);
                assert!(
                    (got - want).abs() < 1e-6,
                    "query {q:?} text {t:?}: got {got}, reference {want}"
                );
            }
        }
    }

    #[test]
    fn complete_query_coverage_beats_partial_match() {
        let query = RelevanceQuery::new("transactional rebuild rollback");
        let complete = query.lexical_score("Transactional rebuild uses a rollback snapshot");
        let partial = query.lexical_score("Rebuild completed successfully");
        assert!(
            complete > partial + 0.4,
            "{complete} should dominate {partial}"
        );
    }

    #[test]
    fn unicode_and_punctuation_are_normalized() {
        let query = RelevanceQuery::new("visszakeresési minőség");
        assert!(query.lexical_score("A visszakeresési-minőség mérhető.") >= 0.95);
    }

    #[test]
    fn continuous_distance_does_not_collapse_keyword_matches() {
        let query = RelevanceQuery::new("octopus snapshot lifecycle");
        let complete = query.rank_distance("Octopus snapshot lifecycle is durable", 0.5, 0.4, 5);
        let partial = query.rank_distance("Octopus runtime", 0.01, 0.4, 5);
        assert!(complete < partial, "complete={complete}, partial={partial}");
        assert_ne!(complete, 0.0);
        assert_ne!(partial, 0.0);
    }

    #[test]
    fn boosts_preserve_existing_order() {
        assert!(apply_boost(0.2, 0.5) < apply_boost(0.4, 0.5));
    }

    #[test]
    fn every_boost_improves_rank_for_negative_distances_too() {
        // certXiv v3 referee (2026-12-23): the hybrid distance can go
        // negative (semantic term), and plain `distance / (1 + boost)`
        // then moves a boosted hit *toward* zero — the often-recalled
        // memory ranked worse, not better. Every boost path must move
        // the distance down (better) whatever its sign, and keep the
        // exact positive-distance formula existing measurements used.
        for d in [0.9f32, 0.0, -0.5, -2.0] {
            assert!(
                apply_boost(d, 0.5) <= d,
                "apply_boost({d}) must not worsen rank"
            );
            assert!(
                apply_confidence_boost(d, 100) <= d,
                "confidence boost({d}) must not worsen rank"
            );
            assert!(
                apply_access_boost(d, 5, 0.10) <= d,
                "access boost({d}) must not worsen rank"
            );
        }
        // Strict improvement away from zero, identity at zero / no boost.
        assert!(apply_boost(-0.5, 0.5) < -0.5);
        assert!(apply_confidence_boost(-0.5, 100) < -0.5);
        assert!(apply_access_boost(-0.5, 5, 0.10) < -0.5);
        assert_eq!(apply_boost(0.0, 0.5), 0.0);
        assert_eq!(apply_boost(-0.5, 0.0), -0.5);
        assert_eq!(apply_access_boost(-0.5, 0, 0.10), -0.5);
        // Positive distances keep the shipped formula bit-for-bit.
        assert_eq!(apply_boost(0.9, 0.5), 0.9 / 1.5);
        assert_eq!(apply_confidence_boost(0.9, 100), 0.9 / 1.1);
        assert!((apply_access_boost(0.9, 5, 0.10) - 0.9 / 1.10).abs() < 1e-6);
        // A uniform boost is monotone across the sign boundary, so a
        // corpus boosted uniformly keeps its order.
        let ordered = [-2.0f32, -0.5, 0.0, 0.2, 0.9];
        for pair in ordered.windows(2) {
            assert!(apply_boost(pair[0], 0.5) < apply_boost(pair[1], 0.5));
            assert!(apply_access_boost(pair[0], 5, 0.10) < apply_access_boost(pair[1], 5, 0.10));
        }
        // Predict/pattern path inherits the fix through apply_boost.
        use std::collections::{HashMap, HashSet};
        let cached: HashSet<u32> = [1].into_iter().collect();
        let pattern: HashMap<u32, f32> = [(2, 0.75)].into_iter().collect();
        let mut results = vec![(-0.5f32, 1usize, true), (-0.5, 2, true), (-0.5, 3, true)];
        apply_predict_pattern_boosts(&mut results, Some((&cached, 0.15)), &pattern, 2.0);
        assert!(
            results[0].0 < -0.5,
            "predict boost inverted: {}",
            results[0].0
        );
        assert!(
            results[1].0 < -0.5,
            "pattern boost inverted: {}",
            results[1].0
        );
        assert_eq!(results[2].0, -0.5);
    }

    #[test]
    fn predict_and_pattern_boosts_do_not_stack_on_the_same_block() {
        use std::collections::{HashMap, HashSet};
        // Block 1 is in both sets (same pattern evidence twice),
        // block 2 only predicted, block 3 only pattern-boosted,
        // block 4 in both but not a main result.
        let cached: HashSet<u32> = [1, 2, 4].into_iter().collect();
        let pattern: HashMap<u32, f32> = [(1, 0.75), (3, 0.75), (4, 0.75)].into_iter().collect();
        let mut results = vec![
            (0.9f32, 1usize, true),
            (0.9, 2, true),
            (0.9, 3, true),
            (0.9, 4, false),
            (0.9, 5, true),
        ];
        apply_predict_pattern_boosts(&mut results, Some((&cached, 0.15)), &pattern, 2.0);
        // Both: the larger single boost (0.75 * 2.0), not the product.
        assert!((results[0].0 - apply_boost(0.9, 1.5)).abs() < 1e-6);
        // Predict only / pattern only: unchanged single boosts.
        assert!((results[1].0 - apply_boost(0.9, 0.15)).abs() < 1e-6);
        assert!((results[2].0 - apply_boost(0.9, 1.5)).abs() < 1e-6);
        // Non-main and unboosted blocks are untouched.
        assert_eq!(results[3].0, 0.9);
        assert_eq!(results[4].0, 0.9);
    }

    #[test]
    fn access_boost_is_zero_at_zero_count_and_capped_at_ten_percent() {
        // 2B (2026-12-10): recall frequency must count, but never more
        // than 10%. Count 0 is the identity; count >= 5 is the full cap.
        assert_eq!(apply_access_boost(0.9, 0, 0.10), 0.9);
        let five = apply_access_boost(0.9, 5, 0.10);
        assert!(
            (five - 0.9 / 1.10).abs() < 1e-6,
            "count 5 must hit the cap: {five}"
        );
        let hundred = apply_access_boost(0.9, 100, 0.10);
        assert!(
            (hundred - five).abs() < 1e-6,
            "count 100 must not exceed the cap: {hundred} vs {five}"
        );
        // One recall is a small nudge, not a rescue: ~3.9% at cap 0.10.
        let one = apply_access_boost(0.9, 1, 0.10);
        assert!(one < 0.9 && one > five, "count 1: {one}");
        // A knob above 0.10 is clamped to 0.10, never more.
        assert_eq!(
            apply_access_boost(0.9, 5, 0.50),
            five,
            "max_boost above 0.10 must be clamped"
        );
        // The boost is monotone in count and preserves order.
        assert!(apply_access_boost(0.2, 3, 0.10) < apply_access_boost(0.4, 3, 0.10));
    }

    #[test]
    fn layer_weights_follow_layer_names_order() {
        // LAYER_NAMES (src/lib.rs): 0 identity, 1 long_term, 6 reflections,
        // 11 session. The test pins the mapping to the names, not the raw
        // ids, so a reorder of the layer list fails loudly here instead of
        // silently weighting the wrong layer.
        assert_eq!(layer_weight(crate::layer_to_id("identity")), 1.15);
        assert_eq!(layer_weight(crate::layer_to_id("long_term")), 1.10);
        assert_eq!(layer_weight(crate::layer_to_id("reflections")), 0.95);
        assert_eq!(layer_weight(crate::layer_to_id("session")), 0.85);
        assert_eq!(layer_weight(crate::layer_to_id("associative")), 0.85);
        for name in ["short_term", "emotional", "relational", "code"] {
            assert_eq!(
                layer_weight(crate::layer_to_id(name)),
                1.0,
                "{name} must stay neutral"
            );
        }
        assert_eq!(layer_weight(255), 1.0, "unknown id must stay neutral");
    }

    #[test]
    fn layer_weight_strengthens_identity_and_weakens_session() {
        // Positive distance: the suggested formula, distance / weight.
        assert!(
            (apply_layer_weight(0.9, crate::layer_to_id("identity")) - 0.9 / 1.15).abs() < 1e-6
        );
        assert!((apply_layer_weight(0.9, crate::layer_to_id("session")) - 0.9 / 0.85).abs() < 1e-6);
        // The order must move the intended way, not just the numbers.
        let d = 0.9f32;
        assert!(apply_layer_weight(d, crate::layer_to_id("identity")) < d);
        assert!(apply_layer_weight(d, crate::layer_to_id("session")) > d);
        assert_eq!(apply_layer_weight(d, crate::layer_to_id("code")), d);
        // Negative distance: plain division would invert the prior, so the
        // negative branch multiplies instead — identity still improves,
        // session still worsens.
        assert!(apply_layer_weight(-0.5, crate::layer_to_id("identity")) < -0.5);
        assert!(apply_layer_weight(-0.5, crate::layer_to_id("session")) > -0.5);
        assert_eq!(apply_layer_weight(0.0, crate::layer_to_id("identity")), 0.0);
        // A uniform weight is monotone, so a single-layer corpus ranks
        // identically with the prior on or off (the LongMemEval control):
        // weighting the sorted order must give the sorted weighted order.
        let ordered = [0.9f32, 0.5, -0.2, 0.1];
        let mut by_original: Vec<f32> = ordered
            .iter()
            .map(|&x| apply_layer_weight(x, crate::layer_to_id("long_term")))
            .collect();
        by_original.sort_by(|a, b| a.total_cmp(b));
        let mut original_sorted = ordered;
        original_sorted.sort_by(|a, b| a.total_cmp(b));
        let by_sorted: Vec<f32> = original_sorted
            .iter()
            .map(|&x| apply_layer_weight(x, crate::layer_to_id("long_term")))
            .collect();
        assert_eq!(by_original, by_sorted);
    }

    #[test]
    fn length_prior_rewards_short_facts_and_caps_both_ways() {
        // 2026-12-14: long reflections outranked short facts on factual
        // questions. The prior must move a short fact ahead of an
        // otherwise-equal long reflection, stay neutral at the reference
        // length, and never grow unbounded in either direction.
        let d = 0.5f32;
        assert!(apply_length_prior(d, 40) < d, "short fact must improve");
        assert!((apply_length_prior(d, 160) - d).abs() < 1e-6);
        assert!(apply_length_prior(d, 900) > d + 0.2);
        assert!(
            (apply_length_prior(d, 1) - (d - 0.06)).abs() < 1e-6,
            "bonus capped"
        );
        assert!(
            (apply_length_prior(d, 100_000) - (d + 0.28)).abs() < 1e-6,
            "penalty capped"
        );
        // Monotone in length, and additive so negative hybrid distances
        // (semantic term) keep the intended direction.
        assert!(apply_length_prior(-0.5, 40) < -0.5);
        assert!(apply_length_prior(-0.5, 900) > -0.5);
        let lens = [10usize, 40, 160, 400, 900, 4000];
        for pair in lens.windows(2) {
            assert!(apply_length_prior(d, pair[0]) <= apply_length_prior(d, pair[1]));
        }
    }

    #[test]
    fn uniform_weights_reproduce_the_unweighted_score() {
        // The IDF path is only allowed to change the score when the weights
        // actually differ.  With uniform weights the weighted score must be
        // bit-for-bit the unweighted one, otherwise "IDF off" stops being a
        // control and the A/B comparison measures the rewrite, not the idea.
        let texts = [
            "the user has a cat named Bella",
            "transactional rebuild uses a rollback snapshot",
            "unrelated gardening tools",
            "",
        ];
        let queries = [
            "cat",
            "rebuild rollback",
            "the user cat named bella",
            "gardening",
        ];
        for q in &queries {
            let query = RelevanceQuery::new(q);
            let uniform = vec![1.0f32; query.tokens.len()];
            for t in &texts {
                let weighted = query.lexical_score_weighted(t, &uniform);
                let plain = query.lexical_score(t);
                assert_eq!(
                    weighted, plain,
                    "query {q:?} text {t:?}: weighted {weighted} != unweighted {plain}"
                );
            }
        }
    }

    #[test]
    fn a_zero_weight_token_contributes_nothing() {
        // A token that does not occur in the corpus carries no evidence, so it
        // must not enter the coverage denominator either.  If it did, the
        // coverage of every block would be divided by a larger number and the
        // lexical signal would flatten towards the spatial/temporal terms.
        //
        // The reference is the same query with the absent token *removed*, not
        // the uniform weights: a uniform weight is the claim that the absent
        // token carries evidence, and it must still dilute the coverage.
        // "catalogue" matches the corpus word "catalog" through the 5-character
        // prefix rule, but it is not a substring of the text, so the phrase
        // bonus is 0 in both variants and the comparison stays exact.
        let text = "the user has a catalog named Bella";
        let query = RelevanceQuery::new("catalogue gardening");
        let zero_weighted = query.lexical_score_weighted(text, &[1.0, 0.0]);
        let short = RelevanceQuery::new("catalogue");
        let short_score = short.lexical_score_weighted(text, &[1.0]);
        assert!(
            (zero_weighted - short_score).abs() < 1e-6,
            "a zero-weight token changed the score: {zero_weighted} vs {short_score}"
        );
        // Uniform weights do dilute the coverage: the absent token takes a
        // share of the denominator and lowers the score.
        let uniform = query.lexical_score_weighted(text, &[1.0, 1.0]);
        assert!(
            uniform < zero_weighted,
            "uniform weights must dilute the coverage: {uniform} vs {zero_weighted}"
        );
    }

    #[test]
    fn two_character_tokens_are_dropped_by_character_count() {
        // "aő" is 2 characters but 3 bytes in UTF-8.  A byte-length filter let
        // it through; it can never match a corpus word and used to take a
        // large share of the IDF denominator on Hungarian queries.
        let query = RelevanceQuery::new("aő memória");
        assert!(
            !query.tokens().iter().any(|t| t == "aő"),
            "two-character token survived: {:?}",
            query.tokens()
        );
        assert!(query.tokens().iter().any(|t| t == "memória"));
    }
}

/// Build the block set that recall ranks, from the two independent candidate
/// sources.
///
/// The inverted text index and the embedding index each produce a partial view:
/// tokens for one, nearest neighbours for the other. Neither is a gate on the
/// other. An earlier CLI implementation walked the depth ranges and *skipped*
/// any block absent from the lexical candidate list, which silently discarded
/// every vector hit that was not also a lexical hit -- and returned nothing at
/// all when the lexical list came back empty, i.e. for exactly the paraphrases
/// the embedding path is meant to answer.
///
/// Returns a sorted, deduplicated list; out-of-range ids are dropped so a stale
/// or corrupt index cannot cause an out-of-bounds read.
pub fn merge_candidates(
    lexical: impl IntoIterator<Item = u32>,
    semantic: impl IntoIterator<Item = usize>,
    block_count: usize,
) -> Vec<usize> {
    let mut out: Vec<usize> = lexical
        .into_iter()
        .map(|c| c as usize)
        .chain(semantic)
        .filter(|&i| i < block_count)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(test)]
mod candidate_tests {
    use super::merge_candidates;

    #[test]
    fn semantic_candidates_survive_without_any_lexical_overlap() {
        // The regression: a paraphrase sharing no token with the target block.
        // The lexical index contributes nothing; the vector hit must still rank.
        let merged = merge_candidates(Vec::<u32>::new(), [7usize], 16);
        assert_eq!(merged, vec![7]);
    }

    #[test]
    fn lexical_and_semantic_are_unioned_and_deduplicated() {
        let merged = merge_candidates([3u32, 1, 9], [9usize, 4, 1], 16);
        assert_eq!(merged, vec![1, 3, 4, 9]);
    }

    #[test]
    fn out_of_range_ids_are_dropped() {
        // A corrupt or stale index must not produce an out-of-bounds access.
        let merged = merge_candidates([2u32, 99], [50usize, 2], 16);
        assert_eq!(merged, vec![2]);
    }

    #[test]
    fn empty_sources_yield_no_candidates() {
        assert!(merge_candidates(Vec::<u32>::new(), Vec::<usize>::new(), 16).is_empty());
    }
}

#[cfg(test)]
mod bm25_tests {
    use super::{bm25_score, RelevanceQuery};

    fn tokens(q: &str) -> Vec<String> {
        RelevanceQuery::new(q).tokens().to_vec()
    }

    #[test]
    fn rare_exact_code_outweighs_common_words() {
        // Frozen synthetic lexical set (2026-12-25): the answer block
        // carries one rare exact code; distractors carry the common query
        // words. Coverage alone ranks distractors first or tied; BM25
        // must put the code block first.
        let q = tokens("laptop cover 0747kp ordered");
        // df: laptop/cover/ordered common, 0747kp in exactly one doc.
        let df = vec![400usize, 380, 1, 300];
        let n = 1000usize;
        let answer = "Dell LCD back cover part 0747KP received from Allegro";
        let distractor = "laptop cover ordered laptop cover ordered for the laptop";
        let a = bm25_score(&q, answer, &df, n, 12.0);
        let d = bm25_score(&q, distractor, &df, n, 12.0);
        assert!(a > d, "BM25 answer {a} must beat distractor {d}");
        assert!(a > 0.0 && d > 0.0);
    }

    #[test]
    fn absent_token_and_no_match_score_zero() {
        let q = tokens("zebra quokka");
        assert_eq!(bm25_score(&q, "zebra crossing", &[0, 0], 100, 10.0), 0.0);
        assert_eq!(
            bm25_score(&q, "nothing relevant here", &[5, 5], 100, 10.0),
            0.0
        );
        assert_eq!(bm25_score(&[], "zebra", &[], 100, 10.0), 0.0);
    }

    #[test]
    fn length_normalisation_prefers_the_dense_fact() {
        // Same single match: the short fact beats the long reflection
        // that mentions the term once in passing (BM25 b term).
        let q = tokens("residence rem");
        let df = vec![50usize, 2];
        let short = "residence: Rem village";
        let long = format!("residence thoughts {} rem", "filler ".repeat(200));
        let s = bm25_score(&q, short, &df, 1000, 40.0);
        let l = bm25_score(&q, &long, &df, 1000, 40.0);
        assert!(s > l, "dense fact {s} must beat long mention {l}");
    }

    #[test]
    fn frozen_lexical_measurement_bm25_top1() {
        // 20 frozen queries, each with one answer carrying a rare exact
        // token and 9 distractors carrying only common words. BM25-alone
        // top-1 must be 20/20; coverage-alone is measured for disclosure
        // and printed, not asserted (it is the known-weak baseline).
        let mut bm25_top1 = 0usize;
        let mut coverage_top1 = 0usize;
        for i in 0..20usize {
            let code = format!("code{i:04}x");
            let query = format!("memory recall {code} question");
            let q = RelevanceQuery::new(&query);
            let toks = q.tokens().to_vec();
            let df: Vec<usize> = toks
                .iter()
                .map(|t| if *t == code { 1 } else { 500 })
                .collect();
            let answer = format!("the stored fact carries {code} exactly");
            let mut docs: Vec<String> = (0..9)
                .map(|j| {
                    format!("memory recall question memory recall question variant {j} memory")
                })
                .collect();
            docs.push(answer);
            let bm25_best = docs
                .iter()
                .enumerate()
                .max_by(|a, b| {
                    bm25_score(&toks, a.1, &df, 1000, 12.0)
                        .total_cmp(&bm25_score(&toks, b.1, &df, 1000, 12.0))
                })
                .map(|(pos, _)| pos);
            if bm25_best == Some(9) {
                bm25_top1 += 1;
            }
            let cov_best = docs
                .iter()
                .enumerate()
                .max_by(|a, b| q.lexical_score(a.1).total_cmp(&q.lexical_score(b.1)))
                .map(|(pos, _)| pos);
            if cov_best == Some(9) {
                coverage_top1 += 1;
            }
        }
        eprintln!("frozen lexical: BM25 top1 {bm25_top1}/20, coverage top1 {coverage_top1}/20");
        assert_eq!(bm25_top1, 20, "BM25 must find every rare-code answer");
    }
}
