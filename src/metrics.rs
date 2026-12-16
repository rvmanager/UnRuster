use syn::spanned::Spanned;
use syn::visit::{self, Visit};

use crate::ast::{line_of, scope_visits, ScopeTracker};
use crate::context::AnalysisCtx;
use crate::emit::row;
use crate::parse::display_path;

#[derive(Debug)]
struct FnMetric {
    qpath: String,
    file: String,
    line: usize,
    /// Last line of the body. Already computed to derive `loc`; kept so
    /// `--spans` can report `file:start-end` instead of making the reader
    /// re-derive it from `loc:`.
    end: usize,
    loc: usize,
    params: usize,
    cyclo: usize,
    nesting: usize,
}

#[derive(Debug)]
struct StructMetric {
    qpath: String,
    file: String,
    line: usize,
    end: usize,
    fields: usize,
}

#[derive(Debug)]
struct EnumMetric {
    qpath: String,
    file: String,
    line: usize,
    end: usize,
    variants: usize,
}

struct MetricsVisitor<'a> {
    file: &'a str,
    scope: ScopeTracker,
    fns: &'a mut Vec<FnMetric>,
    structs: &'a mut Vec<StructMetric>,
    enums: &'a mut Vec<EnumMetric>,
}

impl<'a> MetricsVisitor<'a> {
    fn qualify(&self, name: &str) -> String {
        self.scope.qualify(name)
    }

    fn record_fn(&mut self, sig: &syn::Signature, body: &syn::Block) {
        let start = line_of(&sig.ident);
        let end = body.span().end().line.max(start);
        let loc = end.saturating_sub(start) + 1;
        let params = sig
            .inputs
            .iter()
            .filter(|i| !matches!(i, syn::FnArg::Receiver(_)))
            .count();
        let (cyclo, nesting) = compute_complexity(body);
        let qpath = self.qualify(&sig.ident.to_string());
        self.fns.push(FnMetric {
            qpath,
            file: self.file.to_string(),
            line: start,
            end,
            loc,
            params,
            cyclo,
            nesting,
        });
    }
}

impl<'ast, 'a> Visit<'ast> for MetricsVisitor<'a> {
    scope_visits!(item_mod, item_impl, item_trait);

    fn visit_item_fn(&mut self, i: &'ast syn::ItemFn) {
        self.record_fn(&i.sig, &i.block);
    }
    fn visit_impl_item_fn(&mut self, i: &'ast syn::ImplItemFn) {
        self.record_fn(&i.sig, &i.block);
    }
    fn visit_trait_item_fn(&mut self, i: &'ast syn::TraitItemFn) {
        // Trait default-method bodies are measurable fns like any other.
        if let Some(body) = &i.default {
            self.record_fn(&i.sig, body);
        }
    }

    fn visit_item_struct(&mut self, i: &'ast syn::ItemStruct) {
        let fields = match &i.fields {
            syn::Fields::Named(n) => n.named.len(),
            syn::Fields::Unnamed(u) => u.unnamed.len(),
            syn::Fields::Unit => 0,
        };
        let qpath = self.qualify(&i.ident.to_string());
        let line = line_of(&i.ident);
        self.structs.push(StructMetric {
            qpath,
            file: self.file.to_string(),
            line,
            end: i.span().end().line.max(line),
            fields,
        });
    }

    fn visit_item_enum(&mut self, i: &'ast syn::ItemEnum) {
        let qpath = self.qualify(&i.ident.to_string());
        let line = line_of(&i.ident);
        self.enums.push(EnumMetric {
            qpath,
            file: self.file.to_string(),
            line,
            end: i.span().end().line.max(line),
            variants: i.variants.len(),
        });
    }
}

// ─── complexity ────────────────────────────────────────────────────────────

/// Cyclomatic complexity = 1 + N(decision points). Decision points:
/// - each `if` / `else if` (one per ExprIf node)
/// - each non-wildcard match arm
/// - each `while`, `while let`, `for`, `loop`
/// - each `&&` / `||` in expressions
/// - each `?` operator
///
/// Nesting depth = max depth of nested control-flow bodies (if / else / match
/// arm / while / for / loop). Closures and plain blocks don't count.
fn compute_complexity(body: &syn::Block) -> (usize, usize) {
    let mut v = ComplexityVisitor {
        cyclo: 1, // base path
        nest_current: 0,
        nest_max: 0,
    };
    v.visit_block(body);
    (v.cyclo, v.nest_max)
}

struct ComplexityVisitor {
    cyclo: usize,
    nest_current: usize,
    nest_max: usize,
}

impl ComplexityVisitor {
    /// One branch, one nesting level, then the head expression and the body —
    /// the shape `while` and `for` share.
    ///
    /// `near-clones` reported the two as a one-leaf divergence (`cond` against
    /// `expr`) and it was right: the difference is only which syn field holds
    /// the head, and Rust spells that differently for the two loops. `loop`
    /// keeps its own method because it genuinely has no head.
    fn loop_with_head(&mut self, head: &syn::Expr, body: &syn::Block) {
        self.cyclo += 1;
        self.enter();
        self.visit_expr(head);
        for stmt in &body.stmts {
            self.visit_stmt(stmt);
        }
        self.exit();
    }

    fn enter(&mut self) {
        self.nest_current += 1;
        if self.nest_current > self.nest_max {
            self.nest_max = self.nest_current;
        }
    }
    fn exit(&mut self) {
        self.nest_current = self.nest_current.saturating_sub(1);
    }

    fn is_wildcard_pat(p: &syn::Pat) -> bool {
        matches!(p, syn::Pat::Wild(_)) || matches!(p, syn::Pat::Ident(i) if i.subpat.is_none())
    }
}

impl<'ast> Visit<'ast> for ComplexityVisitor {
    fn visit_expr_if(&mut self, e: &'ast syn::ExprIf) {
        self.cyclo += 1;
        self.enter();
        self.visit_expr(&e.cond);
        for stmt in &e.then_branch.stmts {
            self.visit_stmt(stmt);
        }
        if let Some((_, else_expr)) = &e.else_branch {
            self.visit_expr(else_expr);
        }
        self.exit();
    }

    fn visit_expr_match(&mut self, e: &'ast syn::ExprMatch) {
        for arm in &e.arms {
            if !Self::is_wildcard_pat(crate::ast::arm_pat(arm)) {
                self.cyclo += 1;
            }
        }
        self.enter();
        self.visit_expr(&e.expr);
        for arm in &e.arms {
            if let Some(g) = crate::ast::arm_guard(arm) {
                self.cyclo += 1;
                self.visit_expr(g);
            }
            self.visit_expr(&arm.body);
        }
        self.exit();
    }

    fn visit_expr_while(&mut self, e: &'ast syn::ExprWhile) {
        self.loop_with_head(&e.cond, &e.body);
    }

    fn visit_expr_for_loop(&mut self, e: &'ast syn::ExprForLoop) {
        self.loop_with_head(&e.expr, &e.body);
    }

    fn visit_expr_loop(&mut self, e: &'ast syn::ExprLoop) {
        self.cyclo += 1;
        self.enter();
        for stmt in &e.body.stmts {
            self.visit_stmt(stmt);
        }
        self.exit();
    }

    fn visit_expr_binary(&mut self, e: &'ast syn::ExprBinary) {
        if matches!(e.op, syn::BinOp::And(_) | syn::BinOp::Or(_)) {
            self.cyclo += 1;
        }
        visit::visit_expr_binary(self, e);
    }

    fn visit_expr_try(&mut self, e: &'ast syn::ExprTry) {
        self.cyclo += 1;
        visit::visit_expr_try(self, e);
    }

    // Decision points inside macro args (`&&`, `?`, `if` in a `format!`)
    // count too — flagged by `cohort-callees visit_macro`: every sibling
    // scanner walks macro bodies.
    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        for expr in crate::macro_scan::macro_exprs(m) {
            self.visit_expr(&expr);
        }
    }
}

// ─── run ────────────────────────────────────────────────────────────────────

/// `--sort` key for the fn table. Parsed by clap (value_enum).
#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum SortKey {
    Loc,
    Params,
    Cyclo,
    Nesting,
}

impl SortKey {
    fn as_str(self) -> &'static str {
        match self {
            SortKey::Loc => "loc",
            SortKey::Params => "params",
            SortKey::Cyclo => "cyclo",
            SortKey::Nesting => "nesting",
        }
    }
}

impl FnMetric {
    /// This fn's value for the metric being ranked.
    fn key(&self, sort: SortKey) -> usize {
        match sort {
            SortKey::Loc => self.loc,
            SortKey::Params => self.params,
            SortKey::Cyclo => self.cyclo,
            SortKey::Nesting => self.nesting,
        }
    }
}

/// The same ranking taken over the tree as it was at a git ref — what
/// `--since` compares against.
///
/// **Why the command needs one.** The question a ranked metric is read for is
/// almost never "how complex is this fn"; it is "is it worse than it was", and
/// the tool had no answer. One session asked it seven times and built the
/// baseline by hand every time: `git archive HEAD | tar -x` into a scratch
/// directory, then `unruster -r <scratch> metrics` — three tries to get the
/// first one working (a `git archive` from the wrong directory, then a denied
/// `rm -rf`), settling on `git show HEAD:<file> > base.rs` and a per-file run
/// that can only see one file's fns. `audit --since` already materialises a ref
/// this way; this is the same mechanism where the ranking lives.
///
/// Keyed by qualified path, so a fn that moves within its module still matches.
/// A rename reads as one `gone` and one `new`, which is the honest answer — the
/// tool cannot know they are the same fn.
pub struct Baseline {
    /// The ref as the caller spelled it, for the summary line.
    pub git_ref: String,
    /// Qualified path → that fn's value for the ranked metric at the ref, and
    /// the file it lived in.
    ///
    /// The file is carried for `--changed-since`: the baseline is a whole tree
    /// while the current rows are filtered to the changed files, so without it
    /// every fn in an untouched file counts as `gone`. It read `42 gone` on a
    /// two-file edit.
    pub by_qpath: std::collections::HashMap<String, (usize, String)>,
    /// Keep a fn that was over `--threshold` at the ref and is under it now as
    /// a row — see [`apply_threshold`]. On for `metrics --since`, where that
    /// row is the one the reader ran the command to see. Off for `audit`,
    /// whose rows are findings: a fn cut from 20 to 10 is a fix, not a finding,
    /// so there it is counted in the summary instead.
    pub keep_fallen: bool,
}

/// Collect the ranked metric for every fn in an already-parsed tree.
///
/// Takes the parse rather than a root: the caller has already materialised the
/// snapshot and parsed it, and re-walking from a path here would be a second
/// parse of the same files.
pub fn baseline_of(files: &[crate::parse::ParsedFile], sort: SortKey, git_ref: &str) -> Baseline {
    let mut fns: Vec<FnMetric> = Vec::new();
    let mut structs: Vec<StructMetric> = Vec::new();
    let mut enums: Vec<EnumMetric> = Vec::new();
    for f in files {
        let mut v = MetricsVisitor {
            file: &display_path(&f.path),
            scope: ScopeTracker::new(f.module.as_str()),
            fns: &mut fns,
            structs: &mut structs,
            enums: &mut enums,
        };
        v.visit_file(&f.ast);
    }
    Baseline {
        git_ref: git_ref.to_string(),
        by_qpath: fns
            .into_iter()
            .map(|m| (m.qpath.clone(), (m.key(sort), m.file.clone())))
            .collect(),
        keep_fallen: true,
    }
}

/// Drop fns whose sort metric is below the threshold.
///
/// With a `--since` baseline, a fn that *was* above it is kept whatever it
/// reads now. Otherwise the one row a reader ran the command to see — the fn
/// they just cut from 60 to 19 — is the row the threshold hides, and "did it
/// improve" comes back as an empty table, which is the same output as "it never
/// tripped the threshold at all".
///
/// Unless the baseline says not to ([`Baseline::keep_fallen`]); then those fns
/// are dropped like any other, and the count of them is returned so the
/// summary can still say the edit brought them under the bar.
fn apply_threshold(
    fns: &mut Vec<FnMetric>,
    sort: SortKey,
    t: usize,
    base: Option<&Baseline>,
) -> usize {
    let mut fallen = 0;
    fns.retain(|m| {
        if m.key(sort) >= t {
            return true;
        }
        let was_over = base
            .and_then(|b| b.by_qpath.get(&m.qpath))
            .is_some_and(|(was, _)| *was >= t);
        if !was_over {
            return false;
        }
        if base.is_some_and(|b| b.keep_fallen) {
            return true;
        }
        fallen += 1;
        false
    });
    fallen
}

/// Sort the fn table by the key, descending, with stable tie-breakers.
fn sort_fns(fns: &mut [FnMetric], sort: SortKey) {
    match sort {
        SortKey::Loc => fns.sort_by(|a, b| b.loc.cmp(&a.loc).then_with(|| b.cyclo.cmp(&a.cyclo))),
        SortKey::Params => {
            fns.sort_by(|a, b| b.params.cmp(&a.params).then_with(|| b.loc.cmp(&a.loc)))
        }
        SortKey::Cyclo => fns.sort_by(|a, b| {
            b.cyclo
                .cmp(&a.cyclo)
                .then_with(|| b.nesting.cmp(&a.nesting))
                .then_with(|| b.loc.cmp(&a.loc))
        }),
        SortKey::Nesting => fns.sort_by(|a, b| {
            b.nesting
                .cmp(&a.nesting)
                .then_with(|| b.cyclo.cmp(&a.cyclo))
                .then_with(|| b.loc.cmp(&a.loc))
        }),
    }
}

/// One file or module, sized. What `--by file` / `--by module` report.
#[derive(Debug)]
struct BulkMetric {
    /// The file path, or the module path. `retain_changed` keys on `file`, so
    /// a module row carries the first file that contributed to it.
    label: String,
    file: String,
    lines: usize,
    /// Only ever > 1 for a module row.
    files: usize,
    items: usize,
    fns: usize,
}

/// Size every file, or every module, instead of every fn.
///
/// The gap this closes, verbatim from a session about to restructure a 59k-line
/// crate: `wc -l src/*.rs src/geom/*.rs src/cmd/*.rs | sort -rn | head -25`.
/// `metrics` ranked fns, structs and enums and had nothing to say about the
/// unit the reader was actually deciding about — which module is big enough to
/// be worth splitting, and how much of it is code rather than doc comment.
///
/// `lines` is the file's real line count, read from disk rather than derived
/// from the last item's end line: a file's trailing `mod tests` under `--scope
/// production`, or its module header, is length a reader is sizing up too.
/// `items`/`fns` come from the index, which was built from the same parse, so
/// the two columns cannot disagree with `inventory`.
fn bulk(ctx: &AnalysisCtx, by_module: bool, threshold: Option<usize>) -> Vec<BulkMetric> {
    use std::collections::BTreeMap;
    let mut acc: BTreeMap<String, BulkMetric> = BTreeMap::new();
    for f in ctx.files {
        let file = display_path(&f.path);
        // A file that cannot be re-read is not a reason to drop the row — the
        // item counts are still right, and a `lines: 0` beside them is visibly
        // odd in a way a silently missing file is not.
        let lines = std::fs::read_to_string(&f.path)
            .map(|s| s.lines().count())
            .unwrap_or(0);
        let (mut items, mut fns) = (0usize, 0usize);
        for d in ctx.idx.iter().filter(|d| d.file == file) {
            items += 1;
            if matches!(d.kind, "fn" | "impl-fn" | "trait-fn") {
                fns += 1;
            }
        }
        let label = if by_module {
            match f.module.as_str() {
                "" => "<crate root>".to_string(),
                m => m.to_string(),
            }
        } else {
            file.clone()
        };
        let e = acc.entry(label.clone()).or_insert_with(|| BulkMetric {
            label,
            file: file.clone(),
            lines: 0,
            files: 0,
            items: 0,
            fns: 0,
        });
        e.lines += lines;
        e.files += 1;
        e.items += items;
        e.fns += fns;
    }
    let mut out: Vec<BulkMetric> = acc.into_values().collect();
    if let Some(t) = threshold {
        out.retain(|m| m.lines >= t);
    }
    // Biggest first — the `sort -rn` the idiom this replaces always ended with.
    out.sort_by(|a, b| b.lines.cmp(&a.lines).then_with(|| a.label.cmp(&b.label)));
    out
}

/// `--by file` / `--by module`: rank whole files or modules by size.
///
/// Split out of [`run`] rather than branching inside it. The two share their
/// entry point and nothing else — different rows, different sort, a different
/// meaning for `--threshold` — and folding them together took `run` to cyclo
/// 17, past this tool's own god-function threshold. Failing your own check on
/// the commit that adds a check is a poor advertisement for it.
fn run_bulk(ctx: &AnalysisCtx, by_module: bool, threshold: Option<usize>) -> anyhow::Result<usize> {
    let mut rows = bulk(ctx, by_module, threshold);
    ctx.retain_changed(&mut rows, |m| &m.file);
    let unit = if by_module { "module" } else { "file" };
    if !ctx.summary {
        for m in &rows {
            let mut cells: Vec<(&'static str, crate::emit::Val)> = vec![
                ("kind", unit.into()),
                ("lines", format!("lines:{}", m.lines).into()),
            ];
            // Only a module can span more than one file, so the column would be
            // a constant `files:1` in the other view.
            if by_module {
                cells.push(("files", format!("files:{}", m.files).into()));
            }
            cells.push(("items", format!("items:{}", m.items).into()));
            cells.push(("fns", format!("fns:{}", m.fns).into()));
            cells.push(("name", m.label.clone().into()));
            ctx.out.row(cells);
        }
    }
    ctx.out.summary(&format!(
        "({} {}(s), {} line(s) total; sorted by lines{}; `--sort` ranks fns and does not \
         apply here)",
        rows.len(),
        unit,
        rows.iter().map(|m| m.lines).sum::<usize>(),
        threshold
            .map(|t| format!("; threshold={} line(s)", t))
            // unruster: ok(error-swallows/.unwrap_or_default) 2026-08-15 — `threshold` is an
            // Option<usize> flag; an absent flag renders as the empty string by design.
            .unwrap_or_default()
    ));
    Ok(rows.len())
}

/// Rows past which a per-fn ranking is worth routing to `--by file|module`.
///
/// Matches `audit`'s own default metrics cap: past twenty rows the reader is
/// already scrolling, which is the moment the grouped view answers better.
const ROUTE_TO_GROUPING_ABOVE: usize = 20;

pub fn run(
    ctx: &AnalysisCtx,
    sort: SortKey,
    threshold: Option<usize>,
    fns_only: bool,
    by: crate::context::GroupBy,
    base: Option<&Baseline>,
) -> anyhow::Result<usize> {
    if by != crate::context::GroupBy::Fn {
        return run_bulk(ctx, by == crate::context::GroupBy::Module, threshold);
    }
    let files = ctx.files;
    let summary = ctx.summary;
    let mut fns: Vec<FnMetric> = Vec::new();
    let mut structs: Vec<StructMetric> = Vec::new();
    let mut enums: Vec<EnumMetric> = Vec::new();
    for f in files {
        let mut v = MetricsVisitor {
            file: &display_path(&f.path),
            scope: ScopeTracker::new(f.module.as_str()),
            fns: &mut fns,
            structs: &mut structs,
            enums: &mut enums,
        };
        v.visit_file(&f.ast);
    }

    ctx.retain_changed(&mut fns, |m| &m.file);
    ctx.retain_changed(&mut structs, |m| &m.file);
    ctx.retain_changed(&mut enums, |m| &m.file);

    // Every fn in frame, before the threshold and the waivers thin the rows —
    // what `gone` is measured against. Measured against the rows instead, a fn
    // still in the tree but under the bar, or waived, read as deleted.
    let present: std::collections::HashSet<String> = fns.iter().map(|m| m.qpath.clone()).collect();
    let fallen = match threshold {
        Some(t) => apply_threshold(&mut fns, sort, t, base),
        None => 0,
    };
    // After the threshold, so a waiver over a fn that no longer trips it is
    // not credited with a hit. Keyed by the fn's short name, so
    // `ok(metrics/evaluate)` reads as it is meant and bare `ok(metrics)`
    // covers the item.
    let waived = ctx.retain_unsuppressed("metrics", &mut fns, |m| {
        crate::suppress::Site::keyed(m.file.as_str(), m.line, crate::ast::last_segment(&m.qpath))
    });
    sort_fns(&mut fns, sort);
    structs.sort_by_key(|s| std::cmp::Reverse(s.fields));
    enums.sort_by_key(|e| std::cmp::Reverse(e.variants));

    if !summary {
        for m in fns.iter() {
            // Under `--since` one extra trailing cell, never a reshuffle: the
            // five leading cells stay where every existing reader expects them.
            let was = base.map(|b| match b.by_qpath.get(&m.qpath) {
                Some((w, _)) => format!("was:{}", w),
                None => "was:new".to_string(),
            });
            let mut cells = vec![
                ("kind", crate::emit::Val::from("fn")),
                ("loc", crate::emit::Val::from(format!("loc:{}", m.loc))),
                (
                    "params",
                    crate::emit::Val::from(format!("params:{}", m.params)),
                ),
                (
                    "cyclo",
                    crate::emit::Val::from(format!("cyclo:{}", m.cyclo)),
                ),
                (
                    "nesting",
                    crate::emit::Val::from(format!("nesting:{}", m.nesting)),
                ),
                ("qpath", crate::emit::Val::from(m.qpath.clone())),
                ("at", ctx.at(&m.file, m.line, m.end)),
            ];
            if let Some(w) = was {
                cells.push(("was", crate::emit::Val::from(w)));
            }
            ctx.out.row(cells);
        }
        for m in structs.iter().take(if fns_only { 0 } else { usize::MAX }) {
            row!(
                ctx.out,
                "kind" => "struct",
                "fields" => format!("fields:{}", m.fields),
                "qpath" => m.qpath.clone(),
                "at" => ctx.at(&m.file, m.line, m.end),
            );
        }
        for m in enums.iter().take(if fns_only { 0 } else { usize::MAX }) {
            row!(
                ctx.out,
                "kind" => "enum",
                "variants" => format!("variants:{}", m.variants),
                "qpath" => m.qpath.clone(),
                "at" => ctx.at(&m.file, m.line, m.end),
            );
        }
    }

    // A long per-fn ranking is where the question stops being "which fn" and
    // starts being "which file". `--by` was added for exactly that and went
    // unused across 5,997 lines of one session, because nothing pointed at it
    // when the list got long. Only when it is long: a note on every invocation
    // is noise of its own.
    if fns.len() >= ROUTE_TO_GROUPING_ABOVE {
        ctx.out.note(&format!(
            "(note: {} fns ranked — `--by file` or `--by module` totals the same metric per \
             file or per module, which is the shape of the question once the list is this long)",
            fns.len()
        ));
    }
    // The comparison, in words. `--since` is asked to answer "did the row I
    // just worked on improve"; a reader should not have to diff two columns by
    // eye to find out, and a `| grep` that keeps the rows drops the summary.
    let since_note = base.map(|b| {
        let (mut worse, mut better, mut same, mut fresh) = (0, 0, 0, 0);
        for m in fns.iter() {
            match b.by_qpath.get(&m.qpath) {
                None => fresh += 1,
                Some((w, _)) => match m.key(sort).cmp(w) {
                    std::cmp::Ordering::Greater => worse += 1,
                    std::cmp::Ordering::Less => better += 1,
                    std::cmp::Ordering::Equal => same += 1,
                },
            }
        }
        // Fns that were in the ranking at the ref and are not in it now. A
        // deletion and a rename both land here, and so does a fn that fell
        // below a threshold it no longer needs to pass — but that last one is
        // kept as a row by `apply_threshold`, so what is left really is gone.
        let gone: Vec<&str> = b
            .by_qpath
            .iter()
            .filter(|(q, _)| !present.contains(q.as_str()))
            // Same scope as the rows it is compared against: under
            // `--changed-since` the current side sees only the changed files,
            // so a baseline fn in an untouched file is not gone, it is out of
            // frame.
            .filter(|(_, (_, file))| ctx.in_scope(file))
            .filter(|(_, (was, _))| threshold.is_none_or(|t| *was >= t))
            .map(|(q, _)| q.as_str())
            .collect();
        (
            format!(
                "; vs {}: {} worse, {} better, {} unchanged, {} new, {} gone{}",
                b.git_ref,
                worse,
                better,
                same,
                fresh,
                gone.len(),
                if fallen > 0 {
                    format!(", {} now under the threshold", fallen)
                } else {
                    String::new()
                }
            ),
            gone.len(),
        )
    });
    if let Some((_, n)) = &since_note {
        if *n > 0 {
            ctx.out.note(&format!(
                "(note: {} fn(s) were in this ranking at the ref and are not now — renamed, \
                 moved to another module, or deleted; a rename reads as one `gone` and one \
                 `was:new`)",
                n
            ));
        }
    }
    ctx.out.summary(&format!(
        "({} fns, {} structs, {} enums; sort={}{}{}{})",
        fns.len(),
        structs.len(),
        enums.len(),
        sort.as_str(),
        threshold
            .map(|t| format!("; threshold={}", t))
            // unruster: ok(error-swallows/.unwrap_or_default) 2026-08-06 — `threshold` is an
            // Option<usize> flag; an absent flag renders as the empty string by design.
            .unwrap_or_default(),
        if waived > 0 {
            format!("; {} waived", waived)
        } else {
            String::new()
        },
        since_note.map(|(t, _)| t).unwrap_or_default()
    ));
    // With --threshold the fn table is the findings set; otherwise everything shown counts.
    Ok(if threshold.is_some() || fns_only {
        fns.len()
    } else {
        fns.len() + structs.len() + enums.len()
    })
}
