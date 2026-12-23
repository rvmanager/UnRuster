use std::collections::{BTreeMap, HashSet};

use syn::visit::{self, Visit};

use crate::ast::{line_of, peel_expr, scope_visits, ScopeTracker};
use crate::context::AnalysisCtx;
use crate::emit::{row, site as site_cell};
use crate::macro_scan::{macro_body, Body};
use crate::parse::{display_path, ParsedFile};

/// One scanned enum-dispatch site. `pub(crate)` because `catch-all-arms` is a
/// filtered view over the same scanner (see `catch_all::run`).
#[derive(Debug)]
pub(crate) struct Site {
    pub(crate) file: String,
    pub(crate) line: usize,
    pub(crate) context: String,
    /// Names of the target enum's variants that appear in this match site.
    pub(crate) variants: Vec<String>,
    /// Did this site have a wildcard arm? `matches!()` always counts as having
    /// one — the implicit "no-match" branch is exactly the silent-misclassify
    /// risk this tool hunts for.
    pub(crate) wildcard: bool,
    /// True if this site is a `matches!()` invocation rather than a `match` expr.
    pub(crate) is_macro: bool,
    /// True if this site is an `if x == E::A { … } else if x == E::B { … }`
    /// dispatch chain rather than a `match` / `matches!`. Same risk class: the
    /// implicit (or explicit non-If) `else` silently re-bins a new variant.
    pub(crate) is_if_chain: bool,
    /// True if the wildcard / catch-all arm routes through a method call on the
    /// matched scrutinee (e.g. `_ => node.paint_slots()`). Such sites are a
    /// structural false positive for the partial-enumeration defect: a new
    /// variant must implement the trait method, so the catch-all picks up its
    /// behavior automatically. The tool can't see through the method call, so
    /// it would otherwise flag them. Always `false` for `matches!()` (no arm
    /// body to inspect).
    pub(crate) trait_routed: bool,
    /// A `matches!` on one variant with an `if` guard, or that is the whole body
    /// of a `-> bool` fn named `is_<variant>`: a yes-or-no question about that
    /// variant (`matches!(m, Req(r) if r.term < now)`, `fn is_string`), not
    /// a dispatch over the enum. `divergence` does not pair it with a sibling's
    /// variant set (FIELD_REPORTS 2026-12-07 #45, #53).
    pub(crate) predicate: bool,
    /// The catch-all arm fails, with an error that names the value it caught:
    /// `t => return Err(format!("IsA of {}", t.rust()))`, `_ =>
    /// unreachable!("{kind:?}")`. The variants it catches are handled — turned
    /// away, loudly — not forgotten, so `divergence` does not take the site as
    /// the side that is missing them (FIELD_REPORTS 2026-12-07 #54).
    pub(crate) rejecting: bool,
    /// The module written before the enum in the site's variant paths:
    /// `edit_request` in `edit_request::Edit::A`. It names which `Edit` the
    /// site matches on, whatever bare `Edit` the file imports (FIELD_REPORTS
    /// 2026-12-09 #83).
    pub(crate) qualifier: Option<String>,
    /// The name the site's paths give the enum: `Step`, or `S` under `use
    /// a::Step as S`. It says which of the file's imports to read.
    pub(crate) spelled: String,
}

/// The variants a site names through one spelling of the enum
/// (`S` in `S::Email`, `subject::Key` in `subject::Key::Email`).
#[derive(Debug)]
struct Named {
    prefix: String,
    spelled: String,
    qualifier: Option<String>,
    variants: Vec<String>,
}

struct ParaVisitor<'a> {
    target_enum: &'a str,
    variant_names: &'a [String],
    file: &'a str,
    scope: ScopeTracker,
    /// Scan `matches!(scrutinee, PAT)` invocations in addition to `match` exprs.
    include_matches_macro: bool,
    /// Scan `if x == E::A { … } else if x == E::B { … }` dispatch chains.
    include_if_chains: bool,
    /// `(line, column)` of the `if` token of every `Expr::If` we have already
    /// absorbed as a non-head arm of some chain. Keeps each chain reported once
    /// from its head while still letting chains nested inside an arm's body be
    /// discovered as their own heads.
    consumed_if_spans: HashSet<(usize, usize)>,
    /// `(line, column)` of the path of every `matches!` that is the whole body
    /// of a `-> bool` fn, with that fn's name. See [`whole_body_matches`].
    whole_body: std::collections::HashMap<(usize, usize), String>,
    /// The tree's fns whose whole body is one `Err(…)`, computed on first
    /// need. See [`rejecting_helpers`].
    helpers: &'a std::cell::OnceCell<HashSet<String>>,
    all_files: &'a [ParsedFile],
    /// What this file's `use … as …` lines make of the target's name. See
    /// [`use_aliases`].
    aliases: UseAliases,
    sites: Vec<Site>,
    /// One variant list per definition of the target.
    sets: &'a [Vec<String>],
    /// The variant paths read since the last site, by spelling.
    named: std::cell::RefCell<Vec<Named>>,
}

impl<'a> ParaVisitor<'a> {
    fn enclosing(&self) -> String {
        self.scope.enclosing()
    }

    fn variant_in_pattern(&self, pat: &syn::Pat) -> Vec<String> {
        let mut out = Vec::new();
        self.collect_variants(pat, &mut out);
        out
    }

    fn collect_variants(&self, pat: &syn::Pat, out: &mut Vec<String>) {
        match pat {
            syn::Pat::Path(p) => self.push_if_match(&p.path, out),
            // Tuple-struct / struct patterns: check the pattern's own path,
            // then recurse into the payload patterns. The enum dispatch this
            // tool hunts for routinely hides one level down, inside an
            // Option/Result wrapper produced by a lookup:
            //   match doc.find_node(id) { Some(NodeContent::BaseShape(_)) => … }
            // Without the recursion the site scores as "no variants" and the
            // partial-enumeration scanner never sees it.
            syn::Pat::TupleStruct(p) => {
                self.push_if_match(&p.path, out);
                for elem in &p.elems {
                    self.collect_variants(elem, out);
                }
            }
            syn::Pat::Struct(p) => {
                self.push_if_match(&p.path, out);
                for f in &p.fields {
                    self.collect_variants(&f.pat, out);
                }
            }
            // Plain tuple patterns: multi-scrutinee dispatch
            // (`match (kind, other) { (E::A, _) => … }`).
            syn::Pat::Tuple(t) => {
                for elem in &t.elems {
                    self.collect_variants(elem, out);
                }
            }
            syn::Pat::Slice(s) => {
                for elem in &s.elems {
                    self.collect_variants(elem, out);
                }
            }
            // `binding @ E::A(..)` — the subpattern carries the variant.
            syn::Pat::Ident(i) => {
                if let Some((_, sub)) = &i.subpat {
                    self.collect_variants(sub, out);
                }
            }
            syn::Pat::Or(o) => {
                for c in &o.cases {
                    self.collect_variants(c, out);
                }
            }
            syn::Pat::Reference(r) => self.collect_variants(&r.pat, out),
            syn::Pat::Paren(p) => self.collect_variants(&p.pat, out),
            syn::Pat::Guard(g) => self.collect_variants(&g.pat, out),
            _ => {}
        }
    }

    fn push_if_match(&self, p: &syn::Path, out: &mut Vec<String>) {
        if let Some(v) = self.variant_from_path(p) {
            if !out.contains(&v) {
                out.push(v);
            }
        }
    }

    /// If `p` is `<EnumName>::<Variant>` where `EnumName` is the target enum
    /// (last-segment rule) or an alias of it, return the variant ident and note
    /// it for [`Self::settle`]. A name the target does not have is returned too,
    /// when it is written as a variant is: it is the evidence that the enum
    /// matched on is another of the same name. `Key::DEFAULT` and `Key::new`,
    /// an associated const and fn, say nothing.
    fn variant_from_path(&self, p: &syn::Path) -> Option<String> {
        let n = p.segments.len();
        if n < 2 {
            return None;
        }
        let spelled = p.segments[n - 2].ident.to_string();
        // `Step::Done` in a file where `Step` is another enum's alias is not
        // the target's `Done`; `S::Done` under `use …::Step as S` is.
        let target = spelled == self.target_enum && !(self.aliases.shadowed && n == 2);
        if !target && !self.aliases.names.contains(&spelled) {
            return None;
        }
        let v = p.segments[n - 1].ident.to_string();
        let camel = v.starts_with(char::is_uppercase) && v.contains(char::is_lowercase);
        if !camel && !self.variant_names.contains(&v) {
            return None;
        }
        let before: Vec<String> = p
            .segments
            .iter()
            .take(n - 1)
            .map(|s| s.ident.to_string())
            .collect();
        let prefix = before.join("::");
        let mut named = self.named.borrow_mut();
        match named.iter_mut().find(|g| g.prefix == prefix) {
            Some(g) => g.variants.push(v.clone()),
            None => named.push(Named {
                qualifier: (n >= 3)
                    .then(|| before[n - 3].clone())
                    .filter(|q| !matches!(q.as_str(), "self" | "super" | "crate" | "Self")),
                prefix,
                spelled,
                variants: vec![v.clone()],
            }),
        }
        Some(v)
    }

    /// End a site: keep of `variants` those of the target enum, and say how
    /// the site spells it. One spelling names one enum, so when no definition
    /// of the target has every variant written after `S::`, `S` is another
    /// enum of that name, one this tree does not hold (generated code), and
    /// none of its variants count (FIELD_REPORTS 2026-12-23 #123).
    fn settle(&self, variants: &mut Vec<String>) -> Option<(String, Option<String>)> {
        let mut named = self.named.take();
        named.retain(|g| {
            self.sets
                .iter()
                .any(|set| g.variants.iter().all(|v| set.contains(v)))
        });
        variants.retain(|v| named.iter().any(|g| g.variants.contains(v)));
        variants.sort();
        variants.dedup();
        if variants.is_empty() {
            return None;
        }
        let qualifier = named.iter().find_map(|g| g.qualifier.clone());
        named.into_iter().next().map(|g| (g.spelled, qualifier))
    }

    /// Pull the target-enum variant ident out of an `==` operand expression.
    /// Handles a bare path (`E::Unit`) and a call to a variant constructor
    /// (`E::Payload(expr)`), peeling borrows/parens. The variant identity is
    /// what coverage scores; any payload is irrelevant.
    fn variant_from_expr(&self, e: &syn::Expr) -> Option<String> {
        match peel_expr(e) {
            syn::Expr::Path(p) => self.variant_from_path(&p.path),
            syn::Expr::Call(c) => match peel_expr(&c.func) {
                syn::Expr::Path(p) => self.variant_from_path(&p.path),
                _ => None,
            },
            _ => None,
        }
    }

    /// If `cond` is `scrutinee == E::Variant` (either operand order), return the
    /// scrutinee expression and the covered variant ident. Skips `!=` and any
    /// comparison where neither (or both) side names a target-enum variant.
    fn eq_arm<'e>(&self, cond: &'e syn::Expr) -> Option<(&'e syn::Expr, String)> {
        let syn::Expr::Binary(b) = peel_expr(cond) else {
            return None;
        };
        if !matches!(b.op, syn::BinOp::Eq(_)) {
            return None;
        }
        let lhs_v = self.variant_from_expr(&b.left);
        let rhs_v = self.variant_from_expr(&b.right);
        match (lhs_v, rhs_v) {
            // Variant on the right: `x == E::A` (the canonical shape).
            (None, Some(v)) => Some((&b.left, v)),
            // Variant on the left: `E::A == x` (reversed).
            (Some(v), None) => Some((&b.right, v)),
            // Neither side is a variant, or both are (ambiguous) → not a dispatch arm.
            _ => None,
        }
    }

    /// Walk an `if x == E::A { … } else if x == E::B { … }` chain from its head,
    /// collecting the covered variant idents. Stops at the first arm that isn't
    /// `<same-scrutinee> == E::Variant` (an explicit non-If `else` marks a
    /// catch-all). Returns a site only for chains of ≥ 2 covered variants;
    /// shorter ones are a single guard, not a dispatch. Records every absorbed
    /// else-if span so the chain is reported once, from its head.
    fn collect_if_chain(&mut self, head: &syn::ExprIf) -> Option<Site> {
        self.named.take();
        let (scrut_expr, first) = self.eq_arm(&head.cond)?;
        let scrutinee = peel_expr(scrut_expr);
        let mut variants: Vec<String> = vec![first];
        let mut consumed: Vec<(usize, usize)> = Vec::new();
        let mut has_catch_all = false;
        let mut else_block: Option<&syn::Expr> = None;

        let mut cur = head;
        // Implicit `else` (no else_branch) terminates the chain with no
        // catch-all body.
        while let Some((_, else_expr)) = cur.else_branch.as_ref() {
            match else_expr.as_ref() {
                syn::Expr::If(next) => match self.eq_arm(&next.cond) {
                    Some((s2, v2)) if peel_expr(s2) == scrutinee => {
                        consumed.push(span_key(&next.if_token));
                        if !variants.contains(&v2) {
                            variants.push(v2);
                        }
                        cur = next;
                    }
                    // Different scrutinee / negated / non-enum guard: the chain
                    // ends here, and this tail is itself an `if` (not a catch-all
                    // block), so `has_catch_all` stays false.
                    _ => break,
                },
                other => {
                    // Terminal non-If `else { … }` — the explicit catch-all.
                    has_catch_all = true;
                    else_block = Some(other);
                    break;
                }
            }
        }

        if variants.len() < 2 {
            return None;
        }
        for k in consumed {
            self.consumed_if_spans.insert(k);
        }
        let (spelled, qualifier) = self.settle(&mut variants)?;
        if variants.len() < 2 {
            return None;
        }

        // A catch-all that routes through a method call on the scrutinee is
        // structurally safe (a new variant must implement the trait method) —
        // same false-positive class the match scanner already tags.
        let trait_routed = else_block
            .map(|b| arm_routes_through_scrutinee(b, scrutinee))
            .unwrap_or(false);

        Some(Site {
            file: self.file.to_string(),
            line: line_of(&head.if_token),
            context: self.enclosing(),
            variants,
            wildcard: has_catch_all,
            is_macro: false,
            is_if_chain: true,
            trait_routed,
            predicate: false,
            rejecting: false,
            qualifier,
            spelled,
        })
    }

    /// Wildcard / catch-all arm: `_`, a plain ident binding, or either of
    /// those inside `|`-cases, references, or parens (`A | B | _`, `&_`).
    fn is_wildcard(pat: &syn::Pat) -> bool {
        match pat {
            syn::Pat::Wild(_) => true,
            syn::Pat::Ident(i) => i.subpat.is_none(),
            syn::Pat::Or(o) => o.cases.iter().any(Self::is_wildcard),
            syn::Pat::Reference(r) => Self::is_wildcard(&r.pat),
            syn::Pat::Paren(p) => Self::is_wildcard(&p.pat),
            _ => false,
        }
    }
}

fn span_key<T: syn::spanned::Spanned>(t: &T) -> (usize, usize) {
    let s = t.span().start();
    (s.line, s.column)
}

/// The `matches!` invocations that are the entire body of a fn returning
/// `bool`, keyed by [`span_key`] of the macro path, with the fn's name.
///
/// Read with [`names_its_variant`]: `fn is_string(n) -> bool { matches!(n,
/// Some(Node::String(_))) }`, one of a family `is_list`, `is_integer`, …, is
/// a predicate named for the one variant it tests, with no arm for another
/// variant to be missing from (FIELD_REPORTS 2026-12-07 #53; #45 is the
/// guarded form). The name is what tells it from `handle_anchor_delete_anim`,
/// a whole-body one-variant `matches!` that forgot its twin's other variant —
/// the case this check was built for.
fn whole_body_matches(file: &syn::File) -> std::collections::HashMap<(usize, usize), String> {
    struct V(std::collections::HashMap<(usize, usize), String>);
    impl V {
        fn consider(&mut self, sig: &syn::Signature, block: &syn::Block) {
            let syn::ReturnType::Type(_, ty) = &sig.output else {
                return;
            };
            let syn::Type::Path(tp) = ty.as_ref() else {
                return;
            };
            if !tp.path.is_ident("bool") {
                return;
            }
            let [stmt] = block.stmts.as_slice() else {
                return;
            };
            let mac = match stmt {
                syn::Stmt::Expr(syn::Expr::Macro(em), None) => &em.mac,
                syn::Stmt::Macro(sm) if sm.semi_token.is_none() => &sm.mac,
                _ => return,
            };
            if mac.path.is_ident("matches") {
                self.0.insert(span_key(&mac.path), sig.ident.to_string());
            }
        }
    }
    impl<'ast> Visit<'ast> for V {
        fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
            self.consider(&f.sig, &f.block);
            visit::visit_item_fn(self, f);
        }
        fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
            self.consider(&f.sig, &f.block);
            visit::visit_impl_item_fn(self, f);
        }
        fn visit_trait_item_fn(&mut self, f: &'ast syn::TraitItemFn) {
            if let Some(b) = &f.default {
                self.consider(&f.sig, b);
            }
            visit::visit_trait_item_fn(self, f);
        }
    }
    let mut v = V(std::collections::HashMap::new());
    v.visit_file(file);
    v.0
}

/// Is `fn_name` `is_<variant>`, case and underscores aside (`is_string` for
/// `String`, `is_a_star` for `A_Star`)?
fn names_its_variant(fn_name: &str, variant: &str) -> bool {
    let squash = |s: &str| {
        s.chars()
            .filter(|c| *c != '_')
            .collect::<String>()
            .to_lowercase()
    };
    squash(fn_name) == format!("is{}", squash(variant))
}

/// Is `body`, a catch-all arm, a failure that names the value it caught (see
/// [`Site::rejecting`])? `names` are the arm's own binding and the identifiers
/// of the scrutinee, `self` left out: an error built from none of them says
/// nothing about which value was turned away, and stays an omission.
fn arm_rejects(body: &syn::Expr, names: &HashSet<String>, helpers: &HashSet<String>) -> bool {
    let failure: proc_macro2::TokenStream = match peel_failure(body, helpers) {
        Some(ts) => ts,
        None => return false,
    };
    let mut used = HashSet::new();
    token_idents(failure, &mut used);
    used.iter().any(|u| names.contains(u))
}

/// The tokens of the error a failing arm body builds: `Err(…)`, possibly
/// returned and inside a one-statement block, the arguments of `panic!`,
/// `unreachable!` or `unimplemented!`, or the arguments of a call to one of
/// the tree's `helpers`, fns whose whole body is one `Err(…)`
/// (`other => return unsupported(other, "…")`, FIELD_REPORTS 2026-12-08
/// #59). `None` when the body does anything else.
fn peel_failure(body: &syn::Expr, helpers: &HashSet<String>) -> Option<proc_macro2::TokenStream> {
    match body {
        syn::Expr::Block(b) => match b.block.stmts.as_slice() {
            [syn::Stmt::Expr(e, _)] => peel_failure(e, helpers),
            [syn::Stmt::Macro(m)] => failing_macro(&m.mac),
            _ => None,
        },
        syn::Expr::Return(r) => r.expr.as_deref().and_then(|e| peel_failure(e, helpers)),
        syn::Expr::Paren(p) => peel_failure(&p.expr, helpers),
        syn::Expr::Call(c) => match peel_expr(&c.func) {
            syn::Expr::Path(p)
                if p.path.segments.last().is_some_and(|s| {
                    s.ident == "Err" || helpers.contains(&s.ident.to_string())
                }) =>
            {
                Some(quote::ToTokens::to_token_stream(&c.args))
            }
            _ => None,
        },
        syn::Expr::Macro(m) => failing_macro(&m.mac),
        _ => None,
    }
}

/// The tree's fns whose whole body is one `Err(…)` expression: a helper that
/// builds the rejection (`fn unsupported<T>(node: &Node, place: &str) ->
/// Result<T, E> { Err(…) }`). Items only; fn bodies are not entered.
fn rejecting_helpers(files: &[ParsedFile]) -> HashSet<String> {
    struct V(HashSet<String>);
    impl V {
        fn note(&mut self, sig: &syn::Signature, block: &syn::Block) {
            let empty = HashSet::new();
            let only_err = match block.stmts.as_slice() {
                [syn::Stmt::Expr(e @ syn::Expr::Call(_), None)] => {
                    peel_failure(e, &empty).is_some()
                }
                _ => false,
            };
            if only_err {
                self.0.insert(sig.ident.to_string());
            }
        }
    }
    impl<'ast> Visit<'ast> for V {
        fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
            self.note(&f.sig, &f.block);
        }
        fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
            self.note(&f.sig, &f.block);
        }
    }
    let mut v = V(HashSet::new());
    for f in files {
        v.visit_file(&f.ast);
    }
    v.0
}

fn failing_macro(m: &syn::Macro) -> Option<proc_macro2::TokenStream> {
    let name = m.path.segments.last()?.ident.to_string();
    matches!(name.as_str(), "panic" | "unreachable" | "unimplemented").then(|| m.tokens.clone())
}

/// The identifiers a catch-all arm may name to say which value it turned away:
/// its own binding (`t => …`) and those of the scrutinee (`match (p, &ty)`).
fn rejection_names(pat: &syn::Pat, scrutinee: &syn::Expr) -> HashSet<String> {
    let mut names = HashSet::new();
    token_idents(quote::ToTokens::to_token_stream(scrutinee), &mut names);
    names.remove("self");
    if let syn::Pat::Ident(i) = pat {
        names.insert(i.ident.to_string());
    }
    names
}

/// Every identifier in `ts`, groups included.
pub(crate) fn token_idents(ts: proc_macro2::TokenStream, out: &mut HashSet<String>) {
    for tt in ts {
        match tt {
            proc_macro2::TokenTree::Ident(i) => {
                out.insert(i.to_string());
            }
            proc_macro2::TokenTree::Group(g) => token_idents(g.stream(), out),
            _ => {}
        }
    }
}

/// Does `body` contain a method call whose receiver is the match scrutinee
/// (e.g. the catch-all arm `_ => node.paintable_kind() == Path` where the
/// scrutinee was `node`)? If so, the site routes new-variant behavior through
/// a trait method and is a false positive for the partial-enumeration defect.
fn arm_routes_through_scrutinee(body: &syn::Expr, scrutinee: &syn::Expr) -> bool {
    struct V<'s> {
        scrutinee: &'s syn::Expr,
        found: bool,
    }
    impl<'ast, 's> Visit<'ast> for V<'s> {
        fn visit_expr_method_call(&mut self, c: &'ast syn::ExprMethodCall) {
            if peel_expr(&c.receiver) == self.scrutinee {
                self.found = true;
            }
            visit::visit_expr_method_call(self, c);
        }
    }
    let mut v = V {
        scrutinee: peel_expr(scrutinee),
        found: false,
    };
    v.visit_expr(body);
    v.found
}

impl<'ast, 'a> Visit<'ast> for ParaVisitor<'a> {
    scope_visits!(
        item_mod,
        item_impl,
        item_trait,
        item_fn,
        impl_item_fn,
        trait_item_fn
    );

    fn visit_expr_match(&mut self, e: &'ast syn::ExprMatch) {
        let mut variants: Vec<String> = Vec::new();
        let mut wildcard = false;
        let mut trait_routed = false;
        let mut rejecting = false;
        self.named.take();
        for arm in &e.arms {
            let pat = crate::ast::arm_pat(arm);
            for v in self.variant_in_pattern(pat) {
                if !variants.contains(&v) {
                    variants.push(v);
                }
            }
            if Self::is_wildcard(pat) {
                wildcard = true;
                if arm_routes_through_scrutinee(&arm.body, &e.expr) {
                    trait_routed = true;
                }
                if crate::ast::arm_guard(arm).is_none()
                    && arm_rejects(
                        &arm.body,
                        &rejection_names(pat, &e.expr),
                        self.helpers
                            .get_or_init(|| rejecting_helpers(self.all_files)),
                    )
                {
                    rejecting = true;
                }
            }
        }
        if let Some((spelled, qualifier)) = self.settle(&mut variants) {
            self.sites.push(Site {
                file: self.file.to_string(),
                line: line_of(&e.match_token),
                context: self.enclosing(),
                variants,
                wildcard,
                is_macro: false,
                is_if_chain: false,
                trait_routed,
                predicate: false,
                rejecting,
                qualifier,
                spelled,
            });
        }
        visit::visit_expr_match(self, e);
    }

    fn visit_expr_if(&mut self, e: &'ast syn::ExprIf) {
        if self.include_if_chains && !self.consumed_if_spans.contains(&span_key(&e.if_token)) {
            if let Some(site) = self.collect_if_chain(e) {
                self.sites.push(site);
            }
        }
        // Always recurse: chains nested inside a then-branch (or deeper) are
        // discovered as their own heads; else-if arms we already absorbed are
        // gated out above via `consumed_if_spans`.
        visit::visit_expr_if(self, e);
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        if self.include_matches_macro {
            // `matches!(scrutinee, PAT)` — PAT is the only thing that matches; every
            // other variant falls through to an implicit `false`. So a partial
            // pattern is a silent-misclassify just like `match { .. => _ }`.
            if let Body::Matches { pat, .. } = macro_body(m) {
                let guarded = crate::macro_scan::matches_has_guard(m);
                self.named.take();
                let mut variants = self.variant_in_pattern(&pat);
                if let Some((spelled, qualifier)) = self.settle(&mut variants) {
                    let predicate = variants.len() == 1
                        && (guarded
                            || self
                                .whole_body
                                .get(&span_key(&m.path))
                                .is_some_and(|f| names_its_variant(f, &variants[0])));
                    self.sites.push(Site {
                        file: self.file.to_string(),
                        line: line_of(&m.path),
                        context: self.enclosing(),
                        variants,
                        wildcard: true,
                        is_macro: true,
                        is_if_chain: false,
                        trait_routed: false,
                        predicate,
                        rejecting: false,
                        qualifier,
                        spelled,
                    });
                }
            }
        }
        visit::visit_macro(self, m);
    }
}

/// Read the target enum's variant names from any definition in the tree.
/// Uses a visitor so enums declared inside nested inline modules are found
/// too (a plain loop over `f.ast.items` would miss them).
pub(crate) fn variant_names_of(files: &[ParsedFile], enum_name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for set in variant_sets_of(files, enum_name) {
        for v in set {
            if !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}

/// One variant list per *definition* of `enum_name` in the tree.
///
/// Targets are matched by last segment, so two enums can share a name —
/// `edit::Op` (26 variants) and `geom::boolean::Op` (4). Flattening both into
/// one list made every exhaustive `match` on the small one look like 4/26
/// coverage: six false-positive rows on one real codebase, and
/// `enum-coverage Op` unable to answer for either enum. Keeping the sets apart
/// lets each site be scored against the definition it actually dispatches on.
///
/// `enum_name` must arrive bare — callers reduce it with
/// [`crate::ast::last_segment`]. A qualified `edit::Op` therefore selects no
/// *fewer* definitions than `Op` does: the qualifier is accepted so a name
/// copied off `show` resolves, not to narrow the scan. Narrowing it would be a
/// different answer from the one `fields`, `field-uses` and `variants` give the
/// same spelling, and one command disagreeing with the rest about what a name
/// means is what sent a reader back to `grep` in the first place.
pub(crate) fn variant_sets_of(files: &[ParsedFile], enum_name: &str) -> Vec<Vec<String>> {
    files
        .iter()
        .flat_map(|f| f.enums())
        .filter(|e| e.name == enum_name)
        .map(|e| e.variants.clone())
        .collect()
}

/// The definition a site dispatches on: the smallest variant set that contains
/// every variant the site named. A site can only be scored against an enum
/// whose variants it stays inside, so this is exact whenever the covered set is
/// non-empty and the definitions differ. Falls back to the union (index 0 of
/// the caller's list) when nothing fits — a site mixing variants from two
/// same-named enums is not valid Rust, so this only happens if the scan itself
/// mis-attributed a path.
pub(crate) fn definition_for<'a>(
    sets: &'a [Vec<String>],
    covered: &[String],
) -> Option<&'a Vec<String>> {
    sets.iter()
        .filter(|set| covered.iter().all(|v| set.contains(v)))
        .min_by_key(|set| set.len())
}

/// Where a file's `use` lines say a bare name comes from.
#[derive(Debug, PartialEq, Eq)]
enum ImportRoot {
    /// `use crate::…`, `use self::…`, `use super::…`: this file's own crate.
    Own,
    /// `use other_crate::…`: the crate of that name.
    Extern(String),
}

/// One declaration of an enum, with what tells it from another of its name.
struct Def<'a> {
    /// The directory of the crate it is in ([`crate::concepts::crate_of`]).
    dir: String,
    /// That crate's package name, as a path spells it.
    package: Option<String>,
    generated: bool,
    variants: &'a Vec<String>,
    /// The module it is declared in, last segment: its inline `mod`, or else
    /// the file's own module.
    module: Option<String>,
}

fn defs_of<'a>(files: &'a [ParsedFile], enum_name: &str) -> Vec<Def<'a>> {
    files
        .iter()
        .flat_map(|f| {
            f.enums()
                .iter()
                .filter(|e| e.name == enum_name)
                .map(|e| Def {
                    module: e.inline_mods.last().cloned().or_else(|| last_module(f)),
                    dir: crate::concepts::crate_of(&display_path(&f.path)),
                    package: package_of(f),
                    generated: f.is_generated(),
                    variants: &e.variants,
                })
        })
        .collect()
}

fn last_module(f: &ParsedFile) -> Option<String> {
    f.module.rsplit("::").next().map(|m| m.replace('-', "_"))
}

fn package_of(f: &ParsedFile) -> Option<String> {
    crate::parse::crate_name_of(&f.path).map(|n| n.replace('-', "_"))
}

/// Is the crate at `dir`, of package `package`, the one a path calls `want`?
/// `use fleetpicket_state::Level` names the package `fleetpicket-state`,
/// which may live in `crates/state`: the package name decides, the directory
/// only when no manifest names one.
fn crate_is(dir: &str, package: Option<&str>, want: &str) -> bool {
    match package {
        Some(p) => p == want,
        None => std::path::Path::new(dir)
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.replace('-', "_") == want),
    }
}

/// Where one `use` says an enum comes from.
struct Origin {
    root: ImportRoot,
    /// The module the path ends in: `subject` in `kr_proto::v1::subject::Key`.
    /// `None` when it is the crate's root or a bare `self`/`super`.
    module: Option<String>,
}

/// What `f`'s `use` lines say about `spelled`, its name for the enum `target`.
/// Empty when none brings it in, and when the file declares an enum of that
/// name itself: a `use` in some fn body does not speak for the rest of it.
fn origins(f: &ParsedFile, target: &str, spelled: &str) -> Vec<Origin> {
    if f.enums().iter().any(|e| e.name == spelled) {
        return Vec::new();
    }
    f.uses()
        .iter()
        .filter(|u| u.binds == spelled && u.item == target)
        .flat_map(|u| match u.path.as_slice() {
            // `use Level as L;` renames what the file calls `Level` already.
            [] if spelled != target => origins(f, target, target),
            [] => Vec::new(),
            path => vec![origin_of(f, path)],
        })
        .collect()
}

fn origin_of(f: &ParsedFile, path: &[String]) -> Origin {
    let mut path = path.to_vec();
    let own = |s: &str| matches!(s, "crate" | "self" | "super");
    // `use kr_proto::mkt::v1::segment_condition;` and then `use
    // segment_condition::Value as V;`: the first segment is an import itself.
    for _ in 0..4 {
        let Some(via) = path.first().filter(|s| !own(s)).and_then(|first| {
            f.uses()
                .iter()
                .find(|u| u.binds == *first && u.path.first().is_some_and(|p| p != first))
        }) else {
            break;
        };
        let mut full = via.path.clone();
        full.push(via.item.clone());
        full.extend(path.drain(1..));
        path = full;
    }
    let root = match path.first() {
        Some(s) if !own(s) && !declares_mod(f, s) => ImportRoot::Extern(s.clone()),
        _ => ImportRoot::Own,
    };
    let module = match (&root, path.as_slice()) {
        (ImportRoot::Extern(_), [_]) => None,
        (_, [.., last]) => Some(last.clone()).filter(|s| !own(s)),
        _ => None,
    };
    Origin { root, module }
}

fn declares_mod(f: &ParsedFile, name: &str) -> bool {
    f.ast
        .items
        .iter()
        .any(|i| matches!(i, syn::Item::Mod(m) if m.ident == name))
}

/// Can the `use` behind `o`, written in `f`, bring in the enum `d`? It can
/// when `d` is declared in the module of the crate the path names, or when
/// that module (for another crate, any of its modules) imports the name or a
/// glob, which may pass `d` on. It cannot otherwise: a path into a generated
/// module, whose file is not in the tree, names an enum this tree does not
/// hold, whatever local enum shares its name (FIELD_REPORTS 2026-12-23 #123).
fn may_bring(files: &[ParsedFile], f: &ParsedFile, target: &str, o: &Origin, d: &Def) -> bool {
    let own = crate::concepts::crate_of(&display_path(&f.path));
    let same_crate = |dir: &str, package: Option<&str>| match &o.root {
        ImportRoot::Own => dir == own,
        ImportRoot::Extern(c) => crate_is(dir, package, c),
    };
    let here = same_crate(&d.dir, d.package.as_deref());
    if here && (o.module.is_none() || o.module == d.module) {
        return true;
    }
    files.iter().any(|g| {
        let dir = crate::concepts::crate_of(&display_path(&g.path));
        same_crate(&dir, package_of(g).as_deref())
            && (!here
                || last_module(g) == o.module
                || o.module.as_deref().is_some_and(|m| declares_inline(g, m)))
            && g.uses().iter().any(|u| {
                (u.is_glob() || u.item == target)
                    && (here
                        || ((u.public || matches!(o.root, ImportRoot::Own))
                            && passes_on(&origin_of(g, &u.path).root)))
            })
    })
}

/// A `use` of another crate, which may re-export that crate's items. The
/// standard library's are none of this tree's.
fn passes_on(root: &ImportRoot) -> bool {
    matches!(root, ImportRoot::Extern(c) if !matches!(c.as_str(), "std" | "core" | "alloc"))
}

fn declares_inline(f: &ParsedFile, name: &str) -> bool {
    struct V<'n>(&'n str, bool);
    impl<'ast> Visit<'ast> for V<'_> {
        fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
            self.1 |= m.content.is_some() && m.ident == self.0;
            visit::visit_item_mod(self, m);
        }
    }
    let mut v = V(name, false);
    v.visit_file(&f.ast);
    v.1
}

/// What a file's `use` lines do to an enum's name.
#[derive(Debug, Default)]
struct UseAliases {
    /// The names the file imports the enum under: `S` for `use a::Step as S`.
    names: Vec<String>,
    /// The enum's own name is another item's in this file, so a bare
    /// `Step::Done` there is that item's variant: another item is imported
    /// under it (`use pgv_txn::Effect as Step`), or an enum of the same name
    /// from a place none of the target's declarations is in.
    shadowed: bool,
}

/// Read `f`'s `use` lines for what they make of `name`: a match on an alias
/// is a match on the enum it names, and a match on a name some other item
/// goes by is not a match on the enum of that name (FIELD_REPORTS 2026-12-18
/// #121). An alias or import whose path rules out every one of `defs` is of
/// another enum (2026-12-23 #123).
fn use_aliases(files: &[ParsedFile], f: &ParsedFile, name: &str, defs: &[Def]) -> UseAliases {
    let elsewhere = |spelled: &str| {
        let from = origins(f, name, spelled);
        !from.is_empty()
            && !from
                .iter()
                .any(|o| defs.iter().any(|d| may_bring(files, f, name, o, d)))
    };
    let mut names: Vec<String> = f
        .uses()
        .iter()
        .filter(|u| u.item == name && u.binds != name && u.binds != "_")
        .map(|u| u.binds.clone())
        .collect();
    names.sort();
    names.dedup();
    names.retain(|s| !elsewhere(s));
    UseAliases {
        names,
        shadowed: elsewhere(name) || f.uses().iter().any(|u| u.binds == name && u.item != name),
    }
}

/// The definition one site dispatches on, when two crates define an enum of
/// the same name (FIELD_REPORTS 2026-12-09 #71, #73). [`definition_for`]
/// alone picks the smallest definition holding every variant the site names,
/// and a site naming only `Int` then fits another crate's two-variant `Value`
/// best: its own five-variant enum lost to a stranger that merely shares a
/// variant. The site's own file says which one it means: a `use` of the name
/// roots it in this crate or in a named one (matched by package name, as a
/// path spells it, or else by directory), and with no `use` an enum the
/// site's own crate defines is the one in scope. Within that crate a
/// hand-written definition outranks an `@generated` one.
///
/// When neither settles it there is no right guess: the smaller definition
/// raised #71's row from 0.20 to 0.50, the larger lifted #73's exhaustive
/// matches to 0.75. So an unsettled site is given its own variants as its
/// definition: read as exhaustive, it makes no row, and a guess can never be
/// what brings one to the gate.
pub(crate) fn definition_at(
    files: &[ParsedFile],
    enum_name: &str,
    sets: &[Vec<String>],
    site: &Site,
) -> Option<Vec<String>> {
    let (site_file, covered) = (site.file.as_str(), site.variants.as_slice());
    let mut defs = defs_of(files, enum_name);
    defs.retain(|d| covered.iter().all(|c| d.variants.contains(c)));
    // `edit_request::Edit::A` names the module its `Edit` is declared in:
    // only a definition there can be the one matched. With none in sight
    // (prost's code, generated into `OUT_DIR`), the site cannot be scored
    // and is read as exhaustive (FIELD_REPORTS 2026-12-09 #83).
    if let Some(q) = &site.qualifier {
        return Some(
            defs.iter()
                .filter(|d| d.module.as_deref() == Some(q.as_str()))
                .min_by_key(|d| d.variants.len())
                .map_or_else(|| covered.to_vec(), |d| d.variants.clone()),
        );
    }
    let file = files.iter().find(|f| display_path(&f.path) == site_file);
    let from = file.map_or_else(Vec::new, |f| origins(f, enum_name, &site.spelled));
    if let Some(f) = file.filter(|_| !from.is_empty()) {
        defs.retain(|d| from.iter().any(|o| may_bring(files, f, enum_name, o, d)));
    }
    let crates: HashSet<&str> = defs.iter().map(|d| d.dir.as_str()).collect();
    if crates.len() < 2 {
        return match defs.iter().min_by_key(|d| d.variants.len()) {
            Some(d) => Some(d.variants.clone()),
            None => definition_for(sets, covered).cloned(),
        };
    }
    let own = crate::concepts::crate_of(site_file);
    let resolved: Vec<&Def> = defs
        .iter()
        .filter(|d| match from.first().map(|o| &o.root) {
            Some(ImportRoot::Extern(c)) => crate_is(&d.dir, d.package.as_deref(), c),
            Some(ImportRoot::Own) | None => d.dir == own,
        })
        .collect();
    let written = resolved.iter().any(|d| !d.generated);
    match resolved
        .iter()
        .filter(|d| !(written && d.generated))
        .min_by_key(|d| d.variants.len())
    {
        Some(d) => Some(d.variants.clone()),
        None => Some(covered.to_vec()),
    }
}

/// Walk every file and collect the match / `matches!` sites that mention the enum.
pub(crate) fn collect_sites(
    files: &[ParsedFile],
    enum_name: &str,
    variant_names: &[String],
    include_matches_macro: bool,
    include_if_chains: bool,
    spans: bool,
) -> Vec<Site> {
    let mut all_sites: Vec<Site> = Vec::new();
    let sets = variant_sets_of(files, enum_name);
    let defs = defs_of(files, enum_name);
    let helpers = std::cell::OnceCell::new();
    for f in files {
        // Every site this visitor records names the enum — `enum_variant_of_path`
        // requires `Enum::Variant`, never a bare variant — so a file that does
        // not spell it cannot hold one. Skipping it is what keeps a sweep over
        // every enum from walking the whole tree once per enum.
        if !f.mentions(enum_name) {
            continue;
        }
        let mut v = ParaVisitor {
            target_enum: enum_name,
            variant_names,
            file: &display_path(&f.path),
            scope: ScopeTracker::new(f.module.as_str()).with_spans(spans),
            include_matches_macro,
            include_if_chains,
            consumed_if_spans: HashSet::new(),
            whole_body: whole_body_matches(&f.ast),
            helpers: &helpers,
            all_files: files,
            aliases: use_aliases(files, f, enum_name, &defs),
            sites: Vec::new(),
            sets: &sets,
            named: std::cell::RefCell::new(Vec::new()),
        };
        v.visit_file(&f.ast);
        all_sites.extend(v.sites);
    }
    all_sites
}

/// Variants present in `full` but absent from `covered`, preserving `full`'s order.
fn missing_variants(covered: &[String], full: &[String]) -> Vec<String> {
    full.iter()
        .filter(|v| !covered.contains(v))
        .cloned()
        .collect()
}

#[allow(clippy::too_many_arguments)]
/// Flags controlling a `parallel-matches` scan. Grouped into one value so the
/// entrypoint takes a single options argument instead of five positional bools.
#[derive(Default, Clone, Copy)]
pub struct ScanOpts {
    /// Hide compiler-protected exhaustive groups.
    pub partial_only: bool,
    /// Order groups by coverage ratio (covered/total) instead of site count.
    pub rank_by_gap: bool,
    /// Annotate each group with the variants it leaves uncovered.
    pub show_missing: bool,
    /// Also scan `matches!()` invocations.
    pub include_matches_macro: bool,
    /// Also scan `if x == E::A { … } else if … ` dispatch chains.
    pub include_if_chains: bool,
}

pub fn run(ctx: &AnalysisCtx, target: Option<&str>, opts: ScanOpts) -> anyhow::Result<usize> {
    // Reduce `scene::Kind` to `Kind` before anything reads it: `variant_sets_of`
    // matches an `ItemEnum`'s bare ident, and the name is threaded on into the
    // `Enum::Variant` strings the scan compares against. See the note on
    // [`variant_sets_of`] for why the qualifier cannot narrow the answer.
    let target = target.map(crate::ast::last_segment);
    match target {
        Some(enum_name) => {
            let variant_names = variant_names_of(ctx.files, enum_name);
            if variant_names.is_empty() {
                return Err(ctx.unknown_target("enum", enum_name));
            }
            let (sites, groups) = scan_groups(ctx, enum_name, &variant_names, opts, false);
            ctx.out.summary(&format!(
                "({} match site(s) across {} variant-set group(s) on `{}`{})",
                sites,
                groups,
                enum_name,
                if opts.partial_only {
                    "; exhaustive groups hidden"
                } else {
                    ""
                }
            ));
            Ok(groups)
        }
        // The sweep branch — every enum in the index; group rows gain a leading enum column.
        None => {
            let mut total_sites = 0usize;
            let mut total_groups = 0usize;
            let mut scanned = 0usize;
            for name in ctx.idx.enum_names() {
                let variant_names = variant_names_of(ctx.files, &name);
                if variant_names.is_empty() {
                    continue;
                }
                scanned += 1;
                let (sites, groups) = scan_groups(ctx, &name, &variant_names, opts, true);
                total_sites += sites;
                total_groups += groups;
            }
            ctx.out.summary(&format!(
                "({} match site(s) across {} group(s) on {} enum(s); every enum{})",
                total_sites,
                total_groups,
                scanned,
                if opts.partial_only {
                    "; exhaustive groups hidden"
                } else {
                    ""
                }
            ));
            Ok(total_groups)
        }
    }
}

/// Group, sort, and print the match sites of one enum. With `prefixed`
/// (--all mode) each group row carries a leading enum-name column. Returns
/// (site count, group count shown).
fn scan_groups(
    ctx: &AnalysisCtx,
    enum_name: &str,
    variant_names: &[String],
    opts: ScanOpts,
    prefixed: bool,
) -> (usize, usize) {
    let summary = ctx.summary;
    // Per-definition variant sets, for the same reason `coverage_one` keeps
    // them: two crates in one workspace can both define `enum Side`, and
    // scoring a site against the *union* reports a match the compiler accepts
    // as exhaustive as a partial one — with the other enum's variants listed as
    // "missing". That decision was made and documented on `variant_sets_of`,
    // but only `enum-coverage` ever acted on it; this scan, `catch-all-arms`
    // and `divergence` all kept taking the union. On one real workspace it
    // produced false partial-dispatch rows for seven enum names in a *gating*
    // check, and the reader's fix was to write down the seven names somewhere.
    let sets = variant_sets_of(ctx.files, enum_name);
    let owned_union = variant_names.to_vec();
    // The set a group dispatches on: the smallest definition containing every
    // variant it named. Falls back to the union when nothing fits, which for a
    // real `match` means the scan mis-attributed a path rather than that the
    // code is odd.
    let set_for = |variants: &[String]| -> Vec<String> {
        definition_for(&sets, variants)
            .cloned()
            .unwrap_or_else(|| owned_union.clone())
    };
    let mut all_sites = collect_sites(
        ctx.files,
        enum_name,
        variant_names,
        opts.include_matches_macro,
        opts.include_if_chains,
        ctx.spans,
    );
    ctx.retain_changed(&mut all_sites, |s| &s.file);

    // Group by variant set (key = joined sorted variants + wildcard flag).
    let mut groups: BTreeMap<(Vec<String>, bool), Vec<&Site>> = BTreeMap::new();
    for s in &all_sites {
        groups
            .entry((s.variants.clone(), s.wildcard))
            .or_default()
            .push(s);
    }
    let mut rows: Vec<_> = groups.into_iter().collect();

    // A group is "exhaustive" when it names every variant of the enum it
    // dispatches on — those are compiler-protected, so `--hide-exhaustive`
    // drops them. Measured against that enum, not against the union: a match
    // the compiler accepts must never be reported as partial.
    let is_exhaustive = |variants: &[String]| {
        let n = set_for(variants).len();
        n > 0 && variants.len() == n
    };
    if opts.partial_only {
        rows.retain(|((variants, _), _)| !is_exhaustive(variants));
    }

    // Default ordering: by group size descending (parallel-shot first). With
    // --rank-by-gap, order by coverage ratio descending instead — a 7/8 group
    // (one new variant silently mis-binds) is a louder defect signal than a 1/8.
    if opts.rank_by_gap {
        // Groups no longer share a denominator — with two same-named enums,
        // 2-of-2 and 2-of-9 both have a covered-count of 2 and are not remotely
        // the same signal. Compare `covered/total` as a cross-multiplied
        // integer ratio, which keeps the old ordering exactly when there is one
        // definition (the usual case) and stays exact with no floats.
        rows.sort_by(|a, b| {
            let (ca, cb) = (a.0 .0.len(), b.0 .0.len());
            let (ta, tb) = (set_for(&a.0 .0).len().max(1), set_for(&b.0 .0).len().max(1));
            (cb * ta)
                .cmp(&(ca * tb))
                .then_with(|| b.1.len().cmp(&a.1.len()))
                .then_with(|| a.0.cmp(&b.0))
        });
    } else {
        rows.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
    }

    if !summary {
        for ((variants, wildcard), sites) in &rows {
            // The group's own enum, so `[covered/total]` and `missing:` name
            // variants that exist on the type being matched.
            let set = set_for(variants);
            let key = group_label(variants, *wildcard, opts, set.len(), &set);
            if prefixed {
                row!(
                    ctx.out,
                    "kind" => "group",
                    "enum" => enum_name,
                    "variants" => key,
                    "sites" => format!("{} site(s)", sites.len()),
                );
            } else {
                // Same width whether or not an enum was named — see
                // `print_coverage_row`.
                row!(
                    ctx.out,
                    "kind" => "group",
                    "enum" => enum_name,
                    "variants" => key,
                    "sites" => format!("{} site(s)", sites.len()),
                );
            }
            print_group_sites(ctx, sites);
        }
    }
    (all_sites.len(), rows.len())
}

/// One `enum-coverage` output row: a partial site, its gap score, and the
/// variants it leaves uncovered.
struct Row<'s> {
    gap: f64,
    site: &'s Site,
    missing: Vec<String>,
    /// Variant count of the definition *this site* dispatches on, which is not
    /// necessarily the union when two enums in the tree share a name.
    total: usize,
}

/// Print one `enum-coverage` row (with kind/SEALED tags, optional enum-name
/// prefix in --all mode, and the optional --context snippet).
///
/// `compact` drops the covered/missing variant lists from the row. On a wide
/// enum those two columns repeat nearly the whole variant set on every site —
/// a 19-variant enum with 37 sites spent thousands of tokens restating what a
/// single per-enum header line says once.
fn print_coverage_row(
    ctx: &AnalysisCtx,
    r: &Row,
    sealed: bool,
    prefixed: bool,
    enum_name: &str,
    compact: bool,
) {
    let total = r.total;
    let mut tag = if r.site.trait_routed {
        " (catchall→method; likely false positive)".to_string()
    } else if r.site.is_macro {
        " (matches!)".to_string()
    } else if r.site.is_if_chain {
        " (if-chain)".to_string()
    } else {
        String::new()
    };
    if sealed {
        tag.push_str(" SEALED");
    }
    let context = format!("{}{}", r.site.context, tag);
    let covered = format!("{}/{}", r.site.variants.len(), total);
    let at = site_cell(&r.site.file, r.site.line);
    // `enum` is always emitted, whether or not the caller named one. It used
    // to be dropped when a single enum was named, so `enum-coverage Foo` and
    // `enum-coverage` returned rows of different widths — the column a TSV
    // consumer indexes by moved depending on the argument, and nothing in the
    // output said so. A constant column costs one repeated word; a shifting
    // shape costs a parser.
    let _ = prefixed;
    if compact {
        row!(
            ctx.out,
            "enum" => enum_name,
            "gap" => r.gap,
            "covered" => covered,
            "at" => at,
            "in_fn" => context,
        );
    } else {
        row!(
            ctx.out,
            "enum" => enum_name,
            "gap" => r.gap,
            "covered" => covered,
            "variants" => r.site.variants.clone(),
            "missing" => r.missing.clone(),
            "at" => at,
            "in_fn" => context,
        );
    }
}

/// Print one group's indented site lines (with kind tag and optional
/// --context snippet).
fn print_group_sites(ctx: &AnalysisCtx, sites: &[&Site]) {
    for s in sites {
        let tag = if s.is_macro {
            " (matches!)"
        } else if s.is_if_chain {
            " (if-chain)"
        } else {
            ""
        };
        row!(
            ctx.out,
            "in_fn" => format!("  {}{}", s.context, tag),
            "at" => site_cell(&s.file, s.line),
        );
    }
}

/// Display label of one variant-set group: the covered variants, wildcard
/// marker, and optional `[covered/total]` / `missing:` annotations.
fn group_label(
    variants: &[String],
    wildcard: bool,
    opts: ScanOpts,
    total: usize,
    variant_names: &[String],
) -> String {
    let mut key = format!(
        "{}{}",
        variants.join(","),
        if wildcard { " | _" } else { "" }
    );
    if opts.rank_by_gap && total > 0 {
        key = format!("[{}/{}] {}", variants.len(), total, key);
    }
    if opts.show_missing && total > 0 {
        let miss = missing_variants(variants, variant_names);
        let miss = if miss.is_empty() {
            "(none)".to_string()
        } else {
            miss.join(",")
        };
        key = format!("{}\tmissing: {}", key, miss);
    }
    key
}

/// True if any definition of `enum_name` carries the in-source contract
/// marker `unruster: sealed` in its doc comments. Sealed enums must never
/// appear in partial dispatch — `enum-coverage` / `catch-all-arms` tag their
/// findings SEALED and `audit` treats them as highest severity. The marker
/// lives with the code; there is no config file.
pub(crate) fn enum_sealed(files: &[ParsedFile], enum_name: &str) -> bool {
    files
        .iter()
        .flat_map(|f| f.enums())
        .any(|e| e.name == enum_name && e.sealed)
}

/// Knobs for an `enum-coverage` scan.
#[derive(Default, Clone, Copy)]
pub struct CoverageOpts {
    /// Drop rows whose `_` arm calls a method on the scrutinee.
    pub hide_trait_routed: bool,
    /// Keep only sites missing at most N variants. `Some(1)` isolates the
    /// "forgot exactly one" shape — the highest-yield subset, and previously
    /// only reachable by piping the rows through `awk -F'\t' '{split($5,a,",")…}'`.
    pub max_missing: Option<usize>,
    /// Drop the covered/missing variant columns and print one header line per
    /// enum instead.
    pub compact: bool,
    /// Instead of per-site rows, print one row per enum: how many partial sites
    /// it has and its worst gap. Replaces the `awk | sort | uniq -c | sort -rn`
    /// pipeline for "which enum should I look at first".
    pub rank_enums: bool,
    /// Skip enums with fewer than this many variants. On a two-variant enum,
    /// "covers 1 of 2" is the definition of an if/else — `is_playing`,
    /// `is_animating`, `is_cage_edit_for` are predicates, not partial dispatch.
    /// Nine of fifteen rows on a real audit were this shape, and every one was
    /// waived. Sweeps (`--all`) default to 3; naming an enum explicitly means
    /// "tell me about *this* one", so that path keeps the floor at 0.
    pub min_variants: usize,
}

/// `enum-coverage <Enum>` — synthesis of the partial-enumeration defect class.
/// One row per *partial* match / `matches!` site (exhaustive sites are
/// compiler-protected and hidden), sorted by gap_score = covered/total
/// descending. The top rows — predicates that cover almost every variant —
/// are the sites most likely to silently mis-bind a newly-added variant.
pub fn run_enum_coverage(
    ctx: &AnalysisCtx,
    target: Option<&str>,
    opts: CoverageOpts,
) -> anyhow::Result<usize> {
    // As in [`run`]: the target reaches `variant_sets_of` and `enum_sealed` as a
    // bare ident or matches nothing. A `/// unruster: sealed` marker is read the
    // same way, so a qualified query used to lose the SEALED tag too.
    let target = target.map(crate::ast::last_segment);
    match target {
        Some(enum_name) => {
            let variant_names = variant_names_of(ctx.files, enum_name);
            if variant_names.is_empty() {
                return Err(ctx.unknown_target("enum", enum_name));
            }
            let scan = coverage_one(ctx, enum_name, &variant_names, opts, false);
            ctx.out.summary(&format!(
                "({} partial site(s) on `{}`; {} total variant(s); exhaustive sites hidden{}{}{}{}; explain: partial-enumeration)",
                scan.shown,
                enum_name,
                variant_names.len(),
                if opts.hide_trait_routed {
                    format!("; {} trait-routed catch-all(s) hidden", scan.hidden)
                } else {
                    String::new()
                },
                gap_filter_note(opts, scan.filtered_by_gap),
                ctx.waived_note(scan.waived),
                if scan.sealed_rows > 0 {
                    format!("; {} on a SEALED enum", scan.sealed_rows)
                } else {
                    String::new()
                }
            ));
            Ok(scan.shown)
        }
        // The sweep branch — every enum in the index; rows gain a leading enum column.
        None => {
            let mut shown = 0usize;
            let mut hidden = 0usize;
            let mut filtered = 0usize;
            let mut waived = 0usize;
            let mut small_enums = 0usize;
            let mut sealed_rows = 0usize;
            let mut scanned = 0usize;
            // `--rank-enums` needs every enum's totals before it can order
            // them, so it collects instead of streaming.
            let mut ranked: Vec<(String, usize, f64, bool)> = Vec::new();
            for name in ctx.idx.enum_names() {
                let variant_names = variant_names_of(ctx.files, &name);
                if variant_names.is_empty() {
                    continue;
                }
                if variant_names.len() < opts.min_variants {
                    small_enums += 1;
                    continue;
                }
                scanned += 1;
                let scan = coverage_one(ctx, &name, &variant_names, opts, true);
                shown += scan.shown;
                hidden += scan.hidden;
                filtered += scan.filtered_by_gap;
                waived += scan.waived;
                sealed_rows += scan.sealed_rows;
                if opts.rank_enums && scan.shown > 0 {
                    ranked.push((name, scan.shown, scan.worst_gap, scan.sealed_rows > 0));
                }
            }
            if opts.rank_enums {
                // Most partial sites first: the enum with the widest spread of
                // disagreeing dispatch sites is where a new variant does the
                // most damage.
                ranked.sort_by(|a, b| {
                    b.1.cmp(&a.1)
                        .then_with(|| b.2.total_cmp(&a.2))
                        .then_with(|| a.0.cmp(&b.0))
                });
                for (name, sites, worst, sealed) in &ranked {
                    row!(
                        ctx.out,
                        "enum" => name.clone(),
                        "partial_sites" => *sites,
                        "worst_gap" => *worst,
                        "sealed" => *sealed,
                    );
                }
            }
            ctx.out.summary(&format!(
                "({} partial site(s) across {} enum(s); every enum; exhaustive sites hidden{}{}{}{}{}; explain: partial-enumeration)",
                shown,
                scanned,
                if opts.hide_trait_routed {
                    format!("; {} trait-routed catch-all(s) hidden", hidden)
                } else {
                    String::new()
                },
                gap_filter_note(opts, filtered),
                ctx.waived_note(waived),
                if small_enums > 0 {
                    format!(
                        "; {} enum(s) with <{} variants skipped (a 1-of-2 `matches!` is \
                         an if/else, not partial dispatch — `--min-variants 0` to include)",
                        small_enums, opts.min_variants
                    )
                } else {
                    String::new()
                },
                if sealed_rows > 0 {
                    format!("; {} on SEALED enums", sealed_rows)
                } else {
                    String::new()
                }
            ));
            Ok(shown)
        }
    }
}

/// Say what `--max-missing` removed. A filter that silently shrinks the result
/// set reads as a clean codebase.
fn gap_filter_note(opts: CoverageOpts, filtered: usize) -> String {
    match opts.max_missing {
        Some(n) if filtered > 0 => format!(
            "; {} site(s) hidden by --max-missing {} (drop the flag to see them)",
            filtered, n
        ),
        Some(n) => format!("; --max-missing {}", n),
        None => String::new(),
    }
}

/// Outcome of scoring one enum.
struct CoverageScan {
    shown: usize,
    /// Rows dropped as trait-routed catch-alls.
    hidden: usize,
    /// Rows dropped by `--max-missing`.
    filtered_by_gap: usize,
    /// Rows retired by an in-source waiver.
    waived: usize,
    sealed_rows: usize,
    /// Highest coverage ratio among shown rows — the closest-to-exhaustive
    /// site, which is the one a new variant most likely mis-binds.
    worst_gap: f64,
}

/// Score one enum's partial sites and print its rows. With `prefixed`
/// (--all mode) each row carries a leading enum-name column.
fn coverage_one(
    ctx: &AnalysisCtx,
    enum_name: &str,
    variant_names: &[String],
    opts: CoverageOpts,
    prefixed: bool,
) -> CoverageScan {
    let summary = ctx.summary;
    // Per-definition variant sets: with two same-named enums in the tree, a
    // site is scored against the one it actually dispatches on.
    let sets = variant_sets_of(ctx.files, enum_name);
    let total = variant_names.len();
    let sealed = enum_sealed(ctx.files, enum_name);

    // matches!() and `==`-if-chains are guaranteed-supported here — both are
    // primary vectors for this defect, so enum-coverage always includes them.
    let mut all_sites = collect_sites(ctx.files, enum_name, variant_names, true, true, ctx.spans);
    ctx.retain_changed(&mut all_sites, |s| &s.file);
    // Unkeyed pass: `ok(enum-coverage)` retires the whole site. Waivers naming
    // one variant are applied per-row below, once `missing` is known.
    let mut waived = ctx.retain_unsuppressed("enum-coverage", &mut all_sites, |s| {
        crate::suppress::Site::new(s.file.as_str(), s.line)
    });

    // The denominator is per-site: `total_for` resolves which same-named enum
    // this site dispatches on. With one definition (the usual case) it is just
    // that enum's variant count.
    let owned_union = variant_names.to_vec();
    let set_of = |s: &Site| -> Vec<String> {
        definition_at(ctx.files, enum_name, &sets, s).unwrap_or_else(|| owned_union.clone())
    };

    // One row per site; keep only partials (covered < its own enum's total).
    let mut hidden_trait_routed = 0usize;
    let mut filtered_by_gap = 0usize;
    let mut rows: Vec<Row> = all_sites
        .iter()
        .filter(|s| s.variants.len() < set_of(s).len())
        .filter(|s| {
            // A catch-all that routes through a method call on the scrutinee is
            // structurally safe (a new variant must implement the trait method).
            // With the flag set, drop those rows; count them for the summary.
            if opts.hide_trait_routed && s.trait_routed {
                hidden_trait_routed += 1;
                false
            } else {
                true
            }
        })
        .filter(|s| match opts.max_missing {
            Some(n) if set_of(s).len() - s.variants.len() > n => {
                filtered_by_gap += 1;
                false
            }
            _ => true,
        })
        .map(|s| {
            let set = set_of(s);
            Row {
                gap: s.variants.len() as f64 / set.len() as f64,
                site: s,
                missing: missing_variants(&s.variants, &set),
                total: set.len(),
            }
        })
        .collect();
    // Variant-level waivers: `ok(enum-coverage/NodeContent::Group)` says this
    // one omission is deliberate. Drop the waived variants from `missing`; a
    // row whose every gap is accounted for is no longer a finding. Two waivers
    // can therefore jointly clear a site, which one all-or-nothing match on the
    // row could not express.
    if !ctx.suppressions.is_empty() {
        let before = rows.len();
        rows.retain_mut(|r| {
            r.missing.retain(|v| {
                let qualified = format!("{}::{}", enum_name, v);
                !ctx.suppressions.matches(
                    "enum-coverage",
                    crate::suppress::Site::keyed(r.site.file.as_str(), r.site.line, &qualified),
                )
            });
            !r.missing.is_empty()
        });
        waived += before - rows.len();
    }
    // Highest coverage ratio (smallest gap to full) first — loudest signal on
    // top. The denominator `total` is shared, so covered-count ordering is
    // exact; `gap` is computed only for display.
    rows.sort_by(|a, b| {
        b.site
            .variants
            .len()
            .cmp(&a.site.variants.len())
            .then_with(|| a.site.file.cmp(&b.site.file))
            .then_with(|| a.site.line.cmp(&b.site.line))
    });

    // `--compact` drops the per-row variant lists, so the variant set has to be
    // stated once somewhere or the rows become unreadable.
    if !summary && opts.compact && !opts.rank_enums && !rows.is_empty() {
        ctx.out.line(&format!(
            "# {} [{} variants: {}]",
            enum_name,
            total,
            variant_names.join(",")
        ));
    }
    // A name shared by two enums is worth saying out loud: it is the reason a
    // reader might otherwise see an exhaustive match reported as partial.
    if !summary && sets.len() > 1 && !rows.is_empty() {
        ctx.out.note(&format!(
            "(note: `{}` names {} distinct enums in this tree ({}); each site is \
             scored against the definition it dispatches on)",
            enum_name,
            sets.len(),
            sets.iter()
                .map(|s| format!("{} variants", s.len()))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !summary && !opts.rank_enums {
        let today = crate::suppress::Date::today();
        for r in &rows {
            print_coverage_row(ctx, r, sealed, prefixed, enum_name, opts.compact);
            // Suggest the narrowest waiver that would retire the row: one per
            // missing variant, so accepting all of them is the same as
            // declaring the site's coverage intentional.
            for v in &r.missing {
                ctx.suggest(
                    "enum-coverage",
                    Some(&format!("{}::{}", enum_name, v)),
                    today,
                    (&r.site.file, r.site.line),
                );
            }
        }
    }
    CoverageScan {
        shown: rows.len(),
        hidden: hidden_trait_routed,
        filtered_by_gap,
        waived,
        sealed_rows: if sealed { rows.len() } else { 0 },
        worst_gap: rows.first().map(|r| r.gap).unwrap_or(0.0),
    }
}
