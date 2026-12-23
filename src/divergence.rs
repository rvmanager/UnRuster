//! `divergence` — sibling paths that treat the same thing differently.
//!
//! This check exists because of a measured result: across two audit passes on
//! a large codebase, most confirmed defects came from one shape — *two pieces
//! of code that should agree, and don't* — while the volume checks (casts,
//! conversions, pass-through) produced none. The shape recurs at three levels:
//!
//! 1. **Enum coverage.** `handle_cage_delete` matched 2 of 3 `AnchorEl`
//!    variants; its animate-mode twin `try_anim_cage_remove_selected_knot`
//!    matched 1. The variant one of them forgot was a live user action that
//!    silently did nothing.
//! 2. **Error handling.** `take_open_file` recovered from a poisoned mutex
//!    with a warning; `handle_open_urls`, in the same file, dropped the value
//!    on the floor.
//! 3. **Bounds discipline.** `restore_enabled` bounds-checked an index;
//!    `is_enabled` and `set_enabled`, its siblings on the same table,
//!    indexed unchecked.
//!
//! Finding these by eye means reading two rows of some other command's output
//! side by side and noticing. This command does the pairing, so the noticing
//! isn't left to luck.
//!
//! Every row is a candidate: divergence is often correct (a read path and a
//! write path legitimately handle different variant sets). The output ranks by
//! how *suspicious* the asymmetry is, and names both sides so the comparison
//! is one read, not two.

use std::collections::BTreeMap;

use syn::visit::{self, Visit};

use crate::ast::{line_of, pat_is_variant, scope_visits, trait_fn_span, ScopeTracker};
use crate::context::AnalysisCtx;
use crate::emit::{row, site};
use crate::parallel_matches::{
    collect_sites, definition_at, enum_sealed, variant_names_of, variant_sets_of, Site,
};
use crate::parse::display_path;

/// How the two sides of a pair were judged to be siblings — printed so a reader
/// can discount a weak pairing without opening the files.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kinship {
    /// Same enclosing type or module *and* a shared verb in the fn name
    /// (`handle_cage_delete` / `try_anim_cage_remove_selected_knot` share
    /// `cage`). The strongest signal.
    NameAndScope,
    /// Same enclosing type or module. Weaker, but a module is a deliberate
    /// grouping — code filed together is usually meant to agree.
    Scope,
    /// A shared distinctive word in the fn name across different modules.
    Name,
}

impl Kinship {
    fn as_str(self) -> &'static str {
        match self {
            Kinship::NameAndScope => "name+scope",
            Kinship::Scope => "scope",
            Kinship::Name => "name",
        }
    }

    /// Ranking weight — a pair related two ways outranks one related one way.
    fn weight(self) -> f64 {
        match self {
            Kinship::NameAndScope => 1.0,
            Kinship::Scope => 0.6,
            Kinship::Name => 0.5,
        }
    }
}

/// Words that carry no discriminating power when matching fn names. Pairing on
/// these would relate every handler in the tree to every other one.
const STOPWORDS: &[&str] = &[
    "handle", "try", "get", "set", "is", "as", "to", "from", "new", "with", "on", "do", "run",
    "the", "for", "and", "of", "in", "at", "by", "fn", "self", "impl", "mut", "ref", "render",
    "show", "draw", "paint", "update", "apply", "make", "build", "into", "inner", "impl_",
];

/// Split a qualified fn label (`app::cage_drag::EditorApp::handle_cage_delete`)
/// into its scope (everything before the last segment) and lowercase name words.
fn split_label(label: &str) -> (String, Vec<String>) {
    // `--spans` appends `@start-end`; strip it so labels pair across modes.
    let label = label.split('@').next().unwrap_or(label);
    let (scope, name) = match label.rsplit_once("::") {
        Some((s, n)) => (s.to_string(), n),
        None => (String::new(), label),
    };
    let words = name
        .split('_')
        .map(|w| w.to_lowercase())
        .filter(|w| w.len() > 2 && !STOPWORDS.contains(&w.as_str()))
        .collect();
    (scope, words)
}

/// Are two sites readers of different kinds, each named for its own? The
/// rich side's name has a word of its own (one the lean side's name lacks)
/// naming a variant only it reads, and the lean side's a word of its own
/// naming a variant it reads: `constant_bool` reading `Boolean` beside
/// `constant_string` reading `String` leaves `Boolean` to its catch-all by
/// specification (FIELD_REPORTS 2026-12-08 #63).
fn reads_its_own_kind(rich: &Site, lean: &Site, delta: &[String]) -> bool {
    let (_, rich_words) = split_label(&rich.context);
    let (_, lean_words) = split_label(&lean.context);
    let names = |w: &str, variant: &str| {
        let v: String = variant
            .chars()
            .filter(|c| *c != '_')
            .collect::<String>()
            .to_lowercase();
        w.len() >= 3 && v.len() >= 3 && (v.starts_with(w) || w.starts_with(v.as_str()))
    };
    let own = |mine: &[String], theirs: &[String], variants: &[String]| {
        mine.iter()
            .filter(|w| !theirs.contains(w))
            .any(|w| variants.iter().any(|v| names(w, v)))
    };
    own(&rich_words, &lean_words, delta) && own(&lean_words, &rich_words, &lean.variants)
}

/// Do two sites look like siblings, and how strongly?
///
/// `file_a`/`file_b` matter because the module path alone is not enough: two
/// free fns at a crate root both have an empty scope, and the real
/// poisoned-lock divergence was between two fns in *the same file*. Filing
/// code together is a deliberate grouping.
///
/// Words too common in a scope to relate two of its fns are left out (see
/// [`CommonWords`]).
fn kinship_in(
    a: &str,
    file_a: &str,
    b: &str,
    file_b: &str,
    common: &CommonWords,
) -> Option<Kinship> {
    let (scope_a, words_a) = split_label(a);
    let (scope_b, words_b) = split_label(b);
    // Same *function* isn't a pair; two sites in one fn are one decision.
    if a == b {
        return None;
    }
    let shared_word = words_a.iter().any(|w| {
        words_b.contains(w) && !common.is_common(&scope_a, w) && !common.is_common(&scope_b, w)
    });
    // Scope kinship: the same module/impl path, or — when the path is
    // uninformative — the same file.
    let same_scope = (!scope_a.is_empty() && scope_a == scope_b) || file_a == file_b;
    match (shared_word, same_scope) {
        (true, true) => Some(Kinship::NameAndScope),
        (false, true) => Some(Kinship::Scope),
        (true, false) => Some(Kinship::Name),
        (false, false) => None,
    }
}

/// Per scope (a module or `module::Type` path), the name words so many of its
/// fns carry that sharing one says nothing: `create_` begins forty of one
/// printer's functions, so `create_event_trigger` and `create_function` are
/// no closer for it (FIELD_REPORTS 2026-12-08 #59). Common means at least
/// five fns and a tenth of the scope's, so a word distinctive in a wide impl
/// (`cage` on a few of three hundred methods) still relates two of them.
#[derive(Default)]
struct CommonWords(std::collections::HashMap<String, std::collections::HashSet<String>>);

impl CommonWords {
    fn of(idx: &crate::index::NameIndex) -> Self {
        let mut per: std::collections::HashMap<String, (usize, BTreeMap<String, usize>)> =
            std::collections::HashMap::new();
        for d in idx
            .iter()
            .filter(|d| matches!(d.kind, "fn" | "impl-fn" | "trait-fn"))
        {
            let (scope, words) = split_label(&d.qpath);
            let e = per.entry(scope).or_default();
            e.0 += 1;
            let unique: std::collections::BTreeSet<String> = words.into_iter().collect();
            for w in unique {
                *e.1.entry(w).or_default() += 1;
            }
        }
        CommonWords(
            per.into_iter()
                .map(|(scope, (n, words))| {
                    let common = words
                        .into_iter()
                        .filter(|(_, c)| *c >= 5 && *c * 10 >= n)
                        .map(|(w, _)| w)
                        .collect();
                    (scope, common)
                })
                .collect(),
        )
    }

    fn is_common(&self, scope: &str, word: &str) -> bool {
        self.0.get(scope).is_some_and(|w| w.contains(word))
    }
}

/// One reported divergence: two sibling sites and what separates them.
struct Pair<'s> {
    /// Higher = more suspicious. Drives the output order.
    score: f64,
    kinship: Kinship,
    /// The side covering more of the enum (or handling the error more
    /// carefully) — the model for what the other side probably should do.
    rich: &'s Site,
    lean: &'s Site,
    /// What `rich` covers that `lean` does not.
    delta: Vec<String>,
    /// Which enum this pair is about (`--all` mode prints it as a column).
    enum_name: String,
    /// Variant count of the enum, for the `[n/total]` annotation.
    total: usize,
    sealed: bool,
}

/// How many variants both sides name. This is the whole basis of the check:
/// two sites are *disagreeing about a shared job* only if they overlap. Two
/// sites with nothing in common are doing different jobs.
fn intersection(a: &[String], b: &[String]) -> usize {
    a.iter().filter(|v| b.contains(v)).count()
}

/// Rank a divergence. The dominant term is how much of the richer site's job
/// the leaner one already does: two paths covering 5 and 4 of 6 variants differ
/// by one deliberate-looking omission, which is a far louder signal than 5-vs-1
/// (two paths doing genuinely different jobs).
///
/// The first version of this used `|lean| / |rich|` for that term, which is not
/// an overlap at all — it made two *disjoint* single-variant sites score 1.00,
/// the maximum. A codebase's families of single-purpose functions
/// (`paint_cage_corners` / `paint_cage_knots` / `paint_cage_midpoints`, or
/// `as_base_shape` / `as_composite_shape`) then filled the top of the ranking:
/// 70 rows scored >= 0.9 on one real tree, and none of them was a defect.
/// Overlap is now a real set intersection, and a pair with none is not a pair.
fn score_unrounded(rich: &Site, lean: &Site, delta: usize, kinship: Kinship, sealed: bool) -> f64 {
    let shared = intersection(&lean.variants, &rich.variants) as f64;
    let rich_n = rich.variants.len() as f64;
    let overlap = if rich_n > 0.0 { shared / rich_n } else { 0.0 };
    // A single missing variant is the classic "forgot one" bug; the signal
    // decays as the gap widens into "these are different jobs".
    let gap_penalty = 1.0 / delta as f64;
    let sealed_boost = if sealed { 1.5 } else { 1.0 };
    overlap * gap_penalty * kinship.weight() * sealed_boost
}

/// The score, rounded to the two decimals every row prints. A tiered gate
/// compares this value and the row budget reads the printed one; rounded
/// once here they cannot disagree, as 0.745 shown as "0.75" did
/// (FIELD_REPORTS 2026-12-06 #25).
fn score(rich: &Site, lean: &Site, delta: usize, kinship: Kinship, sealed: bool) -> f64 {
    crate::emit::round2(score_unrounded(rich, lean, delta, kinship, sealed))
}

/// Pair up one enum's dispatch sites and return the asymmetric ones.
///
/// Collecting rather than printing is what lets `--all` rank across every enum
/// before applying `--top`. Printing here meant the cap stopped the *scan*, so
/// `audit --top 40` only ever reached the first six enums in alphabetical
/// order — every pair in the remaining 164 was unreachable no matter how high
/// it scored.
fn diverge_one<'s>(
    ctx: &AnalysisCtx,
    enum_name: &str,
    variant_names: &[String],
    min_score: f64,
    sites: &'s [Site],
    common: &CommonWords,
    arms: &mut MatchArms,
) -> Vec<Pair<'s>> {
    let sealed = enum_sealed(ctx.files, enum_name);
    // Per-definition sets, as in `scan_groups` and `coverage_one`: with two
    // same-named enums in a workspace, measuring against the union makes a
    // match that is exhaustive over its own type look partial — and a site the
    // compiler already guarantees is then eligible to be somebody's "lean"
    // side, which is a divergence pair that cannot be real.
    let sets = variant_sets_of(ctx.files, enum_name);
    let owned_union = variant_names.to_vec();
    let total_for = |s: &Site| -> usize {
        definition_at(ctx.files, enum_name, &sets, s).map_or(owned_union.len(), |d| d.len())
    };
    // Only partial sites can diverge: an exhaustive match covers everything by
    // construction, so it can't be the lean side, and as the rich side it says
    // nothing the compiler isn't already enforcing.
    let partial: Vec<&Site> = sites
        .iter()
        .filter(|s| s.variants.len() < total_for(s))
        .collect();

    let mut pairs: Vec<Pair> = Vec::new();
    for (i, a) in partial.iter().enumerate() {
        for b in &partial[i + 1..] {
            let Some(k) = kinship_in(&a.context, &a.file, &b.context, &b.file, common) else {
                continue;
            };
            // Orient the pair: `rich` covers more.
            let (rich, lean) = if a.variants.len() >= b.variants.len() {
                (*a, *b)
            } else {
                (*b, *a)
            };
            let delta: Vec<String> = rich
                .variants
                .iter()
                .filter(|v| !lean.variants.contains(v))
                .cloned()
                .collect();
            // A lean side whose catch-all fails naming the value turned the
            // missing variants away on purpose (#54).
            if lean.rejecting {
                continue;
            }
            // No delta = the two sides agree; that's the healthy case.
            if delta.is_empty() {
                continue;
            }
            // `constant_bool` reads `Boolean` and `constant_string` reads
            // `String`: readers of different kinds, not twins (#63).
            if reads_its_own_kind(rich, lean, &delta) {
                continue;
            }
            // No shared variant = not a disagreement. `show_new_doc_dialog`
            // checks `ActiveModal::NewDocument`; `show_file_add_dialog` checks
            // `PendingFileAdd`. Neither forgot anything — each dialog asks
            // about itself.
            if intersection(&lean.variants, &rich.variants) == 0 {
                continue;
            }
            let s = score(rich, lean, delta.len(), k, sealed);
            if s < min_score {
                continue;
            }
            // `plan` routes `Insert|Update|Delete|Merge` to `write` and handles
            // `Select` itself: the helper is the dispatcher's delegate for
            // exactly its own variants, and the one it "misses" never reaches
            // it (FIELD_REPORTS 2026-12-09 #90). Asked last, of the pairs that
            // would be reported: it reads the rich side's file.
            if delegates_only_its_own(ctx.files, arms, rich, lean)
                || steps_where_it_recurses(ctx.files, arms, rich, lean, &delta)
                || is_relation_site(ctx.files, arms, lean)
            {
                continue;
            }
            pairs.push(Pair {
                score: s,
                kinship: k,
                rich,
                lean,
                delta,
                enum_name: enum_name.to_string(),
                // The rich side's enum: it contains every variant the lean side
                // named (the pair shares variants, and `delta` is rich-minus-
                // lean), so it is the denominator both sides are measured on.
                total: total_for(rich),
                sealed,
            });
        }
    }
    pairs
}

/// One arm of a `match`: the fns its body and guard hand the matched value
/// to (the scrutinee, or a binding of the arm's pattern, as an argument), and
/// the variants its pattern names (`None` when it also takes what it does
/// not name: `_`, a binding, a range).
struct Arm {
    calls: std::collections::HashSet<String>,
    /// Every fn and method its body and guard call, whatever they are handed:
    /// what it reaches, for telling a recursing arm from a leaf (#95).
    reaches: std::collections::HashSet<String>,
    variants: Option<Vec<String>>,
}

/// One `match`: its arms, and whether it is a relation between two values
/// (#96).
struct MatchInfo {
    arms: Vec<Arm>,
    /// `match (a, b)` whose explicit arms each pair two *different* variants
    /// and whose catch-all reads both `a` and `b`: `(Kill(x), Stop(y)) => x ==
    /// y, _ => a == b`. The catch-all is the answer for every other pair, not
    /// a rejection.
    relation: bool,
    /// A catch-all arm that does nothing: `_ => None`, `_ => {}`, `_ =>
    /// false`. What it does not name, it has nothing to do for (#95).
    rest_is_nothing: bool,
}

/// What one file holds for these questions: its matches by `match` line, and
/// per fn name the fns and methods its body calls.
#[derive(Default)]
struct FileMatches {
    by_line: std::collections::HashMap<usize, MatchInfo>,
    fn_calls: std::collections::HashMap<String, std::collections::HashSet<String>>,
}

impl FileMatches {
    /// Does a call to one of `from` reach `target`, through the file's own fns?
    fn reaches(&self, from: &std::collections::HashSet<String>, target: &str) -> bool {
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        let mut todo: Vec<&str> = from.iter().map(String::as_str).collect();
        while let Some(n) = todo.pop() {
            if n == target {
                return true;
            }
            if !seen.insert(n) {
                continue;
            }
            if let Some(next) = self.fn_calls.get(n) {
                todo.extend(next.iter().map(String::as_str));
            }
        }
        false
    }
}

/// Every `match` of a file, by the line of its `match` keyword, read once per
/// file and only for files a reportable pair's rich side is in.
#[derive(Default)]
struct MatchArms(std::collections::HashMap<String, FileMatches>);

impl MatchArms {
    fn file(&mut self, files: &[crate::parse::ParsedFile], file: &str) -> &FileMatches {
        self.0.entry(file.to_string()).or_insert_with(|| {
            files
                .iter()
                .find(|f| display_path(&f.path) == file)
                .map(|f| {
                    let mut v = Matches::default();
                    v.visit_file(&f.ast);
                    FileMatches {
                        by_line: v.by_line,
                        fn_calls: v.fn_calls,
                    }
                })
                .unwrap_or_default()
        })
    }

    fn of(
        &mut self,
        files: &[crate::parse::ParsedFile],
        file: &str,
        line: usize,
    ) -> Option<&[Arm]> {
        self.file(files, file)
            .by_line
            .get(&line)
            .map(|m| m.arms.as_slice())
    }
}

/// The calls an expression makes into code of its own file, by last name:
/// a free fn by its bare name or through `Self::`/`self::`/`super::`, and a
/// method on `self`. `digits.parse()` is not one, though a test helper of the
/// file may be named `parse`: following it made `duration` "recurse" into
/// `within` (#95).
struct AllCalls(std::collections::HashSet<String>);
impl<'ast> Visit<'ast> for AllCalls {
    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*c.func {
            let segs: Vec<&syn::PathSegment> = p.path.segments.iter().collect();
            let local = match segs.as_slice() {
                [_] => true,
                [head, _] => matches!(head.ident.to_string().as_str(), "Self" | "self" | "super"),
                _ => false,
            };
            if let (true, Some(s)) = (local, segs.last()) {
                self.0.insert(s.ident.to_string());
            }
        }
        visit::visit_expr_call(self, c);
    }
    fn visit_expr_method_call(&mut self, c: &'ast syn::ExprMethodCall) {
        if matches!(
            crate::ast::peel_expr(&c.receiver),
            syn::Expr::Path(p) if p.path.is_ident("self")
        ) {
            self.0.insert(c.method.to_string());
        }
        visit::visit_expr_method_call(self, c);
    }
}

/// The identifiers an expression mentions, from its tokens.
fn idents_in(e: &syn::Expr) -> std::collections::HashSet<String> {
    fn walk(ts: proc_macro2::TokenStream, out: &mut std::collections::HashSet<String>) {
        for t in ts {
            match t {
                proc_macro2::TokenTree::Ident(i) => {
                    out.insert(i.to_string());
                }
                proc_macro2::TokenTree::Group(g) => walk(g.stream(), out),
                _ => {}
            }
        }
    }
    let mut out = std::collections::HashSet::new();
    walk(quote::ToTokens::to_token_stream(e), &mut out);
    out
}

/// Does this `match` end in a catch-all that does nothing (see [`MatchInfo`])?
fn rest_is_nothing(m: &syn::ExprMatch) -> bool {
    fn nothing(e: &syn::Expr) -> bool {
        match crate::ast::peel_expr(e) {
            syn::Expr::Block(b) => match b.block.stmts.as_slice() {
                [] => true,
                [syn::Stmt::Expr(e, None)] => nothing(e),
                _ => false,
            },
            syn::Expr::Tuple(t) => t.elems.is_empty(),
            syn::Expr::Lit(l) => matches!(&l.lit, syn::Lit::Bool(b) if !b.value),
            syn::Expr::Path(p) => p.path.is_ident("None"),
            syn::Expr::Call(c) => {
                let f = quote::ToTokens::to_token_stream(&*c.func)
                    .to_string()
                    .replace(' ', "");
                (c.args.is_empty()
                    && matches!(f.as_str(), "Vec::new" | "Default::default" | "String::new"))
                    || (f == "Ok" && c.args.len() == 1 && nothing(&c.args[0]))
            }
            _ => false,
        }
    }
    m.arms.iter().any(|a| {
        crate::ast::arm_guard(a).is_none()
            && matches!(crate::ast::arm_pat(a), syn::Pat::Wild(_))
            && nothing(&a.body)
    })
}

/// Is this `match` a relation between two values (see [`MatchInfo`])?
fn is_relation(m: &syn::ExprMatch) -> bool {
    let syn::Expr::Tuple(t) = crate::ast::peel_expr(&m.expr) else {
        return false;
    };
    if t.elems.len() != 2 {
        return false;
    }
    let sides: Vec<String> = t
        .elems
        .iter()
        .map(|e| quote::ToTokens::to_token_stream(crate::ast::peel_expr(e)).to_string())
        .collect();
    // A pattern pairing two different variants, or an `|` of such pairs.
    fn pairs_two(p: &syn::Pat) -> bool {
        match p {
            syn::Pat::Or(o) => o.cases.iter().all(pairs_two),
            syn::Pat::Paren(p) => pairs_two(&p.pat),
            syn::Pat::Guard(g) => pairs_two(&g.pat),
            syn::Pat::Tuple(t) if t.elems.len() == 2 => {
                let one = |p: &syn::Pat| {
                    let mut v = Vec::new();
                    (pat_names(p, &mut v) && v.len() == 1).then(|| v.remove(0))
                };
                match (one(&t.elems[0]), one(&t.elems[1])) {
                    (Some(a), Some(b)) => a != b,
                    _ => false,
                }
            }
            _ => false,
        }
    }
    let catch_all = |p: &syn::Pat| matches!(p, syn::Pat::Wild(_) | syn::Pat::Ident(_));
    let mut explicit = 0;
    let mut answered = false;
    for arm in &m.arms {
        let pat = crate::ast::arm_pat(arm);
        if catch_all(pat) {
            let read = idents_in(&arm.body);
            answered |=
                crate::ast::arm_guard(arm).is_none() && sides.iter().all(|s| read.contains(s));
        } else if pairs_two(pat) {
            explicit += 1;
        } else {
            return false;
        }
    }
    explicit > 0 && answered
}

/// The calls that hand on the matched value: `planner.write(statement)` in
/// `match statement`, or `insert(s)` in `Node::Insert(s) => …`. A call that
/// reads something else (`self.typedef()` reading the next token) says
/// nothing about which variants reach the callee.
struct Calls<'a> {
    /// The scrutinee and the arm's bindings, as tokens.
    matched: &'a [String],
    out: std::collections::HashSet<String>,
}
impl Calls<'_> {
    fn hands_on<'e>(&self, args: impl IntoIterator<Item = &'e syn::Expr>) -> bool {
        args.into_iter().any(|a| {
            let t = quote::ToTokens::to_token_stream(crate::ast::peel_expr(a)).to_string();
            self.matched.contains(&t)
        })
    }
}
impl<'ast> Visit<'ast> for Calls<'_> {
    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*c.func {
            if let Some(s) = p.path.segments.last() {
                if self.hands_on(&c.args) {
                    self.out.insert(s.ident.to_string());
                }
            }
        }
        visit::visit_expr_call(self, c);
    }
    fn visit_expr_method_call(&mut self, c: &'ast syn::ExprMethodCall) {
        if self.hands_on(&c.args) {
            self.out.insert(c.method.to_string());
        }
        visit::visit_expr_method_call(self, c);
    }
}

/// The variants a pattern names; false when it also takes what it does not.
fn pat_names(p: &syn::Pat, out: &mut Vec<String>) -> bool {
    let last = |path: &syn::Path| path.segments.last().map(|s| s.ident.to_string());
    match p {
        syn::Pat::Or(o) => o.cases.iter().all(|c| pat_names(c, out)),
        syn::Pat::Paren(p) => pat_names(&p.pat, out),
        syn::Pat::Guard(g) => pat_names(&g.pat, out),
        syn::Pat::Reference(r) => pat_names(&r.pat, out),
        syn::Pat::TupleStruct(t) => last(&t.path).map(|v| out.push(v)).is_some(),
        syn::Pat::Struct(s) => last(&s.path).map(|v| out.push(v)).is_some(),
        syn::Pat::Path(p) if p.path.segments.len() > 1 => {
            last(&p.path).map(|v| out.push(v)).is_some()
        }
        _ => false,
    }
}

#[derive(Default)]
struct Matches {
    by_line: std::collections::HashMap<usize, MatchInfo>,
    fn_calls: std::collections::HashMap<String, std::collections::HashSet<String>>,
}
impl Matches {
    fn note_fn(&mut self, name: &syn::Ident, body: &syn::Block) {
        let mut c = AllCalls(Default::default());
        c.visit_block(body);
        self.fn_calls
            .entry(name.to_string())
            .or_default()
            .extend(c.0);
    }
}
impl<'ast> Visit<'ast> for Matches {
    fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
        self.note_fn(&f.sig.ident, &f.block);
        visit::visit_item_fn(self, f);
    }
    fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
        self.note_fn(&f.sig.ident, &f.block);
        visit::visit_impl_item_fn(self, f);
    }
    fn visit_expr_match(&mut self, m: &'ast syn::ExprMatch) {
        let scrutinee =
            quote::ToTokens::to_token_stream(crate::ast::peel_expr(&m.expr)).to_string();
        let arms = m
            .arms
            .iter()
            .map(|arm| {
                let mut binds = std::collections::BTreeSet::new();
                crate::callers::pat_idents(crate::ast::arm_pat(arm), &mut binds);
                let mut matched: Vec<String> = binds.into_iter().collect();
                matched.push(scrutinee.clone());
                let mut c = Calls {
                    matched: &matched,
                    out: Default::default(),
                };
                c.visit_expr(&arm.body);
                let mut all = AllCalls(Default::default());
                all.visit_expr(&arm.body);
                if let Some(g) = crate::ast::arm_guard(arm) {
                    c.visit_expr(g);
                    all.visit_expr(g);
                }
                let mut vs = Vec::new();
                let variants =
                    (pat_names(crate::ast::arm_pat(arm), &mut vs) && !vs.is_empty()).then_some(vs);
                Arm {
                    calls: c.out,
                    reaches: all.0,
                    variants,
                }
            })
            .collect();
        self.by_line.insert(
            m.match_token.span.start().line,
            MatchInfo {
                arms,
                relation: is_relation(m),
                rest_is_nothing: rest_is_nothing(m),
            },
        );
        visit::visit_expr_match(self, m);
    }
}

/// Is `lean`'s fn the callee of `rich`'s match only from arms that name
/// nothing but variants `lean` handles? Then the variants `lean` lacks are
/// routed elsewhere by the match that calls it, by construction. An arm
/// `A | B | C` calling a helper that handles `A` and `B` is not this: `C`
/// reaches the helper, and the pair stands.
fn delegates_only_its_own(
    files: &[crate::parse::ParsedFile],
    arms: &mut MatchArms,
    rich: &Site,
    lean: &Site,
) -> bool {
    let callee = fn_name(lean);
    let Some(arms) = arms.of(files, &rich.file, rich.line) else {
        return false;
    };
    let calling: Vec<&Arm> = arms.iter().filter(|a| a.calls.contains(callee)).collect();
    !calling.is_empty()
        && calling.iter().all(|a| {
            a.variants
                .as_ref()
                .is_some_and(|vs| vs.iter().all(|v| lean.variants.contains(v)))
        })
}

/// The bare fn name of a site's context: `a::Planner::router@3` → `router`.
fn fn_name(site: &Site) -> &str {
    site.context
        .split('@')
        .next()
        .unwrap_or(&site.context)
        .rsplit("::")
        .next()
        .unwrap_or_default()
}

/// Is `lean` the step function of a recursive `rich`? `router` recurses on
/// `A_Expr`, `BoolExpr` and `NullTest` (directly or through `operator`) and
/// ends at a `FuncCall`; `child`, which follows a recorded path one step,
/// handles exactly the variants a path can step through, and does nothing
/// for the rest (`_ => None`). The variants `lean` lacks are `rich`'s leaves:
/// no path goes through them (FIELD_REPORTS 2026-12-11 #95). A lean side
/// whose catch-all does something — a `display` that recurses where `eval`
/// does and prints its leaves by a catch-all — stays a pair.
fn steps_where_it_recurses(
    files: &[crate::parse::ParsedFile],
    arms: &mut MatchArms,
    rich: &Site,
    lean: &Site,
    delta: &[String],
) -> bool {
    let quiet = arms
        .file(files, &lean.file)
        .by_line
        .get(&lean.line)
        .is_some_and(|m| m.rest_is_nothing);
    if !quiet {
        return false;
    }
    let name = fn_name(rich).to_string();
    let file = arms.file(files, &rich.file);
    let Some(m) = file.by_line.get(&rich.line) else {
        return false;
    };
    let mut recursing: Vec<&String> = Vec::new();
    let mut leaves: Vec<&String> = Vec::new();
    for arm in &m.arms {
        let Some(vs) = &arm.variants else { continue };
        if file.reaches(&arm.reaches, &name) {
            recursing.extend(vs);
        } else {
            leaves.extend(vs);
        }
    }
    !recursing.is_empty()
        && lean.variants.iter().all(|v| recursing.contains(&v))
        && delta
            .iter()
            .all(|v| leaves.contains(&v) && !recursing.contains(&v))
}

/// Is `lean` a relation between two values (see [`MatchInfo`])? Its catch-all
/// answers for every pair it does not name, so it misses nothing
/// (FIELD_REPORTS 2026-12-11 #96).
fn is_relation_site(files: &[crate::parse::ParsedFile], arms: &mut MatchArms, lean: &Site) -> bool {
    arms.file(files, &lean.file)
        .by_line
        .get(&lean.line)
        .is_some_and(|m| m.relation)
}

/// Order pairs loudest-first, with a stable tiebreak so two runs agree.
fn sort_pairs(pairs: &mut [Pair]) {
    pairs.sort_by(|x, y| {
        y.score
            .partial_cmp(&x.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| x.lean.file.cmp(&y.lean.file))
            .then_with(|| x.lean.line.cmp(&y.lean.line))
            .then_with(|| x.enum_name.cmp(&y.enum_name))
    });
}

/// Collapse pairs that differ only in which richer sibling they were compared
/// against.
///
/// The scan is an N×M cross-product by construction: every partial site is
/// paired with every richer partial sibling. But "`insert` omits `Group`" is
/// **one** decision regardless of how many siblings happen to handle `Group` —
/// and on a real 170-enum tree that one decision printed six identical-verdict
/// rows, with three such decisions filling seventeen of the section's rows.
/// Reading effort scaled with the sibling count instead of the decision count.
///
/// The exemplar kept is the highest-scoring pair in the group (input must be
/// sorted), which is also the sibling most worth comparing against.
fn group_by_lean(pairs: Vec<Pair<'_>>) -> Vec<(Pair<'_>, usize)> {
    let mut out: Vec<(Pair, usize)> = Vec::new();
    let mut seen: BTreeMap<(String, usize, String, String), usize> = BTreeMap::new();
    for p in pairs {
        let key = (
            p.lean.file.clone(),
            p.lean.line,
            p.enum_name.clone(),
            p.delta.join(","),
        );
        match seen.get(&key) {
            Some(&i) => out[i].1 += 1,
            None => {
                seen.insert(key, out.len());
                out.push((p, 0));
            }
        }
    }
    out
}

fn print_pair(ctx: &AnalysisCtx, p: &Pair, prefixed: bool, others: usize) {
    let tag = if p.sealed { " SEALED" } else { "" };
    let lean = format!("{}{}", p.lean.context, tag);
    let more = if others > 0 {
        format!(" (+{} more sibling(s))", others)
    } else {
        String::new()
    };
    let vs = format!(
        "{} [{}/{}]{}",
        p.rich.context,
        p.rich.variants.len(),
        p.total,
        more
    );
    if prefixed {
        row!(
            ctx.out,
            "enum" => p.enum_name.clone(),
            "score" => p.score,
            "kin" => p.kinship.as_str(),
            "missing_here" => p.delta.clone(),
            "lean" => lean,
            "at" => site(&p.lean.file, p.lean.line),
            "vs" => vs,
            "vs_at" => site(&p.rich.file, p.rich.line),
        );
    } else {
        row!(
            ctx.out,
            "score" => p.score,
            "kin" => p.kinship.as_str(),
            "missing_here" => p.delta.clone(),
            "lean" => lean,
            "at" => site(&p.lean.file, p.lean.line),
            "vs" => vs,
            "vs_at" => site(&p.rich.file, p.rich.line),
        );
    }
}

/// `divergence <Enum>` — or, with no enum named, every enum in the tree ranked
/// together.
///
/// The whole tree is scanned before anything is printed. `--top` then cuts the
/// *ranking*, not the scan: capping mid-scan meant the sections a reader
/// actually looks at contained whichever enums sorted first alphabetically.
pub fn run(ctx: &AnalysisCtx, target: Option<&str>, min_score: f64) -> anyhow::Result<usize> {
    // Sites are collected up front and held for the whole run so pairs can
    // borrow them across enums. The sweep branch takes its names from
    // `enum_names()`, which are already bare — a named target has to be reduced
    // to match, since `variant_names_of` and `collect_sites` both compare
    // against an `ItemEnum`'s own ident.
    let names: Vec<String> = match target {
        Some(n) => vec![crate::ast::last_segment(n).to_string()],
        None => ctx.idx.enum_names(),
    };
    let single = target.is_some();

    let mut per_enum: Vec<(String, Vec<String>, Vec<Site>)> = Vec::new();
    let mut waived_sites = 0usize;
    for name in &names {
        let variant_names = variant_names_of(ctx.files, name);
        if variant_names.is_empty() {
            continue;
        }
        let mut sites = collect_sites(ctx.files, name, &variant_names, true, true, ctx.spans);
        // A guarded one-variant `matches!` asks a question of that variant and
        // has no arm for another variant to be missing from (#45).
        sites.retain(|s| !s.predicate);
        ctx.retain_changed(&mut sites, |s| &s.file);
        // Unkeyed pass: `ok(divergence)` retires a dispatch site outright, so
        // it can neither lead nor trail a pair. Variant-keyed waivers are
        // applied to the pair's delta below, where the omission is known.
        waived_sites += ctx.retain_unsuppressed("divergence", &mut sites, |s| {
            crate::suppress::Site::new(s.file.as_str(), s.line)
        });
        per_enum.push((name.clone(), variant_names, sites));
    }

    if single && per_enum.is_empty() {
        let enum_name = &names[0];
        return Err(ctx.unknown_target("enum", enum_name));
    }

    let mut all: Vec<Pair> = Vec::new();
    let common = CommonWords::of(ctx.idx);
    // One reading of each file's matches for every enum's pairs.
    let mut arms = MatchArms::default();
    for (name, variant_names, sites) in &per_enum {
        all.extend(diverge_one(
            ctx,
            name,
            variant_names,
            min_score,
            sites,
            &common,
            &mut arms,
        ));
    }
    // Variant-keyed waivers attach to the *lean* side and read "this fn's
    // omission of that variant is deliberate". Because the delta is filtered
    // rather than the pair matched whole, one comment retires the omission
    // against every sibling at once — the arena `NodeContent::Group` case that
    // produced seventeen unwaivable rows — and two waivers can jointly clear a
    // pair whose delta spans two variants.
    let waived_pairs = if ctx.suppressions.is_empty() {
        0
    } else {
        let before = all.len();
        all.retain_mut(|p| {
            p.delta.retain(|v| {
                let qualified = format!("{}::{}", p.enum_name, v);
                !ctx.suppressions.matches(
                    "divergence",
                    crate::suppress::Site::keyed(&p.lean.file, p.lean.line, &qualified),
                )
            });
            !p.delta.is_empty()
        });
        before - all.len()
    };
    let waived = waived_sites + waived_pairs;
    sort_pairs(&mut all);

    let grouped = group_by_lean(all);
    let found = grouped.len();
    let today = crate::suppress::Date::today();
    for (p, others) in grouped.iter() {
        print_pair(ctx, p, !single, *others);
        for v in &p.delta {
            ctx.suggest(
                "divergence",
                Some(&format!("{}::{}", p.enum_name, v)),
                today,
                (&p.lean.file, p.lean.line),
            );
        }
    }

    let sealed_rows = grouped.iter().filter(|(p, _)| p.sealed).count();
    let sealed_note = if sealed_rows > 0 {
        format!("; {} on SEALED enum(s)", sealed_rows)
    } else {
        String::new()
    };
    if single {
        ctx.out.summary(&format!(
            "({} divergent pair(s) on `{}`; {} variant(s); min_score={:.2}{}{}{}; explain: partial-enumeration)",
            found,
            per_enum[0].0,
            per_enum[0].1.len(),
            min_score,
            ctx.threshold_note(min_score, crate::audit::DIVERGENCE_MIN_SCORE),
            ctx.waived_note(waived),
            sealed_note
        ));
    } else {
        ctx.out.summary(&format!(
            "({} divergent pair(s) across {} enum(s); min_score={:.2}{}{}{}; explain: partial-enumeration)",
            found,
            per_enum.len(),
            min_score,
            ctx.threshold_note(min_score, crate::audit::DIVERGENCE_MIN_SCORE),
            ctx.waived_note(waived),
            sealed_note
        ));
    }
    Ok(found)
}

// ─── sibling-handling divergence ────────────────────────────────────────────
//
// The enum pass above only sees `match`. The other two real cases — a poisoned
// lock recovered in one fn and dropped in its neighbour, an index bounds-checked
// in one accessor and not in its siblings — are about how a *call* is handled,
// so they need their own scanner.

/// One call site, tagged with how its result was treated.
struct Handled {
    /// The called thing. For a path call this is the full path
    /// (`Anchor::parse`); for a method call, the method name. A bare method
    /// name is not enough on its own — see [`Handled::subject`].
    callee: String,
    /// The root of the receiver expression (`OPEN_FILE` in `OPEN_FILE.lock()`,
    /// `t` in `t.parse::<f64>()`), or empty for a path call.
    ///
    /// Pairing on the method name alone merged `str::parse` with
    /// `Anchor::parse` and reported an iterator's `filter_map(|t|
    /// t.parse().ok())` as the careless sibling of an `.expect()` three
    /// hundred lines away. Two sites only get compared when they name the same
    /// subject.
    subject: String,
    /// How the result was handled — the axis siblings are compared on.
    treatment: &'static str,
    /// Weight of the treatment: higher = more careful. Divergence is reported
    /// from the careless side.
    care: u8,
    context: String,
    file: String,
    line: usize,
}

struct HandlingVisitor<'a> {
    file: &'a str,
    scope: ScopeTracker,
    /// Whether the expression currently being visited sits in a closure's tail
    /// position. See [`in_combinator_position`].
    closure_tail: Vec<bool>,
    hits: Vec<Handled>,
}

impl HandlingVisitor<'_> {
    fn push(
        &mut self,
        callee: String,
        subject: String,
        treatment: &'static str,
        care: u8,
        line: usize,
    ) {
        let context = self.scope.enclosing();
        self.hits.push(Handled {
            callee,
            subject,
            treatment,
            care,
            context,
            file: self.file.to_string(),
            line,
        });
    }
}

/// Leftmost identifier of an expression — the "subject" a call is made on.
/// `self.lists[l].closed` → `self`, `OPEN_FILE.lock()` → `OPEN_FILE`.
fn receiver_root(e: &syn::Expr) -> String {
    match e {
        syn::Expr::Path(p) => p
            .path
            .segments
            .first()
            .map(|s| s.ident.to_string())
            .unwrap_or_default(),
        syn::Expr::MethodCall(m) => receiver_root(&m.receiver),
        syn::Expr::Field(f) => receiver_root(&f.base),
        syn::Expr::Index(i) => receiver_root(&i.expr),
        syn::Expr::Call(c) => receiver_root(&c.func),
        syn::Expr::Reference(r) => receiver_root(&r.expr),
        syn::Expr::Paren(p) => receiver_root(&p.expr),
        syn::Expr::Try(t) => receiver_root(&t.expr),
        syn::Expr::Unary(u) => receiver_root(&u.expr),
        _ => String::new(),
    }
}

/// Does this closure body look at the error it was handed — bind and use the
/// parameter, or log? That is the line between "recovered from the failure"
/// and "substituted a constant without looking".
fn closure_inspects_error(args: &[syn::Expr]) -> bool {
    let Some(syn::Expr::Closure(c)) = args.first() else {
        return false;
    };
    // `|_| …` / `|_e| …` discards the error by convention.
    let binds = match c.inputs.first() {
        Some(syn::Pat::Ident(i)) => !i.ident.to_string().starts_with('_'),
        Some(syn::Pat::Wild(_)) | None => false,
        Some(_) => true,
    };
    binds || body_logs(&c.body)
}

/// Does the body make the failure observable? Delegates to
/// [`crate::ast::mentions_logging`] — the one definition both this check and
/// `error-swallows` now share, after each had its own copy and they disagreed
/// about whether a logging *method* counted.
fn body_logs(body: &syn::Expr) -> bool {
    crate::ast::mentions_logging(body)
}

/// How much attention the failure got, on one axis: *did this code notice?*
///
///   3  aborts — `.expect` / `.unwrap`: the failure stops the program.
///   2  inspects — `.unwrap_or_else(|e| …e…)` or a fallback that logs: the
///      error value was read, or the failure was made observable.
///   1  substitutes blindly — `.unwrap_or`, `.unwrap_or_default`,
///      `.unwrap_or_else(|_| CONST)`: a value appears, nobody looked.
///   0  discards — `.ok()`, `if let Ok(..)` with no else.
///
/// The earlier ladder ranked `.unwrap_or_default` above `.ok()`, which made
/// every `read_to_string(p).ok()` the "careless sibling" of every
/// `read_to_string(p).unwrap_or_default()` — two spellings of the same
/// policy, reported as a defect. Tiers 0 and 1 are both silent; the gap that
/// matters is silence versus attention.
fn treatment_of(method: &str, inspects: bool) -> Option<(&'static str, u8)> {
    Some(match method {
        "expect" => ("expect", 3),
        "unwrap" => ("unwrap", 3),
        "unwrap_or_else" if inspects => ("unwrap_or_else(inspects)", 2),
        "unwrap_or_else" => ("unwrap_or_else(const)", 1),
        "unwrap_or_default" => ("unwrap_or_default", 1),
        "unwrap_or" => ("unwrap_or", 1),
        "ok" => ("dropped(.ok)", 0),
        _ => return None,
    })
}

/// Receiver methods that produce an `Option` by *design*, not by failing.
/// `x.map(f).unwrap_or(d)` and `v.first().unwrap_or(&d)` are the ordinary way
/// to spell "use a default"; there is no error, so there is nothing to have
/// handled differently. Left in, `map` was the single loudest remaining row on
/// a real tree — pairing a gradient-drag default against an unrelated
/// `.expect` three modules away.
const NON_FALLIBLE: &[&str] = &[
    "map",
    "and_then",
    "filter",
    "first",
    "last",
    "get",
    "get_mut",
    "next",
    "pop",
    "front",
    "back",
    "peek",
    "iter",
    "into_iter",
    "checked_add",
    "checked_sub",
    "checked_mul",
    "as_ref",
    "as_mut",
    "as_deref",
    "cloned",
    "copied",
    "take",
    "or",
    "or_else",
    "find",
    "position",
    "min",
    "max",
    "chars",
    "bytes",
    "keys",
    "values",
];

/// Is this expression the tail of a closure — i.e. its value is being returned
/// into a combinator? `filter_map(|t| t.parse().ok())` converts a Result into
/// an Option *to filter on it*; the error is not dropped, it is the predicate.
/// Counting those made an iterator idiom the loudest finding in the check.
fn in_combinator_position(stack: &[bool]) -> bool {
    stack.last().copied().unwrap_or(false)
}

impl<'ast> Visit<'ast> for HandlingVisitor<'_> {
    scope_visits!(
        item_mod,
        item_impl,
        item_trait,
        item_fn,
        impl_item_fn,
        expr_closure_tail
    );
    fn visit_trait_item_fn(&mut self, i: &'ast syn::TraitItemFn) {
        self.scope
            .enter_fn(i.sig.ident.to_string(), trait_fn_span(i));
        visit::visit_trait_item_fn(self, i);
        self.scope.leave_fn();
    }

    fn visit_expr_method_call(&mut self, e: &'ast syn::ExprMethodCall) {
        let method = e.method.to_string();
        let inspects = closure_inspects_error(&e.args.iter().cloned().collect::<Vec<_>>());
        if let Some((treatment, care)) = treatment_of(&method, inspects) {
            let combinator_ok = care == 0 && in_combinator_position(&self.closure_tail);
            if !combinator_ok {
                // The receiver's own trailing call names *what* is being
                // handled: in `m.lock().ok()` the subject is `lock`, and the
                // root `m` scopes the comparison to that one subject.
                match &*e.receiver {
                    syn::Expr::MethodCall(inner) => {
                        let callee = inner.method.to_string();
                        if !NON_FALLIBLE.contains(&callee.as_str()) {
                            let subject = receiver_root(&inner.receiver);
                            self.push(callee, subject, treatment, care, line_of(&e.method));
                        }
                    }
                    syn::Expr::Call(inner) => {
                        if let syn::Expr::Path(p) = &*inner.func {
                            // Full path, so `Anchor::parse` and `str::parse`
                            // are never the same callee.
                            let full = p
                                .path
                                .segments
                                .iter()
                                .map(|s| s.ident.to_string())
                                .collect::<Vec<_>>()
                                .join("::");
                            // P1-3: a path call has no receiver, so the
                            // *argument* is what is being converted. Without
                            // it, every `u32::try_from` in the tree shares one
                            // bucket and pairs across unrelated modules.
                            let subject = inner.args.first().map(receiver_root).unwrap_or_default();
                            self.push(full, subject, treatment, care, line_of(&e.method));
                        }
                    }
                    _ => {}
                }
            }
        }
        // A closure argument's body is not in *this* call's tail position.
        self.closure_tail.push(false);
        visit::visit_expr_method_call(self, e);
        self.closure_tail.pop();
    }

    fn visit_expr_if(&mut self, e: &'ast syn::ExprIf) {
        // `if let Ok(x) = m.lock()` with no else — the error path vanishes.
        // Deliberately `Ok` only: `if let Some(x) = v.last_mut()` is ordinary
        // Option handling, and counting it made every optional lookup in the
        // tree a "careless" sibling of every `.expect()` on the same method.
        if e.else_branch.is_none() {
            if let syn::Expr::Let(le) = &*e.cond {
                if pat_is_variant(&le.pat, "Ok") {
                    if let syn::Expr::MethodCall(inner) = &*le.expr {
                        let subject = receiver_root(&inner.receiver);
                        self.push(
                            inner.method.to_string(),
                            subject,
                            "dropped(if-let-ok)",
                            0,
                            line_of(&e.if_token),
                        );
                    }
                }
            }
        }
        visit::visit_expr_if(self, e);
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        for expr in crate::macro_scan::macro_exprs(m) {
            self.visit_expr(&expr);
        }
    }
}

/// Two sites handling the same callee with different care.
struct HandlingPair<'h> {
    gap: u8,
    careful: &'h Handled,
    careless: &'h Handled,
    kinship: Kinship,
}

/// `divergence --handling` — one callee handled with different care by sibling
/// functions. The row is written from the careless side, because that's the one
/// a reader has to decide about.
pub fn run_handling(ctx: &AnalysisCtx, min_care_gap: u8) -> anyhow::Result<usize> {
    let common = CommonWords::of(ctx.idx);
    let mut all: Vec<Handled> = Vec::new();
    for f in ctx.files {
        let mut v = HandlingVisitor {
            file: &display_path(&f.path),
            scope: ScopeTracker::new(f.module.as_str()).with_spans(ctx.spans),
            closure_tail: Vec::new(),
            hits: Vec::new(),
        };
        v.visit_file(&f.ast);
        all.extend(v.hits);
    }
    ctx.retain_changed(&mut all, |h| &h.file);
    // A separate check name from `divergence`: this axis reports different
    // rows with a different key (the callee being handled), so an
    // `ok(divergence)` on a match site must not silence it.
    let waived = ctx.retain_unsuppressed("divergence-handling", &mut all, |h| {
        crate::suppress::Site::keyed(h.file.as_str(), h.line, h.callee.as_str())
    });

    // Group by what is being handled; divergence is only meaningful within one
    // callee (comparing how `lock` is handled against how `parse` is handled
    // says nothing).
    let mut by_callee: BTreeMap<&str, Vec<&Handled>> = BTreeMap::new();
    for h in &all {
        by_callee.entry(h.callee.as_str()).or_default().push(h);
    }

    let mut pairs: Vec<HandlingPair> = Vec::new();
    for hits in by_callee.values() {
        for (i, a) in hits.iter().enumerate() {
            for b in &hits[i + 1..] {
                // Same callee name is not enough: the two sites must also
                // name the same subject, or they are handling different things
                // that happen to share a method name.
                if a.subject != b.subject {
                    continue;
                }
                let (careful, careless) = if a.care >= b.care { (*a, *b) } else { (*b, *a) };
                let gap = careful.care - careless.care;
                if gap < min_care_gap {
                    continue;
                }
                let Some(k) = kinship_in(
                    &careful.context,
                    &careful.file,
                    &careless.context,
                    &careless.file,
                    &common,
                ) else {
                    continue;
                };
                pairs.push(HandlingPair {
                    gap,
                    careful,
                    careless,
                    kinship: k,
                });
            }
        }
    }
    pairs.sort_by(|x, y| {
        y.gap
            .cmp(&x.gap)
            .then_with(|| y.kinship.weight().total_cmp(&x.kinship.weight()))
            .then_with(|| x.careless.file.cmp(&y.careless.file))
            .then_with(|| x.careless.line.cmp(&y.careless.line))
    });

    // One row per careless site, not per (careless, careful) combination. A
    // site whose four sibling `.expect`s all disagree with it is one decision
    // to make, and printing it four times buried the other decisions: 23 rows
    // on a real tree collapsed to 6 once this was applied. The best-ranked
    // exemplar is kept as the model, with a count of the rest.
    let mut seen: BTreeMap<(&str, usize), usize> = BTreeMap::new();
    let mut unique: Vec<&HandlingPair> = Vec::new();
    for p in &pairs {
        let key = (p.careless.file.as_str(), p.careless.line);
        match seen.get_mut(&key) {
            Some(n) => *n += 1,
            None => {
                seen.insert(key, 1);
                unique.push(p);
            }
        }
    }

    for p in &unique {
        let others = seen
            .get(&(p.careless.file.as_str(), p.careless.line))
            .copied()
            .unwrap_or(1)
            - 1;
        let vs = if others > 0 {
            format!(
                "{} [{}] (+{} more sibling(s))",
                p.careful.context, p.careful.treatment, others
            )
        } else {
            format!("{} [{}]", p.careful.context, p.careful.treatment)
        };
        row!(
            ctx.out,
            "gap" => p.gap as usize,
            "kin" => p.kinship.as_str(),
            "callee" => p.careless.callee.clone(),
            "here" => format!("{} [{}]", p.careless.context, p.careless.treatment),
            "at" => site(&p.careless.file, p.careless.line),
            "vs" => vs,
            "vs_at" => site(&p.careful.file, p.careful.line),
        );
        ctx.suggest(
            "divergence-handling",
            Some(&p.careless.callee),
            crate::suppress::Date::today(),
            (&p.careless.file, p.careless.line),
        );
    }
    ctx.out.summary(&format!(
        "({} careless site(s) across {} callee(s); {} sibling comparison(s); \
         min_care_gap={}{}; explain: silent-fallbacks)",
        unique.len(),
        by_callee.len(),
        pairs.len(),
        min_care_gap,
        ctx.waived_note(waived)
    ));
    Ok(unique.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinship(a: &str, file_a: &str, b: &str, file_b: &str) -> Option<Kinship> {
        kinship_in(a, file_a, b, file_b, &CommonWords::default())
    }

    #[test]
    fn same_scope_and_shared_word_is_the_strongest_kinship() {
        assert_eq!(
            kinship(
                "app::cage::Foo::handle_cage_delete",
                "a.rs",
                "app::cage::Foo::cage_insert",
                "b.rs"
            ),
            Some(Kinship::NameAndScope)
        );
    }

    #[test]
    fn a_site_is_not_its_own_sibling() {
        assert_eq!(kinship("a::b::c", "f.rs", "a::b::c", "f.rs"), None);
    }

    #[test]
    fn stopword_only_overlap_does_not_pair_across_modules() {
        // `handle` and `render` relate nearly every UI fn to every other one;
        // pairing on them would bury the real rows.
        assert_eq!(
            kinship("app::x::handle_alpha", "a.rs", "ui::y::handle_beta", "b.rs"),
            None
        );
    }

    #[test]
    fn spans_suffix_does_not_break_pairing() {
        // With --spans a label is `name@12-40`; pairing must survive it or the
        // two flags silently stop composing.
        assert_eq!(
            kinship(
                "app::cage::delete_knot@10-20",
                "a.rs",
                "app::cage::insert_knot@30-40",
                "b.rs"
            ),
            Some(Kinship::NameAndScope)
        );
    }

    #[test]
    fn two_free_fns_in_one_file_are_siblings_despite_empty_scopes() {
        // Crate-root fns have no module path, so scope comparison alone would
        // never pair them — yet "same file" is exactly how the real
        // poisoned-lock divergence presented.
        assert_eq!(
            kinship(
                "open_the_file",
                "src/lib.rs",
                "close_something",
                "src/lib.rs"
            ),
            Some(Kinship::Scope)
        );
        assert_eq!(
            kinship("open_the_file", "src/a.rs", "close_something", "src/b.rs"),
            None
        );
    }

    #[test]
    fn one_missing_variant_outranks_a_wide_gap() {
        let mk = |vars: &[&str]| Site {
            file: "f.rs".into(),
            line: 1,
            context: "m::f".into(),
            variants: vars.iter().map(|s| s.to_string()).collect(),
            wildcard: false,
            is_macro: false,
            is_if_chain: false,
            trait_routed: false,
            predicate: false,
            rejecting: false,
            qualifier: None,
            spelled: "E".into(),
        };
        let rich = mk(&["A", "B", "C", "D"]);
        let near = mk(&["A", "B", "C"]);
        let far = mk(&["A"]);
        let near_score = score(&rich, &near, 1, Kinship::NameAndScope, false);
        let far_score = score(&rich, &far, 3, Kinship::NameAndScope, false);
        assert!(
            near_score > far_score,
            "forgot-one ({near_score}) must outrank different-jobs ({far_score})"
        );
    }
}
