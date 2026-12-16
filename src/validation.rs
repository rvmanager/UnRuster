//! `asserts` and `validation-drift` — where inputs are checked, and where a
//! sibling forgot to.
//!
//! # Two commands over one scan
//!
//! `asserts` is the catalogue: every place this codebase states a condition it
//! requires. `validation-drift` is the judgment built on it: a cohort of
//! sibling functions where most check their inputs and one does not.
//!
//! The second is `arith-drift`'s thesis pointed at validation rather than
//! arithmetic, and it is ranked the same way — a lone unchecked function among
//! three checked siblings is somebody who missed a line, while a one-to-one
//! split is two different jobs sharing a scope.
//!
//! # What counts as validation
//!
//! Three forms, all exact:
//!
//! * an assertion macro — `assert!`, `assert_eq!`, `assert_ne!`, `debug_assert*`
//! * `ensure!` — the `anyhow`/`snafu` spelling of the same thing
//! * a **guard**: `if <cond> { return Err(…) }`, `if <cond> { bail!(…) }`, or
//!   `if <cond> { return None }`, including the `else` form. This is the one
//!   that matters, because it is how most Rust actually validates, and no check
//!   here could see it before.
//!
//! The `None` form was missing from the first cut, and a run over a real
//! codebase named the cost: `Arena::pop_input_at` and `pop_shape_id_at` reject
//! an out-of-range index by returning `None`, and this check called them
//! unvalidated siblings of functions that reject with `Err`. Returning `None`
//! for input the function refuses is the same decision spelled for a fallible
//! *lookup* rather than a fallible *operation*.
//!
//! Deliberately excluded: `?`, `.ok_or(…)`, `.expect(…)`. Those propagate or
//! assert a failure someone *else* detected; they are not this function
//! deciding what it will accept. Counting them would make almost every function
//! "validating" and the divergence check would report nothing.
//!
//! # Cohorts
//!
//! A cohort is *one enclosing scope* (an `impl` block or a module) plus *one
//! shared word* of the members' names — `parse_header`/`parse_body` in one
//! impl, not `parse` on nine unrelated types across the tree. Sibling-ness has
//! to be local for the comparison to mean anything: two constructors on two
//! unrelated types differ for reasons that have nothing to do with rigour.
//!
//! The shared word must also be a domain word rather than Rust API vocabulary
//! ([`crate::concepts::is_generic_api_word`]). Before that filter, the top of
//! this check's output on its own codebase was seven `run`/`run_*` pairs — one
//! entry point and one variant of it, which is not a cohort that should agree
//! about anything.
//!
//! And it must be a *small* cohort. `parse_header`/`parse_body` above is the
//! positive example precisely because there are two of them; in a parser where
//! nine functions are named `parse_*`, the word has stopped saying that they
//! share a contract and started saying only that somebody named things
//! consistently. See [`CONVENTION_SIZE`].

use std::collections::BTreeMap;

use syn::visit::{self, Visit};

use crate::ast::{line_of_span, scope_visits, ScopeTracker};
use crate::context::{AnalysisCtx, Counts, GroupBy};
use crate::emit::{row, site};
use crate::parse::display_path;
use syn::spanned::Spanned;

/// The score at or above which a divergence row is a gating `audit` finding.
///
/// Three checked siblings and one unchecked scores 0.75; an even two-to-two
/// split lands at 0.45 and stays advisory, because that shape is usually two
/// jobs rather than one oversight.
pub const GATING_SCORE: f64 = 0.70;

/// One place a function states what it requires.
#[derive(Debug, Clone)]
pub struct Site {
    /// `assert` | `debug-assert` | `ensure` | `guard-return-err` |
    /// `guard-return-none` | `guard-bail`
    pub kind: &'static str,
    /// Qualified path of the enclosing fn. Cohorts are formed from the `fns`
    /// list rather than from here, so a site needs no more identity than the
    /// function it sits in.
    pub owner: String,
    pub file: String,
    pub line: usize,
    /// The parameters, as `(name, type)`, whose values the condition reads —
    /// directly or through a local computed from them without I/O. Empty for a
    /// condition on the fn's own query result or on `self`'s state: that is a
    /// post-condition, not a decision about the input (FIELD_REPORTS
    /// 2026-12-06 #20). `asserts` lists every site; `validation-drift` counts
    /// only those that test a parameter.
    pub tested: std::collections::BTreeSet<(String, String)>,
    /// The condition reads the outcome of the fn's own write
    /// (`rows_affected()`): a post-condition, never input validation.
    pub post_condition: bool,
}

/// One function the scan walked past, whether or not it validated anything.
///
/// A named struct rather than the five-tuple this started as, for the reason
/// `index::Spot` gives about its own: five positional strings is a call nobody
/// can read, and two of them swapped is a defect that shows as a wrong row
/// rather than as a compile error.
#[derive(Debug, Clone)]
struct FnSeen {
    /// Bare name, for cohort formation.
    name: String,
    qpath: String,
    /// The impl block or module it sits in.
    scope: String,
    file: String,
    line: usize,
    /// Declared `pub` (any form). A private helper is called by operations
    /// that have already checked, so it is not their sibling.
    public: bool,
    /// Bare names of everything its body calls — fn paths and methods — for
    /// crediting a check one call down.
    calls: std::collections::BTreeSet<String>,
    /// The calls written as a path of two or more segments, `crate::`,
    /// `self::` and `super::` stripped: `query::describe::describe`. A path
    /// names one fn however many others share its last name (FIELD_REPORTS
    /// 2026-12-10 #94).
    paths: std::collections::BTreeSet<String>,
    /// Its parameters as `(name, type)`.
    params: Vec<(String, String)>,
    /// It reads rather than writes: its name leads with a read verb, or every
    /// SQL statement it spells is a `SELECT` (FIELD_REPORTS 2026-12-06 #26).
    reads: bool,
    /// It has a channel to refuse through: it is `async`, or returns a
    /// `Result` or an `Option`. A sync fn returning a plain value cannot
    /// refuse its input the way its `Result`-returning siblings do, so it is
    /// not their sibling (FIELD_REPORTS 2026-12-06 #35).
    fallible: bool,
}

/// The fn being walked: bare name, qualified path, line, `pub`, its calls,
/// and the `if` expressions (by `if` token position) that are its return value.
struct Current {
    name: String,
    qpath: String,
    line: usize,
    public: bool,
    calls: std::collections::BTreeSet<String>,
    paths: std::collections::BTreeSet<String>,
    tail_ifs: std::collections::BTreeSet<(usize, usize)>,
    /// `cond.then_some(v)` / `cond.then(|| v)` calls that are the fn's
    /// answer, by method span: `if cond { Some(v) } else { None }` as an
    /// expression (FIELD_REPORTS 2026-12-09 #75).
    tail_thens: std::collections::BTreeSet<(usize, usize)>,
    params: Vec<(String, String)>,
    /// Local or parameter name → the parameters its value came from.
    tainted: BTreeMap<String, std::collections::BTreeSet<(String, String)>>,
    sql_read: bool,
    sql_write: bool,
    /// Free fns and `self` methods it calls — the calls that name code of
    /// its own crate, unlike `name.is_empty()`.
    own_calls: std::collections::BTreeSet<String>,
    is_async: bool,
    fallible: bool,
}

struct Collector<'a> {
    file: &'a str,
    scope: ScopeTracker,
    current: Vec<Current>,
    sites: Vec<Site>,
    /// Every fn seen, so `validation-drift` knows which ones validated *nothing*.
    fns: Vec<FnSeen>,
}

impl Collector<'_> {
    /// The impl/module the current fn belongs to: everything up to the last
    /// `::` of its qualified path.
    fn scope_of(qpath: &str) -> String {
        qpath
            .rsplit_once("::")
            .map(|(s, _)| s.to_string())
            .unwrap_or_default()
    }

    fn enter_fn(&mut self, sig: &syn::Signature, block: &syn::Block, public: bool) {
        let name = sig.ident.to_string();
        let qpath = self.scope.qualify(&name);
        let mut tail_ifs = std::collections::BTreeSet::new();
        tail_ifs_of_block(block, &mut tail_ifs);
        let mut tail_thens = std::collections::BTreeSet::new();
        if let Some(syn::Stmt::Expr(e, None)) = block.stmts.last() {
            tail_thens_of(e, &mut tail_thens);
        }
        let params: Vec<(String, String)> = sig
            .inputs
            .iter()
            .filter_map(|a| match a {
                syn::FnArg::Typed(pt) => match &*pt.pat {
                    syn::Pat::Ident(i) => Some((i.ident.to_string(), type_key(&pt.ty))),
                    _ => None,
                },
                syn::FnArg::Receiver(_) => None,
            })
            .collect();
        let tainted = params
            .iter()
            .map(|p| (p.0.clone(), std::collections::BTreeSet::from([p.clone()])))
            .collect();
        self.current.push(Current {
            name,
            qpath,
            line: crate::ast::line_of(&sig.ident),
            public,
            calls: std::collections::BTreeSet::new(),
            paths: std::collections::BTreeSet::new(),
            tail_ifs,
            tail_thens,
            params,
            tainted,
            sql_read: false,
            sql_write: false,
            own_calls: std::collections::BTreeSet::new(),
            is_async: sig.asyncness.is_some(),
            fallible: sig.asyncness.is_some()
                || match &sig.output {
                    syn::ReturnType::Default => false,
                    syn::ReturnType::Type(_, t) => {
                        let ty = quote::ToTokens::to_token_stream(&**t).to_string();
                        ty.contains("Result") || ty.contains("Option")
                    }
                },
        });
    }

    fn leave_fn(&mut self) {
        if let Some(c) = self.current.pop() {
            let scope = Self::scope_of(&c.qpath);
            // A read by its name, by its SQL, or by what it calls: no write of
            // its own and a call to something read-named (`load_partner`)
            // with nothing write-named — `admitted_partner` loads and checks
            // access, and returns what it loaded (#26).
            let calls_read = c.own_calls.iter().any(|n| reads(n));
            let calls_write = c.own_calls.iter().any(|n| writes(n));
            // The call-based reading is for data access, which is async here;
            // a pure helper calling `find_x` is not a read of anything.
            let is_read = reads(&c.name)
                || (!c.sql_write && !calls_write && (c.sql_read || (calls_read && c.is_async)));
            self.fns.push(FnSeen {
                name: c.name,
                qpath: c.qpath,
                scope,
                file: self.file.to_string(),
                line: c.line,
                public: c.public,
                calls: c.calls,
                paths: c.paths,
                reads: is_read,
                fallible: c.fallible,
                params: c.params,
            });
        }
    }

    fn call(&mut self, name: String) {
        if let Some(c) = self.current.last_mut() {
            c.calls.insert(name);
        }
    }

    fn hit(
        &mut self,
        kind: &'static str,
        line: usize,
        cond: Option<&syn::Expr>,
        tokens: Option<&proc_macro2::TokenStream>,
    ) {
        // Only the innermost fn: a guard inside a closure belongs to the fn
        // that wrote the closure.
        let Some(c) = self.current.last() else {
            return;
        };
        let mut names = std::collections::BTreeSet::new();
        // `if result.rows_affected() == 0 { NotFound }` is a post-condition on
        // the fn's own write, whatever `result` was bound from (#20).
        let post_condition = cond.is_some_and(reads_write_outcome);
        if let Some(e) = cond {
            idents_of_expr(e, &mut names);
        }
        if let Some(ts) = tokens {
            idents_of_tokens(ts, &mut names);
        }
        let tested = names
            .iter()
            .filter_map(|n| c.tainted.get(n))
            .flatten()
            .cloned()
            .collect();
        self.sites.push(Site {
            kind,
            owner: c.qpath.clone(),
            file: self.file.to_string(),
            line,
            tested,
            post_condition,
        });
    }
}

/// A parameter type as compared across siblings: spelled, without spaces,
/// references or `mut`.
fn type_key(t: &syn::Type) -> String {
    let s = quote::ToTokens::to_token_stream(t)
        .to_string()
        .replace(' ', "");
    s.trim_start_matches('&')
        .trim_start_matches("mut")
        .to_string()
}

/// Types too common for a shared one to say two parameters are the same input.
fn generic_type(t: &str) -> bool {
    matches!(
        t,
        "str"
            | "String"
            | "bool"
            | "char"
            | "usize"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "f32"
            | "f64"
    )
}

fn idents_of_expr(e: &syn::Expr, out: &mut std::collections::BTreeSet<String>) {
    struct V<'a>(&'a mut std::collections::BTreeSet<String>);
    impl<'ast> Visit<'ast> for V<'_> {
        fn visit_ident(&mut self, i: &'ast proc_macro2::Ident) {
            self.0.insert(i.to_string());
        }
        fn visit_macro(&mut self, m: &'ast syn::Macro) {
            idents_of_tokens(&m.tokens, self.0);
        }
    }
    V(out).visit_expr(e);
}

fn idents_of_tokens(ts: &proc_macro2::TokenStream, out: &mut std::collections::BTreeSet<String>) {
    for tt in ts.clone() {
        match tt {
            proc_macro2::TokenTree::Ident(i) => {
                out.insert(i.to_string());
            }
            proc_macro2::TokenTree::Group(g) => idents_of_tokens(&g.stream(), out),
            _ => {}
        }
    }
}

/// Does this expression run a write — `.execute(…)` or a SQL `INSERT`/
/// `UPDATE`/`DELETE` literal?
fn performs_write(e: &syn::Expr) -> bool {
    struct V(bool);
    impl<'ast> Visit<'ast> for V {
        fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
            if m.method == "execute" || m.method == "execute_many" {
                self.0 = true;
            }
            visit::visit_expr_method_call(self, m);
        }
        fn visit_lit_str(&mut self, l: &'ast syn::LitStr) {
            if sql_kind(&l.value()).1 {
                self.0 = true;
            }
        }
    }
    let mut v = V(false);
    v.visit_expr(e);
    v.0
}

/// Does a condition read the outcome of a write — `rows_affected()`?
fn reads_write_outcome(e: &syn::Expr) -> bool {
    struct V(bool);
    impl<'ast> Visit<'ast> for V {
        fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
            if m.method == "rows_affected" {
                self.0 = true;
            }
            visit::visit_expr_method_call(self, m);
        }
    }
    let mut v = V(false);
    v.visit_expr(e);
    v.0
}

fn pat_names(p: &syn::Pat, out: &mut Vec<String>) {
    match p {
        syn::Pat::Ident(i) => out.push(i.ident.to_string()),
        syn::Pat::Tuple(t) => t.elems.iter().for_each(|e| pat_names(e, out)),
        syn::Pat::TupleStruct(t) => t.elems.iter().for_each(|e| pat_names(e, out)),
        syn::Pat::Type(t) => pat_names(&t.pat, out),
        syn::Pat::Reference(r) => pat_names(&r.pat, out),
        syn::Pat::Guard(g) => pat_names(&g.pat, out),
        _ => {}
    }
}

/// `(reads, writes)` for a string literal that is SQL: `SELECT`/`WITH … SELECT`
/// against `INSERT`/`UPDATE`/`DELETE`/`UPSERT`/`MERGE`/`TRUNCATE`.
fn sql_kind(s: &str) -> (bool, bool) {
    let upper = s.to_ascii_uppercase();
    let words: Vec<&str> = upper
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|w| !w.is_empty())
        .collect();
    let has = |w: &str| words.contains(&w);
    let write = has("INSERT")
        || (has("UPDATE") && has("SET"))
        || (has("DELETE") && has("FROM"))
        || has("UPSERT")
        || has("TRUNCATE");
    let read = has("SELECT") && has("FROM");
    (read, write)
}

fn if_key(i: &syn::ExprIf) -> (usize, usize) {
    let s = i.if_token.span.start();
    (s.line, s.column)
}

/// The `if` expressions that are this block's value, through `else if`
/// chains, nested branch tails and `return if …`.
fn tail_ifs_of_block(b: &syn::Block, out: &mut std::collections::BTreeSet<(usize, usize)>) {
    if let Some(syn::Stmt::Expr(e, None)) = b.stmts.last() {
        tail_ifs_of(e, out);
    }
    for st in &b.stmts {
        if let syn::Stmt::Expr(syn::Expr::Return(r), _) = st {
            if let Some(e) = &r.expr {
                tail_ifs_of(e, out);
            }
        }
    }
}

fn tail_ifs_of(e: &syn::Expr, out: &mut std::collections::BTreeSet<(usize, usize)>) {
    match crate::ast::peel_expr(e) {
        syn::Expr::If(i) => {
            out.insert(if_key(i));
            tail_ifs_of_block(&i.then_branch, out);
            if let Some((_, els)) = &i.else_branch {
                tail_ifs_of(els, out);
            }
        }
        syn::Expr::Block(b) => tail_ifs_of_block(&b.block, out),
        syn::Expr::Return(r) => {
            if let Some(e) = &r.expr {
                tail_ifs_of(e, out);
            }
        }
        _ => {}
    }
}

/// The `bool::then_some` / `bool::then` calls that are this expression's
/// value, through blocks, `if` branches and `match` arms: the fn answers
/// `None` when the condition fails, which is the guard
/// `if !cond { return None }` spelled as an expression (#75).
fn tail_thens_of(e: &syn::Expr, out: &mut std::collections::BTreeSet<(usize, usize)>) {
    match crate::ast::peel_expr(e) {
        syn::Expr::MethodCall(m) if m.method == "then_some" || m.method == "then" => {
            let s = m.method.span().start();
            out.insert((s.line, s.column));
        }
        syn::Expr::Block(b) => {
            if let Some(syn::Stmt::Expr(e, None)) = b.block.stmts.last() {
                tail_thens_of(e, out);
            }
        }
        syn::Expr::If(i) => {
            if let Some(syn::Stmt::Expr(e, None)) = i.then_branch.stmts.last() {
                tail_thens_of(e, out);
            }
            if let Some((_, els)) = &i.else_branch {
                tail_thens_of(els, out);
            }
        }
        syn::Expr::Match(m) => {
            for arm in &m.arms {
                tail_thens_of(&arm.body, out);
            }
        }
        _ => {}
    }
}

/// Does this block do nothing but leave the function empty-handed?
///
/// `return Err(…)`, `bail!(…)`, `return None`, or any of those as the block's
/// tail expression. The tail forms are what `if … { Err(e) } else { Ok(v) }`
/// and `if … { None } else { Some(v) }` look like, and missing them would drop
/// the commonest guard in expression-style Rust.
fn error_exit(b: &syn::Block) -> Option<&'static str> {
    fn is_err_call(e: &syn::Expr) -> bool {
        match crate::ast::peel_expr(e) {
            syn::Expr::Call(c) => matches!(
                crate::ast::peel_expr(&c.func),
                syn::Expr::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "Err")
            ),
            _ => false,
        }
    }
    /// A bare `None`. Only ever a guard here because the block is the body of
    /// an `if` whose other branch produced a value — a fn that returns `None`
    /// unconditionally is not validating, it is a stub, and has no `if` for
    /// this to be reached from.
    fn is_none(e: &syn::Expr) -> bool {
        matches!(
            crate::ast::peel_expr(e),
            syn::Expr::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "None")
        )
    }
    for st in &b.stmts {
        let e = match st {
            syn::Stmt::Expr(e, _) => e,
            syn::Stmt::Macro(m) => {
                if m.mac
                    .path
                    .segments
                    .last()
                    .is_some_and(|s| s.ident == "bail")
                {
                    return Some("guard-bail");
                }
                continue;
            }
            _ => continue,
        };
        match crate::ast::peel_expr(e) {
            syn::Expr::Return(r) => {
                let Some(v) = r.expr.as_deref() else { continue };
                if is_err_call(v) {
                    return Some("guard-return-err");
                }
                if is_none(v) {
                    return Some("guard-return-none");
                }
            }
            syn::Expr::Macro(m) => {
                if m.mac
                    .path
                    .segments
                    .last()
                    .is_some_and(|s| s.ident == "bail")
                {
                    return Some("guard-bail");
                }
            }
            other if is_err_call(other) => return Some("guard-return-err"),
            // A bare `None` as the branch's value. It refuses input only when
            // the `if` is the fn's own answer — the caller asked and got
            // nothing. In `let q = if s.is_empty() { None } else { Some(s) }`
            // it maps an empty field to an absent one and refuses nothing
            // (FIELD_REPORTS 2026-12-06 #10); the caller decides which.
            other if is_none(other) => return Some("tail-none"),
            _ => {}
        }
    }
    None
}

impl<'ast> Visit<'ast> for Collector<'_> {
    scope_visits!(item_mod, item_impl, item_trait);

    fn visit_item_fn(&mut self, i: &'ast syn::ItemFn) {
        self.enter_fn(
            &i.sig,
            &i.block,
            !matches!(i.vis, syn::Visibility::Inherited),
        );
        visit::visit_item_fn(self, i);
        self.leave_fn();
    }

    fn visit_impl_item_fn(&mut self, i: &'ast syn::ImplItemFn) {
        self.enter_fn(
            &i.sig,
            &i.block,
            !matches!(i.vis, syn::Visibility::Inherited),
        );
        visit::visit_impl_item_fn(self, i);
        self.leave_fn();
    }

    fn visit_expr_method_call(&mut self, e: &'ast syn::ExprMethodCall) {
        self.call(e.method.to_string());
        if e.method == "then_some" || e.method == "then" {
            let s = e.method.span().start();
            if self
                .current
                .last()
                .is_some_and(|c| c.tail_thens.contains(&(s.line, s.column)))
            {
                self.hit(
                    "guard-return-none",
                    line_of_span(e.method.span()),
                    Some(&e.receiver),
                    None,
                );
            }
        }
        if matches!(&*e.receiver, syn::Expr::Path(p) if p.path.is_ident("self")) {
            if let Some(c) = self.current.last_mut() {
                c.own_calls.insert(e.method.to_string());
            }
        }
        if e.method == "record" {
            if let Some(c) = self.current.last_mut() {
                c.sql_write = true;
            }
        }
        visit::visit_expr_method_call(self, e);
    }

    /// A local computed from parameters carries them: `let n = name.trim();`
    /// makes a guard on `n` a guard on `name`, and `let target =
    /// self.object(caller, id).await?` makes a guard on the object `id` names
    /// a guard on `id`. The outcome of a *write* does not: what an `UPDATE`
    /// returns describes the fn's own effect, not its input (#20).
    fn visit_local(&mut self, l: &'ast syn::Local) {
        if let (Some(init), Some(c)) = (&l.init, self.current.last()) {
            if !performs_write(&init.expr) {
                let mut names = std::collections::BTreeSet::new();
                idents_of_expr(&init.expr, &mut names);
                let origins: std::collections::BTreeSet<(String, String)> = names
                    .iter()
                    .filter_map(|n| c.tainted.get(n))
                    .flatten()
                    .cloned()
                    .collect();
                if !origins.is_empty() {
                    let mut bound = Vec::new();
                    pat_names(&l.pat, &mut bound);
                    if let Some(c) = self.current.last_mut() {
                        for b in bound {
                            c.tainted.insert(b, origins.clone());
                        }
                    }
                }
            }
        }
        visit::visit_local(self, l);
    }

    fn visit_lit_str(&mut self, l: &'ast syn::LitStr) {
        let (read, write) = sql_kind(&l.value());
        if let Some(c) = self.current.last_mut() {
            c.sql_read |= read;
            c.sql_write |= write;
        }
    }

    fn visit_expr_call(&mut self, e: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*e.func {
            if let Some(last) = p.path.segments.last() {
                self.call(last.ident.to_string());
                if let Some(c) = self.current.last_mut() {
                    c.own_calls.insert(last.ident.to_string());
                }
            }
            let segs: Vec<String> = p
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .skip_while(|s| matches!(s.as_str(), "crate" | "self" | "super"))
                .collect();
            if segs.len() >= 2 {
                if let Some(c) = self.current.last_mut() {
                    c.paths.insert(segs.join("::"));
                }
            }
        }
        visit::visit_expr_call(self, e);
    }

    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        if let Some(last) = m.path.segments.last() {
            let n = last.ident.to_string();
            let kind = match n.as_str() {
                "assert" | "assert_eq" | "assert_ne" => Some("assert"),
                "debug_assert" | "debug_assert_eq" | "debug_assert_ne" => Some("debug-assert"),
                "ensure" => Some("ensure"),
                _ => None,
            };
            if let Some(k) = kind {
                self.hit(k, line_of_span(m.path.span()), None, Some(&m.tokens));
            }
        }
        visit::visit_macro(self, m);
    }

    fn visit_expr_if(&mut self, e: &'ast syn::ExprIf) {
        let tail = self
            .current
            .last()
            .is_some_and(|c| c.tail_ifs.contains(&if_key(e)));
        let guard = |k: &'static str| match k {
            "tail-none" if tail => Some("guard-return-none"),
            "tail-none" => None,
            other => Some(other),
        };
        if let Some(k) = error_exit(&e.then_branch).and_then(guard) {
            self.hit(k, line_of_span(e.if_token.span), Some(&e.cond), None);
        }
        if let Some(syn::Expr::Block(b)) = e.else_branch.as_ref().map(|(_, b)| b.as_ref()) {
            if let Some(k) = error_exit(&b.block).and_then(guard) {
                self.hit(k, line_of_span(e.if_token.span), Some(&e.cond), None);
            }
        }
        visit::visit_expr_if(self, e);
    }

    /// A `match` arm that leaves with an error refuses the input the
    /// scrutinee was built from, as an `if` branch does:
    /// `AgeCheckMethod::Unspecified => return Err(invalid("method"))`.
    /// An `Err(…)` or `None` arm is not one: it hands on a failure or
    /// converts an absent value, which `?` and `.ok_or` are not counted for
    /// either. A bare `None` arm value refuses nothing here (#10).
    fn visit_expr_match(&mut self, e: &'ast syn::ExprMatch) {
        for arm in &e.arms {
            if arm_hands_on(crate::ast::arm_pat(arm)) {
                continue;
            }
            let kind = match crate::ast::peel_expr(&arm.body) {
                syn::Expr::Block(b) => error_exit(&b.block),
                other => error_exit(&syn::Block {
                    brace_token: Default::default(),
                    stmts: vec![syn::Stmt::Expr(other.clone(), None)],
                }),
            };
            if let Some(k) = kind.filter(|k| *k != "tail-none") {
                let line = line_of_span(arm.fat_arrow_token.spans[0]);
                self.hit(k, line, Some(&e.expr), None);
                if let Some(g) = crate::ast::arm_guard(arm) {
                    self.hit(k, line, Some(g), None);
                }
            }
        }
        visit::visit_expr_match(self, e);
    }
}

/// An arm pattern that only passes a failure on: `Err(e)` or `None`.
fn arm_hands_on(p: &syn::Pat) -> bool {
    let last = |path: &syn::Path| path.segments.last().map(|s| s.ident.to_string());
    match p {
        syn::Pat::TupleStruct(t) => last(&t.path).as_deref() == Some("Err"),
        syn::Pat::Path(x) => last(&x.path).as_deref() == Some("None"),
        syn::Pat::Ident(i) => i.ident == "None" && i.subpat.is_none(),
        syn::Pat::Or(o) => o.cases.iter().all(arm_hands_on),
        _ => false,
    }
}

/// `(validation sites, every fn seen)` across the scanned tree.
fn scan(ctx: &AnalysisCtx) -> (Vec<Site>, Vec<FnSeen>) {
    let mut sites = Vec::new();
    let mut fns = Vec::new();
    for f in ctx.files {
        let mut c = Collector {
            file: &display_path(&f.path),
            scope: ScopeTracker::new(f.module.as_str()).with_spans(ctx.spans),
            current: Vec::new(),
            sites: Vec::new(),
            fns: Vec::new(),
        };
        c.visit_file(&f.ast);
        sites.extend(c.sites);
        fns.extend(c.fns);
    }
    (sites, fns)
}

// ──────────────────────────────────────────────────────────────────────────
// `asserts` — the inventory

pub fn run_asserts(ctx: &AnalysisCtx, by: Option<GroupBy>) -> anyhow::Result<usize> {
    let (mut sites, _) = scan(ctx);
    ctx.retain_changed(&mut sites, |s| s.file.as_str());
    sites.sort_by(|a, b| a.file.cmp(&b.file).then_with(|| a.line.cmp(&b.line)));

    if let Some(by) = by {
        crate::ast::print_grouped_counts(ctx.out, &sites, |s| match by {
            GroupBy::Fn => s.owner.clone(),
            GroupBy::File => s.file.clone(),
            GroupBy::Module => crate::ast::top_module_of(&s.owner).to_string(),
        });
    } else if !ctx.summary {
        for s in &sites {
            row!(
                ctx.out,
                "kind" => s.kind,
                "at" => site(&s.file, s.line),
                "fn" => s.owner.clone(),
            );
        }
    }
    let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
    for s in &sites {
        *by_kind.entry(s.kind).or_insert(0) += 1;
    }
    ctx.out.summary(&format!(
        "({} validation site(s) in {} fn(s); {}; `?`, `.ok_or` and `.expect` are \
         deliberately not counted — they propagate a failure someone else detected)",
        sites.len(),
        sites
            .iter()
            .map(|s| s.owner.as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        if by_kind.is_empty() {
            "none".to_string()
        } else {
            by_kind
                .iter()
                .map(|(k, n)| format!("{}={}", k, n))
                .collect::<Vec<_>>()
                .join(", ")
        }
    ));
    Ok(sites.len())
}

// ──────────────────────────────────────────────────────────────────────────
// `validation-drift` — the judgment

struct Drift {
    /// The unchecked sibling.
    name: String,
    owner: String,
    file: String,
    line: usize,
    /// Cohort members that do validate.
    checked: Vec<String>,
    /// Cohort members that do not, this one included.
    unchecked: usize,
    /// The word the cohort shares.
    word: String,
    scope: String,
    /// Every fn in the scope that carries the word, before the read/write and
    /// visibility splits: whether the word is a naming convention is a fact
    /// about the scope, not about the sub-cohort a split left. Splitting a
    /// nine-member `*impl*` family into reads and writes must not lift its
    /// rows over the gate.
    family: usize,
}

/// Cohort size at which a shared word stops being a contract and starts being
/// a naming convention.
///
/// Measured on two codebases. `edit::*parse*` (9 members) and
/// `Document::*transform*` (10) produced 20 gating findings between them and
/// zero defects: in a parser every function is named `parse_*`, and the word
/// says nothing about whether they share an input contract. The cohorts that
/// produced real findings were small — a handful of siblings in one impl.
///
/// The score's `weight` term ramps the wrong way here. It saturates at four
/// checked siblings, so a nine-member family scores *higher* than a three-
/// member one, on the reasonable-sounding but wrong premise that more careful
/// siblings means more evidence. Past this point more siblings is evidence of
/// a *convention*.
///
/// Demoted rather than dropped, on [`crate::concepts::TAXONOMY_SIZE`]'s
/// reasoning: a large cohort is still where a *new* member would be added, and
/// a reader scanning advisory rows may want it. It must not hold the gating
/// loop open.
const CONVENTION_SIZE: usize = 6;

impl Drift {
    /// How many functions share this cohort's word inside this scope.
    fn cohort(&self) -> usize {
        (self.checked.len() + self.unchecked).max(self.family)
    }

    /// Rank by how outnumbered the unchecked sibling is.
    ///
    /// The same shape `arith-drift` uses, and for the same reason: three
    /// checked siblings and one raw is somebody who missed a line, where a
    /// one-to-one split is two different jobs that happen to share a scope.
    fn score_unrounded(&self) -> f64 {
        let c = self.checked.len() as f64;
        let u = self.unchecked as f64;
        let ratio = c / (c + u);
        // Two checked siblings say more than one; saturating at four, past
        // which the answer is already yes.
        let weight = ((c - 1.0) / 3.0).clamp(0.0, 1.0);
        // See [`CONVENTION_SIZE`]. Sized so the two measured families — nine
        // and ten members, scoring 0.73 — land at 0.48 and stay advisory.
        let convention = if self.cohort() >= CONVENTION_SIZE {
            0.25
        } else {
            0.0
        };
        (0.25 + 0.45 * ratio + 0.30 * weight - convention).clamp(0.0, 1.0)
    }

    /// The score, rounded to the two decimals every row prints. A tiered gate
    /// compares this value and the row budget reads the printed one; rounded
    /// once here they cannot disagree, as 0.745 shown as "0.75" did
    /// (FIELD_REPORTS 2026-12-06 #25).
    fn score(&self) -> f64 {
        crate::emit::round2(self.score_unrounded())
    }
}

/// Verbs that read or enumerate: a fn named for one has no target to refuse
/// the way a create, claim or cancel does. `handle_` and `try_` are skipped.
const READ_VERBS: &[&str] = &[
    "get", "list", "fetch", "find", "search", "count", "load", "read", "query", "lookup", "show",
    "view", "describe", "is", "has",
];

/// Verbs that change a record: a fn that calls one is not a read.
const WRITE_VERBS: &[&str] = &[
    "create",
    "insert",
    "update",
    "upsert",
    "delete",
    "remove",
    "archive",
    "restore",
    "activate",
    "deactivate",
    "set",
    "add",
    "save",
    "store",
    "write",
    "record",
    "put",
    "post",
    "import",
    "approve",
    "reject",
    "cancel",
    "claim",
    "void",
    "post",
    "issue",
    "grant",
    "revoke",
    "make",
    "execute",
    "commit",
    "send",
    "publish",
    "close",
    "reopen",
    "merge",
    "move",
    "rename",
];

/// The verb a fn name leads with, past `handle_` and `try_`.
fn lead_verb(name: &str) -> Option<&str> {
    name.split('_')
        .find(|w| !w.is_empty() && *w != "handle" && *w != "try")
}

fn writes(name: &str) -> bool {
    lead_verb(name).is_some_and(|w| WRITE_VERBS.contains(&w))
}

fn reads(name: &str) -> bool {
    lead_verb(name).is_some_and(|w| READ_VERBS.contains(&w))
}

/// Every fn that validates, directly or one call down.
///
/// `get_session` whose whole body is `self.get_authorized_session(..)` checks
/// exactly what its sibling checks; the check is just in the callee. A call
/// counts when it names a validating fn in the caller's own scope, or a name
/// every fn of which in the tree validates — so a call to a shared `get`
/// credits nothing unless every `get` checks. Iterated, so a two-hop
/// delegation is credited too. BEST-EFFORT: callees are matched by name.
fn delegated<'a>(
    fns: &'a [FnSeen],
    direct: &std::collections::BTreeSet<&'a str>,
) -> std::collections::BTreeSet<&'a str> {
    let mut validating = direct.clone();
    for _ in 0..3 {
        let mut by_name: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for f in fns {
            let e = by_name.entry(f.name.as_str()).or_default();
            e.0 += 1;
            if validating.contains(f.qpath.as_str()) {
                e.1 += 1;
            }
        }
        let in_scope: std::collections::BTreeSet<(&str, &str)> = fns
            .iter()
            .filter(|g| validating.contains(g.qpath.as_str()))
            .map(|g| (g.scope.as_str(), g.name.as_str()))
            .collect();
        let mut grew = false;
        for f in fns {
            if validating.contains(f.qpath.as_str()) {
                continue;
            }
            let credited = f.calls.iter().any(|c| {
                c != &f.name
                    && (by_name.get(c.as_str()).is_some_and(|(n, v)| n == v)
                        || in_scope.contains(&(f.scope.as_str(), c.as_str())))
            }) || f.paths.iter().any(|p| {
                // A written path resolves to the one fn whose path it ends
                // on, then credits as that fn validates (#94).
                let mut named = fns.iter().filter(|g| {
                    crate::contract_drift::ends_on_segment(&g.qpath.replace('-', "_"), p)
                });
                matches!((named.next(), named.next()), (Some(g), None)
                    if g.qpath != f.qpath && validating.contains(g.qpath.as_str()))
            });
            if credited {
                validating.insert(f.qpath.as_str());
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    validating
}

/// Where `audit` stands, when this run's floor is not audit's. Audit *lists*
/// from [`crate::audit::VALIDATION_DRIFT_MIN_SCORE`] and *gates* at
/// [`GATING_SCORE`]; one number in the note read as the gate and sent readers
/// after advisory rows (FIELD_REPORTS 2026-12-06 #21).
fn audit_note(min_score: f64) -> String {
    let list = crate::audit::VALIDATION_DRIFT_MIN_SCORE;
    if (min_score - list).abs() < f64::EPSILON {
        String::new()
    } else {
        format!(" (audit lists from {list:.2} and gates at {GATING_SCORE:.2})")
    }
}

pub fn run_drift(ctx: &AnalysisCtx, min_score: f64) -> anyhow::Result<usize> {
    Ok(run_drift_counted(ctx, min_score)?.total)
}

pub fn run_drift_counted(ctx: &AnalysisCtx, min_score: f64) -> anyhow::Result<Counts> {
    let (sites, fns) = scan(ctx);
    // A post-condition on the fn's own write makes nobody "checked" (#20).
    let direct: std::collections::BTreeSet<&str> = sites
        .iter()
        .filter(|s| !s.post_condition)
        .map(|s| s.owner.as_str())
        .collect();
    // Per fn, what its checks test: `None` when some check's input could not
    // be traced to a parameter (it then counts for every sibling, as before),
    // otherwise the parameters tested.
    let mut tested_by: BTreeMap<&str, Option<Vec<&(String, String)>>> = BTreeMap::new();
    for s in sites.iter().filter(|s| !s.post_condition) {
        let e = tested_by
            .entry(s.owner.as_str())
            .or_insert_with(|| Some(Vec::new()));
        match (e.as_mut(), s.tested.is_empty()) {
            (Some(_), true) => *e = None,
            (Some(v), false) => v.extend(s.tested.iter()),
            (None, _) => {}
        }
    }
    let validating = delegated(&fns, &direct);

    // Cohort key: (enclosing scope, shared name word). A fn joins every cohort
    // its name has a word for, so `parse_header` sits in both the `parse` and
    // the `header` cohort of its impl — and a genuine oversight shows up in
    // whichever of the two its siblings actually share.
    let mut cohorts: BTreeMap<(String, String), Vec<&FnSeen>> = BTreeMap::new();
    for f in &fns {
        // Each word once: a name that spells one twice is still one member.
        let words: std::collections::BTreeSet<String> =
            crate::concepts::words_of(&f.name).into_iter().collect();
        for w in words {
            // Rust API vocabulary is not a shared concept. Without this the
            // top of the list on this codebase was `run`/`run_handling`,
            // `run`/`run_playbook`, `run`/`run_candidates` — one entry point
            // and one variant of it, in seven modules, none of them a cohort
            // whose members should agree about validating their inputs.
            // Three characters, unlike `concepts --kind newtype` where a
            // two-letter word (`id`, `db`) usually *is* the concept. A cohort
            // is a claim that two functions do the same kind of work, and `co`
            // shared by `partition_co` and `run_co_call` does not support one.
            if w.chars().count() < 3 || crate::concepts::is_generic_api_word(&w) {
                continue;
            }
            // A list and a claim do different work; so do a public operation
            // and the private helper it calls after checking (FIELD_REPORTS
            // 2026-12-06 #11). The scope's own word is not enough to make
            // them siblings.
            let key = format!(
                "{w}{}{}{}",
                if f.reads { "" } else { "\u{0}w" },
                if f.public { "" } else { "\u{0}p" },
                if f.fallible { "" } else { "\u{0}i" }
            );
            cohorts.entry((f.scope.clone(), key)).or_default().push(f);
        }
    }

    // Word family sizes, summed over the split sub-cohorts.
    let mut families: BTreeMap<(String, String), usize> = BTreeMap::new();
    for ((scope, key), members) in &cohorts {
        let word = key.split('\u{0}').next().unwrap_or_default().to_string();
        *families.entry((scope.clone(), word)).or_insert(0) += members.len();
    }
    let mut drifts: Vec<Drift> = Vec::new();
    for ((scope, word), members) in cohorts {
        if members.len() < 2 {
            continue;
        }
        // Checked means *it* checks. A fn credited for delegating is spared
        // from the unchecked side, but it is not evidence that the scope
        // checks: counted as checked, every sibling that calls the one
        // checking fn made the siblings that do not into new rows.
        let checked: Vec<&&FnSeen> = members
            .iter()
            .filter(|m| direct.contains(m.qpath.as_str()))
            .collect();
        let unchecked: Vec<&&FnSeen> = members
            .iter()
            .filter(|m| !validating.contains(m.qpath.as_str()))
            .collect();
        if checked.is_empty() || unchecked.is_empty() {
            continue;
        }
        let word = word.split('\u{0}').next().unwrap_or_default().to_string();
        for u in &unchecked {
            // A sibling's check counts against `u` only when it tests an input
            // `u` also takes, by name or by a type more specific than a
            // primitive: guarding `image_data` says nothing about a fn that
            // takes none (#20).
            let relevant: Vec<&&&FnSeen> = checked
                .iter()
                .filter(|c| match tested_by.get(c.qpath.as_str()) {
                    Some(None) => true,
                    Some(Some(ts)) => ts.iter().any(|(tn, tt)| {
                        u.params
                            .iter()
                            .any(|(un, ut)| un == tn || (ut == tt && !generic_type(ut)))
                    }),
                    None => false,
                })
                .collect();
            if relevant.is_empty() {
                continue;
            }
            drifts.push(Drift {
                name: u.name.clone(),
                owner: u.qpath.clone(),
                file: u.file.clone(),
                line: u.line,
                checked: relevant.iter().map(|c| c.qpath.clone()).collect(),
                unchecked: unchecked.len(),
                word: word.clone(),
                scope: scope.clone(),
                family: families
                    .get(&(scope.clone(), word.clone()))
                    .copied()
                    .unwrap_or(0),
            });
        }
    }

    // One fn can land in several cohorts; report it once, under the cohort that
    // makes the strongest case. Reporting all of them would count a single
    // missing check three times.
    drifts.sort_by(|a, b| {
        a.owner
            .cmp(&b.owner)
            .then_with(|| b.score().total_cmp(&a.score()))
    });
    drifts.dedup_by(|a, b| a.owner == b.owner && a.file == b.file && a.line == b.line);

    if ctx.changed.is_some() {
        drifts.retain(|d| ctx.in_scope(&d.file));
    }
    // The tier `audit` gates on is applied below — after this retain, because a
    // suppressed row must not be counted at all. Telling the ledger which side
    // of it each hit falls on is what makes `hits` mean "suppressed something
    // the audit battery would have gated on", which is what the column claims.
    let waived = ctx.retain_unsuppressed_tiered(
        "validation-drift",
        &mut drifts,
        |d| crate::suppress::Site::keyed(d.file.as_str(), d.line, &d.name),
        |d| d.score() >= min_score && d.score() >= GATING_SCORE,
    );
    let below = {
        let n = drifts.len();
        drifts.retain(|d| d.score() >= min_score);
        n - drifts.len()
    };

    drifts.sort_by(|a, b| {
        b.score()
            .total_cmp(&a.score())
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.line.cmp(&b.line))
    });

    if !ctx.summary {
        let today = crate::suppress::Date::today();
        for d in &drifts {
            row!(
                ctx.out,
                "score" => format!("{:.2}", d.score()),
                "cohort" => format!("{}::*{}*", d.scope, d.word),
                "at" => site(&d.file, d.line),
                "fn" => d.owner.clone(),
                "checked_siblings" => d.checked.join("  "),
            );
            ctx.suggest("validation-drift", Some(&d.name), today, (&d.file, d.line));
        }
    }

    let gating = drifts.iter().filter(|d| d.score() >= GATING_SCORE).count();
    // Same disclosure `concepts` makes about taxonomies: a demoted row still
    // prints, and a reader who cannot see *why* it scores what it does will
    // re-derive the arithmetic by hand.
    let conventions = drifts
        .iter()
        .filter(|d| d.cohort() >= CONVENTION_SIZE)
        .count();
    ctx.out.summary(&format!(
        "({} unchecked sibling(s){}{}{}; {} validation site(s) across {} fn(s) scanned; \
         explain: validation-drift)",
        drifts.len(),
        if gating > 0 {
            format!(
                ", {} at score >= {:.2} (the tier `audit` gates on)",
                gating, GATING_SCORE
            )
        } else {
            String::new()
        },
        if below > 0 {
            format!(
                "; {} below --min-score {:.2}{}",
                below,
                min_score,
                audit_note(min_score)
            )
        } else {
            audit_note(min_score)
        },
        if conventions > 0 {
            format!(
                "; {} in cohort(s) of {}+ member(s) and demoted as naming conventions",
                conventions, CONVENTION_SIZE
            )
        } else {
            String::new()
        },
        sites.len(),
        fns.len(),
    ));
    let _ = waived;
    Ok(Counts {
        total: drifts.len(),
        gating,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sites_of(src: &str) -> Vec<Site> {
        let ast = syn::parse_file(src).expect("parse");
        let mut c = Collector {
            file: "src/t.rs",
            scope: ScopeTracker::new("t"),
            current: Vec::new(),
            sites: Vec::new(),
            fns: Vec::new(),
        };
        c.visit_file(&ast);
        c.sites
    }

    #[test]
    fn assertion_macros_are_collected_and_classified() {
        let s = sites_of(
            "fn f(n: usize) { assert!(n > 0); debug_assert_eq!(n, n); assert_ne!(n, 9); }",
        );
        let kinds: Vec<&str> = s.iter().map(|x| x.kind).collect();
        assert_eq!(kinds, ["assert", "debug-assert", "assert"]);
    }

    /// The form that matters: most Rust validates with a guard, not an assert,
    /// and nothing in this tool could see one before.
    #[test]
    fn an_early_return_err_guard_counts_as_validation() {
        let s = sites_of(
            "fn f(n: usize) -> Result<(), E> { if n == 0 { return Err(E::Empty); } Ok(()) }",
        );
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].kind, "guard-return-err");
    }

    /// The form a fallible *lookup* uses. A run over a real codebase reported
    /// `Arena::pop_input_at` as an unvalidated sibling because it rejects an
    /// out-of-range index with `None` rather than `Err`.
    #[test]
    fn a_return_none_guard_counts_as_validation() {
        let s = sites_of("fn f(v: &[u8], i: usize) -> Option<u8> { if i >= v.len() { return None; } Some(v[i]) }");
        assert_eq!(
            s.iter().map(|x| x.kind).collect::<Vec<_>>(),
            ["guard-return-none"]
        );
        let t = sites_of("fn f(v: &[u8], i: usize) -> Option<u8> { if i >= v.len() { None } else { Some(v[i]) } }");
        assert_eq!(t.len(), 1, "the expression form counts too");
    }

    #[test]
    fn a_then_some_answer_counts_as_a_return_none_guard() {
        let s = sites_of(
            "fn f(n: i64, w: W) -> Option<i64> { match w { W::A => (0..=9).contains(&n).then_some(n), W::B => Some(n) } }",
        );
        assert_eq!(
            s.iter().map(|x| x.kind).collect::<Vec<_>>(),
            ["guard-return-none"]
        );
        // Not the fn's answer: a filter inside a closure decides nothing the
        // fn refuses.
        let t = sites_of(
            "fn f(v: &[i64]) -> Option<i64> { let w: Vec<_> = v.iter().filter_map(|n| (*n > 0).then_some(*n)).collect(); w.first().copied() }",
        );
        assert!(
            t.is_empty(),
            "{:?}",
            t.iter().map(|x| x.kind).collect::<Vec<_>>()
        );
    }

    #[test]
    fn an_expression_style_guard_counts_too() {
        let s = sites_of(
            "fn f(n: usize) -> Result<u8, E> { if n == 0 { Err(E::Empty) } else { Ok(1) } }",
        );
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn a_bail_guard_counts() {
        let s = sites_of("fn f(n: usize) -> Result<(), E> { if n == 0 { bail!(\"no\"); } Ok(()) }");
        assert_eq!(s.iter().map(|x| x.kind).collect::<Vec<_>>(), ["guard-bail"]);
    }

    /// Propagation is not validation. Counting `?` would make nearly every
    /// function "validating" and leave the divergence check with nothing to say.
    #[test]
    fn propagation_and_assertion_of_someone_elses_failure_are_not_validation() {
        assert!(sites_of("fn f(s: &str) -> Result<u8, E> { Ok(s.parse()?) }").is_empty());
        assert!(sites_of("fn f(s: &str) -> u8 { s.parse().expect(\"num\") }").is_empty());
        assert!(sites_of("fn f(o: Option<u8>) -> Result<u8, E> { o.ok_or(E::None) }").is_empty());
    }

    /// A guard inside a closure belongs to the fn that wrote the closure.
    #[test]
    fn a_site_is_attributed_to_the_innermost_enclosing_fn() {
        let s = sites_of(
            "fn outer(v: &[u8]) -> Result<(), E> { \
             let g = |n: u8| -> Result<(), E> { if n == 0 { return Err(E::Z); } Ok(()) }; \
             g(v[0]) }",
        );
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].owner, "t::outer");
    }

    fn drift(checked: usize, unchecked: usize) -> Drift {
        Drift {
            name: "f".into(),
            owner: "m::f".into(),
            file: "src/t.rs".into(),
            line: 1,
            checked: (0..checked).map(|i| format!("m::c{i}")).collect(),
            unchecked,
            word: "parse".into(),
            scope: "m".into(),
            family: 0,
        }
    }

    /// The `arith-drift` shape: one unchecked sibling among three checked ones
    /// is somebody who missed a line.
    #[test]
    fn a_lone_unchecked_sibling_among_three_gates() {
        assert!(
            drift(3, 1).score() >= GATING_SCORE,
            "score {:.2}",
            drift(3, 1).score()
        );
    }

    /// An even split is two different jobs sharing a scope, not an oversight.
    #[test]
    fn an_even_split_does_not_gate() {
        assert!(
            drift(2, 2).score() < GATING_SCORE,
            "score {:.2}",
            drift(2, 2).score()
        );
        assert!(drift(1, 1).score() < GATING_SCORE);
    }

    #[test]
    fn being_more_outnumbered_ranks_higher() {
        assert!(drift(4, 1).score() > drift(2, 1).score());
        assert!(drift(2, 1).score() > drift(1, 1).score());
    }
}
