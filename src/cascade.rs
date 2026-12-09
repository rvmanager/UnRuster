//! `clones --cascade` — clones modulo clones.
//!
//! `clones` compares called names verbatim, which is what keeps it a defect
//! report rather than a shape metric. Its blind spot is the duplication that
//! sits *above* a duplicate: `load_user` and `load_order` are one function if
//! the `parse_id` and `parse_ident` they call are one body under two names,
//! and `clones` cannot see that, because the names differ.
//!
//! The cascade fixes that from the bottom up. Round 0 is the exact grouping.
//! Each round then treats every function name whose bodies all fall in one
//! class as the same name as the other names in that class, and regroups; the
//! callers of the merged helpers may now agree, and *their* callers in the
//! next round. Classes only merge, so it reaches a fixed point.
//!
//! Three sections come out of that:
//!
//! - `groups` — bodies identical once the unified names count as one, which
//!   plain `clones` misses; `depth` is the round they formed in.
//! - `near` — pairs one shape apart that differ in a unified name *and* in at
//!   most `--max-diff` other leaves: the cascade's reading of `near-clones`.
//!   A pair whose every difference is a plain leaf is `near-clones`' row, not
//!   this one.
//! - `seeds` — the bottom of it all: functions with one body under two or more
//!   names, at any size, with how many rows above they `unlock`. These are
//!   often the real finding even when nothing above collapses.
//!
//! # Precision
//!
//! APPROXIMATE. There is no type information, so a callee is resolved by its
//! last name segment. A name with bodies in two classes (`run`, `new`, `fmt`)
//! is never unified, and neither is a name the tree does not define, so a
//! `width()` against a `rows()` on some outside type never matches. What
//! remains possible is a local name that shadows a unified one; every row
//! prints the pairs it unified (`unified`) so the claim is checkable. The rows
//! are advisory and never gate.
//!
//! Mutual recursion is not caught: two functions that each call themselves
//! never agree from below. An optimistic partition refinement would.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::clones::{below_note, others, settle, Group};
use crate::context::{AnalysisCtx, Counts};
use crate::emit::{row, site};
use crate::facts::BodyFact;
use crate::near_clones::{delta_of, spanning_pairs, Opts, MAX_BUCKET};

/// Smallest body whose name the cascade may unify with another's. Below it,
/// two bodies agree because there is nothing in them — `{}`, `{ self.0 }` —
/// and unifying every empty visitor hook would merge callers that share
/// nothing but the hooks' shape.
const SEED_MIN_TOKENS: usize = 6;

/// Rounds before the cascade stops even if it has not reached a fixed point.
/// Each round needs a group the previous one formed, so the depth reached is
/// bounded by the call depth; this only guards against a pathological tree.
const MAX_ROUNDS: usize = 16;

/// Class id of every body in `all` under the name map `rep`: bodies share an
/// id exactly when their canonical forms agree after every leaf is mapped.
fn classify<'a>(all: &[&'a BodyFact], rep: &HashMap<&'a str, &'a str>) -> Vec<usize> {
    let mut ids: HashMap<String, usize> = HashMap::new();
    all.iter()
        .map(|b| {
            let key = b.canon_with(|l| rep.get(l).copied().unwrap_or(l));
            let next = ids.len();
            *ids.entry(key).or_insert(next)
        })
        .collect()
}

/// The name map one round of classes implies: every function name whose
/// bodies all fall in one class, mapped to the smallest such name in that
/// class. A name with bodies in two classes is ambiguous without type
/// information and is never mapped, which is what keeps name resolution from
/// merging unrelated callers. Trait impl methods never seed.
fn unify<'a>(all: &[&'a BodyFact], class: &[usize]) -> HashMap<&'a str, &'a str> {
    let mut classes_of: HashMap<&str, BTreeSet<usize>> = HashMap::new();
    for (b, &c) in all.iter().zip(class) {
        classes_of.entry(b.name.as_str()).or_default().insert(c);
    }
    let mut names_of: HashMap<usize, Vec<&'a str>> = HashMap::new();
    for (b, &c) in all.iter().zip(class) {
        // A trait impl's method names are the trait's: `visit_item_const` and
        // `visit_item_static` with one body cannot become one function, and
        // nothing in the tree calls them by those names anyway.
        if b.tokens >= SEED_MIN_TOKENS && !b.in_trait_impl && classes_of[b.name.as_str()].len() == 1
        {
            names_of.entry(c).or_default().push(b.name.as_str());
        }
    }
    let mut rep = HashMap::new();
    for mut names in names_of.into_values() {
        names.sort_unstable();
        names.dedup();
        if let Some((&first, rest)) = names.split_first() {
            for &n in rest {
                rep.insert(n, first);
            }
        }
    }
    rep
}

/// Every position where the members' written bodies differ, as `a=b`. The
/// members share one cascade class, so they share a skeleton and leaf count.
fn unified_names(members: &[&BodyFact]) -> Vec<String> {
    let mut pairs: BTreeSet<String> = BTreeSet::new();
    for i in 0..members[0].leaves.len() {
        let mut names: Vec<&str> = members
            .iter()
            .filter_map(|m| m.leaves.get(i).map(String::as_str))
            .collect();
        names.sort_unstable();
        names.dedup();
        if names.len() > 1 {
            pairs.insert(names.join("="));
        }
    }
    pairs.into_iter().collect()
}

/// The fixed point: one class vector per round, and the name map that
/// produced the last one.
struct Cascade<'a> {
    all: Vec<&'a BodyFact>,
    /// `rounds[0]` is the exact grouping; `rounds[r]` the classes after `r`
    /// rounds of unification.
    rounds: Vec<Vec<usize>>,
    rep: HashMap<&'a str, &'a str>,
}

impl<'a> Cascade<'a> {
    /// Every body seeds the classes, whatever `--min-tokens` says: a small
    /// helper copied twice is exactly what lets two large callers collapse.
    fn run(bodies: &'a [BodyFact]) -> Self {
        let all: Vec<&BodyFact> = bodies.iter().collect();
        let mut rounds = vec![classify(&all, &HashMap::new())];
        let mut rep: HashMap<&str, &str> = HashMap::new();
        while rounds.len() <= MAX_ROUNDS {
            let Some(last) = rounds.last() else { break };
            let next = unify(&all, last);
            // The map grows monotonically (classes only merge), so an
            // unchanged size is an unchanged map: the fixed point.
            if next.len() == rep.len() {
                break;
            }
            let classes = classify(&all, &next);
            // A round that merged no classes (the map grew only by names
            // nothing calls) cannot change the next map either. Ids are dense
            // from 0, so the largest id counts the classes.
            let merged = classes.iter().max() != last.iter().max();
            // The names are unified even so: a near pair may differ in one.
            rep = next;
            if !merged {
                break;
            }
            rounds.push(classes);
        }
        Cascade { all, rounds, rep }
    }

    fn last(&self) -> &[usize] {
        self.rounds.last().map(Vec::as_slice).unwrap_or_default()
    }

    fn map<'s>(&'s self, leaf: &'s str) -> &'s str {
        self.rep.get(leaf).copied().unwrap_or(leaf)
    }

    /// Groups of bodies at or above `min_tokens` that agree under the final
    /// map but whose written forms are *not* already identical — the exact
    /// ones are plain `clones`.
    fn groups(&self, min_tokens: usize) -> Vec<Group<'a>> {
        let last = self.last();
        let first = &self.rounds[0];
        let mut by_class: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, b) in self.all.iter().enumerate() {
            if b.tokens >= min_tokens {
                by_class.entry(last[i]).or_default().push(i);
            }
        }
        by_class
            .into_values()
            .filter(|ix| ix.len() > 1)
            .filter(|ix| ix.iter().any(|&i| first[i] != first[ix[0]]))
            .map(|ix| {
                let depth = self
                    .rounds
                    .iter()
                    .position(|r| ix.iter().all(|&i| r[i] == r[ix[0]]))
                    .unwrap_or(self.rounds.len() - 1);
                let mut g = Group::new(ix.iter().map(|&i| self.all[i]).collect());
                g.depth = depth;
                g.unified = unified_names(&g.members);
                g
            })
            .collect()
    }

    /// Pairs one skeleton apart that differ in at least one unified name and
    /// in 1..=`max_diff` other leaves, reduced per shape to a spanning forest
    /// as `near-clones` does. Returns the pairs and how many over-full shape
    /// buckets were skipped.
    fn near(&self, min_tokens: usize, max_diff: usize) -> (Vec<NearPair<'a>>, usize) {
        let last = self.last();
        let mut buckets: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (i, b) in self.all.iter().enumerate() {
            if b.tokens >= min_tokens {
                buckets.entry(b.skeleton.as_str()).or_default().push(i);
            }
        }
        let mut pairs = Vec::new();
        let mut skipped = 0;
        for ix in buckets.values().filter(|ix| ix.len() > 1) {
            if ix.len() > MAX_BUCKET {
                skipped += 1;
                continue;
            }
            let mut edges = Vec::new();
            for i in 0..ix.len() {
                for j in i + 1..ix.len() {
                    // One class is a `groups` row, not a near pair.
                    if last[ix[i]] == last[ix[j]] {
                        continue;
                    }
                    if let Some(p) = self.split(self.all[ix[i]], self.all[ix[j]]) {
                        if !p.unified.is_empty() && p.diffs.len() <= max_diff {
                            edges.push((p.diffs.len(), i, j));
                        }
                    }
                }
            }
            for (i, j) in spanning_pairs(edges, ix.len()) {
                if let Some(p) = self.split(self.all[ix[i]], self.all[ix[j]]) {
                    pairs.push(p);
                }
            }
        }
        (pairs, skipped)
    }

    /// The differing leaves of two same-skeleton bodies, split into those the
    /// map unifies and those it does not. `None` if the leaf lists do not line
    /// up (a corrupt cache entry: report nothing rather than abort).
    fn split(&self, x: &'a BodyFact, y: &'a BodyFact) -> Option<NearPair<'a>> {
        if x.leaves.len() != y.leaves.len() {
            return None;
        }
        let (a, b) = if (x.file.as_str(), x.line) <= (y.file.as_str(), y.line) {
            (x, y)
        } else {
            (y, x)
        };
        let mut unified = BTreeSet::new();
        let mut diffs = Vec::new();
        for (l, r) in a.leaves.iter().zip(&b.leaves) {
            if l == r {
                continue;
            }
            if self.map(l) == self.map(r) {
                let (lo, hi) = if l < r { (l, r) } else { (r, l) };
                unified.insert(format!("{lo}={hi}"));
            } else {
                diffs.push((l.as_str(), r.as_str()));
            }
        }
        let label = if a.name == b.name {
            a.name.clone()
        } else {
            format!("{}/{}", a.name, b.name)
        };
        Some(NearPair {
            a,
            b,
            diffs,
            unified: unified.into_iter().collect(),
            label,
        })
    }

    /// The names unified in round 0 — one body under several names, at any
    /// size from [`SEED_MIN_TOKENS`] — each with every body that bears one.
    fn seeds(&self) -> Vec<Seed<'a>> {
        let rep0 = unify(&self.all, &self.rounds[0]);
        let mut sets: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for (&n, &r) in &rep0 {
            let set = sets.entry(r).or_default();
            set.insert(n);
            set.insert(r);
        }
        sets.into_values()
            .map(|names| {
                let mut members: Vec<&BodyFact> = self
                    .all
                    .iter()
                    .copied()
                    .filter(|b| names.contains(b.name.as_str()))
                    .collect();
                members.sort_by(|a, b| a.file.cmp(&b.file).then_with(|| a.line.cmp(&b.line)));
                Seed {
                    names: names.into_iter().collect(),
                    members,
                    unlocks: 0,
                }
            })
            .collect()
    }
}

/// Two bodies of one shape that the cascade brings within `--max-diff`.
struct NearPair<'a> {
    a: &'a BodyFact,
    b: &'a BodyFact,
    /// Leaves that still differ after unification.
    diffs: Vec<(&'a str, &'a str)>,
    /// Leaves that differ as written but unify, each `a=b`.
    unified: Vec<String>,
    label: String,
}

/// One body written under several names.
struct Seed<'a> {
    names: Vec<&'a str>,
    members: Vec<&'a BodyFact>,
    /// `groups` and `near` rows whose `unified` names one of these names.
    unlocks: usize,
}

/// Does any `a=b` in `unified` name one of `names`?
fn mentions(unified: &[String], names: &[&str]) -> bool {
    unified
        .iter()
        .any(|u| u.split('=').any(|n| names.contains(&n)))
}

/// Close a section: a blank separator after rows, or, for an empty one, drop
/// its deferred TSV header so three empty sections do not print three bare
/// `##` lines. JSON keeps every section either way.
fn end_section(ctx: &AnalysisCtx, emitted: bool) {
    if emitted {
        ctx.out.section_end();
    } else {
        ctx.out.drop_pending_section();
    }
}

/// Takes `near-clones`' options: the same three knobs, and `max_diff` means
/// the same thing here, minus the differences the cascade unifies.
pub fn run(ctx: &AnalysisCtx, opts: &Opts) -> anyhow::Result<Counts> {
    let corpus = ctx.corpus;
    let scanned = corpus
        .bodies
        .iter()
        .filter(|b| b.tokens >= opts.min_tokens)
        .count();
    let cascade = Cascade::run(&corpus.bodies);

    let mut groups = cascade.groups(opts.min_tokens);
    let (waived_groups, below_floor) = settle(ctx, &mut groups, opts.min_score, false);

    let (mut pairs, skipped) = cascade.near(opts.min_tokens, opts.max_diff);
    let generated = ctx.generated_files();
    pairs.retain(|p| !(generated.contains(&p.a.file) && generated.contains(&p.b.file)));
    if ctx.changed.is_some() {
        pairs.retain(|p| ctx.in_scope(&p.a.file) || ctx.in_scope(&p.b.file));
    }
    let waived_pairs = ctx.retain_unsuppressed_multi(
        "clones",
        &mut pairs,
        |p| {
            vec![
                crate::suppress::Site::keyed(p.a.file.as_str(), p.a.line, &p.label),
                crate::suppress::Site::keyed(p.b.file.as_str(), p.b.line, &p.label),
            ]
        },
        |_| false,
    );
    // Fewest remaining differences first: the closest to one function.
    pairs.sort_by(|x, y| {
        x.diffs
            .len()
            .cmp(&y.diffs.len())
            .then_with(|| y.a.tokens.cmp(&x.a.tokens))
            .then_with(|| x.a.file.cmp(&y.a.file))
            .then_with(|| x.a.line.cmp(&y.a.line))
    });

    let mut seeds = cascade.seeds();
    seeds.retain(|s| !s.members.iter().all(|m| generated.contains(&m.file)));
    if ctx.changed.is_some() {
        seeds.retain(|s| s.members.iter().any(|m| ctx.in_scope(&m.file)));
    }
    for s in &mut seeds {
        s.unlocks = groups
            .iter()
            .filter(|g| mentions(&g.unified, &s.names))
            .count()
            + pairs
                .iter()
                .filter(|p| mentions(&p.unified, &s.names))
                .count();
    }
    // What unlocks the most above it first; then the most code.
    seeds.sort_by(|x, y| {
        y.unlocks
            .cmp(&x.unlocks)
            .then_with(|| y.members[0].tokens.cmp(&x.members[0].tokens))
            .then_with(|| x.names.cmp(&y.names))
    });

    if !ctx.summary {
        let today = crate::suppress::Date::today();
        ctx.out.section("groups");
        for g in &groups {
            let first = g.members[0];
            row!(
                ctx.out,
                "what" => g.label.clone(),
                "score" => format!("{:.2}", g.score()),
                "copies" => g.members.len().to_string(),
                "tokens" => g.tokens.to_string(),
                "depth" => g.depth.to_string(),
                "unified" => g.unified.join(", "),
                "at" => site(&first.file, first.line),
                "fn" => first.qpath.clone(),
                "others" => others(&g.members),
            );
            ctx.suggest("clones", Some(&g.label), today, (&first.file, first.line));
        }
        end_section(ctx, !groups.is_empty());
        ctx.out.section("near");
        for p in &pairs {
            row!(
                ctx.out,
                "what" => p.label.clone(),
                "diffs" => p.diffs.len().to_string(),
                "tokens" => p.a.tokens.to_string(),
                "unified" => p.unified.join(", "),
                "delta" => delta_of(&p.diffs),
                "at" => site(&p.a.file, p.a.line),
                "fn" => p.a.qpath.clone(),
                "vs_at" => site(&p.b.file, p.b.line),
                "vs" => p.b.qpath.clone(),
            );
            ctx.suggest("clones", Some(&p.label), today, (&p.a.file, p.a.line));
        }
        if skipped > 0 {
            ctx.out.row_note(&format!(
                "(note: {skipped} shared-shape group(s) larger than {MAX_BUCKET} members were \
                 not expanded, as in `near-clones`)"
            ));
        }
        end_section(ctx, !pairs.is_empty() || skipped > 0);
        ctx.out.section("seeds");
        for s in &seeds {
            let first = s.members[0];
            row!(
                ctx.out,
                "what" => s.names.join("="),
                "unlocks" => s.unlocks.to_string(),
                "copies" => s.members.len().to_string(),
                "tokens" => first.tokens.to_string(),
                "at" => site(&first.file, first.line),
                "fn" => first.qpath.clone(),
                "others" => others(&s.members),
            );
        }
        end_section(ctx, !seeds.is_empty());
    }

    let copies: usize = groups.iter().map(|g| g.members.len()).sum();
    ctx.out.summary(&format!(
        "({} cascade group(s) covering {} bod(ies), {} near pair(s), {} seed set(s){}; \
         {} fn(s) scanned; min_tokens={} max_diff={}; {} round(s) to a fixed point; \
         APPROXIMATE: callees resolve by name, every `unified` pair is a claim to check; \
         advisory, never gates{}; explain: replication)",
        groups.len(),
        copies,
        pairs.len(),
        seeds.len(),
        below_note(below_floor, opts.min_score),
        scanned,
        opts.min_tokens,
        opts.max_diff,
        cascade.rounds.len() - 1,
        ctx.waived_note(waived_groups + waived_pairs)
    ));
    Ok(Counts {
        total: groups.len() + pairs.len(),
        gating: 0,
    })
}
