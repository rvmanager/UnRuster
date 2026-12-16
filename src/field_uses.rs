use syn::visit::{self, Visit};

use crate::ast::{
    fn_span, fn_visits, line_of, path_last, path_to_string, scope_visits, ScopeTracker,
};
use crate::context::{AnalysisCtx, Confidence, TargetNotFound};
use crate::emit::{row, site};
use crate::parse::{display_path, ParsedFile};
use crate::semantic::{FnSigIndex, FnTypes};

#[derive(Debug)]
struct FieldHit {
    kind: FieldKind,
    /// Why we believe this hit refers to the target type:
    /// "self" — self in `impl Type`
    /// "init" — `Type { f: ... }` struct literal
    /// "ti"   — receiver type inferred (function-local) to be Type
    /// "?"    — receiver type unknown (only emitted in --candidates mode)
    via: &'static str,
    file: String,
    line: usize,
    context: String, // enclosing fn or impl
    receiver: String,
}

struct FieldVisitor<'a> {
    file: &'a str,
    target_type: &'a str,
    target_field: &'a str,
    /// strict: only emit "self" / "init" / "ti" hits.
    /// non-strict (candidates): also emit "?" hits.
    strict: bool,

    scope: ScopeTracker,
    /// Per-fn-body type maps. Pushed on fn entry, popped on exit. The last
    /// entry is the currently-enclosing fn.
    fn_types_stack: Vec<FnTypes>,
    /// The typed bindings of the match arms and `if let`/`while let`
    /// patterns being visited, innermost last (`Occ::Surface(s) => s.role`).
    pat_scopes: Vec<std::collections::BTreeMap<String, String>>,
    in_write_lhs: bool,

    fn_sigs: &'a FnSigIndex,
    hits: Vec<FieldHit>,
}

impl<'a> FieldVisitor<'a> {
    fn enclosing(&self) -> String {
        self.scope.enclosing()
    }

    /// Open a fn and push the local-type inference the receiver resolution
    /// reads. Shared by every fn-shaped visit method — see [`fn_visits`].
    fn enter_fn(&mut self, sig: &syn::Signature, block: Option<&syn::Block>) {
        let Some(block) = block else { return };
        self.scope
            .enter_fn(sig.ident.to_string(), fn_span(sig, block));
        self.fn_types_stack.push(FnTypes::build(
            sig,
            block,
            self.fn_sigs,
            self.scope.impl_stack.last().map(String::as_str),
        ));
    }

    fn leave_fn(&mut self, _sig: &syn::Signature, block: Option<&syn::Block>) {
        if block.is_some() {
            self.fn_types_stack.pop();
            self.scope.leave_fn();
        }
    }

    fn in_target_impl(&self) -> bool {
        self.scope
            .impl_stack
            .last()
            .map(|t| t == self.target_type)
            .unwrap_or(false)
    }

    fn record(&mut self, kind: FieldKind, via: &'static str, line: usize, receiver: String) {
        self.hits.push(FieldHit {
            kind,
            via,
            file: self.file.to_string(),
            line,
            context: self.enclosing(),
            receiver,
        });
    }

    /// Try to infer the receiver type using the enclosing fn's `FnTypes`.
    /// Returns `Some(type_last)` if known, `None` if no inference possible.
    fn infer_receiver(&self, base: &syn::Expr) -> Option<String> {
        self.fn_types_stack
            .last()
            .and_then(|ft| ft.type_of_under(base, self.fn_sigs, &self.pat_scopes))
    }

    /// The typed bindings of a pattern, `Self::` read in the enclosing impl.
    fn bindings_of(&self, p: &syn::Pat) -> std::collections::BTreeMap<String, String> {
        crate::semantic::pat_bindings(
            p,
            self.fn_sigs,
            self.scope.impl_stack.last().map(String::as_str),
        )
    }

    /// The bindings of every `let` in a condition: `if let A(x) = o`, and
    /// each `let` of a chain joined by `&&`.
    fn cond_bindings(&self, e: &syn::Expr) -> std::collections::BTreeMap<String, String> {
        match e {
            syn::Expr::Let(l) => self.bindings_of(&l.pat),
            syn::Expr::Binary(b) if matches!(b.op, syn::BinOp::And(_)) => {
                let mut out = self.cond_bindings(&b.left);
                out.extend(self.cond_bindings(&b.right));
                out
            }
            syn::Expr::Paren(p) => self.cond_bindings(&p.expr),
            _ => Default::default(),
        }
    }

    /// Classify the receiver of a `<base>.<target_field>` access.
    /// Returns `Some((via, receiver-display))` when the access matches the
    /// target type (under strict + candidates rules), `None` when it should
    /// be dropped (inferred to a different type, or strict-mode unknown).
    fn classify_base(&self, base: &syn::Expr) -> Option<(&'static str, String)> {
        // `self` in an `impl Type` — always emit.
        if let syn::Expr::Path(p) = base {
            if p.path.is_ident("self") {
                if self.in_target_impl() {
                    return Some(("self", "self".to_string()));
                }
                if self.strict {
                    return None;
                }
                let owner = self.scope.impl_stack.last().cloned().unwrap_or_default();
                return Some(("?", format!("self (in impl {})", owner)));
            }
        }
        // Non-self: try the local type inferencer.
        match self.infer_receiver(base) {
            Some(t) if t == self.target_type => Some(("ti", recv_display(base))),
            Some(_) => None, // inferred to a different type — definitely not target
            None if self.strict => None,
            None => Some(("?", recv_display(base))),
        }
    }
}

fn recv_display(base: &syn::Expr) -> String {
    match base {
        syn::Expr::Path(p) => path_to_string(&p.path),
        _ => "<expr>".to_string(),
    }
}

impl<'ast, 'a> Visit<'ast> for FieldVisitor<'a> {
    scope_visits!(item_mod, item_impl, item_trait, trait_item_fn_typed);

    fn_visits!(around enter_fn, leave_fn; item_fn, impl_item_fn);

    fn visit_arm(&mut self, a: &'ast syn::Arm) {
        let b = self.bindings_of(&a.pat);
        self.pat_scopes.push(b);
        visit::visit_arm(self, a);
        self.pat_scopes.pop();
    }

    fn visit_expr_if(&mut self, e: &'ast syn::ExprIf) {
        let b = self.cond_bindings(&e.cond);
        if b.is_empty() {
            visit::visit_expr_if(self, e);
            return;
        }
        self.pat_scopes.push(b);
        self.visit_expr(&e.cond);
        self.visit_block(&e.then_branch);
        self.pat_scopes.pop();
        if let Some((_, els)) = &e.else_branch {
            self.visit_expr(els);
        }
    }

    fn visit_expr_while(&mut self, e: &'ast syn::ExprWhile) {
        let b = self.cond_bindings(&e.cond);
        self.pat_scopes.push(b);
        visit::visit_expr_while(self, e);
        self.pat_scopes.pop();
    }

    fn visit_expr_assign(&mut self, e: &'ast syn::ExprAssign) {
        self.in_write_lhs = true;
        self.visit_expr(&e.left);
        self.in_write_lhs = false;
        self.visit_expr(&e.right);
    }

    fn visit_expr_binary(&mut self, e: &'ast syn::ExprBinary) {
        let is_compound = matches!(
            e.op,
            syn::BinOp::AddAssign(_)
                | syn::BinOp::SubAssign(_)
                | syn::BinOp::MulAssign(_)
                | syn::BinOp::DivAssign(_)
                | syn::BinOp::RemAssign(_)
                | syn::BinOp::BitXorAssign(_)
                | syn::BinOp::BitAndAssign(_)
                | syn::BinOp::BitOrAssign(_)
                | syn::BinOp::ShlAssign(_)
                | syn::BinOp::ShrAssign(_)
        );
        if is_compound {
            self.in_write_lhs = true;
            self.visit_expr(&e.left);
            self.in_write_lhs = false;
            self.visit_expr(&e.right);
        } else {
            visit::visit_expr_binary(self, e);
        }
    }

    fn visit_expr_reference(&mut self, e: &'ast syn::ExprReference) {
        if e.mutability.is_some() {
            let saved = self.in_write_lhs;
            self.in_write_lhs = true;
            self.visit_expr(&e.expr);
            self.in_write_lhs = saved;
        } else {
            visit::visit_expr_reference(self, e);
        }
    }

    fn visit_expr_field(&mut self, e: &'ast syn::ExprField) {
        let syn::Member::Named(id) = &e.member else {
            visit::visit_expr_field(self, e);
            return;
        };
        if id != self.target_field {
            visit::visit_expr_field(self, e);
            return;
        }
        let is_write = self.in_write_lhs;
        let was_write = self.in_write_lhs;
        self.in_write_lhs = false;
        let kind = if is_write {
            FieldKind::Write
        } else {
            FieldKind::Read
        };

        if let Some((via, recv)) = self.classify_base(&e.base) {
            self.record(kind, via, line_of(id), recv);
        }

        self.visit_expr(&e.base);
        self.in_write_lhs = was_write;
    }

    fn visit_expr_struct(&mut self, e: &'ast syn::ExprStruct) {
        let lit_ty = path_last(&e.path);
        let resolved_ty = if lit_ty == "Self" {
            self.scope
                .impl_stack
                .last()
                .cloned()
                .unwrap_or_else(|| lit_ty.clone())
        } else {
            lit_ty.clone()
        };
        if resolved_ty == self.target_type {
            for fv in &e.fields {
                if let syn::Member::Named(id) = &fv.member {
                    if id == self.target_field {
                        let line = line_of(id);
                        self.record(FieldKind::Init, "init", line, resolved_ty.clone());
                    }
                }
            }
        }
        visit::visit_expr_struct(self, e);
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        for expr in crate::macro_scan::macro_exprs(m) {
            self.visit_expr(&expr);
        }
    }
}

/// `--kind` filter values for `field-uses`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum FieldKind {
    Read,
    Write,
    Init,
}

impl FieldKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FieldKind::Read => "read",
            FieldKind::Write => "write",
            FieldKind::Init => "init",
        }
    }
}

/// Strict-mode (self / init / type-inferred) read/write/init counts for one
/// (Type, field) pair. `fields` aggregates with this, so its per-field counts
/// always equal the sum of `field-uses` strict rows for the same field.
pub fn count_kinds(
    files: &[ParsedFile],
    ty: &str,
    field: &str,
    fn_sigs: &FnSigIndex,
) -> (usize, usize, usize) {
    let (mut reads, mut writes, mut inits) = (0, 0, 0);
    for h in collect(files, ty, field, true, fn_sigs, false) {
        match h.kind {
            FieldKind::Read => reads += 1,
            FieldKind::Write => writes += 1,
            FieldKind::Init => inits += 1,
        }
    }
    (reads, writes, inits)
}

/// Reads of `.field` on a receiver whose type is not known, so not verified
/// as `ty`'s: a closure's parameter over a chain (`.filter(|f| f.author…)`).
/// The strict count leaves them out, so a zero there is "no verified read",
/// not "never read" (FIELD_REPORTS 2026-12-16 #109).
pub fn unverified_reads(
    files: &[ParsedFile],
    ty: &str,
    field: &str,
    fn_sigs: &FnSigIndex,
) -> usize {
    collect(files, ty, field, false, fn_sigs, false)
        .iter()
        .filter(|h| h.via == "?" && matches!(h.kind, FieldKind::Read))
        .count()
}

fn collect(
    files: &[ParsedFile],
    ty: &str,
    field: &str,
    strict: bool,
    fn_sigs: &FnSigIndex,
    spans: bool,
) -> Vec<FieldHit> {
    let mut all = Vec::new();
    for f in files {
        let mut v = FieldVisitor {
            file: &display_path(&f.path),
            scope: ScopeTracker::new(f.module.as_str()).with_spans(spans),
            target_type: ty,
            target_field: field,
            strict,
            fn_types_stack: Vec::new(),
            pat_scopes: Vec::new(),
            in_write_lhs: false,
            fn_sigs,
            hits: Vec::new(),
        };
        v.visit_file(&f.ast);
        all.extend(v.hits);
    }
    all
}

/// Confidence tier of a `via` label: `self`/`init` are structurally certain,
/// `ti` came from local type inference, `?` is receiver-unknown.
fn conf_of_via(via: &str) -> Confidence {
    match via {
        "self" | "init" => Confidence::Exact,
        "ti" => Confidence::Inferred,
        _ => Confidence::Heuristic,
    }
}

/// Options for a `field-uses` query, grouped per the `ScanOpts` precedent —
/// its own `metrics --sort params` flagged the previous 7-param signature.
pub struct FieldUsesOpts<'a> {
    /// Strict mode (self/init/ti only); false = --candidates.
    pub strict: bool,
    /// `--kind` filter; empty = all kinds.
    pub kinds: &'a [FieldKind],
    /// `--via-receiver` substring filter.
    pub via_receiver: Option<&'a str>,
    /// `--min-confidence` tier filter.
    pub min_confidence: Option<Confidence>,
}

/// Print each hit row (unless --summary) and tally the summary counters:
/// (reads, writes, inits, type-inferred, unknown-receiver).
fn tally_and_print(ctx: &AnalysisCtx, all: &[FieldHit]) -> (usize, usize, usize, usize, usize) {
    let (mut reads, mut writes, mut inits) = (0usize, 0usize, 0usize);
    let (mut ti_count, mut q_count) = (0usize, 0usize);
    for h in all {
        match h.kind {
            FieldKind::Read => reads += 1,
            FieldKind::Write => writes += 1,
            FieldKind::Init => inits += 1,
        }
        match h.via {
            "ti" => ti_count += 1,
            "?" => q_count += 1,
            _ => {}
        }
        if !ctx.summary {
            row!(
                ctx.out,
                "kind" => h.kind.as_str(),
                "via" => h.via,
                "receiver" => h.receiver.clone(),
                "in_fn" => h.context.clone(),
                "at" => site(&h.file, h.line),
            );
        }
    }
    (reads, writes, inits, ti_count, q_count)
}

/// A field that is built and never read is a finding, so say the word.
///
/// The counts were already right. `field-uses render::Built radius` answered
/// `(0 reads, 0 writes, 3 inits; …)` in a session whose entire purpose was
/// finding removable machinery — three construction sites, nothing anywhere
/// reading the value — and the reader moved on without remarking on it. A
/// number a reader has to interpret is a finding the tool declined to make.
///
/// Held to the run that could honestly conclude it: any filter (`--class`,
/// `--via-receiver`, `--min-confidence`) means the zero is the filter's doing,
/// and `--candidates` is a wider net whose zero says less, not more. The scope
/// caveat is real and stays attached — a field read only from tests reads as
/// write-only under the default `--scope production`.
fn note_write_only(
    ctx: &AnalysisCtx,
    ty: &str,
    field: &str,
    reads: usize,
    writes: usize,
    inits: usize,
    opts: &FieldUsesOpts,
) {
    let unfiltered = opts.strict
        && opts.kinds.is_empty()
        && opts.via_receiver.is_none()
        && opts.min_confidence.is_none();
    if !unfiltered || reads > 0 || inits == 0 {
        return;
    }
    let unverified = unverified_reads(ctx.files, ty, field, &ctx.sem.fn_sigs);
    if unverified > 0 {
        ctx.out.note(&format!(
            "note: no read of `{}::{}` is verified, but {} read(s) of `.{}` are on receivers of \
             unknown type (a closure's parameter, a chain's result) and may be it: \
             `--candidates` lists them. Check those before taking the field for unused.",
            ty, field, unverified, field
        ));
        return;
    }
    ctx.out.note(&format!(
        "note: no site reads `{}::{}` — {} init(s){} and no read, so the value is written and \
         never used. Confirm with `--scope all` before removing it: a field read only from \
         tests looks exactly like this one.",
        ty,
        field,
        inits,
        if writes > 0 {
            format!(", {} write(s)", writes)
        } else {
            String::new()
        }
    ));
}

pub fn run(ctx: &AnalysisCtx, ty: &str, field: &str, opts: FieldUsesOpts) -> anyhow::Result<usize> {
    // See the note in `fields::run`: targets resolve by last `::` segment.
    let ty = crate::ast::last_segment(ty);
    let files = ctx.files;
    let fn_sigs = &ctx.sem.fn_sigs;
    let known = ctx.idx.knows_name(ty);
    if !known {
        ctx.warn_unknown("type", ty);
    }
    let mut all = collect(files, ty, field, opts.strict, fn_sigs, ctx.spans);

    if !opts.kinds.is_empty() {
        all.retain(|h| opts.kinds.contains(&h.kind));
    }
    if let Some(pat) = opts.via_receiver {
        all.retain(|h| h.receiver.contains(pat));
    }
    if let Some(min) = opts.min_confidence {
        all.retain(|h| conf_of_via(h.via) >= min);
    }
    ctx.retain_changed(&mut all, |h| &h.file);

    all.sort_by(|a, b| {
        a.kind
            .as_str()
            .cmp(b.kind.as_str())
            .then_with(|| a.via.cmp(b.via))
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.line.cmp(&b.line))
    });

    let (reads, writes, inits, ti_count, q_count) = tally_and_print(ctx, &all);
    // Strict found nothing but the wider net would: print the candidates now,
    // under a line that says what they are, rather than a hint that costs the
    // rerun it describes. The hint was followed on the next call every time it
    // was seen; the rerun was the only thing it bought.
    let mut candidates = 0usize;
    if opts.strict && all.is_empty() && opts.via_receiver.is_none() && opts.kinds.is_empty() {
        let mut cand = collect(files, ty, field, false, fn_sigs, ctx.spans);
        ctx.retain_changed(&mut cand, |h| &h.file);
        if !cand.is_empty() {
            candidates = cand.len();
            ctx.out.row_note(&format!(
                "(note: strict matched 0 — the {} row(s) below are candidates, receivers not \
                 verified as `{}`; `--candidates --via-receiver <substring>` narrows them)",
                cand.len(),
                ty
            ));
            cand.sort_by(|a, b| a.file.cmp(&b.file).then_with(|| a.line.cmp(&b.line)));
            tally_and_print(ctx, &cand);
        }
    }
    ctx.out.summary(&format!(
        "({} reads, {} writes, {} inits; via: {} type-inferred, {} unknown receiver; strict={}{})",
        reads,
        writes,
        inits,
        ti_count,
        q_count,
        opts.strict,
        if candidates > 0 {
            format!("; {} unverified candidate(s) listed", candidates)
        } else {
            String::new()
        }
    ));
    note_write_only(ctx, ty, field, reads, writes, inits, &opts);
    if !known && all.is_empty() && candidates == 0 {
        return Err(TargetNotFound::err("type", ty));
    }
    Ok(all.len())
}
