//! `near-clones` — two bodies that were one body until somebody edited one.
//!
//! # Why `clones` cannot answer this
//!
//! [`crate::clones`] is EXACT by design and says so: two bodies in a group are
//! token-identical after alpha-renaming, with no similarity threshold. That cut
//! makes its findings believable, and it has one consequence nobody wants —
//! **the check goes quiet at exactly the moment the copies start to diverge.**
//! Two byte-identical copies of a helper are a maintenance smell. The same two
//! copies after one of them gains a bug fix are a *defect*, and that is the
//! version `clones` stops reporting.
//!
//! # How a near clone is found without a similarity metric
//!
//! Not by scoring how alike two bodies look. Every body is canonicalized into a
//! **skeleton** — punctuation, delimiters and leaf positions — and a list of
//! **leaves**: the idents and literals that sat in those positions, with the
//! function's own bindings already alpha-renamed ([`crate::facts`]).
//!
//! Two bodies that differ only at leaf positions therefore have a *byte-equal*
//! skeleton. So bucketing on the skeleton is not an optimisation, it is the
//! definition: everything in one bucket has identical structure, identical
//! token count and identical control flow, and the only question left is how
//! many of the leaves disagree. That question is answered by a positional
//! comparison, not an edit distance, so a row says something exact — "these two
//! differ in one leaf, and that leaf is `users` against `orders`".
//!
//! It is also what makes the search affordable: one linear pass to bucket, then
//! small within-bucket comparisons, rather than the quadratic all-pairs sweep a
//! real similarity metric would need.
//!
//! # Precision
//!
//! EXACT about *what* differs; a judgment call about whether it should. Two
//! bodies differing in one literal are sometimes two jobs that legitimately
//! share a shape (`min` and `max`, `left` and `right`) — the check ranks a
//! one-leaf difference highest precisely because that is where both the worst
//! copy-paste bugs and the most deliberate twins live. The row names the
//! difference so the reader can tell them apart in one glance instead of
//! opening two files.

use std::collections::BTreeMap;

use crate::context::{AnalysisCtx, Counts};
use crate::corpus::Corpus;
use crate::emit::{row, site};
use crate::facts::BodyFact;

/// Leaves that may differ before two bodies stop being versions of one body.
///
/// Two is the useful default rather than one. A drifted copy usually differs in
/// the fixed thing *and* in something the fix dragged along — a renamed local
/// that alpha-renaming cannot absorb because it became a different call, or a
/// changed constant beside a changed method. One catches the cleanest cases and
/// misses the common one; past three the rows stop being "the same code" in any
/// sense a reader will accept.
pub const DEFAULT_MAX_DIFF: usize = 2;

/// Same floor as `clones`, and for the same reason: two copies of a three-token
/// accessor say something about Rust, not about the codebase.
pub const DEFAULT_MIN_TOKENS: usize = 24;

/// The score at or above which a pair is a gating `audit` finding.
///
/// Tuned so the gate admits "a substantial body, duplicated under one name,
/// differing in a single leaf" — the shape where one copy has a fix and the
/// other does not, and where the row already tells you which leaf to look at.
pub const GATING_SCORE: f64 = 0.75;

/// Bodies sharing one skeleton, past which the bucket is reported rather than
/// expanded.
///
/// A skeleton shared by dozens of functions is a shape the language or a macro
/// imposes — `impl Display` bodies, generated accessors, exhaustive match arms
/// — and every pair inside it is a coincidence of form. Expanding it would emit
/// hundreds of rows and bury the real findings. The cap announces itself, per
/// this tool's rule that a silent truncation reads as "that is all there is".
pub(crate) const MAX_BUCKET: usize = 12;

/// One pair of bodies that differ in a few leaves.
struct Pair<'a> {
    a: &'a BodyFact,
    b: &'a BodyFact,
    /// Positions whose leaves disagree, as `(a_leaf, b_leaf)`.
    diffs: Vec<(&'a str, &'a str)>,
    tokens: usize,
    same_name: bool,
    same_dir: bool,
    /// How many bodies are in this pair's family (see [`spanning_pairs`]).
    family: usize,
    /// Both bodies implement a trait method — the shape was dictated, not
    /// chosen. See [`Pair::score`].
    dictated: bool,
    /// Every differing leaf is each fn's own name, projected into its body.
    /// See [`self_named`].
    self_named: bool,
    /// Every differing leaf is a whole SQL statement. See [`sql_only`].
    sql_only: bool,
    /// A short body whose differing leaves are names it uses once. See
    /// [`subject_only`].
    subject_only: bool,
    /// Two short bodies of different types, each binding shared code to its
    /// own constants. See [`own_bindings`].
    own_bindings: bool,
    /// Waiver key and row identity.
    label: String,
}

impl Pair<'_> {
    /// Rank: how close the two are, how much code that covers, and how strongly
    /// they claim to be one thing.
    ///
    /// Closeness leads, which is the inversion this check exists to make. Every
    /// other duplication rank in this tool asks "how much is duplicated"; here
    /// the interesting quantity is how *little* is not, because one differing
    /// leaf between two forty-token bodies is either a fix that landed once or
    /// a bug that was pasted twice, and both are worth a reader's next minute.
    ///
    /// # The trait-impl demotion, and why it is a demotion
    ///
    /// A run over a 2372-body codebase gated **42 of 82** pairs, and the top of
    /// the list was per-variant trait boilerplate: `viz_endpoints` on nine
    /// constraint kinds, `collected` on six wizards, `apply` on two actions.
    /// Rust cannot abstract over a field inside an enum variant, so N sibling
    /// types implementing one trait *must* produce N bodies of one shape — the
    /// trait dictated it, and the author had no other way to write it.
    ///
    /// Not an exclusion, though. In that same run `Distance::residuals` and
    /// `Radius::residuals` — two trait impls — were the same equation under two
    /// field names, and consolidating them was the session's real find. So the
    /// class is ranked down rather than filtered out: it stays readable, and it
    /// stops crowding the gate.
    fn score_unrounded(&self, max_diff: usize) -> f64 {
        let n = self.diffs.len() as f64;
        let span = max_diff.max(1) as f64;
        // 1 differing leaf → 1.0, falling linearly to the cap.
        let closeness = (1.0 - (n - 1.0) / span).clamp(0.0, 1.0);
        let bulk = (self.tokens as f64 / 40.0).min(1.0);
        let named = if self.same_name { 0.15 } else { 0.0 };
        let local = if self.same_dir { 0.05 } else { 0.0 };
        let raw = 0.30 + 0.25 * closeness + 0.20 * bulk + named + local;
        // Enough to move the boilerplate below the gate while leaving the
        // biggest, closest pairs — the `residuals` shape — above it.
        let dictated = if self.dictated { 0.20 } else { 0.0 };
        // Same weight, same reasoning: a per-RPC wrapper surface has one body
        // per method because the generated client has one method per RPC.
        let self_named =
            if self.self_named || self.sql_only || self.subject_only || self.own_bindings {
                0.20
            } else {
                0.0
            };
        (raw - dictated - self_named).clamp(0.0, 1.0)
    }

    /// The score, rounded to the two decimals every row prints. A tiered gate
    /// compares this value and the row budget reads the printed one; rounded
    /// once here they cannot disagree, as 0.745 shown as "0.75" did
    /// (FIELD_REPORTS 2026-12-06 #25).
    fn score(&self, max_diff: usize) -> f64 {
        crate::emit::round2(self.score_unrounded(max_diff))
    }

    /// `users→orders, 3→5` — the drift itself, capped so a row stays a row.
    fn delta(&self) -> String {
        delta_of(&self.diffs)
    }
}

/// Is every difference between two bodies just each fn's own name?
///
/// `move_job` calling `.move_job(…)` on a generated client and `close_job`
/// calling `.close_job(…)`, each with its own `MoveJobRequest` /
/// `CloseJobRequest`, differ only where each spells *itself*: a client's
/// one-method-per-RPC surface (FIELD_REPORTS 2026-12-06 #7). Nothing can be
/// factored out of that without a macro, and it is not the drift this check
/// hunts — a fix that landed in one copy changes a leaf that is *not* the
/// copy's own name. Ranked down rather than dropped, like trait boilerplate.
///
/// A body's identity is also its crate when the two sit in different crates:
/// each portal's `shell` passing `"/pkg/chopper.css"` and `CHOPPER_CSS`
/// against `"/pkg/denarius.css"` and `DENARIUS_CSS` differs only where each
/// names its own binary (FIELD_REPORTS 2026-12-06 #18).
fn self_named(a: &BodyFact, b: &BodyFact, diffs: &[(&str, &str)]) -> bool {
    fn norm(s: &str) -> String {
        s.chars()
            .filter(|c| *c != '_' && *c != '-')
            .flat_map(char::to_lowercase)
            .collect()
    }
    let crate_name = |f: &str| {
        let c = crate::concepts::crate_of(f);
        norm(c.rsplit('/').next().unwrap_or(""))
    };
    let mut ids_a = vec![norm(&a.name)];
    let mut ids_b = vec![norm(&b.name)];
    let (ca, cb) = (crate_name(&a.file), crate_name(&b.file));
    if !ca.is_empty() && !cb.is_empty() && ca != cb {
        ids_a.push(ca);
        ids_b.push(cb);
    }
    let own = |leaf: &str, ids: &[String], other: &[String]| {
        let l = norm(leaf);
        ids.iter()
            .zip(other)
            .any(|(i, o)| i != o && !i.is_empty() && l.contains(i.as_str()))
    };
    !diffs.is_empty()
        && diffs
            .iter()
            .all(|(x, y)| own(x, &ids_a, &ids_b) && own(y, &ids_b, &ids_a))
}

/// Is every difference a whole SQL statement, one string literal against
/// another? Two repository methods that bind, execute and `?` the same way
/// differ in the query they run — a different table, columns and `WHERE` in
/// one leaf — and share only the driver's call shape (FIELD_REPORTS
/// 2026-12-06 #22). Ranked down like [`self_named`]; still listed, because a
/// predicate one statement has and its twin lacks is worth a reader's look.
fn sql_only(diffs: &[(&str, &str)]) -> bool {
    !diffs.is_empty()
        && diffs
            .iter()
            .all(|(a, b)| sql_statement(a) && sql_statement(b))
}

/// Is this leaf a string literal holding a whole SQL statement?
fn sql_statement(leaf: &str) -> bool {
    let body = leaf
        .trim_start_matches('r')
        .trim_matches('#')
        .trim_matches('"')
        .trim_start();
    let head: String = body
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect::<String>()
        .to_ascii_uppercase();
    matches!(
        head.as_str(),
        "SELECT" | "INSERT" | "UPDATE" | "DELETE" | "WITH" | "UPSERT" | "MERGE"
    )
}

/// The tables a SQL statement names: the word after each `FROM`, `INTO`,
/// `UPDATE`, `JOIN` and `TABLE`, lowercased, unquoted, keywords skipped (`DO
/// UPDATE SET`, `FROM (SELECT …)`, `JOIN LATERAL`).
fn sql_tables(stmt: &str) -> std::collections::BTreeSet<String> {
    const KEYWORDS: &[&str] = &[
        "SET", "SELECT", "LATERAL", "ONLY", "WITH", "VALUES", "IF", "EXISTS", "NOT",
    ];
    let words: Vec<String> = stmt
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    let mut out = std::collections::BTreeSet::new();
    for pair in words.windows(2) {
        let head = pair[0].to_ascii_uppercase();
        if !matches!(head.as_str(), "FROM" | "INTO" | "UPDATE" | "JOIN" | "TABLE") {
            continue;
        }
        let next = &pair[1];
        if KEYWORDS.contains(&next.to_ascii_uppercase().as_str()) {
            continue;
        }
        out.insert(next.to_ascii_lowercase());
    }
    out
}

/// Is some differing leaf two SQL statements about different tables?
///
/// Two repository functions that are each one `sqlx::query("<SQL>").bind(…)
/// .execute(db).await?` differ in the statement, and the statement is the
/// whole function: `UPDATE list SET deleted_at = now() …` against `UPDATE
/// note SET deleted_at = now() …` is two operations on two tables, and the
/// statement cannot be a parameter (FIELD_REPORTS 2026-12-17 #111). Such a
/// pair is not a clone, whatever else differs beside the statement (a
/// `fetch_one` against a `fetch_all` only says so twice), and is no edge of a
/// family either, so every new soft-deleted table does not grow one. Two
/// statements on the *same* table
/// stay a candidate, ranked down by [`sql_only`]: there, a predicate one has
/// and the other lacks may be the drift.
fn different_tables(diffs: &[(&str, &str)]) -> bool {
    diffs.iter().any(|(a, b)| {
        if !(sql_statement(a) && sql_statement(b)) {
            return false;
        }
        let (ta, tb) = (sql_tables(a), sql_tables(b));
        !ta.is_empty() && !tb.is_empty() && ta != tb
    })
}

/// Is this a short body whose every difference is a name it uses once — the
/// type a constructor builds, the field a one-line lookup searches?
///
/// `ActivityDomain::new(repo.clone())` against `DailyLearnDomain::new(..)` in
/// two services' `new` (FIELD_REPORTS 2026-12-07 #37), `t.uses.iter().any(..)`
/// against `t.contrasts.iter().any(..)` in two predicates over one table
/// (#48), `is_zone_member` against `is_zone_admin` in two one-call wrappers
/// (#25): the name is the whole meaning of each body, and the body is too short
/// for anything but a generic or a macro to take it out. A drift worth gating
/// is a fix in a substantial body, or a literal that changed (`max(1)` against
/// `max(0)`), and neither is this. Ranked down like [`self_named`], still
/// listed.
fn subject_only(a: &BodyFact, b: &BodyFact, diffs: &[(&str, &str)]) -> bool {
    /// Under the token count at which `bulk` saturates: not a substantial body.
    const SHORT: usize = 40;
    fn name(leaf: &str) -> bool {
        leaf.chars()
            .next()
            .is_some_and(|c| c.is_alphabetic() || c == '_')
            && leaf.chars().all(|c| c.is_alphanumeric() || c == '_')
    }
    let once =
        |leaves: &[String], leaf: &str| leaves.iter().filter(|l| l.as_str() == leaf).count() == 1;
    a.tokens < SHORT
        && !diffs.is_empty()
        && diffs
            .iter()
            .all(|(x, y)| name(x) && name(y) && once(&a.leaves, x) && once(&b.leaves, y))
}

/// Are these two short bodies of *different* types, each binding shared code
/// to its own constants: a constructor building its own `Self`, or a body
/// that is one call to a helper both share?
///
/// `Kerning::parse` calls `otl::feature_subtables(data, gpos, b"kern", PAIR,
/// EXTENSION)` and returns `Ok(Self { lookups })`; `Ligatures::parse` makes
/// the same call with `b"ccmp"` and `LIGATURE` (FIELD_REPORTS 2026-12-13
/// #101). The shared logic is already the helper; what differs is each
/// type's own table, tag and lookup kind, and a function over both would
/// take the same constants and still return a different type each time.
///
/// `Es256Key::sign` is `sign_jwt(Algorithm::ES256, …).unwrap_or_else(|| panic!
/// ("ES256 …"))` and `Rs256Key::sign` the same with `RS256` and its own panic
/// text (FIELD_REPORTS 2026-12-18 #115): the shared body was already pulled
/// into `sign_jwt`, as the check's own repair says, and what is left is each
/// type's binding of it, which a function over both would take as the same
/// two constants. Ranked down like [`self_named`], still listed: a constant
/// that drifted between two such types is worth a reader's look, not the gate.
fn own_bindings(a: &BodyFact, b: &BodyFact) -> bool {
    /// Under the token count at which `bulk` saturates: not a substantial body.
    const SHORT: usize = 40;
    let owner = |q: &str| q.rsplit_once("::").map(|(o, _)| o.to_string());
    let builds_self = |f: &BodyFact| f.leaves.iter().any(|l| l == "Self");
    // Methods of two types (`jwt::Es256Key`), not free fns of two modules.
    let of_a_type = |f: &BodyFact| {
        owner(&f.qpath).is_some_and(|o| {
            o.rsplit("::")
                .next()
                .is_some_and(|t| t.starts_with(|c: char| c.is_uppercase()))
        })
    };
    let shared_helper = of_a_type(a)
        && of_a_type(b)
        && match (delegates_to(a), delegates_to(b)) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        };
    a.tokens < SHORT
        && b.tokens < SHORT
        && ((builds_self(a) && builds_self(b)) || shared_helper)
        && owner(&a.qpath).is_some()
        && owner(&a.qpath) != owner(&b.qpath)
}

/// The function a body is one call to: `{ sign_jwt(…).unwrap_or_else(…) }` →
/// `sign_jwt`. The body is a single expression (no `;`) that opens with a
/// call to a path; the path names no binding (`_0`), no `self`/`Self` (each
/// type's own, so not shared) and no tuple constructor (`Ok(…)`, `Some(…)`).
fn delegates_to(f: &BodyFact) -> Option<String> {
    use crate::facts::LEAF;
    if f.skeleton.contains(';') {
        return None;
    }
    let mut rest = f.skeleton.strip_prefix('{')?;
    let mut n = 0usize;
    loop {
        rest = rest.strip_prefix(LEAF)?;
        n += 1;
        match rest.strip_prefix("::") {
            Some(r) => rest = r,
            None => break,
        }
    }
    if !rest.starts_with('(') {
        return None;
    }
    let path = f.leaves.get(..n)?;
    let named = |l: &String| {
        !(l == "self" || l == "Self" || (l.starts_with('_') && l[1..].parse::<u32>().is_ok()))
    };
    let callee = path.last()?;
    let function = callee
        .chars()
        .next()
        .is_some_and(|c| c.is_lowercase() || c == '_');
    (path.iter().all(named) && function).then(|| path.join("::"))
}

/// `users→orders, 3→5`: the differing leaves of a pair, capped at three so a
/// row stays a row. Shared with `clones --cascade`'s near pairs.
pub(crate) fn delta_of(diffs: &[(&str, &str)]) -> String {
    let shown: Vec<String> = diffs
        .iter()
        .take(3)
        .map(|(a, b)| format!("{}→{}", a, b))
        .collect();
    if diffs.len() > 3 {
        format!("{}, +{} more", shown.join(", "), diffs.len() - 3)
    } else {
        shown.join(", ")
    }
}

fn dir_of(file: &str) -> &str {
    file.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
}

/// The positions at which two leaf lists disagree, or `None` if they are not
/// comparable.
///
/// Equal lengths are guaranteed by construction — one skeleton placeholder per
/// leaf — so an inequality here would mean the canonicalizer and the skeleton
/// had drifted apart. Returning `None` rather than asserting keeps a corrupt
/// cache entry from aborting a run, and the bucket simply reports nothing.
fn leaf_diffs<'a>(a: &'a [String], b: &'a [String]) -> Option<Vec<(&'a str, &'a str)>> {
    if a.len() != b.len() {
        return None;
    }
    Some(
        a.iter()
            .zip(b.iter())
            .filter(|(x, y)| x != y)
            .map(|(x, y)| (x.as_str(), y.as_str()))
            .collect(),
    )
}

/// Reduce a family of mutually-near bodies to the pairs that connect it.
///
/// Six sibling visitors that differ in one literal are one finding, and the
/// all-pairs reading of them is fifteen rows. Worse than verbose: the fifteen
/// crowd every other check out of the top of an `audit`, and the reader cannot
/// tell from any one row that the other fourteen describe the same family.
///
/// So the qualifying pairs are treated as edges of a graph and a **minimum
/// spanning forest** is taken over them, cheapest edge first (Kruskal). Every
/// emitted row is still a real, checkable claim about two named functions —
/// nothing is invented or merged — and a family of *n* bodies produces *n − 1*
/// rows that chain through it, led by its closest pair. `family` on each row
/// says how large the family it belongs to is, so one row is enough to know
/// there are others.
pub(crate) fn spanning_pairs(
    mut edges: Vec<(usize, usize, usize)>,
    n: usize,
) -> Vec<(usize, usize)> {
    // Cheapest first, then by index so the choice among equal-cost edges is
    // deterministic across runs.
    edges.sort_by_key(|&(d, i, j)| (d, i, j));
    let mut parent: Vec<usize> = (0..n).collect();
    let mut kept = Vec::new();
    for (_, i, j) in edges {
        let (ri, rj) = (uf_find(&mut parent, i), uf_find(&mut parent, j));
        if ri == rj {
            continue;
        }
        parent[ri] = rj;
        kept.push((i, j));
    }
    kept
}

/// Union-find root of `x`, with path compression.
fn uf_find(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        parent[x] = parent[parent[x]];
        x = parent[x];
    }
    x
}

/// Size of each index's component, after [`spanning_pairs`] has joined them.
pub(crate) fn family_sizes(pairs: &[(usize, usize)], n: usize) -> Vec<usize> {
    let mut parent: Vec<usize> = (0..n).collect();
    for &(i, j) in pairs {
        let (ri, rj) = (uf_find(&mut parent, i), uf_find(&mut parent, j));
        if ri != rj {
            parent[ri] = rj;
        }
    }
    let mut count = vec![0usize; n];
    for i in 0..n {
        let r = uf_find(&mut parent, i);
        count[r] += 1;
    }
    (0..n)
        .map(|i| {
            let r = uf_find(&mut parent, i);
            count[r]
        })
        .collect()
}

pub struct Opts {
    pub min_tokens: usize,
    pub max_diff: usize,
    pub min_score: f64,
}

pub fn run(ctx: &AnalysisCtx, corpus: &Corpus, opts: &Opts) -> anyhow::Result<usize> {
    Ok(run_counted(ctx, corpus, opts)?.total)
}

pub fn run_counted(ctx: &AnalysisCtx, corpus: &Corpus, opts: &Opts) -> anyhow::Result<Counts> {
    let mut buckets: BTreeMap<&str, Vec<&BodyFact>> = BTreeMap::new();
    for b in &corpus.bodies {
        if b.tokens >= opts.min_tokens {
            buckets.entry(b.skeleton.as_str()).or_default().push(b);
        }
    }
    let scanned: usize = buckets.values().map(Vec::len).sum();

    // Two bodies both in generated files are no pair: neither can be edited by
    // hand (#55). Left out as edges, so they cannot carry a family either.
    let generated = ctx.generated_files();
    let mut pairs: Vec<Pair> = Vec::new();
    let mut skipped_buckets = 0usize;
    let mut skipped_bodies = 0usize;
    for members in buckets.values() {
        if members.len() < 2 {
            continue;
        }
        if members.len() > MAX_BUCKET {
            skipped_buckets += 1;
            skipped_bodies += members.len();
            continue;
        }
        let mut edges: Vec<(usize, usize, usize)> = Vec::new();
        for i in 0..members.len() {
            for j in i + 1..members.len() {
                let Some(diffs) = leaf_diffs(&members[i].leaves, &members[j].leaves) else {
                    continue;
                };
                // Zero differences is an exact clone; `clones` owns those, and
                // reporting them here would double-count every one of them.
                if diffs.is_empty() || diffs.len() > opts.max_diff {
                    continue;
                }
                if generated.contains(&members[i].file) && generated.contains(&members[j].file) {
                    continue;
                }
                // Static SQL on different tables: two operations that share
                // only the driver's call shape. See [`different_tables`].
                if different_tables(&diffs) {
                    continue;
                }
                edges.push((diffs.len(), i, j));
            }
        }
        let spanning = spanning_pairs(edges, members.len());
        let sizes = family_sizes(&spanning, members.len());
        for &(i, j) in &spanning {
            let (a, b) = if (members[i].file.as_str(), members[i].line)
                <= (members[j].file.as_str(), members[j].line)
            {
                (members[i], members[j])
            } else {
                (members[j], members[i])
            };
            let same_name = a.name == b.name;
            let label = if same_name {
                a.name.clone()
            } else {
                format!("{}/{}", a.name, b.name)
            };
            let diffs = leaf_diffs(&a.leaves, &b.leaves).unwrap_or_default();
            pairs.push(Pair {
                self_named: self_named(a, b, &diffs),
                sql_only: sql_only(&diffs),
                subject_only: subject_only(a, b, &diffs),
                own_bindings: own_bindings(a, b),
                diffs,
                tokens: a.tokens,
                same_name,
                same_dir: dir_of(&a.file) == dir_of(&b.file),
                dictated: a.in_trait_impl && b.in_trait_impl,
                family: sizes[i],
                label,
                a,
                b,
            });
        }
    }

    // `--changed-since` keeps a pair when either end moved: the finding is the
    // divergence between them, and it is actionable from either side.
    if ctx.changed.is_some() {
        pairs.retain(|p| ctx.in_scope(&p.a.file) || ctx.in_scope(&p.b.file));
    }

    // The tier `audit` gates on is applied below — after this retain, because a
    // suppressed row must not be counted at all. Telling the ledger which side
    // of it each hit falls on is what makes `hits` mean "suppressed something
    // the audit battery would have gated on", which is what the column claims.
    // Multi-site: the finding is the pair, so either half can carry it.
    let waived = ctx.retain_unsuppressed_multi(
        "near-clones",
        &mut pairs,
        |p| {
            vec![
                crate::suppress::Site::keyed(p.a.file.as_str(), p.a.line, &p.label),
                crate::suppress::Site::keyed(p.b.file.as_str(), p.b.line, &p.label),
            ]
        },
        |p| p.score(opts.max_diff) >= opts.min_score && p.score(opts.max_diff) >= GATING_SCORE,
    );

    let below = {
        let n = pairs.len();
        pairs.retain(|p| p.score(opts.max_diff) >= opts.min_score);
        n - pairs.len()
    };

    pairs.sort_by(|x, y| {
        y.score(opts.max_diff)
            .total_cmp(&x.score(opts.max_diff))
            .then_with(|| x.diffs.len().cmp(&y.diffs.len()))
            .then_with(|| x.a.file.cmp(&y.a.file))
            .then_with(|| x.a.line.cmp(&y.a.line))
    });

    if !ctx.summary {
        let today = crate::suppress::Date::today();
        for p in &pairs {
            row!(
                ctx.out,
                "what" => p.label.clone(),
                "score" => format!("{:.2}", p.score(opts.max_diff)),
                "diffs" => p.diffs.len().to_string(),
                "family" => p.family.to_string(),
                "tokens" => p.tokens.to_string(),
                "delta" => p.delta(),
                "at" => site(&p.a.file, p.a.line),
                "fn" => p.a.qpath.clone(),
                "vs_at" => site(&p.b.file, p.b.line),
                "vs" => p.b.qpath.clone(),
                // Appended rather than inserted: every column before it keeps
                // the position an existing `awk` reads it at. It says why a row
                // scores what it does — `trait-impl` is the demoted class.
                "via" => if p.dictated { "trait-impl" } else { "free" },
            );
            ctx.suggest("near-clones", Some(&p.label), today, (&p.a.file, p.a.line));
        }
    }

    if skipped_buckets > 0 {
        ctx.out.row_note(&format!(
            "(note: {} shared-shape group(s) covering {} bod(ies) were larger than {} members \
             and were not expanded — a shape that many functions share is imposed by a macro \
             or by the language, not copy-pasted)",
            skipped_buckets, skipped_bodies, MAX_BUCKET
        ));
    }

    let gating = pairs
        .iter()
        .filter(|p| p.score(opts.max_diff) >= GATING_SCORE)
        .count();
    ctx.out.summary(&format!(
        "({} near-duplicate pair(s){}{}; {} bod(ies) scanned; max_diff={} min_tokens={}{}{}; \
         explain: replication)",
        pairs.len(),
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
        scanned,
        opts.max_diff,
        opts.min_tokens,
        corpus.cache_note(),
        ctx.waived_note(waived)
    ));
    Ok(Counts {
        total: pairs.len(),
        gating,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bodies(srcs: &[(&str, &str)]) -> Corpus {
        let mut c = Corpus::default();
        for (path, src) in srcs {
            let pf = crate::parse::ParsedFile {
                path: std::path::PathBuf::from(path),
                ast: syn::parse_file(src).expect("parse"),
                module: "m".into(),
                derived: Default::default(),
            };
            let f = crate::facts::derive(&pf);
            c.items.extend(f.items);
            c.bodies.extend(f.bodies);
        }
        c
    }

    /// A copy that gained a fix. The literal is the whole finding, and the row
    /// must be able to name it.
    #[test]
    fn one_differing_literal_is_a_near_clone_and_the_delta_names_it() {
        let c = bodies(&[
            (
                "src/a.rs",
                r#"fn purge(d: &D, n: usize) -> Result<()> {
                       let rows = d.query("DELETE FROM users WHERE age > ?", n)?;
                       log::info!("purged {} rows", rows);
                       Ok(())
                   }"#,
            ),
            (
                "src/b.rs",
                r#"fn purge(d: &D, n: usize) -> Result<()> {
                       let rows = d.query("DELETE FROM orders WHERE age > ?", n)?;
                       log::info!("purged {} rows", rows);
                       Ok(())
                   }"#,
            ),
        ]);
        assert_eq!(c.bodies.len(), 2);
        let d = leaf_diffs(&c.bodies[0].leaves, &c.bodies[1].leaves).expect("comparable");
        assert_eq!(d.len(), 1);
        assert!(d[0].0.contains("users") && d[0].1.contains("orders"));
    }

    /// The hand-off to `clones`: identical bodies are not near clones.
    #[test]
    fn an_exact_copy_is_left_to_the_clones_check() {
        let src = r#"fn f(d: &D) -> Result<()> {
                         let rows = d.query("DELETE FROM users", 1)?;
                         log::info!("purged {} rows", rows);
                         Ok(())
                     }"#;
        let c = bodies(&[("src/a.rs", src), ("src/b.rs", src)]);
        let d = leaf_diffs(&c.bodies[0].leaves, &c.bodies[1].leaves).expect("comparable");
        assert!(d.is_empty());
    }

    /// Different structure must never enter one bucket, or the positional
    /// comparison would be lining up unrelated leaves.
    #[test]
    fn a_pair_differing_only_in_its_sql_statement_is_driver_shaped() {
        let diffs = [(
            r##"r#" UPDATE a SET x = $2 WHERE id = $1 "#"##,
            r##"r#" UPDATE b SET y = $2 WHERE id = $1 "#"##,
        )];
        assert!(sql_only(&diffs));
        assert!(!sql_only(&[("\"users\"", "\"orders\"")]));
    }

    /// FIELD_REPORTS 2026-12-17 #111: the table is what a repository
    /// function's statement is about; a different one is a different operation.
    #[test]
    fn statements_on_different_tables_are_not_a_pair() {
        let list = r#""UPDATE list SET deleted_at = now() WHERE id = $2""#;
        let note = r#""UPDATE note SET deleted_at = now() WHERE id = $2""#;
        let list2 = r#""UPDATE list SET deleted_at = now() WHERE id = $2 AND x""#;
        assert!(different_tables(&[(list, note)]));
        assert!(!different_tables(&[(list, list2)]));
        assert!(different_tables(&[
            (list, note),
            ("fetch_one", "fetch_all")
        ]));
        assert!(!different_tables(&[
            (list, list2),
            ("fetch_one", "fetch_all")
        ]));
        assert_eq!(
            sql_tables("INSERT INTO a (x) VALUES (1) ON CONFLICT (x) DO UPDATE SET x = 2"),
            ["a".to_string()].into()
        );
        assert_eq!(
            sql_tables("SELECT * FROM s.a JOIN LATERAL (SELECT 1 FROM b) q ON true"),
            ["b".to_string(), "s.a".to_string()].into()
        );
    }

    #[test]
    fn restructured_code_is_not_a_near_clone() {
        let c = bodies(&[
            (
                "src/a.rs",
                "fn f(x: T) -> u32 { let y = x.a(); y + x.b() + x.c() }",
            ),
            (
                "src/b.rs",
                "fn g(x: T) -> u32 { x.a() + x.b() + x.c() + 1 }",
            ),
        ]);
        assert_ne!(c.bodies[0].skeleton, c.bodies[1].skeleton);
    }

    fn pair<'a>(
        a: &'a BodyFact,
        b: &'a BodyFact,
        diffs: usize,
        tokens: usize,
        named: bool,
    ) -> Pair<'a> {
        Pair {
            a,
            b,
            diffs: (0..diffs).map(|_| ("x", "y")).collect(),
            tokens,
            same_name: named,
            same_dir: true,
            dictated: false,
            self_named: false,
            sql_only: false,
            subject_only: false,
            own_bindings: false,
            family: 2,
            label: "l".into(),
        }
    }

    fn body(name: &str, file: &str) -> BodyFact {
        BodyFact {
            name: name.into(),
            qpath: format!("m::{name}"),
            file: file.into(),
            line: 1,
            end: 9,
            tokens: 40,
            skeleton: "·".into(),
            leaves: vec!["a".into()],
            in_trait_impl: false,
            value: false,
        }
    }

    /// Closeness leads the rank: the pair that differs least is the pair most
    /// likely to be one fix that landed once.
    #[test]
    fn fewer_differences_rank_higher() {
        let (a, b) = (body("f", "src/a.rs"), body("f", "src/b.rs"));
        let one = pair(&a, &b, 1, 40, true);
        let two = pair(&a, &b, 2, 40, true);
        assert!(one.score(2) > two.score(2));
        assert!(
            one.score(2) >= GATING_SCORE,
            "a big single-leaf divergence under one name should gate ({:.2})",
            one.score(2)
        );
    }

    #[test]
    fn a_small_differently_named_pair_does_not_gate() {
        let (a, b) = (body("encode", "src/a.rs"), body("write", "src/b.rs"));
        let p = pair(&a, &b, 2, 24, false);
        assert!(p.score(2) < GATING_SCORE, "score {:.2}", p.score(2));
    }

    /// Six sibling visitors differing in one literal are one family, not
    /// fifteen findings. The spanning forest is what keeps a clique from
    /// crowding every other check out of an `audit`.
    #[test]
    fn a_family_of_six_yields_five_rows_not_fifteen() {
        let mut edges = Vec::new();
        for i in 0..6 {
            for j in i + 1..6 {
                edges.push((1usize, i, j));
            }
        }
        let kept = spanning_pairs(edges, 6);
        assert_eq!(kept.len(), 5);
        assert!(family_sizes(&kept, 6).iter().all(|&n| n == 6));
    }

    /// Two independent families in one bucket must stay independent.
    #[test]
    fn disjoint_families_are_not_joined() {
        let kept = spanning_pairs(vec![(1, 0, 1), (1, 2, 3)], 4);
        assert_eq!(kept.len(), 2);
        assert_eq!(family_sizes(&kept, 4), vec![2, 2, 2, 2]);
    }

    /// Kruskal takes the cheapest edges, so the rows a reader sees first are
    /// the closest pairs in the family rather than an arbitrary chain.
    #[test]
    fn the_closest_pair_is_the_one_kept() {
        // 0–1 differ in 2, 0–2 and 1–2 differ in 1. A spanning tree of three
        // nodes has two edges; both cheap ones must win.
        let kept = spanning_pairs(vec![(2, 0, 1), (1, 0, 2), (1, 1, 2)], 3);
        assert_eq!(kept.len(), 2);
        assert!(
            !kept.contains(&(0, 1)),
            "the expensive edge should be dropped"
        );
    }

    /// Per-variant trait boilerplate must not crowd the gate — 42 of 82 pairs
    /// on a real codebase were this shape — while the biggest, closest pairs in
    /// the same class stay above it, because one of those was the session's
    /// real find.
    #[test]
    fn a_dictated_pair_ranks_below_a_freely_written_one() {
        let (a, b) = (body("f", "src/a.rs"), body("f", "src/b.rs"));
        let free = pair(&a, &b, 1, 40, true);
        let mut dictated = pair(&a, &b, 1, 40, true);
        dictated.dictated = true;
        assert!(dictated.score(2) < free.score(2));
        assert!(free.score(2) >= GATING_SCORE);
        // Boilerplate: two short bodies under a shared trait method name.
        let mut small = pair(&a, &b, 2, 26, true);
        small.dictated = true;
        assert!(
            small.score(2) < GATING_SCORE,
            "score {:.2} should not gate",
            small.score(2)
        );
    }

    #[test]
    fn the_delta_cell_stays_one_row_long() {
        let (a, b) = (body("f", "src/a.rs"), body("f", "src/b.rs"));
        let p = pair(&a, &b, 7, 40, true);
        let d = p.delta();
        assert!(d.contains("+4 more"), "{d}");
        assert!(!d.contains('\n'));
    }
}
