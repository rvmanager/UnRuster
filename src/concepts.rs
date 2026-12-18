//! `concepts` — the same idea declared more than once, on the **noun** axis.
//!
//! # The gap this fills
//!
//! Every other duplication check here works on what code *does*: `clones`
//! compares bodies, `divergence` compares dispatch, `config-drift` compares
//! literals, `builder-drift` compares call chains. Nothing compared what data
//! *is*. So a codebase could carry `UserId(u64)`, `AccountId(u64)` and
//! `OwnerId(u64)` — three spellings of one concept, three sets of conversions,
//! three chances to drift — and the battery reported nothing, because no two
//! bodies were alike and no dispatch site disagreed.
//!
//! That shape is the commonest form of concept drift in Rust specifically,
//! because the language makes minting a new type free and gives the compiler no
//! way to notice that one already means the same thing.
//!
//! # Five views, one thesis
//!
//! | kind           | what groups                                   | precision |
//! |----------------|-----------------------------------------------|-----------|
//! | `newtype`      | newtypes/aliases over one inner type, cognate names | EXACT |
//! | `struct-shape` | named structs with the same field-type multiset | EXACT   |
//! | `enum-shape`   | enums whose variant names largely coincide     | APPROXIMATE |
//! | `signature`    | cognate fns with identical parameter and return types | APPROXIMATE |
//! | `doc`          | items whose doc comments say the same sentence | EXACT |
//!
//! # Why a shared *name word* is required, and not merely a shared shape
//!
//! The first cut of `newtype` grouped by inner type alone. On a real tree that
//! reported "31 newtypes over `String`", which is a fact about Rust, not about
//! the codebase, and no reader could act on it. Requiring the members to share
//! a word of their names — `UserId`/`OrderId` share `Id`, `Meters`/`Celsius`
//! share nothing — turns the same scan into a list of concepts somebody
//! actually duplicated. The same rule carries `signature`, for the same reason:
//! `(&str) -> Result<T>` is every parser in the tree, and `parse_user` beside
//! `parse_account` is two of them.
//!
//! # Precision
//!
//! A shape match is a **candidate**, never a proof. Types are compared as they
//! are spelled ([`crate::facts`] does no resolution), and two structs with
//! identical fields can still be two concepts — `Point` and `Size` are both
//! `{x: f64, y: f64}` in shape and neither is the other. Which is what the
//! waiver is for.

use std::collections::{BTreeMap, BTreeSet};

use crate::context::{AnalysisCtx, Counts};
use crate::corpus::Corpus;
use crate::emit::{row, site};
use crate::facts::{ItemFact, Shape};

/// The score at or above which a cluster is a gating `audit` finding.
///
/// Set so the gate admits "three or more cognate declarations of one shape,
/// spread across modules, exported" — the class where the fix is a single
/// canonical definition and it deletes the other findings rather than moving
/// them. A cognate *pair* inside one module lands below it and stays advisory,
/// on the same reasoning `clones` gives for not gating on pairs: two is how a
/// deliberate boundary looks, and gating on two puts the whole list in the gate.
pub const GATING_SCORE: f64 = 0.70;

/// Clusters below this are dropped outright. Everything above it is at least
/// worth one line of a reader's attention.
pub const DEFAULT_MIN_SCORE: f64 = 0.35;

/// How alike two variant-name sets must be before two enums are called the same
/// concept. Two thirds: `{Idle,Busy,Failed}` against `{Idle,Busy,Failed,Done}`
/// clears it (0.75), `{Idle,Busy}` against `{Read,Write}` does not (0.0).
const ENUM_JACCARD: f64 = 0.6;

/// Fewest words a doc comment must have before repeating it means anything.
/// "The name." is not a duplicated concept, it is English.
const DOC_MIN_WORDS: usize = 6;

/// Words that name a *language or library* concept rather than a domain one,
/// and so cannot be the thing two functions duplicated.
///
/// This list applies to the `signature` view only, and it exists because of
/// what the first run over this codebase produced: thirteen `as_str` methods
/// clustered on the word `str`, four `run` functions on `run`, four `build`
/// on `build`. Every one is a true observation about Rust's conventions and
/// none is a duplicated concept — `as_str` on thirteen enums is thirteen
/// different mappings that happen to share a name their authors did not choose
/// freely.
///
/// It deliberately does **not** apply to `newtype`, `struct-shape` or
/// `enum-shape`, where a shared word like `id` or `key` usually *is* the
/// concept. A stoplist that fired everywhere would suppress this module's
/// headline finding.
const GENERIC_API_WORDS: &[&str] = &[
    "and", "as", "at", "build", "by", "default", "err", "fmt", "for", "from", "get", "has", "in",
    "inner", "into", "is", "item", "iter", "key", "len", "map", "new", "next", "not", "of", "ok",
    "on", "opt", "option", "or", "out", "res", "result", "run", "set", "split", "str", "string",
    "strip", "the", "to", "trim", "try", "value", "vec", "visit", "with",
];

// ──────────────────────────────────────────────────────────────────────────
// Names

/// Lowercased words of an identifier, splitting `CamelCase`, `snake_case` and
/// `SCREAMING_CASE` alike. `UserId` → `["user", "id"]`.
///
/// One-character fragments are dropped: `T`, `x` and the `s` of `Ids` carry no
/// concept, and admitting them makes every name cognate with every other.
pub fn words_of(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for c in name.chars() {
        if c == '_' || c == '-' {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        // A lower→upper transition is a word boundary (`userId`), an
        // upper→upper one is not (`HTTPServer` stays whole rather than
        // shattering into eight letters).
        if c.is_uppercase() && prev_lower && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        prev_lower = c.is_lowercase() || c.is_numeric();
        cur.push(c.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out.retain(|w| w.chars().count() > 1);
    out
}

/// Words two names share, filtered as the `signature` view filters them.
///
/// Exposed because [`crate::gate`] asks the same question one candidate at a
/// time, and two implementations of "do these two names mean the same thing"
/// would drift — which is the defect this whole module reports about other
/// codebases.
pub fn cognate_words(a: &str, b: &str, drop_generic: bool) -> Vec<String> {
    let bw: BTreeSet<String> = words_of(b).into_iter().collect();
    words_of(a)
        .into_iter()
        .filter(|w| bw.contains(w))
        .filter(|w| !(drop_generic && GENERIC_API_WORDS.contains(&w.as_str())))
        .collect()
}

/// Is this word Rust API vocabulary rather than a domain concept?
///
/// Shared with [`crate::validation`], which forms sibling cohorts the same way
/// and hit the same wall: a `run`/`run_handling` cohort is not two functions
/// that should agree about validating their inputs, it is one entry point and
/// one variant of it.
pub fn is_generic_api_word(w: &str) -> bool {
    GENERIC_API_WORDS.contains(&w)
}

/// Words shared by every name in `names`, best-first by length — the longest
/// shared word is the most specific thing the group has in common.
fn shared_words(names: &[&str]) -> Vec<String> {
    let mut it = names
        .iter()
        .map(|n| words_of(n).into_iter().collect::<BTreeSet<String>>());
    let Some(mut acc) = it.next() else {
        return Vec::new();
    };
    for s in it {
        acc = acc.intersection(&s).cloned().collect();
    }
    let mut v: Vec<String> = acc.into_iter().collect();
    v.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    v
}

/// Do every one of these names end with `word` (a suffix cohort like
/// `UserId`/`OrderId`), or every one begin with it?
///
/// A cohort that agrees on *where* the shared word sits is a naming convention
/// somebody followed on purpose, which is much stronger evidence of one concept
/// than the word merely occurring somewhere in each name.
fn positional_cohort(names: &[&str], word: &str) -> bool {
    let all = |f: fn(&[String], &str) -> bool| {
        names.iter().all(|n| {
            let w = words_of(n);
            !w.is_empty() && f(&w, word)
        })
    };
    all(|w, x| w.last().map(String::as_str) == Some(x))
        || all(|w, x| w.first().map(String::as_str) == Some(x))
}

/// |A ∩ B| / |A ∪ B| over two sets: name sets here, shingle-hash sets in
/// [`crate::similar`].
pub(crate) fn jaccard<T: Ord>(a: &BTreeSet<T>, b: &BTreeSet<T>) -> f64 {
    let inter = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    if union == 0.0 {
        0.0
    } else {
        inter / union
    }
}

// ──────────────────────────────────────────────────────────────────────────
// Clusters

/// Cluster size at which "many declarations of one shape" stops meaning
/// *duplicated* and starts meaning *a family*.
///
/// Measured, and the separation is clean. On a 4856-item codebase the check
/// gated seven noun-shape clusters. The three the reader acted on — two
/// parameter structs declared twice and a five-field `TransformParams` — had
/// **2, 2 and 4** members. The four that were noise had **6, 7, 8 and 12**:
/// `{CpRef, CpRef}` on six constraint kinds, `{CpRef×4, bool}` on seven,
/// `{Document, NodeId×3}` on twelve test fixtures, `(Vec<NodeId>)` on eight
/// command structs. The reader's own word for them was "inherent taxonomy".
///
/// The mechanism: two declarations of one shape is somebody who did not know
/// the first existed. Twelve is a family whose members are *meant* to be
/// parallel — a variant per constraint kind, a fixture per test — and
/// collapsing it would delete the distinctions it exists to draw. The score's
/// count term ramps the other way, on the reasonable-sounding but wrong premise
/// that more copies is worse; past this point more copies is *evidence of a
/// taxonomy*.
const TAXONOMY_SIZE: usize = 6;

/// Tree-wide population of a *shape* past which a cluster of it is a family,
/// however small the cluster is. A shape is a signature for fns and an inner
/// type for newtypes — both are grouped whole and then split by name word,
/// which is the step that hides the population from every other guard.
///
/// [`TAXONOMY_SIZE`] cannot reach this case and says so: `cognate_partition`
/// splits a large signature family into word groups *first*, so the clusters
/// that reach the score are small by construction no matter how common the
/// signature is. [`signature_rarity`] measures the population correctly and
/// then enters the score as `0.15 * (0.4 * rarity)` — 0.0004 at a population of
/// 139, against a 0.28 floor. Both guards are looking at the right thing and
/// neither can move the answer.
///
/// A spec-per-topic engine is the shape that proved it: 139 `pub fn <topic>()
/// -> Spec`, one per module, named on a convention. Every term the score has
/// for "somebody designed this interface twice" is maximised by a table that
/// is merely well organised — all `pub` (1.0), four modules (1.0), positional
/// (1.0) — and five clusters gated at 0.72–0.83 against a 0.70 gate. All five
/// were false positives and all five cost a hand-written waiver.
///
/// Twelve, because the measured ends bracket it and nothing sits between them:
/// the false positives this check has recorded are signatures worn by *dozens*
/// of functions (`() -> bool` with *active*, `() -> usize` with *count*,
/// `() -> &str` with *label*, and now `() -> Spec` × 139), while the true
/// positive it must keep is `(AabbHandle, Rect, egui::Pos2) -> bool` on
/// *three*. It is also `TAXONOMY_SIZE * 2`, which keeps one idea in this file
/// rather than two.
///
/// Demotion, not exclusion, like its siblings: -0.25 puts the 0.83 cluster at
/// 0.58, under the gate and still listed. A table is where a new member gets
/// added and where a drifted one would show.
const SHAPE_FAMILY: usize = TAXONOMY_SIZE * 2;

/// Tree-wide population of a fn *name word* past which a signature cluster
/// formed on it is a family. A project that names every builder of a host
/// command `<what>_cmd` has a hundred of them, split by signature into
/// clusters of 45, 18, 11, 7 … and 4: the large ones were `via taxonomy`, and
/// four unrelated builders sharing `(&str, &[String]) -> String` gated at
/// 0.84 (FIELD_REPORTS 2026-12-08 #66). Splitting a convention by signature
/// makes its small signatures look like duplicates. Twice [`SHAPE_FAMILY`]: a
/// name word is a weaker grouping than a whole signature, so it takes more
/// fns to say "convention".
const WORD_FAMILY: usize = SHAPE_FAMILY * 2;

/// The highest score a demoted family can reach: under [`GATING_SCORE`], so a
/// cluster the tool itself calls a family is listed and never gates.
const TAXONOMY_CEILING: f64 = 0.65;

/// One reported group: N declarations the tool believes name one concept.
struct Cluster<'a> {
    kind: &'static str,
    /// Short identity, also the waiver key. Free of spaces so it is typeable
    /// inside `ok(concepts/<key>)` without quoting.
    label: String,
    /// What the members have in common, in prose, for the row's `shape` cell.
    shape: String,
    members: Vec<&'a ItemFact>,
    /// The shared name word this cluster was formed on, when it has one.
    word: Option<String>,
    /// Members agree on where the shared word sits in the name.
    positional: bool,
    /// Extra evidence particular to the kind, already normalized to 0..1 — the
    /// field-name overlap for `struct-shape`, the variant overlap for
    /// `enum-shape`. `1.0` when the kind's grouping is itself exact.
    agreement: f64,
    /// How many declarations tree-wide wear this cluster's shape, counted
    /// *before* [`cognate_partition`] split it into word groups.
    ///
    /// The distinction the size demotion could not see without it. Equal to
    /// `members.len()` for the kinds whose grouping is not split, which is why
    /// reading it is always safe.
    family: usize,
    /// For a `signature` cluster, how many fns tree-wide carry its name word
    /// in the same place, whatever their signature. See [`WORD_FAMILY`].
    word_family: usize,
}

impl Cluster<'_> {
    fn modules(&self) -> usize {
        self.members
            .iter()
            .map(|m| m.module.as_str())
            .collect::<BTreeSet<_>>()
            .len()
    }

    /// Rank: how many, how public, how far apart, and how deliberate the naming
    /// looks.
    ///
    /// The four terms answer four different questions a reader has, in the
    /// order they ask them. *How many* — three copies is a pattern, two is a
    /// pair. *How public* — a duplicated exported type costs every downstream
    /// caller, a duplicated private one costs this module. *How far apart* —
    /// declarations in one module are visible to each other and drift slowly;
    /// declarations in four modules cannot see each other at all, which is the
    /// mechanism this check exists to catch. *How deliberate* — a suffix cohort
    /// is a convention somebody was following, so a collision inside one is
    /// much more likely to be an oversight than a coincidence.
    /// Is this a family rather than a duplication? By size (see
    /// [`TAXONOMY_SIZE`]), by shape (see [`Self::dispatch_family`]), or by the
    /// population of the shape itself (see [`SHAPE_FAMILY`]).
    fn taxonomy(&self) -> bool {
        self.members.len() >= TAXONOMY_SIZE
            || self.family >= SHAPE_FAMILY
            || self.word_family >= WORD_FAMILY
            || self.dispatch_family()
            || self.role_family()
    }

    /// A `doc` cluster of same-named structs, one per module, no two of which
    /// share a field: `Seen` in each model of a checker, a record of what a
    /// step did there. The sentence names the role every module fills; the
    /// fields, which are what a duplicate would repeat, say each one is its
    /// own (FIELD_REPORTS 2026-12-07 #52). There is no canonical declaration
    /// to convert the others to.
    fn role_family(&self) -> bool {
        if self.kind != "doc" || self.modules() != self.members.len() {
            return false;
        }
        let name = &self.members[0].name;
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for m in &self.members {
            let Shape::Fields(fields) = &m.shape else {
                return false;
            };
            if &m.name != name || fields.is_empty() {
                return false;
            }
            for (f, _) in fields {
                if !seen.insert(f.as_str()) {
                    return false;
                }
            }
        }
        true
    }

    /// A `signature` cluster that is one module's dispatch table: three or more
    /// private functions, all in that module, all named on the same word in the
    /// same position.
    ///
    /// This exists because the check was reporting the *output of the repair
    /// another check prescribes*. `metrics` gates a god function on cyclomatic
    /// complexity and parameter count, and the fix is to split it into one
    /// function per case and give them a uniform interface so the dispatch
    /// `match` stays a flat table. That fix, by construction, produces private
    /// same-module siblings sharing a signature — which is what `signature`
    /// clusters on. A real session did exactly this: splitting three parser and
    /// renderer giants cleared six `metrics` findings and immediately raised
    /// five `concepts` ones, none of them real, and cost seven waivers to
    /// silence. A tool that reports its own advice back as a defect teaches
    /// people to stop reading it.
    ///
    /// The three conditions are what separate a table from a duplication, and
    /// each is load-bearing:
    ///
    /// * **Private.** A duplicated *exported* interface is the expensive case
    ///   this check exists for — every downstream caller pays for it, and no
    ///   dispatch table needs its arms to be `pub`.
    /// * **One module.** Members that can see each other were written together;
    ///   the drift this check hunts happens between declarations that cannot.
    ///   This is the condition that keeps the one finding worth having in that
    ///   session — `graph::Plot::px` against `number_line::Line::px`, two
    ///   modules, a genuine question about whether one scale type should serve
    ///   both.
    /// * **Positionally named.** `nl_point`/`nl_interval`/`nl_ray` is somebody
    ///   writing a table. Three same-module functions that merely happen to
    ///   share a signature are not, and stay reported.
    ///
    /// Three, not two: a same-module pair is what the check's own guidance
    /// already calls a lead rather than a gate, and it takes a third member
    /// before "family" is the simpler explanation than "written twice".
    ///
    /// Deliberately `signature`-only. The noun kinds were measured against real
    /// findings that [`TAXONOMY_SIZE`] documents — a four-member parameter
    /// struct among them — and demoting small noun clusters on these grounds
    /// would hide exactly those.
    fn dispatch_family(&self) -> bool {
        self.kind == "signature"
            && self.members.len() >= 3
            && self.word.is_some()
            && self.positional
            && self.modules() == 1
            && self.members.iter().all(|m| !m.is_pub())
    }

    fn score_unrounded(&self) -> f64 {
        let n = self.members.len() as f64;
        // Zero at exactly two, saturating at five: past five the answer is
        // already "yes, consolidate", and letting it run would sort one large
        // cluster above three obvious ones.
        let count = ((n - 2.0) / 3.0).clamp(0.0, 1.0);
        let public = self.members.iter().filter(|m| m.is_pub()).count() as f64 / n;
        let spread = ((self.modules() as f64 - 1.0) / 2.0).clamp(0.0, 1.0);
        let deliberate = if self.positional { 1.0 } else { 0.0 };
        let raw = 0.28
            + 0.22 * count
            + 0.14 * public
            + 0.16 * spread
            + 0.10 * deliberate
            + 0.15 * self.agreement;
        // Demoted, not dropped. A taxonomy is still worth one line of a
        // reader's attention — it is where a *new* member would be added, and
        // where a member that has drifted from its siblings would show — but it
        // must not hold an agent loop open. Sized so the four measured noise
        // rows (0.87, 0.77, 0.77, 0.89) all fall under the gate while the three
        // real ones (n ≤ 4, so unaffected) stay above it.
        let taxonomy = if self.taxonomy() { 0.25 } else { 0.0 };
        // And a family never gates, however high it started: an eleven-member
        // `…Rules` family scored 0.70 after the demotion and held the exit
        // code open, while the explanation says a demoted cluster needs no
        // waiver (FIELD_REPORTS 2026-12-07 #52).
        let ceiling = if self.taxonomy() {
            TAXONOMY_CEILING
        } else {
            1.0
        };
        // Newtypes that share only the word every identifier carries are
        // numbers of different things kept apart on purpose until something
        // says otherwise: listed, never gating (see `generic_word_family`).
        let ceiling = if self.generic_word_family() {
            ceiling.min(TAXONOMY_CEILING)
        } else {
            ceiling
        };
        (raw - taxonomy).clamp(0.0, ceiling)
    }

    /// Newtypes whose only shared word is a generic identifier word (`id`,
    /// `key`, `index`, `no`, `num`), each with a name of its own, no two with
    /// one doc sentence. `NodeId(u64)` of a Raft group and `RequestId(u64)` of
    /// a simulated disk (FIELD_REPORTS 2026-12-06 #33), then `ProposalId` and
    /// `WriteId` beside them (#57): a code base that names its counters
    /// carefully has many, and more members are not more evidence that they
    /// stand for one thing. Two declarations of one name, or one sentence
    /// describing two, are that evidence and keep the cluster gating.
    fn generic_word_family(&self) -> bool {
        if self.kind != "newtype"
            || !matches!(
                self.word.as_deref(),
                Some("id" | "key" | "index" | "idx" | "no" | "num" | "number")
            )
        {
            return false;
        }
        let names: BTreeSet<&str> = self.members.iter().map(|m| m.name.as_str()).collect();
        let docs: Vec<String> = self
            .members
            .iter()
            .filter_map(|m| m.doc.as_deref().map(normalize_doc))
            .filter(|d| !d.is_empty())
            .collect();
        let distinct_docs: BTreeSet<&str> = docs.iter().map(String::as_str).collect();
        names.len() == self.members.len() && distinct_docs.len() == docs.len()
    }

    /// The score, rounded to the two decimals every row prints. A tiered gate
    /// compares this value and the row budget reads the printed one; rounded
    /// once here they cannot disagree, as 0.745 shown as "0.75" did
    /// (FIELD_REPORTS 2026-12-06 #25).
    fn score(&self) -> f64 {
        crate::emit::round2(self.score_unrounded())
    }

    fn first(&self) -> &ItemFact {
        self.members[0]
    }
}

/// `; demoted: …` for the summary line, naming each demotion route that fired
/// and its criterion — or empty when none did.
///
/// Every route, spelled out, because the output used to say only that a
/// demotion had happened. A reader who met that went looking through
/// `concepts --help` for a `--min-members` flag to lower, found only
/// `--min-score`, and concluded the demotion could not be relied on — then
/// wrote a waiver for a family the tool had already accepted. The rule that
/// fired has to be legible from the run that fired it.
///
/// Counted by priority rather than by subtraction: a cluster can satisfy more
/// than one route (a 12-member group of one shape satisfies all three), and the
/// old `taxonomy() - dispatch_family()` assumed they were disjoint, so one
/// overlap would have under-counted the size route — or, once a third route
/// existed, filed it under the wrong criterion.
fn demotion_note(clusters: &[Cluster]) -> String {
    let (mut by_size, mut by_shape, mut families, mut roles) = (0usize, 0usize, 0usize, 0usize);
    let mut by_word = 0usize;
    for c in clusters.iter().filter(|c| c.taxonomy()) {
        if c.members.len() >= TAXONOMY_SIZE {
            by_size += 1;
        } else if c.family >= SHAPE_FAMILY {
            by_shape += 1;
        } else if c.word_family >= WORD_FAMILY {
            by_word += 1;
        } else if c.role_family() {
            roles += 1;
        } else {
            families += 1;
        }
    }
    let generic = clusters
        .iter()
        .filter(|c| c.generic_word_family() && !c.taxonomy())
        .count();
    let mut parts: Vec<String> = Vec::new();
    if by_size > 0 {
        parts.push(format!(
            "{} of {}+ member(s) each (`via taxonomy`)",
            by_size, TAXONOMY_SIZE
        ));
    }
    if by_shape > 0 {
        parts.push(format!(
            "{} carved out of a shape {}+ declaration(s) wear (`via shape`)",
            by_shape, SHAPE_FAMILY
        ));
    }
    if by_word > 0 {
        parts.push(format!(
            "{by_word} of a name word {WORD_FAMILY}+ fn(s) carry across signatures (`via taxonomy`)"
        ));
    }
    if families > 0 {
        parts.push(format!(
            "{} private single-module sibling set(s) (`via family`)",
            families
        ));
    }
    if generic > 0 {
        parts.push(format!(
            "{generic} of differently named newtypes sharing only a generic word like `id`, \
             with no doc sentence in common (`via generic`)"
        ));
    }
    if roles > 0 {
        parts.push(format!(
            "{roles} same-named struct(s) one per module with no field in common (`via roles`)"
        ));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("; demoted: {}", parts.join(", "))
    }
}

/// Sort members by location so a cluster's row is stable across runs.
fn ordered(mut v: Vec<&ItemFact>) -> Vec<&ItemFact> {
    v.sort_by(|a, b| a.file.cmp(&b.file).then_with(|| a.line.cmp(&b.line)));
    v
}

// ──────────────────────────────────────────────────────────────────────────
// 1. newtypes and aliases over one inner type

/// Wrapper types whose *outer* type is the collection: `Vec`, `Option`, `Rc`,
/// … A newtype over one of these is a *role* for a value that already has a
/// meaning, which is the newtype pattern working rather than a concept
/// duplicated.
///
/// Measured. On a real 4800-item codebase the highest-scoring row in the whole
/// check (0.89) was eight command structs over `Vec<NodeId>` sharing the word
/// `apply` — `ApplyBoolean`, `ApplyOffset`, … — with `Option<NodeId>`,
/// `HashSet<NodeId>` and `Vec<NodeId>` clusters behind it. Every one was noise,
/// and the two rows that were not (`(u64)`, `(String)`) wrapped a primitive.
///
/// That is not a coincidence, it is the mechanism: concept drift is
/// re-*naming* something that carries no meaning of its own. A `u64` means
/// nothing until a wrapper says what it is, so eight wrappers over `u64` are
/// eight attempts to say the same thing. A `Vec<NodeId>` already means
/// something; wrapping it names the *command*, not the payload.
const CONTAINER_HEADS: &[&str] = &[
    "Arc", "Box", "BTreeMap", "BTreeSet", "Cow", "HashMap", "HashSet", "Mutex", "Option", "Rc",
    "RefCell", "Result", "RwLock", "Vec", "VecDeque",
];

/// Is `ty` a container — `Vec<…>`, `Option<…>`, a slice, an array, a tuple?
fn is_container(ty: &str) -> bool {
    let head = ty
        .split(['<', ' '])
        .next()
        .unwrap_or(ty)
        .trim_start_matches('&');
    CONTAINER_HEADS.contains(&head)
        || ty.starts_with('[')
        || ty.starts_with('(') && ty.contains(',')
}

/// `struct Id(u64)`, `type Id = u64` — one concept wrapped once, several times.
///
/// Aliases are included with newtypes on purpose: `type UserId = u64;` and
/// `struct UserId(u64);` are two spellings of one intention, and a codebase
/// that has drifted usually has both.
///
/// Wrappers over a container are excluded — see [`CONTAINER_HEADS`].
fn newtype_clusters<'a>(c: &'a Corpus) -> Vec<Cluster<'a>> {
    let types = CrateTypes::of(c);
    // Keyed by the inner type as resolved per crate, shown as spelled.
    let mut by_inner: BTreeMap<String, (&str, Vec<&ItemFact>)> = BTreeMap::new();
    for i in c.declarations() {
        if i.kind != "struct" && i.kind != "type" {
            continue;
        }
        if let Some(inner) = i.shape.newtype_inner() {
            if is_container(inner) {
                continue;
            }
            by_inner
                .entry(types.qualify(inner, &i.file))
                .or_insert((inner, Vec::new()))
                .1
                .push(i);
        }
    }
    let mut out = Vec::new();
    for (_, (inner, members)) in by_inner {
        if members.len() < 2 {
            continue;
        }
        out.extend(cognate_partition(members, "newtype", false, |word, _| {
            (
                format!("newtype:{}:{}", word, sanitize(inner)),
                format!("({})", inner),
                1.0,
            )
        }));
    }
    out
}

/// Type names declared in more than one crate, and by which.
///
/// Shapes are compared as spelled, so `storebis_grant::KeyId` (an 8-byte
/// alias) and `storebis_seal::KeyId` (a 16-byte newtype) read as one type, and
/// two crates' `type Result<T> = std::result::Result<T, Error>` over their own
/// `Error` enums read as one alias (FIELD_REPORTS 2026-12-06 #3, #4). A name
/// declared in several crates is therefore qualified by the crate that
/// declares it, as seen from the member's own crate — its own declaration when
/// it has one, an unknown import otherwise. Names declared once are left
/// alone, so every existing grouping that did not collide is unchanged.
struct CrateTypes {
    /// Type name → the crates declaring it, for names declared in 2+ crates.
    shared: BTreeMap<String, BTreeSet<String>>,
}

impl CrateTypes {
    fn of(c: &Corpus) -> Self {
        let mut by_name: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for i in c.declarations() {
            if matches!(i.kind.as_str(), "struct" | "enum" | "type" | "trait") {
                by_name
                    .entry(i.name.clone())
                    .or_default()
                    .insert(crate_of(&i.file));
            }
        }
        by_name.retain(|_, crates| crates.len() > 1);
        CrateTypes { shared: by_name }
    }

    /// `text` with each shared type name tagged by the crate it resolves to
    /// from `file`.
    fn qualify(&self, text: &str, file: &str) -> String {
        if self.shared.is_empty() {
            return text.to_string();
        }
        let home = crate_of(file);
        let mut out = String::with_capacity(text.len());
        let mut word = String::new();
        let flush = |word: &mut String, out: &mut String| {
            if let Some(crates) = self.shared.get(word.as_str()) {
                let at = if crates.contains(&home) {
                    home.as_str()
                } else {
                    "?"
                };
                out.push_str(&format!("{word}@{at}"));
            } else {
                out.push_str(word);
            }
            word.clear();
        };
        for ch in text.chars() {
            if ch.is_alphanumeric() || ch == '_' {
                word.push(ch);
            } else {
                flush(&mut word, &mut out);
                out.push(ch);
            }
        }
        flush(&mut word, &mut out);
        out
    }
}

/// The crate a file belongs to: its path up to the last `src` directory (a
/// module named `tests` inside `src/` stays in its crate), else up to the last
/// `tests`, `benches` or `examples` directory, else its directory.
pub(crate) fn crate_of(file: &str) -> String {
    let path = std::path::Path::new(file);
    let comps: Vec<&std::ffi::OsStr> = path.components().map(|c| c.as_os_str()).collect();
    let cut = comps.iter().rposition(|c| *c == "src").or_else(|| {
        comps
            .iter()
            .rposition(|c| matches!(c.to_str(), Some("tests" | "benches" | "examples")))
    });
    match cut {
        Some(n) => comps[..n]
            .iter()
            .collect::<std::path::PathBuf>()
            .to_string_lossy()
            .into_owned(),
        None => path
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default(),
    }
}

/// Split a same-shape group into the sub-groups that share a name word.
///
/// This is the step that turns "everything of this shape" into "everything
/// somebody meant as one thing". A member may share different words with
/// different neighbours, so several sub-groups can come out of one shape; a
/// sub-group wholly contained in another is dropped, since the wider one
/// already says everything it does.
fn cognate_partition<'a, F>(
    members: Vec<&'a ItemFact>,
    kind: &'static str,
    stoplist: bool,
    describe: F,
) -> Vec<Cluster<'a>>
where
    F: Fn(&str, &[&'a ItemFact]) -> (String, String, f64),
{
    // Before the split, which is the only place it can be counted: every
    // cluster below is a word group carved out of this one shape, and
    // `members.len()` on the group says nothing about how common the shape is.
    let family = members.len();
    let mut by_word: BTreeMap<String, Vec<&ItemFact>> = BTreeMap::new();
    for m in &members {
        // Each word once per member: `get_internal_id_by_public_id` spells `id`
        // twice and was counted as two members of its own cluster, lifting a
        // pair to a gating three (FIELD_REPORTS 2026-12-06 #24).
        let words: BTreeSet<String> = words_of(&m.name).into_iter().collect();
        for w in words {
            if stoplist && GENERIC_API_WORDS.contains(&w.as_str()) {
                continue;
            }
            by_word.entry(w).or_default().push(m);
        }
    }
    let mut groups: Vec<(String, Vec<&ItemFact>)> = by_word
        .into_iter()
        .filter(|(_, v)| v.len() >= 2)
        .map(|(w, v)| (w, ordered(v)))
        .collect();
    // Widest first, so a narrower subset can be recognised and dropped.
    groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
    let mut kept: Vec<(String, Vec<&ItemFact>)> = Vec::new();
    for (word, g) in groups {
        let keys: BTreeSet<(&str, usize)> = g.iter().map(|m| (m.file.as_str(), m.line)).collect();
        let subsumed = kept.iter().any(|(_, other)| {
            let ok: BTreeSet<(&str, usize)> =
                other.iter().map(|m| (m.file.as_str(), m.line)).collect();
            keys.is_subset(&ok)
        });
        if !subsumed {
            kept.push((word, g));
        }
    }
    kept.into_iter()
        .map(|(word, g)| {
            let names: Vec<&str> = g.iter().map(|m| m.name.as_str()).collect();
            let (label, shape, agreement) = describe(&word, &g);
            Cluster {
                kind,
                label,
                shape,
                positional: positional_cohort(&names, &word),
                word: Some(word),
                agreement,
                family,
                word_family: 0,
                members: g,
            }
        })
        .collect()
}

// ──────────────────────────────────────────────────────────────────────────
// 2. named structs with one field-type multiset

/// Two structs whose fields have the same types, in any order.
///
/// Order is discarded because a reordered copy is still a copy — and because
/// keeping it would let a field moved during a refactor hide the duplication
/// this check exists to find.
fn struct_shape_clusters<'a>(c: &'a Corpus) -> Vec<Cluster<'a>> {
    let mut by_shape: BTreeMap<String, Vec<&ItemFact>> = BTreeMap::new();
    for i in c.of_kind("struct") {
        let Shape::Fields(f) = &i.shape else { continue };
        if f.len() < 2 {
            continue;
        }
        let mut types: Vec<&str> = f.iter().map(|(_, t)| t.as_str()).collect();
        types.sort_unstable();
        by_shape.entry(types.join(", ")).or_default().push(i);
    }
    let mut out = Vec::new();
    for (types, members) in by_shape {
        if members.len() < 2 {
            continue;
        }
        let members = ordered(members);
        let overlap = field_name_overlap(&members);
        // A two-field `{String, String}` coincidence is not evidence; four or
        // more fields agreeing on type is, whatever the fields are called —
        // unless every one of them is a primitive. `{i32, i32, i32, i64}` is
        // a browser view model, a config section and two DB aggregates on one
        // real tree (FIELD_REPORTS 2026-12-06 #19): a multiset of integers is
        // not a concept until the names agree too.
        let fields = field_count(members[0]);
        let primitive_only = match &members[0].shape {
            Shape::Fields(f) => f.iter().all(|(_, t)| is_primitive(t)),
            _ => false,
        };
        if overlap < 0.5 && (fields < 4 || primitive_only) {
            continue;
        }
        let names: Vec<&str> = members.iter().map(|m| m.name.as_str()).collect();
        let word = shared_words(&names).into_iter().next();
        let label = format!(
            "struct-shape:{}",
            sanitize(&names.iter().take(3).copied().collect::<Vec<_>>().join("/"))
        );
        out.push(Cluster {
            kind: "struct-shape",
            label,
            shape: format!("{{{}}}", types),
            positional: word
                .as_deref()
                .map(|w| positional_cohort(&names, w))
                .unwrap_or(false),
            word,
            agreement: overlap,
            // Not split by word, so the cluster is the whole family.
            family: members.len(),
            word_family: 0,
            members,
        });
    }
    out
}

/// A scalar, `String`, or an `Option` of one.
fn is_primitive(t: &str) -> bool {
    let inner = t
        .strip_prefix("Option<")
        .and_then(|r| r.strip_suffix('>'))
        .unwrap_or(t);
    SCALAR_RETURNS.contains(&inner)
}

fn field_count(i: &ItemFact) -> usize {
    match &i.shape {
        Shape::Fields(f) => f.len(),
        _ => 0,
    }
}

/// Average pairwise Jaccard over the members' field-*name* sets. Types already
/// match by construction; this asks whether the authors also agreed on what to
/// call them, which is what separates two copies of one record from two
/// unrelated types that happen to be two `f64`s.
fn field_name_overlap(members: &[&ItemFact]) -> f64 {
    let sets: Vec<BTreeSet<String>> = members
        .iter()
        .map(|m| match &m.shape {
            Shape::Fields(f) => f.iter().map(|(n, _)| n.to_lowercase()).collect(),
            _ => BTreeSet::new(),
        })
        .collect();
    let mut total = 0.0;
    let mut pairs = 0.0;
    for i in 0..sets.len() {
        for j in i + 1..sets.len() {
            total += jaccard(&sets[i], &sets[j]);
            pairs += 1.0;
        }
    }
    if pairs == 0.0 {
        0.0
    } else {
        total / pairs
    }
}

// ──────────────────────────────────────────────────────────────────────────
// 3. enums with coinciding variant sets

/// `Status{Idle,Busy,Failed}` beside `State{Idle,Busy,Failed,Done}`.
///
/// Reported pairwise rather than as one cluster: enum similarity is a
/// *relation*, not an equivalence — A can be close to B and B to C without A
/// being close to C — so merging them into a group would assert something the
/// measurement does not support.
fn enum_shape_clusters<'a>(c: &'a Corpus) -> Vec<Cluster<'a>> {
    let enums: Vec<(&ItemFact, BTreeSet<String>)> = c
        .of_kind("enum")
        .filter_map(|i| match &i.shape {
            Shape::Variants(v) if v.len() >= 3 => {
                Some((i, v.iter().map(|s| s.to_lowercase()).collect()))
            }
            _ => None,
        })
        .collect();
    let mut out = Vec::new();
    for i in 0..enums.len() {
        for j in i + 1..enums.len() {
            let (a, sa) = &enums[i];
            let (b, sb) = &enums[j];
            let sim = jaccard(sa, sb);
            if sim < ENUM_JACCARD {
                continue;
            }
            let shared: Vec<&str> = sa.intersection(sb).map(String::as_str).collect();
            let members = ordered(vec![*a, *b]);
            let names: Vec<&str> = members.iter().map(|m| m.name.as_str()).collect();
            let word = shared_words(&names).into_iter().next();
            out.push(Cluster {
                kind: "enum-shape",
                label: format!("enum-shape:{}", sanitize(&format!("{}/{}", a.name, b.name))),
                shape: format!(
                    "{} of {} variant(s) shared: {}",
                    shared.len(),
                    sa.union(sb).count(),
                    shared.join(",")
                ),
                positional: false,
                word,
                agreement: sim,
                family: members.len(),
                word_family: 0,
                members,
            });
        }
    }
    out
}

// ──────────────────────────────────────────────────────────────────────────
// 4. cognate fns with one signature

/// How much a shared signature says about two functions being one concept,
/// given how many functions tree-wide wear that signature.
///
/// Measured. On a 4867-item codebase every one of the 52 gating `signature`
/// clusters was a false positive, and they clustered on three shapes:
/// `() -> bool` with the word *active*, `() -> usize` with *count*,
/// `() -> &str` with *label*. Each of those signatures is worn by dozens of
/// functions, so sharing it carries no information — it says only that Rust
/// has booleans. `(AabbHandle, Rect, egui::Pos2) -> bool` on three functions is
/// a real interface somebody designed twice.
///
/// The flat weight the check used before could not tell those apart, and the
/// existing [`TAXONOMY_SIZE`] demotion could not either: `cognate_partition`
/// splits a large signature family into small word-groups *first*, so the
/// clusters that reach the score are small by construction no matter how
/// common the signature is. Rarity has to be measured before the split.
///
/// Reciprocal in the population, pinned at 1.0 for a signature only two
/// functions share — the case where the old flat weight was right.
fn signature_rarity(population: usize) -> f64 {
    (1.0 / (population as f64 - 1.0).max(1.0)).clamp(0.0, 1.0)
}

/// The scalar return types an accessor hands back.
///
/// Deliberately closed and deliberately small: a nullary method returning a
/// *domain* type (`-> Aabb`, `-> Result<Scene>`) is an interface somebody
/// designed, and stays clustered. These are the types Rust gives you.
const SCALAR_RETURNS: &[&str] = &[
    "bool", "char", "usize", "isize", "String", "&str", "&String", "f32", "f64", "u8", "u16",
    "u32", "u64", "u128", "i8", "i16", "i32", "i64", "i128",
    // Bytes are what Rust gives you too: `to_bytes(&self) -> Vec<u8>` on
    // three unrelated types in three crates is three encoders, not one
    // interface (FIELD_REPORTS 2026-12-06 #14).
    "Vec<u8>", "&[u8]",
];

/// Is `(params) -> ret` an accessor shape — a method that takes nothing but
/// `self` and hands back a scalar?
///
/// The three shapes the check's own [`signature_rarity`] doc names as its
/// measured false positives are all of exactly this form: `() -> bool` with
/// the word *active*, `() -> usize` with *count*, `() -> &str` with *label*.
/// Sharing one says only that Rust has integers.
///
/// `signature_rarity` was the first attempt at demoting them and could not
/// reach: it enters the score as `0.15 * agreement` where `agreement` is
/// already `0.4 * rarity`, so its entire authority is 0.06 of a score whose
/// floor is 0.28 — while *spread*, which idiomatic accessors on unrelated
/// types maximise by construction, adds 0.16. On a 23-crate workspace three
/// such clusters scored 0.83, 0.76 and 0.76 against a 0.70 gate and cost three
/// hand-written waivers; the reader's verdict was "a correct observation and a
/// wrong concern". Skipping the shape is the honest version of what the
/// rarity term was trying to say.
fn is_accessor_shape(params: &[String], ret: &str) -> bool {
    params.is_empty() && SCALAR_RETURNS.contains(&ret)
}

/// Is this item a target's `fn main` — of a binary, an example, a bench or a
/// build script?
///
/// Every binary has its own, and the language fixes its name, so two of them
/// sharing an interface records no decision anyone made. The `() -> ()` skip in
/// [`signature_clusters`] already let the plain form through quietly, but
/// `#[tokio::main] async fn main() -> Result<()>` is not nullary-unit, and the
/// same `ok(concepts/signature:main) — every binary has its own main` waiver
/// had been hand-carried into eight repositories before this existed.
///
/// Only a free fn in a file a target starts from: `main.rs`, `build.rs`, or a
/// file under `bin/`, `examples/` or `benches/`. A method or a nested helper
/// called `main` elsewhere is still an ordinary fn.
fn is_entry_point(i: &ItemFact) -> bool {
    if i.kind != "fn" || i.name != "main" {
        return false;
    }
    let path = std::path::Path::new(&i.file);
    let file = path.file_name().and_then(|f| f.to_str()).unwrap_or("");
    if file == "main.rs" || file == "build.rs" {
        return true;
    }
    path.components()
        .any(|c| matches!(c.as_os_str().to_str(), Some("bin" | "examples" | "benches")))
}

/// Is this body `self.<field>` with at most a borrow or clone on it —
/// `self.f.clone()`, `&self.f`, `self.f.as_ref()`?
fn is_field_getter(b: &crate::facts::BodyFact) -> bool {
    const ADAPTERS: &[&str] = &[
        "clone", "to_owned", "as_ref", "as_str", "as_slice", "as_deref", "copied", "cloned",
    ];
    let mut leaves = b.leaves.iter().map(String::as_str);
    if leaves.next() != Some("self") {
        return false;
    }
    let rest: Vec<&str> = leaves.collect();
    !rest.is_empty()
        && rest.len() <= 2
        && rest.iter().skip(1).all(|l| ADAPTERS.contains(l))
        && !rest[0].starts_with('"')
}

/// A Leptos app's framework entry points: `shell(LeptosOptions) -> impl
/// IntoView`, which `leptos_axum` calls by shape, and the root `App()`
/// component. Every portal binary has one of each, as it has a `main`
/// (FIELD_REPORTS 2026-12-06 #18).
fn is_app_entry(i: &ItemFact, params: &[String], ret: &str) -> bool {
    i.kind == "fn"
        && ret == "impl IntoView"
        && (params.iter().map(String::as_str).eq(["LeptosOptions"])
            || (i.name == "App" && params.is_empty()))
}

/// A signature with `Self` spelled as the type of the impl the fn is in
/// (`tls::Roots` for `tls::Roots::from_pem`); unchanged outside an impl.
fn resolve_self(sig: &str, qpath: &str) -> String {
    let Some((owner, _)) = qpath.rsplit_once("::") else {
        return sig.to_string();
    };
    let mut out = String::with_capacity(sig.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if word == "Self" {
            out.push_str(owner);
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for ch in sig.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            word.push(ch);
        } else {
            flush(&mut word, &mut out);
            out.push(ch);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// The same operation, written twice, over the same types.
///
/// This is the shape `clones` cannot see. `clones` groups on the body, and two
/// implementations of one decision stop having the same body the moment one of
/// them is fixed — so the check goes quiet exactly when the drift starts. This
/// one groups on the *interface* and the *name*, both of which survive the
/// drift.
///
/// Bodies that `clones` already groups are excluded, so the two checks report a
/// finding once between them rather than each claiming it.
fn signature_clusters<'a>(c: &'a Corpus) -> Vec<Cluster<'a>> {
    // Bodies with a twin somewhere: `clones` owns these.
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for b in &c.bodies {
        *seen.entry(b.canon()).or_insert(0) += 1;
    }
    let exact_cloned: BTreeSet<(&str, usize)> = c
        .bodies
        .iter()
        .filter(|b| seen.get(&b.canon()).copied().unwrap_or(0) > 1)
        .map(|b| (b.file.as_str(), b.line))
        .collect();

    let types = CrateTypes::of(c);
    let getters: BTreeSet<(&str, usize)> = c
        .bodies
        .iter()
        .filter(|b| is_field_getter(b))
        .map(|b| (b.file.as_str(), b.line))
        .collect();
    let values: BTreeSet<(&str, usize)> = c
        .bodies
        .iter()
        .filter(|b| b.value)
        .map(|b| (b.file.as_str(), b.line))
        .collect();
    let mut by_sig: BTreeMap<String, (String, Vec<&ItemFact>)> = BTreeMap::new();
    let mut eligible: Vec<Vec<String>> = Vec::new();
    for i in c.declarations() {
        if i.kind != "fn" && i.kind != "impl-fn" {
            continue;
        }
        // A trait implementation's signature is the trait's decision, not its
        // author's, so two of them agreeing says nothing about this codebase.
        if i.in_trait_impl {
            continue;
        }
        let Shape::Signature {
            params,
            ret,
            has_self,
        } = &i.shape
        else {
            continue;
        };
        // A no-argument fn returning unit is a shape shared by every `main`,
        // every `drop` and every test; it discriminates nothing.
        if params.is_empty() && ret == "()" {
            continue;
        }
        // Nor does any other nullary accessor. See [`is_accessor_shape`].
        if is_accessor_shape(params, ret) {
            continue;
        }
        // Nor a field getter of any type: `fn channel(&self) -> Channel {
        // self.shard_channel.clone() }` beside an `InternalClient::channel`
        // returning its own field shares a return type and nothing else —
        // there is no body to share and no caller generic over them
        // (FIELD_REPORTS 2026-12-06 #14).
        if params.is_empty() && getters.contains(&(i.file.as_str(), i.line)) {
            continue;
        }
        // Nor a named value: a receiver-less, argument-less fn whose body
        // only builds a struct literal or a `json!` is a `const` Rust would
        // not accept, and five presets of one config type are five values,
        // not one interface declared five times (FIELD_REPORTS 2026-12-17
        // #112). See [`crate::facts::value_body`].
        if params.is_empty() && !has_self && values.contains(&(i.file.as_str(), i.line)) {
            continue;
        }
        // Nor a Leptos app's entry points, one per binary, shaped by the
        // framework. See [`is_app_entry`].
        if is_app_entry(i, params, ret) {
            continue;
        }
        // Nor does a binary's entry point, whatever it returns. See
        // [`is_entry_point`].
        if is_entry_point(i) {
            continue;
        }
        if exact_cloned.contains(&(i.file.as_str(), i.line)) {
            continue;
        }
        eligible.push(words_of(&i.name));
        let sig = format!("({}) -> {}", params.join(", "), ret);
        // `Self` is the impl's own type: `DkimKey::from_pem` and
        // `Roots::from_pem`, both `(&str) -> Result<Self, KeyFormat>`, build
        // different things and share a name, not an interface. And a method
        // taking `self` is not the receiver-less constructor beside it
        // (FIELD_REPORTS 2026-12-12 #97). Only where the signature names
        // `Self`: elsewhere a method and a free fn of one shape have always
        // been compared, and splitting them re-weighs every such cluster.
        let resolved = resolve_self(&sig, &i.qpath);
        let key = if *has_self && resolved != sig {
            format!("self, {resolved}")
        } else {
            resolved
        };
        by_sig
            .entry(types.qualify(&key, &i.file))
            .or_insert((sig, Vec::new()))
            .1
            .push(i);
    }
    let mut out = Vec::new();
    for (_, (sig, members)) in by_sig {
        if members.len() < 2 {
            continue;
        }
        let sig = sig.clone();
        // How many fns tree-wide wear this signature, *before* the word split.
        let population = members.len();
        out.extend(cognate_partition(
            members,
            "signature",
            true,
            move |word, _| {
                (
                    format!("signature:{}", sanitize(word)),
                    sig.clone(),
                    // The weakest of the five groupings, and weighted like it:
                    // two functions sharing an interface and a name word is
                    // suggestive, where two structs sharing every field type is
                    // nearly conclusive.
                    0.4 * signature_rarity(population),
                )
            },
        ));
    }
    // The name word's population across every signature (#66), counted in
    // the place the members carry it: last, first, or anywhere.
    for cl in &mut out {
        let Some(word) = cl.word.clone() else {
            continue;
        };
        let names: Vec<Vec<String>> = cl.members.iter().map(|m| words_of(&m.name)).collect();
        let last = names.iter().all(|w| w.last() == Some(&word));
        let first = names.iter().all(|w| w.first() == Some(&word));
        cl.word_family = eligible
            .iter()
            .filter(|w| {
                if last {
                    w.last() == Some(&word)
                } else if first {
                    w.first() == Some(&word)
                } else {
                    w.contains(&word)
                }
            })
            .count();
    }
    out
}

// ──────────────────────────────────────────────────────────────────────────
// 5. items documented with one sentence

/// Two items whose doc comments say the same thing.
///
/// The cheapest signal in this module and one of the strongest: a reader who
/// wrote the same sentence twice was describing the same concept twice. The
/// comparison is on normalized text, so punctuation and casing do not matter,
/// and it is exact rather than fuzzy — a near-miss between two English
/// sentences is a similarity metric, and this check is meant to be believed.
fn doc_clusters<'a>(c: &'a Corpus) -> Vec<Cluster<'a>> {
    let mut by_doc: BTreeMap<String, Vec<&ItemFact>> = BTreeMap::new();
    for i in c.declarations() {
        let Some(d) = &i.doc else { continue };
        let norm = normalize_doc(d);
        if norm.split(' ').filter(|w| !w.is_empty()).count() < DOC_MIN_WORDS {
            continue;
        }
        by_doc.entry(norm).or_default().push(i);
    }
    let mut out = Vec::new();
    for (doc, members) in by_doc {
        if members.len() < 2 {
            continue;
        }
        // A trait method and its implementations legitimately repeat the
        // trait's doc; that is the doc comment doing its job, not a duplicated
        // concept.
        if members.iter().all(|m| m.name == members[0].name)
            && members
                .iter()
                .all(|m| m.kind == "impl-fn" || m.kind == "trait-fn")
        {
            continue;
        }
        let members = ordered(members);
        let names: Vec<&str> = members.iter().map(|m| m.name.as_str()).collect();
        let word = shared_words(&names).into_iter().next();
        let short: String = doc.chars().take(48).collect();
        out.push(Cluster {
            kind: "doc",
            label: format!("doc:{}", sanitize(&short)),
            shape: format!("\"{}\"", short),
            positional: false,
            word,
            agreement: 1.0,
            family: members.len(),
            word_family: 0,
            members,
        });
    }
    out
}

/// Lowercase, punctuation to spaces, whitespace collapsed. Two sentences that
/// differ only in how they were typeset are one sentence.
///
/// Shared with [`crate::gate`], which asks the same question one candidate at a
/// time. The two had a copy each and `clones` reported them.
pub fn normalize_doc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_alphanumeric() {
            o.extend(c.to_lowercase());
        } else if !o.ends_with(' ') {
            o.push(' ');
        }
    }
    o.trim().to_string()
}

/// Make a fragment safe to sit inside `ok(concepts/<key>)`: no whitespace and
/// no parenthesis, so the waiver the tool suggests is one a reader can type and
/// the parser can close.
fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            c if c.is_whitespace() => '_',
            '(' | ')' => '_',
            c => c,
        })
        .collect()
}

// ──────────────────────────────────────────────────────────────────────────
// Run

/// Which views to run. `None` means all five.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Kind {
    Newtype,
    StructShape,
    EnumShape,
    Signature,
    Doc,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Newtype => "newtype",
            Kind::StructShape => "struct-shape",
            Kind::EnumShape => "enum-shape",
            Kind::Signature => "signature",
            Kind::Doc => "doc",
        }
    }
}

pub struct Opts {
    pub kind: Option<Kind>,
    pub min_score: f64,
}

pub fn run(ctx: &AnalysisCtx, corpus: &Corpus, opts: &Opts) -> anyhow::Result<usize> {
    Ok(run_counted(ctx, corpus, opts)?.total)
}

/// Every cluster the requested views form, unfiltered and unranked.
fn collect<'a>(corpus: &'a Corpus, kind: Option<Kind>) -> Vec<Cluster<'a>> {
    let want = |k: &'static str| kind.is_none_or(|w| w.as_str() == k);
    let mut out: Vec<Cluster> = Vec::new();
    if want("newtype") {
        out.extend(newtype_clusters(corpus));
    }
    if want("struct-shape") {
        out.extend(struct_shape_clusters(corpus));
    }
    if want("enum-shape") {
        out.extend(enum_shape_clusters(corpus));
    }
    if want("signature") {
        out.extend(signature_clusters(corpus));
    }
    if want("doc") {
        out.extend(doc_clusters(corpus));
    }
    let leaves = body_leaves(corpus);
    let mut by_name: BTreeMap<&str, Vec<&BTreeSet<&str>>> = BTreeMap::new();
    for b in &corpus.bodies {
        if let Some(l) = leaves.get(&(b.file.as_str(), b.line)) {
            by_name.entry(b.name.as_str()).or_default().push(l);
        }
    }
    out.retain(|c| match c.kind {
        "doc" => !delegation_chain(c, &leaves, &by_name),
        "signature" => !pipeline_steps(c, corpus) && !delegation_chain(c, &leaves, &by_name),
        "struct-shape" => !one_trait_each(c, corpus),
        _ => true,
    });
    out
}

/// Every body's leaves, by the `(file, line)` of the item it belongs to.
fn body_leaves(c: &Corpus) -> BTreeMap<(&str, usize), BTreeSet<&str>> {
    c.bodies
        .iter()
        .map(|b| {
            (
                (b.file.as_str(), b.line),
                b.leaves.iter().map(String::as_str).collect(),
            )
        })
        .collect()
}

/// Do the members call one another, down a chain? A gRPC handler calling the
/// domain method calling the repository method, each documented "Get a content
/// header by ID.", is one job in three layers, not one concept declared three
/// times — and a client of the RPC calling the handler's name is the fourth
/// (FIELD_REPORTS 2026-12-06 #23). All but one member must be called by
/// another member.
///
/// A call through one intermediate counts: `get_session` reaches the
/// repository's `get_learning_session` by way of `get_authorized_session`.
fn delegation_chain(
    c: &Cluster,
    leaves: &BTreeMap<(&str, usize), BTreeSet<&str>>,
    by_name: &BTreeMap<&str, Vec<&BTreeSet<&str>>>,
) -> bool {
    let n = c.members.len();
    let reach = |o: &ItemFact| -> BTreeSet<&str> {
        let mut out: BTreeSet<&str> = BTreeSet::new();
        if let Some(own) = leaves.get(&(o.file.as_str(), o.line)) {
            out.extend(own.iter().copied());
            for callee in own {
                if *callee == o.name.as_str() {
                    continue;
                }
                for l in by_name.get(callee).into_iter().flatten() {
                    out.extend(l.iter().copied());
                }
            }
        }
        out
    };
    let reaches: Vec<BTreeSet<&str>> = c.members.iter().map(|o| reach(o)).collect();
    let called = c
        .members
        .iter()
        .enumerate()
        .filter(|(i, m)| {
            c.members.iter().enumerate().any(|(j, o)| {
                j != *i
                    && (o.file.as_str(), o.line) != (m.file.as_str(), m.line)
                    && reaches[j].contains(m.name.as_str())
            })
        })
        .count();
    n >= 2 && called + 1 >= n
}

/// Are the members the steps of one pipeline — all called from one function
/// that is not itself a member? `create_dev_accounts`, `create_dev_modules`
/// and `create_dev_streets` run in turn from one match arm and share their
/// signature because they share the command's context (FIELD_REPORTS
/// 2026-12-06 #28).
fn pipeline_steps(c: &Cluster, corpus: &Corpus) -> bool {
    let members: BTreeSet<(&str, usize)> = c
        .members
        .iter()
        .map(|m| (m.file.as_str(), m.line))
        .collect();
    c.members.len() >= 2
        && corpus.bodies.iter().any(|b| {
            !members.contains(&(b.file.as_str(), b.line))
                && c.members
                    .iter()
                    .all(|m| b.leaves.iter().any(|l| l == &m.name))
        })
}

/// Does each member implement trait methods no other member implements — one
/// generated service trait each? 28 tonic service structs all holding the
/// pool and the token verifier agree on fields because every service needs
/// the same handles; one type cannot implement their 28 traits (FIELD_REPORTS
/// 2026-12-06 #32). Members that implement the *same* trait share method
/// names and stay clustered.
fn one_trait_each(c: &Cluster, corpus: &Corpus) -> bool {
    let methods: Vec<BTreeSet<&str>> = c
        .members
        .iter()
        .map(|m| {
            corpus
                .items
                .iter()
                .filter(|i| {
                    i.in_trait_impl
                        && i.qpath.rsplit_once("::").is_some_and(|(owner, _)| {
                            owner.ends_with(&format!("::{}", m.name)) || owner == m.name
                        })
                })
                .map(|i| i.name.as_str())
                .collect()
        })
        .collect();
    if methods.iter().any(BTreeSet::is_empty) {
        return false;
    }
    methods
        .iter()
        .enumerate()
        .all(|(i, a)| methods.iter().skip(i + 1).all(|b| a.is_disjoint(b)))
}

/// Every cluster at or above [`DEFAULT_MIN_SCORE`], as `(score, members)`.
///
/// Exposed for [`crate::vocabulary`], which runs the same clustering to ask a
/// different question — "does this group of look-alikes have a declared home?"
/// Two implementations of "what counts as one concept here" would drift apart,
/// and the two commands would then disagree about the same three types.
///
/// The score comes back with the members because `vocabulary` needs different
/// floors for its two statuses: a cluster containing a declared marker is
/// interesting at any score, and one containing none is only worth advice at
/// the gating tier. Returning the number is what lets it draw that line without
/// a second pass over the corpus.
pub fn clusters(corpus: &Corpus, kind: Option<Kind>) -> Vec<(f64, Vec<&ItemFact>)> {
    collect(corpus, kind)
        .into_iter()
        .filter(|c| c.score() >= DEFAULT_MIN_SCORE)
        .map(|c| (c.score(), c.members))
        .collect()
}

pub fn run_counted(ctx: &AnalysisCtx, corpus: &Corpus, opts: &Opts) -> anyhow::Result<Counts> {
    let mut clusters: Vec<Cluster> = collect(corpus, opts.kind);

    // Every member in a file a program wrote (`@generated`): the one
    // declaration the row asks for is an edit nobody can make, and the next
    // regeneration would lose a waiver written there. bindgen writes four
    // accessors per C bitfield, so a struct of five one-bit fields is five of
    // each (FIELD_REPORTS 2026-12-09 #72). Counted in the summary, not
    // listed; a cluster with one hand-written member stays.
    let generated = ctx.generated_files();
    let in_generated = {
        let n = clusters.len();
        clusters.retain(|c| !c.members.iter().all(|m| generated.contains(&m.file)));
        n - clusters.len()
    };

    // `--changed-since` keeps a cluster when *any* member is in the changed
    // set: the finding is the duplication, and it can be acted on from either
    // end. Same rule `clones` uses, for the same reason.
    if ctx.changed.is_some() {
        clusters.retain(|c| c.members.iter().any(|m| ctx.in_scope(&m.file)));
    }

    // The tier `audit` gates on is applied below — after this retain, because a
    // suppressed row must not be counted at all. Telling the ledger which side
    // of it each hit falls on is what makes `hits` mean "suppressed something
    // the audit battery would have gated on", which is what the column claims.
    // Multi-site: a cluster is its members, and a waiver above any one of
    // them is a reader saying the family is deliberate.
    let waived = ctx.retain_unsuppressed_multi(
        "concepts",
        &mut clusters,
        |c| {
            c.members
                .iter()
                .map(|m| crate::suppress::Site::keyed(m.file.as_str(), m.line, &c.label))
                .collect()
        },
        |c| c.score() >= opts.min_score && c.score() >= GATING_SCORE,
    );

    let below = {
        let n = clusters.len();
        clusters.retain(|c| c.score() >= opts.min_score);
        n - clusters.len()
    };

    clusters.sort_by(|a, b| {
        b.score()
            .total_cmp(&a.score())
            .then_with(|| b.members.len().cmp(&a.members.len()))
            .then_with(|| a.first().file.cmp(&b.first().file))
            .then_with(|| a.first().line.cmp(&b.first().line))
    });

    if !ctx.summary {
        let today = crate::suppress::Date::today();
        for c in &clusters {
            let first = c.first();
            row!(
                ctx.out,
                "kind" => c.kind,
                "score" => format!("{:.2}", c.score()),
                "n" => c.members.len().to_string(),
                "concept" => c.word.clone().unwrap_or_else(|| first.name.clone()),
                "shape" => c.shape.clone(),
                "at" => site(&first.file, first.line),
                "item" => first.qpath.clone(),
                // Appended after the existing columns so no reader's `awk`
                // moves. Says why a row scores what it does.
                // Three values, not two: a reader who has been told "six or
                // more members is a taxonomy" and then meets a demoted cluster
                // of three needs the row itself to say which rule fired.
                "via" => if c.dispatch_family() {
                    "family"
                } else if c.generic_word_family() && !c.taxonomy() {
                    "generic"
                } else if c.role_family() && c.members.len() < TAXONOMY_SIZE {
                    "roles"
                } else if c.taxonomy() {
                    "taxonomy"
                } else {
                    "duplicate"
                },
                "others" => c.members[1..]
                    .iter()
                    .map(|m| format!("{} {}:{}", m.qpath, m.file, m.line))
                    .collect::<Vec<_>>()
                    .join("  "),
            );
            ctx.suggest("concepts", Some(&c.label), today, (&first.file, first.line));
        }
    }

    let gating = clusters
        .iter()
        .filter(|c| c.score() >= GATING_SCORE)
        .count();
    let decls: usize = clusters.iter().map(|c| c.members.len()).sum();
    // Per-view counts, and per-view *gating* counts. Without these the only way
    // to find out which view produced a run's volume was to list every row, and
    // a run capped by `--top` could not answer it at all: a session that gated
    // 66 clusters here left a log from which the views behind ~50 of them could
    // not be recovered. A summary that reports a total nobody can attribute is
    // a number, not an answer.
    let mut by_kind: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for c in &clusters {
        let e = by_kind.entry(c.kind).or_insert((0, 0));
        e.0 += 1;
        e.1 += usize::from(c.score() >= GATING_SCORE);
    }
    let breakdown = by_kind
        .iter()
        .map(|(k, (n, g))| {
            if *g > 0 {
                format!("{}={} ({} gating)", k, n, g)
            } else {
                format!("{}={}", k, n)
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    ctx.out.summary(&format!(
        "({} declaration(s) across {} cluster(s){}{}{}; {}{}; {} item(s) scanned{}{}; \
         explain: concept-drift)",
        decls,
        clusters.len(),
        if gating > 0 {
            format!(
                ", {} at score >= {:.2} (the tier `audit` gates on)",
                gating, GATING_SCORE
            )
        } else {
            String::new()
        },
        if below > 0 {
            format!("; {} below --min-score {:.2}", below, opts.min_score)
        } else {
            String::new()
        },
        if in_generated > 0 {
            format!(
                "; {in_generated} cluster(s) wholly in generated file(s) not listed \
                 (`@generated`: a program writes them and nobody edits them)"
            )
        } else {
            String::new()
        },
        if breakdown.is_empty() {
            "no view fired".to_string()
        } else {
            breakdown
        },
        demotion_note(&clusters),
        corpus.items.len(),
        corpus.cache_note(),
        ctx.waived_note(waived)
    ));
    Ok(Counts {
        total: clusters.len(),
        gating,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::FileFacts;

    fn corpus_of(srcs: &[(&str, &str)]) -> Corpus {
        let files: Vec<crate::parse::ParsedFile> = srcs
            .iter()
            .map(|(path, src)| crate::parse::ParsedFile {
                path: std::path::PathBuf::from(path),
                ast: syn::parse_file(src).expect("parse"),
                module: crate::parse::module_of(
                    std::path::Path::new("."),
                    std::path::Path::new(path),
                ),
                derived: Default::default(),
            })
            .collect();
        let mut c = Corpus::default();
        for f in &files {
            let FileFacts { items, bodies } = crate::facts::derive(f);
            c.items.extend(items);
            c.bodies.extend(bodies);
        }
        c
    }

    #[test]
    fn camel_and_snake_split_the_same_way() {
        assert_eq!(words_of("UserId"), ["user", "id"]);
        assert_eq!(words_of("parse_user_id"), ["parse", "user", "id"]);
        assert_eq!(words_of("HTTPServer"), ["httpserver"]);
        // One-character fragments carry no concept.
        assert_eq!(words_of("T"), Vec::<String>::new());
    }

    /// Three ids over one primitive cluster on the shared word. Named
    /// differently and with no doc sentence in common, they are listed below
    /// the gate (FIELD_REPORTS 2026-12-07 #57); a shared sentence or a
    /// repeated name is what makes them one concept.
    #[test]
    fn three_id_newtypes_over_one_primitive_cluster() {
        let c = corpus_of(&[
            ("src/user.rs", "pub struct UserId(u64);"),
            ("src/order.rs", "pub struct OrderId(u64);"),
            ("src/owner.rs", "pub struct OwnerId(u64);"),
        ]);
        let cl = newtype_clusters(&c);
        assert_eq!(cl.len(), 1, "one cluster, on the shared word");
        assert_eq!(cl[0].members.len(), 3);
        assert_eq!(cl[0].word.as_deref(), Some("id"));
        assert!(cl[0].positional, "all three are suffix-cohort names");
        assert!(
            cl[0].score() < GATING_SCORE,
            "score {:.2} should not gate",
            cl[0].score()
        );
    }

    /// The false positive the shared-word rule exists to prevent: unrelated
    /// concepts that happen to wrap the same primitive.
    #[test]
    fn unrelated_newtypes_over_one_primitive_do_not_cluster() {
        let c = corpus_of(&[(
            "src/units.rs",
            "pub struct Meters(f64); pub struct Celsius(f64); pub struct Volts(f64);",
        )]);
        assert!(newtype_clusters(&c).is_empty());
    }

    /// The top row of the whole check on a real codebase, and pure noise:
    /// eight command structs over one collection. Wrapping a `Vec<NodeId>`
    /// names the command; wrapping a `u64` names the concept.
    #[test]
    fn wrappers_over_a_container_are_the_newtype_pattern_working() {
        let c = corpus_of(&[(
            "src/actions.rs",
            "pub struct ApplyBoolean(Vec<NodeId>);\n\
             pub struct ApplyOffset(Vec<NodeId>);\n\
             pub struct ApplyOutline(Vec<NodeId>);\n\
             pub struct ToggleVisible(Option<NodeId>);\n\
             pub struct ToggleLocked(Option<NodeId>);",
        )]);
        assert!(newtype_clusters(&c).is_empty());
    }

    #[test]
    fn an_alias_and_a_newtype_of_one_concept_land_together() {
        let c = corpus_of(&[
            ("src/a.rs", "pub type UserId = u64;"),
            ("src/b.rs", "pub struct OrderId(u64);"),
        ]);
        let cl = newtype_clusters(&c);
        assert_eq!(cl.len(), 1);
        assert_eq!(cl[0].members.len(), 2);
    }

    #[test]
    fn two_records_with_the_same_fields_cluster() {
        let c = corpus_of(&[
            (
                "src/a.rs",
                "pub struct UserRec { pub id: u64, pub name: String, pub email: String }",
            ),
            (
                "src/b.rs",
                "pub struct Account { pub id: u64, pub name: String, pub email: String }",
            ),
        ]);
        let cl = struct_shape_clusters(&c);
        assert_eq!(cl.len(), 1);
        assert!(
            (cl[0].agreement - 1.0).abs() < 1e-9,
            "field names all agree"
        );
    }

    /// Two two-field structs of the same primitive types are a coincidence
    /// unless their fields are also called the same things.
    #[test]
    fn a_two_field_coincidence_is_not_a_finding() {
        let c = corpus_of(&[(
            "src/geom.rs",
            "pub struct Point { pub x: f64, pub y: f64 } \
             pub struct Extent { pub w: f64, pub h: f64 }",
        )]);
        assert!(struct_shape_clusters(&c).is_empty());
    }

    #[test]
    fn enums_with_mostly_the_same_variants_pair_up() {
        let c = corpus_of(&[
            ("src/a.rs", "pub enum Status { Idle, Busy, Failed }"),
            ("src/b.rs", "pub enum State { Idle, Busy, Failed, Done }"),
            ("src/c.rs", "pub enum Dir { North, South, East }"),
        ]);
        let cl = enum_shape_clusters(&c);
        assert_eq!(cl.len(), 1, "Dir shares nothing with either");
        assert!(cl[0].agreement >= ENUM_JACCARD);
    }

    /// The gap `clones` leaves: same interface, cognate names, bodies that have
    /// already drifted apart.
    #[test]
    fn cognate_fns_with_one_signature_cluster_even_when_bodies_differ() {
        let c = corpus_of(&[
            (
                "src/a.rs",
                "pub fn parse_user(s: &str) -> Result<u64, E> { s.parse().map_err(E::from) }",
            ),
            (
                "src/b.rs",
                "pub fn parse_owner(s: &str) -> Result<u64, E> { Ok(s.trim().parse()?) }",
            ),
        ]);
        let cl = signature_clusters(&c);
        assert_eq!(cl.len(), 1);
        assert_eq!(cl[0].word.as_deref(), Some("parse"));
    }

    /// Every binary has its own `main`; two that return `Result<()>` share an
    /// interface only because the language names the entry point.
    #[test]
    fn binary_entry_points_do_not_cluster() {
        let c = corpus_of(&[
            (
                "server/src/main.rs",
                "async fn main() -> Result<(), E> { serve().await?; Ok(()) }",
            ),
            (
                "src/bin/migrate.rs",
                "fn main() -> Result<(), E> { migrate()?; Ok(()) }",
            ),
            (
                "examples/demo.rs",
                "fn main() -> Result<(), E> { let x = demo()?; show(x); Ok(()) }",
            ),
        ]);
        assert!(signature_clusters(&c).is_empty());
    }

    /// The exemption is for entry points, not for the name: two library fns
    /// called `main` are still a cluster.
    #[test]
    fn a_library_fn_named_main_still_clusters() {
        let c = corpus_of(&[
            (
                "src/a.rs",
                "pub fn main(s: &str) -> Result<u64, E> { s.parse().map_err(E::from) }",
            ),
            (
                "src/b.rs",
                "pub fn main(s: &str) -> Result<u64, E> { Ok(s.trim().parse()?) }",
            ),
        ]);
        assert_eq!(signature_clusters(&c).len(), 1);
    }

    /// And the hand-off: when the bodies *are* identical, `clones` owns the
    /// finding and this check stays quiet rather than reporting it twice.
    #[test]
    fn exact_body_clones_are_left_to_the_clones_check() {
        let body = "{ s.parse().map_err(E::from) }";
        let c = corpus_of(&[
            (
                "src/a.rs",
                &format!("pub fn parse_user(s: &str) -> Result<u64, E> {body}"),
            ),
            (
                "src/b.rs",
                &format!("pub fn parse_owner(s: &str) -> Result<u64, E> {body}"),
            ),
        ]);
        assert!(signature_clusters(&c).is_empty());
    }

    #[test]
    fn one_sentence_written_twice_is_a_finding() {
        let c = corpus_of(&[
            (
                "src/a.rs",
                "/// The canonical identifier for a user in this system.\npub struct UserKey(u64);",
            ),
            (
                "src/b.rs",
                "/// The canonical identifier for a user in this system.\npub struct Principal(u64);",
            ),
        ]);
        assert_eq!(doc_clusters(&c).len(), 1);
    }

    #[test]
    fn a_short_doc_repeated_is_english_not_a_finding() {
        let c = corpus_of(&[
            ("src/a.rs", "/// The name.\npub struct A(String);"),
            ("src/b.rs", "/// The name.\npub struct B(String);"),
        ]);
        assert!(doc_clusters(&c).is_empty());
    }

    /// The measurement that set [`TAXONOMY_SIZE`], as two tests.
    ///
    /// Six constraint kinds declaring `{CpRef, CpRef}` scored 0.87 — the
    /// highest row in the whole check on that codebase — and the reader's word
    /// for it was "inherent taxonomy". Collapsing it would delete the
    /// distinctions the family exists to draw.
    #[test]
    fn a_family_of_six_declarations_is_a_taxonomy_and_does_not_gate() {
        let src: String = [
            "Coincident",
            "Horizontal",
            "Vertical",
            "AlignX",
            "AlignY",
            "LevelH",
        ]
        .iter()
        .map(|k| format!("pub struct {k} {{ pub a: CpRef, pub b: CpRef }}\n"))
        .collect();
        let c = corpus_of(&[("src/kinds.rs", &src), ("src/other.rs", "pub struct X;")]);
        let cl = struct_shape_clusters(&c);
        assert_eq!(cl.len(), 1);
        assert!(cl[0].taxonomy(), "six members is a family");
        assert!(
            cl[0].score() < GATING_SCORE,
            "score {:.2} should not gate",
            cl[0].score()
        );
        assert!(cl[0].score() >= DEFAULT_MIN_SCORE, "…but stays readable");
    }

    /// The check-on-check loop this closes. `metrics` gates a god function and
    /// the prescribed repair is one function per case behind a uniform
    /// interface — which is precisely what `signature` clusters on. Splitting
    /// three functions in a real session cleared six `metrics` findings and
    /// raised five `concepts` ones, all noise, all waived.
    #[test]
    fn a_private_single_module_dispatch_family_is_demoted() {
        // Bodies differ on purpose: identical ones belong to `clones`, which
        // takes them out of this view before it runs.
        let c = corpus_of(&[(
            "src/render/graph.rs",
            "pub struct Svg; pub struct Plot;
             fn draw_guides(s: &mut Svg, p: &Plot) { let _ = (s, p); println!(\"g\"); }
             fn draw_curves(s: &mut Svg, p: &Plot) { if true { let _ = (s, p); } }
             fn draw_geometry(s: &mut Svg, p: &Plot) { let _ = s; let _ = p; }",
        )]);
        let cl = signature_clusters(&c);
        assert_eq!(cl.len(), 1, "still one cluster, just not a finding");
        assert!(cl[0].dispatch_family(), "private, one module, `draw_*`");
        assert!(cl[0].taxonomy(), "so it must not gate");
        assert!(
            cl[0].score() < DEFAULT_MIN_SCORE,
            "score {:.2} should fall out of the default listing",
            cl[0].score()
        );
    }

    /// Each condition carries its own weight, so each is asserted alone. The
    /// cross-module case is the one that matters most: it is the shape of the
    /// single real finding that session had — two cognate `px` methods in two
    /// widgets, a genuine question about whether one scale type serves both.
    #[test]
    fn the_dispatch_family_rule_holds_its_three_conditions() {
        // Public: a duplicated exported interface is the expensive case.
        let public = corpus_of(&[(
            "src/render/graph.rs",
            "pub struct Svg; pub struct Plot;
             pub fn draw_guides(s: &mut Svg, p: &Plot) { let _ = (s, p); println!(\"g\"); }
             pub fn draw_curves(s: &mut Svg, p: &Plot) { if true { let _ = (s, p); } }
             pub fn draw_geometry(s: &mut Svg, p: &Plot) { let _ = s; let _ = p; }",
        )]);
        assert!(
            !signature_clusters(&public)[0].dispatch_family(),
            "exported siblings are not a private table"
        );

        // Two modules: they cannot see each other, which is the drift this
        // check exists to catch.
        let split = corpus_of(&[
            (
                "src/render/graph.rs",
                "pub struct Svg; pub struct Plot;
                 fn draw_guides(s: &mut Svg, p: &Plot) { let _ = (s, p); println!(\"g\"); }
                 fn draw_curves(s: &mut Svg, p: &Plot) { if true { let _ = (s, p); } }",
            ),
            (
                "src/render/number_line.rs",
                "use crate::render::graph::{Svg, Plot};
                 fn draw_axis(s: &mut Svg, p: &Plot) { let _ = s; let _ = p; }",
            ),
        ]);
        assert!(
            !signature_clusters(&split)[0].dispatch_family(),
            "across modules it stays a finding"
        );

        // Two members: a pair is a lead, not yet a family.
        let pair = corpus_of(&[(
            "src/render/graph.rs",
            "pub struct Svg; pub struct Plot;
             fn draw_guides(s: &mut Svg, p: &Plot) { let _ = (s, p); println!(\"g\"); }
             fn draw_curves(s: &mut Svg, p: &Plot) { if true { let _ = (s, p); } }",
        )]);
        assert!(
            !signature_clusters(&pair)[0].dispatch_family(),
            "two is not a table"
        );
    }

    /// …while the shape the same run *did* act on — one parameter struct
    /// declared twice, in two modules — must still gate. Its whole point is
    /// that it has few members.
    #[test]
    fn one_struct_declared_twice_across_modules_still_gates() {
        let c = corpus_of(&[
            (
                "src/model/outline.rs",
                "pub struct OutlineParams { pub start: CapStyle, pub end: CapStyle, pub width: f64 }",
            ),
            (
                "src/composite/outline.rs",
                "pub struct Outline { pub start: CapStyle, pub end: CapStyle, pub width: f64 }",
            ),
        ]);
        let cl = struct_shape_clusters(&c);
        assert_eq!(cl.len(), 1);
        assert!(!cl[0].taxonomy());
        assert!(
            cl[0].score() >= GATING_SCORE,
            "score {:.2} should gate",
            cl[0].score()
        );
    }

    #[test]
    fn a_pair_in_one_module_reports_but_does_not_gate() {
        let c = corpus_of(&[("src/ids.rs", "struct UserId(u64); struct OrderId(u64);")]);
        let cl = newtype_clusters(&c);
        assert_eq!(cl.len(), 1);
        assert!(cl[0].score() >= DEFAULT_MIN_SCORE, "still worth reading");
        assert!(
            cl[0].score() < GATING_SCORE,
            "score {:.2} should not gate",
            cl[0].score()
        );
    }

    #[test]
    fn waiver_keys_are_spellable_inside_a_waiver_comment() {
        let c = corpus_of(&[
            ("src/a.rs", "pub struct UserId(u64);"),
            ("src/b.rs", "pub struct OrderId(u64);"),
        ]);
        for cl in newtype_clusters(&c) {
            assert!(
                !cl.label.contains(char::is_whitespace) && !cl.label.contains(')'),
                "{} is not typeable inside ok(concepts/…)",
                cl.label
            );
        }
    }
}
