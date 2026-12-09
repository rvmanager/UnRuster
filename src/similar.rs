//! `similar` — bodies that share most of their code without sharing a shape.
//!
//! `clones` reports bodies that are identical after renaming locals and
//! `near-clones` those of one *skeleton* that differ in a couple of leaves.
//! Both go quiet the moment a copy gains or loses a statement: one inserted
//! `log` line changes the skeleton, and the pair is invisible to both. This
//! check measures overlap instead of identity, which is the Type-3 clone of
//! the literature — a copy that has been edited, not merely renamed.
//!
//! # How
//!
//! Each body becomes its canonical token stream ([`BodyFact::tokens`]: locals
//! alpha-renamed, everything else verbatim) and then the set of its
//! [`SHINGLE`]-token windows. Two bodies' similarity is the Jaccard index of
//! those sets — shared windows over all windows — computed exactly for every
//! reported pair, so the score in a row is a measurement, not an estimate.
//!
//! What would be quadratic is *finding* the pairs. A MinHash signature of
//! [`HASHES`] values summarises each set so that two signatures agree in a
//! position with probability equal to the sets' Jaccard index, and banding the
//! signature ([`BANDS`] bands of [`ROWS`]) puts two bodies in a common bucket
//! with high probability when they are similar and low probability when they
//! are not. Only bucket-mates are compared. At the default threshold of 0.70 a
//! pair is missed with probability about 1 in 7,000; at 0.50, 1 in 20.
//!
//! Everything is seeded and hashed deterministically (no `RandomState`), so a
//! run on the same tree gives the same rows — the property an embeddings
//! service could not offer.
//!
//! # Precision
//!
//! The score is EXACT; what it means is a lead. Shared windows say two bodies
//! do much the same thing to the same APIs, not that they can be one
//! function. Advisory, never gates. Pairs `clones` or `near-clones` already
//! report are left to them.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::concepts::jaccard;
use crate::context::{AnalysisCtx, Counts};
use crate::emit::{row, site};
use crate::facts::BodyFact;
use crate::near_clones::{family_sizes, spanning_pairs};

/// Tokens per shingle. Punctuation is most of a Rust token stream, so short
/// windows (`) ; let _0 =`) are shared by every body there is; five is the
/// shortest that still has to contain a name or a literal to be distinctive.
pub const SHINGLE: usize = 5;

/// MinHash signature length.
const HASHES: usize = 128;
/// Signature bands, and rows per band: `BANDS * ROWS == HASHES`. Four rows
/// put the banding's 50%-candidate point near a Jaccard index of 0.42, well
/// below any useful threshold, so misses are rare where rows are reported.
const BANDS: usize = 32;
const ROWS: usize = 4;

/// A band bucket with more members than this is boilerplate the language
/// imposes (thirty `impl Display` bodies), not copy-paste; it is counted and
/// not expanded, as `near-clones` does with its shape buckets.
const MAX_BUCKET: usize = 40;

pub const DEFAULT_MIN_TOKENS: usize = 24;
pub const DEFAULT_THRESHOLD: f64 = 0.70;

pub struct Opts {
    pub min_tokens: usize,
    /// Smallest Jaccard index reported.
    pub threshold: f64,
}

/// SplitMix64's finalizer: a fixed, well-mixed 64-bit permutation.
fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// FNV-1a over a token's bytes: stable across runs and platforms.
fn token_hash(t: &str) -> u64 {
    t.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The hashes of a body's [`SHINGLE`]-token windows.
fn shingles(b: &BodyFact) -> BTreeSet<u64> {
    let toks: Vec<u64> = b.tokens().into_iter().map(token_hash).collect();
    toks.windows(SHINGLE)
        .map(|w| w.iter().fold(0u64, |h, &t| mix(h.rotate_left(17) ^ t)))
        .collect()
}

/// The MinHash signature of one shingle set: for each of [`HASHES`] seeded
/// permutations, the smallest permuted value.
fn signature(set: &BTreeSet<u64>) -> [u64; HASHES] {
    let mut sig = [u64::MAX; HASHES];
    for &x in set {
        for (k, slot) in sig.iter_mut().enumerate() {
            let v = mix(x ^ mix(k as u64 + 1));
            if v < *slot {
                *slot = v;
            }
        }
    }
    sig
}

/// Is this pair already a `clones` or `near-clones` row? Identical canonical
/// forms are `clones`; one skeleton with few differing leaves is
/// `near-clones`. Those checks say more about such a pair than an overlap
/// score can.
fn owned_elsewhere(a: &BodyFact, b: &BodyFact) -> bool {
    if a.skeleton != b.skeleton || a.leaves.len() != b.leaves.len() {
        return false;
    }
    let diffs = a
        .leaves
        .iter()
        .zip(&b.leaves)
        .filter(|(x, y)| x != y)
        .count();
    diffs <= crate::near_clones::DEFAULT_MAX_DIFF
}

/// One body inside the other (a nested fn): its tokens are the outer body's
/// tokens, so the overlap says nothing about duplication.
fn nested(a: &BodyFact, b: &BodyFact) -> bool {
    a.file == b.file
        && ((a.line <= b.line && b.end <= a.end) || (b.line <= a.line && a.end <= b.end))
}

struct Pair<'a> {
    a: &'a BodyFact,
    b: &'a BodyFact,
    sim: f64,
    family: usize,
    label: String,
}

impl Pair<'_> {
    /// Both halves implement a trait method: N types implementing one trait
    /// look alike because the trait said so (the `near-clones` demotion).
    fn dictated(&self) -> bool {
        self.a.in_trait_impl && self.b.in_trait_impl
    }
}

/// Candidate pairs from the bands: indices `(i, j)` with `i < j` that share at
/// least one bucket. Returns them and how many over-full buckets were skipped.
fn candidates(sigs: &[[u64; HASHES]]) -> (Vec<(usize, usize)>, usize) {
    let mut seen: HashSet<(usize, usize)> = HashSet::new();
    let mut skipped = 0;
    for band in 0..BANDS {
        let mut buckets: HashMap<u64, Vec<usize>> = HashMap::new();
        for (i, sig) in sigs.iter().enumerate() {
            let key = sig[band * ROWS..(band + 1) * ROWS]
                .iter()
                .fold(mix(band as u64), |h, &v| mix(h ^ v));
            buckets.entry(key).or_default().push(i);
        }
        for members in buckets.values().filter(|m| m.len() > 1) {
            if members.len() > MAX_BUCKET {
                skipped += 1;
                continue;
            }
            for (x, &i) in members.iter().enumerate() {
                for &j in &members[x + 1..] {
                    seen.insert((i.min(j), i.max(j)));
                }
            }
        }
    }
    let mut out: Vec<(usize, usize)> = seen.into_iter().collect();
    out.sort_unstable();
    (out, skipped)
}

pub fn run(ctx: &AnalysisCtx, opts: &Opts) -> anyhow::Result<Counts> {
    let bodies: Vec<&BodyFact> = ctx
        .corpus
        .bodies
        .iter()
        .filter(|b| b.tokens >= opts.min_tokens)
        .collect();
    let sets: Vec<BTreeSet<u64>> = bodies.iter().map(|b| shingles(b)).collect();
    let sigs: Vec<[u64; HASHES]> = sets.iter().map(signature).collect();
    let (cands, skipped) = candidates(&sigs);

    let generated = ctx.generated_files();
    let mut edges: Vec<(usize, usize, usize)> = Vec::new();
    let mut sims: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    for &(i, j) in &cands {
        let (a, b) = (bodies[i], bodies[j]);
        if owned_elsewhere(a, b)
            || nested(a, b)
            || (generated.contains(&a.file) && generated.contains(&b.file))
        {
            continue;
        }
        let sim = jaccard(&sets[i], &sets[j]);
        if sim < opts.threshold {
            continue;
        }
        // Kruskal takes the cheapest edge first: the most similar pair.
        edges.push((((1.0 - sim) * 1_000_000.0) as usize, i, j));
        sims.insert((i, j), sim);
    }
    // A family of mutually similar bodies is n − 1 rows, not n·(n − 1)/2.
    let spanning = spanning_pairs(edges, bodies.len());
    let sizes = family_sizes(&spanning, bodies.len());
    let mut pairs: Vec<Pair> = spanning
        .iter()
        .map(|&(i, j)| {
            let (i, j) = (i.min(j), i.max(j));
            let (a, b) = if (bodies[i].file.as_str(), bodies[i].line)
                <= (bodies[j].file.as_str(), bodies[j].line)
            {
                (bodies[i], bodies[j])
            } else {
                (bodies[j], bodies[i])
            };
            let label = if a.name == b.name {
                a.name.clone()
            } else {
                format!("{}/{}", a.name, b.name)
            };
            Pair {
                a,
                b,
                sim: sims.get(&(i, j)).copied().unwrap_or(0.0),
                family: sizes[i],
                label,
            }
        })
        .collect();

    if ctx.changed.is_some() {
        pairs.retain(|p| ctx.in_scope(&p.a.file) || ctx.in_scope(&p.b.file));
    }
    let waived = ctx.retain_unsuppressed_multi(
        "similar",
        &mut pairs,
        |p| {
            vec![
                crate::suppress::Site::keyed(p.a.file.as_str(), p.a.line, &p.label),
                crate::suppress::Site::keyed(p.b.file.as_str(), p.b.line, &p.label),
            ]
        },
        |_| false,
    );
    // Most similar first; among equals, a free pair before a trait-dictated
    // one, then the bigger body.
    pairs.sort_by(|x, y| {
        y.sim
            .total_cmp(&x.sim)
            .then_with(|| x.dictated().cmp(&y.dictated()))
            .then_with(|| y.a.tokens.cmp(&x.a.tokens))
            .then_with(|| x.a.file.cmp(&y.a.file))
            .then_with(|| x.a.line.cmp(&y.a.line))
    });

    if !ctx.summary {
        let today = crate::suppress::Date::today();
        for p in &pairs {
            row!(
                ctx.out,
                "what" => p.label.clone(),
                "similarity" => format!("{:.2}", p.sim),
                "family" => p.family.to_string(),
                "tokens" => p.a.tokens.to_string(),
                "vs_tokens" => p.b.tokens.to_string(),
                "at" => site(&p.a.file, p.a.line),
                "fn" => p.a.qpath.clone(),
                "vs_at" => site(&p.b.file, p.b.line),
                "vs" => p.b.qpath.clone(),
                "via" => if p.dictated() { "trait-impl" } else { "free" },
            );
            ctx.suggest("similar", Some(&p.label), today, (&p.a.file, p.a.line));
        }
        if skipped > 0 {
            ctx.out.row_note(&format!(
                "(note: {skipped} signature bucket(s) larger than {MAX_BUCKET} bodies were not \
                 expanded — a shape that many bodies share is imposed by the language or a macro)"
            ));
        }
    }

    ctx.out.summary(&format!(
        "({} similar pair(s) at Jaccard >= {:.2} over {}-token shingles; {} bod(ies) scanned, \
         {} candidate pair(s) compared; min_tokens={}; pairs `clones` and `near-clones` own are \
         left to them; advisory, never gates{}; explain: replication)",
        pairs.len(),
        opts.threshold,
        SHINGLE,
        bodies.len(),
        cands.len(),
        opts.min_tokens,
        ctx.waived_note(waived)
    ));
    Ok(Counts {
        total: pairs.len(),
        gating: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Signature agreement estimates the Jaccard index: that is the whole
    /// contract MinHash makes, and banding relies on it. 500 shared of 1,500
    /// is 1/3; 128 hashes put the estimate within ±0.15 with overwhelming
    /// probability, and the hashes are fixed, so the test is deterministic.
    #[test]
    fn signature_agreement_estimates_jaccard() {
        let a: BTreeSet<u64> = (0..1000).map(mix).collect();
        let b: BTreeSet<u64> = (500..1500).map(mix).collect();
        let (sa, sb) = (signature(&a), signature(&b));
        let agree = sa.iter().zip(&sb).filter(|(x, y)| x == y).count() as f64 / HASHES as f64;
        let exact = jaccard(&a, &b);
        assert!((exact - 1.0 / 3.0).abs() < 1e-9, "exact {exact}");
        assert!((agree - exact).abs() < 0.15, "estimate {agree} vs {exact}");
    }

    /// The point of hashing by hand: the same input gives the same signature
    /// in every run and on every platform.
    #[test]
    fn hashing_is_deterministic() {
        assert_eq!(token_hash("parse_id"), token_hash("parse_id"));
        assert_ne!(token_hash("parse_id"), token_hash("parse_ident"));
        let s: BTreeSet<u64> = [1, 2, 3].into_iter().collect();
        assert_eq!(signature(&s), signature(&s));
    }
}
