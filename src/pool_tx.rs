//! `pool-in-transaction` — a second pool connection awaited while a
//! transaction (or a connection taken out of the pool) is still held.
//!
//! Written for a stall found in production (FIELD_REPORTS 2026-12-22 #122):
//!
//! ```text
//! let mut tx = self.pool.begin().await?;
//! let through = newest_change(&self.pool).await?;   // a second connection
//! …
//! tx.commit().await?;
//! ```
//!
//! Between `begin()` and `commit()` the task holds one connection and waits
//! for another from the same pool. With as many such tasks as the pool has
//! connections, each waits for the others until the acquire timeout. One task
//! alone never shows it, so no test does.
//!
//! The check follows each fn body in evaluation order and keeps the list of
//! holders alive at each point: a `tx` ends at `commit()`, `rollback()`,
//! `drop(tx)`, any other move, or the end of its block, on the branch where
//! that happens. Two kinds of row:
//!
//! * `given` — the awaited call is handed the pool the holder came from, or
//!   is made on it. Which pool is decided by path (`self.pool`, through `let`
//!   aliases, borrows and clones), and that it is a pool by the declared type,
//!   the name only when no type is in sight. Gating.
//! * `helper` — the awaited call is handed something that holds the pool
//!   (`self.audit(…)`, `record(&app, …)`), and the fn it resolves to, or one
//!   that fn awaits, takes a connection from it. Best effort: the callee is
//!   found by name and declared type, not by a type checker. Not gating.

use std::collections::{BTreeSet, HashMap, HashSet};

use quote::ToTokens;
use syn::visit::{self, Visit};

use crate::ast::{
    arm_guard, arm_pat, fn_span, last_segment, line_of, path_last, path_to_string, peel_grouping,
    scope_visits, trait_fn_span, ScopeTracker,
};
use crate::context::{AnalysisCtx, Counts};
use crate::emit::{row, site};
use crate::parallel_matches::token_idents;
use crate::parse::{display_path, ParsedFile};

/// Rows at or above this score gate `audit`: the `given` kind.
pub const GATING_SCORE: f64 = 0.8;
const GIVEN: f64 = 0.9;
const HELPER: f64 = 0.5;

/// The pool types of sqlx, deadpool and bb8, by last segment. A `type` alias
/// of one counts too; a struct the tree itself calls `Pool` does not.
const POOL_TYPES: &[&str] = &["Pool", "PgPool", "SqlitePool", "MySqlPool", "AnyPool"];

/// The pool methods that hand out a connection to hold.
const OPENERS: &[&str] = &["begin", "begin_with", "try_begin", "acquire", "get"];

/// What a holder's type is called, for a helper fn that returns one.
const HOLDER_TYPES: &[&str] = &["Transaction", "PoolConnection", "PooledConnection"];

/// Pool methods that are awaited without waiting for a connection.
const NOT_TAKING: &[&str] = &["try_begin", "close", "close_event"];

/// Methods that take a holder by value and so end it.
const ENDING: &[&str] = &[
    "commit",
    "rollback",
    "detach",
    "leak",
    "close",
    "close_hard",
];

/// Adaptors that leave the awaited call what it was.
const ADAPTORS: &[&str] = &[
    "map_err",
    "map_ok",
    "map",
    "and_then",
    "or_else",
    "inspect_err",
    "inspect_ok",
    "boxed",
    "boxed_local",
    "fuse",
    "instrument",
    "in_current_span",
    "into_future",
];

/// `Result` methods that keep the holder inside.
const KEEPING: &[&str] = &[
    "map_err",
    "inspect_err",
    "context",
    "with_context",
    "wrap_err",
    "wrap_err_with",
    "ok",
    "ok_or",
    "ok_or_else",
];

/// `Result` methods that hand the holder out, as `?` does.
const UNWRAPPING: &[&str] = &["unwrap", "expect", "unwrap_or_else"];

/// Calls that wait for the futures they are given.
const WAITERS: &[&str] = &[
    "timeout",
    "timeout_at",
    "pin",
    "spawn",
    "join",
    "try_join",
    "join_all",
    "try_join_all",
];

/// Smart pointers and extractors a declared type is read through.
const WRAPPERS: &[&str] = &["Arc", "Rc", "Box", "Option", "State", "Data", "Extension"];

/// A place, as its segments: `self.app.pool` is `["self", "app", "pool"]`, a
/// getter `store.pool()` is `["store", "pool()"]`.
type Place = Vec<String>;

/// A parameter (by position, `self` first) and what is reached from it: the
/// pool `app.pool` in `fn audit(app: &App)` is `(0, ["pool"])`.
type FromParam = (usize, Place);

// ── the tree's types and fns ──────────────────────────────────────────────

struct FnInfo<'a> {
    owner: Option<String>,
    file: usize,
    /// The crate's directory, and the module's last segment.
    dir: String,
    module: String,
    label: String,
    params: Vec<(String, Option<String>)>,
    returns_holder: bool,
    block: &'a syn::Block,
    /// The pools an await in this fn takes a connection from, as reached from
    /// its parameters. Its own first, then its callees' (see [`close_over`]).
    takes: BTreeSet<FromParam>,
}

#[derive(Default)]
struct PoolTree<'a> {
    fns: Vec<FnInfo<'a>>,
    by_name: HashMap<String, Vec<usize>>,
    /// Struct name → its declarations' fields and their types.
    structs: HashMap<String, Vec<HashMap<String, String>>>,
    pools: HashSet<String>,
}

/// The type a declaration is about: `&Arc<App>` → `App`, `Pool<Postgres>` →
/// `Pool`.
fn core_type(t: &syn::Type) -> Option<String> {
    match t {
        syn::Type::Reference(r) => core_type(&r.elem),
        syn::Type::Paren(p) => core_type(&p.elem),
        syn::Type::Group(g) => core_type(&g.elem),
        syn::Type::Path(p) => {
            let last = p.path.segments.last()?;
            let name = last.ident.to_string();
            let inner = match &last.arguments {
                syn::PathArguments::AngleBracketed(a) if WRAPPERS.contains(&name.as_str()) => {
                    a.args.iter().find_map(|g| match g {
                        syn::GenericArgument::Type(t) => core_type(t),
                        _ => None,
                    })
                }
                _ => None,
            };
            inner.or(Some(name))
        }
        _ => None,
    }
}

/// Gathers the fns, structs and fields of one file into the [`PoolTree`].
struct TreeReader<'a, 't> {
    file: usize,
    dir: String,
    scope: ScopeTracker,
    tree: &'t mut PoolTree<'a>,
}

impl<'a> TreeReader<'a, '_> {
    fn add_fn(&mut self, sig: &'a syn::Signature, block: &'a syn::Block) {
        let owner = self.owner();
        let params = sig
            .inputs
            .iter()
            .map(|p| match p {
                syn::FnArg::Receiver(_) => ("self".to_string(), owner.clone()),
                syn::FnArg::Typed(t) => (bound_name(&t.pat).unwrap_or_default(), core_type(&t.ty)),
            })
            .collect();
        let mut names = HashSet::new();
        token_idents(sig.output.to_token_stream(), &mut names);
        let module = self.scope.mod_stack.last().unwrap_or(&self.scope.module);
        let info = FnInfo {
            owner,
            file: self.file,
            dir: self.dir.clone(),
            module: last_segment(module).replace('-', "_"),
            label: self.scope.enclosing(),
            params,
            returns_holder: HOLDER_TYPES.iter().any(|h| names.contains(*h)),
            block,
            takes: BTreeSet::new(),
        };
        let at = self.tree.fns.len();
        self.tree.fns.push(info);
        self.tree
            .by_name
            .entry(sig.ident.to_string())
            .or_default()
            .push(at);
    }

    /// The type whose impl, or the trait whose default, this fn is in.
    fn owner(&self) -> Option<String> {
        let scope = &self.scope;
        let t = scope.impl_stack.last().or(scope.trait_stack.last())?;
        let bare = t.split('<').next().unwrap_or(t).trim();
        Some(last_segment(bare).to_string())
    }
}

impl<'ast> Visit<'ast> for TreeReader<'ast, '_> {
    scope_visits!(item_mod, item_impl, item_trait);

    fn visit_item_fn(&mut self, i: &'ast syn::ItemFn) {
        self.scope
            .enter_fn(i.sig.ident.to_string(), fn_span(&i.sig, &i.block));
        self.add_fn(&i.sig, &i.block);
        visit::visit_item_fn(self, i);
        self.scope.leave_fn();
    }

    fn visit_impl_item_fn(&mut self, i: &'ast syn::ImplItemFn) {
        self.scope
            .enter_fn(i.sig.ident.to_string(), fn_span(&i.sig, &i.block));
        self.add_fn(&i.sig, &i.block);
        visit::visit_impl_item_fn(self, i);
        self.scope.leave_fn();
    }

    fn visit_trait_item_fn(&mut self, i: &'ast syn::TraitItemFn) {
        if let Some(block) = &i.default {
            self.scope
                .enter_fn(i.sig.ident.to_string(), trait_fn_span(i));
            self.add_fn(&i.sig, block);
            visit::visit_trait_item_fn(self, i);
            self.scope.leave_fn();
        }
    }

    fn visit_item_struct(&mut self, s: &'ast syn::ItemStruct) {
        let mut fields = HashMap::new();
        for (i, f) in s.fields.iter().enumerate() {
            let name = f.ident.as_ref().map_or(i.to_string(), |n| n.to_string());
            if let Some(t) = core_type(&f.ty) {
                fields.insert(name, t);
            }
        }
        self.tree
            .structs
            .entry(s.ident.to_string())
            .or_default()
            .push(fields);
    }
}

impl<'a> PoolTree<'a> {
    fn of(files: &'a [ParsedFile], spans: bool) -> Self {
        let mut tree = PoolTree::default();
        for (file, f) in files.iter().enumerate() {
            let mut r = TreeReader {
                file,
                dir: crate::concepts::crate_of(&display_path(&f.path)),
                scope: ScopeTracker::new(f.module.as_str()).with_spans(spans),
                tree: &mut tree,
            };
            r.visit_file(&f.ast);
        }
        tree.pools = POOL_TYPES
            .iter()
            .filter(|p| !tree.structs.contains_key(**p))
            .map(|p| p.to_string())
            .collect();
        // `pub type DatabasePool = PgPool;`
        for item in files.iter().flat_map(|f| &f.ast.items) {
            if let syn::Item::Type(t) = item {
                if core_type(&t.ty).is_some_and(|c| tree.pools.contains(&c)) {
                    tree.pools.insert(t.ident.to_string());
                }
            }
        }
        tree
    }

    /// The type of `field` on `owner`, when every struct of that name that
    /// has the field agrees on it.
    fn field_of(&self, owner: &str, field: &str) -> Option<&str> {
        let mut types = self
            .structs
            .get(owner)?
            .iter()
            .filter_map(|s| s.get(field).map(String::as_str));
        let first = types.next()?;
        types.all(|t| t == first).then_some(first)
    }
}

/// The name a pattern binds, through a type ascription or a one-field tuple
/// struct (`Ok(tx)`, the extractor `State(app)`).
fn bound_name(p: &syn::Pat) -> Option<String> {
    match p {
        // `None` and `LIMIT` are paths in a pattern, not bindings.
        syn::Pat::Ident(i) => {
            let name = i.ident.to_string();
            (!name.starts_with(char::is_uppercase)).then_some(name)
        }
        syn::Pat::Type(t) => bound_name(&t.pat),
        syn::Pat::Paren(p) => bound_name(&p.pat),
        syn::Pat::TupleStruct(t) if t.elems.len() == 1 => bound_name(&t.elems[0]),
        _ => None,
    }
}

/// `Ok(tx)`, `Some(tx)`: the pattern takes the value out of its wrapper.
fn unwraps(p: &syn::Pat) -> bool {
    matches!(p, syn::Pat::TupleStruct(t) if t.path.is_ident("Ok") || t.path.is_ident("Some"))
}

/// The single identifier `e` is, parentheses aside.
fn bare_ident(e: &syn::Expr) -> Option<String> {
    match peel_grouping(e) {
        syn::Expr::Path(p) => p.path.get_ident().map(|i| i.to_string()),
        _ => None,
    }
}

// ── one fn, in evaluation order ───────────────────────────────────────────

/// A transaction or connection taken from `pool` and not given back yet.
#[derive(Clone, Debug, PartialEq)]
struct Held {
    name: String,
    pool: Place,
    line: usize,
    /// How many blocks were open where it was declared.
    depth: usize,
}

/// What is true at one point of a body.
#[derive(Clone, Default)]
struct Flow {
    held: Vec<Held>,
    /// `let pool = self.pool.clone();`: what a local's name stands for.
    names: HashMap<String, Place>,
    /// Declared types of parameters and locals.
    types: HashMap<String, String>,
    /// Block depth each local was declared at.
    depths: HashMap<String, usize>,
    /// This point is not reached: a `return`, `break` or `panic!` came first.
    ended: bool,
}

impl Flow {
    /// The state after two branches meet: a holder is held if it is on either
    /// branch that gets here.
    fn meet(&mut self, other: Flow) {
        if other.ended {
            return;
        }
        if self.ended {
            self.held = other.held;
            self.ended = false;
            return;
        }
        for h in other.held {
            if !self.held.contains(&h) {
                self.held.push(h);
            }
        }
    }
}

/// One await that takes a connection from a pool while another is held.
struct SecondTake {
    kind: &'static str,
    score: f64,
    file: String,
    line: usize,
    label: String,
    detail: String,
}

/// One call to a fn of the tree: the fns it may land on, and the place each
/// argument names, receiver first.
struct TreeCall {
    targets: Vec<usize>,
    args: Vec<Option<Place>>,
}

struct BodyWalk<'a, 't> {
    tree: &'t PoolTree<'a>,
    files: &'a [ParsedFile],
    me: &'t FnInfo<'a>,
    flow: Flow,
    depth: usize,
    /// The states at each open loop's `break`s, innermost last.
    breaks: Vec<Vec<Flow>>,
    /// Inside the argument of a `spawn(…)`: another task's awaits.
    spawned: usize,
    /// The awaited expression is an `async` block, run where it stands.
    in_place: bool,
    takes: BTreeSet<FromParam>,
    calls: Vec<TreeCall>,
    found: Vec<SecondTake>,
}

impl<'a, 't> BodyWalk<'a, 't> {
    fn new(tree: &'t PoolTree<'a>, files: &'a [ParsedFile], me: &'t FnInfo<'a>) -> Self {
        let typed = me.params.iter();
        let types = typed.filter_map(|(n, t)| Some((n.clone(), t.clone()?)));
        BodyWalk {
            tree,
            files,
            me,
            flow: Flow {
                types: types.collect(),
                ..Flow::default()
            },
            depth: 0,
            breaks: Vec::new(),
            spawned: 0,
            in_place: false,
            takes: BTreeSet::new(),
            calls: Vec::new(),
            found: Vec::new(),
        }
    }

    // ── places ──

    /// The place `e` names, through borrows, clones and `let` aliases.
    fn place(&self, e: &syn::Expr) -> Option<Place> {
        match e {
            syn::Expr::Paren(p) => self.place(&p.expr),
            syn::Expr::Group(g) => self.place(&g.expr),
            syn::Expr::Reference(r) => self.place(&r.expr),
            syn::Expr::Unary(u) if matches!(u.op, syn::UnOp::Deref(_)) => self.place(&u.expr),
            syn::Expr::Path(_) => {
                let name = bare_ident(e)?;
                Some(self.flow.names.get(&name).cloned().unwrap_or(vec![name]))
            }
            syn::Expr::Field(f) => {
                let mut base = self.place(&f.base)?;
                base.push(match &f.member {
                    syn::Member::Named(n) => n.to_string(),
                    syn::Member::Unnamed(i) => i.index.to_string(),
                });
                Some(base)
            }
            syn::Expr::MethodCall(m) if m.args.is_empty() => {
                let mut base = self.place(&m.receiver)?;
                let name = m.method.to_string();
                let same = ["clone", "as_ref", "to_owned", "deref", "borrow"];
                if !same.contains(&name.as_str()) {
                    base.push(format!("{name}()"));
                }
                Some(base)
            }
            // `Arc::clone(&pool)`
            syn::Expr::Call(c) if c.args.len() == 1 => match &*c.func {
                syn::Expr::Path(p)
                    if p.path.segments.len() == 2 && path_last(&p.path) == "clone" =>
                {
                    self.place(&c.args[0])
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn place_type(&self, p: &Place) -> Option<&str> {
        let (root, fields) = p.split_first()?;
        let mut t = self.flow.types.get(root).map(String::as_str)?;
        for f in fields {
            t = self.tree.field_of(t, f)?;
        }
        Some(t)
    }

    /// `e` as a connection pool: by the declared type of the place it names
    /// or, with no type in sight, by a name that says so.
    fn pool_at(&self, e: &syn::Expr) -> Option<Place> {
        let p = self.place(e)?;
        let is_pool = match self.place_type(&p) {
            Some(t) => self.tree.pools.contains(t),
            None => {
                let last = plain(p.last()?).trim_end_matches("()");
                last == "pool" || last.ends_with("_pool")
            }
        };
        is_pool.then_some(p)
    }

    // ── callees ──

    /// The fns of the tree a path call can land on: `Type::f` in an impl of
    /// `Type`, `module::f` in that module or crate, a bare `f` in this file,
    /// each through this file's `use` lines (`use aq_db::digests as d;`).
    fn path_targets(&self, path: &syn::Path) -> Vec<usize> {
        let mut segs: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        let uses = self.files[self.me.file].uses();
        if let Some(u) = uses.iter().find(|u| u.binds == segs[0]) {
            let mut full = u.path.clone();
            full.push(u.item.clone());
            full.extend(segs.drain(1..));
            segs = full;
        }
        let Some(name) = segs.pop() else {
            return Vec::new();
        };
        let me = self.me;
        let lands = |f: &FnInfo| match segs.last().map(String::as_str) {
            None => f.owner.is_none() && f.file == me.file,
            Some("self" | "super" | "crate") => f.owner.is_none() && f.dir == me.dir,
            Some("Self") => f.owner == me.owner,
            Some(q) if q.starts_with(char::is_uppercase) => f.owner.as_deref() == Some(q),
            Some(q) => f.owner.is_none() && (f.module == q || f.dir.replace('-', "_").ends_with(q)),
        };
        self.nearest(&name, lands)
    }

    fn method_targets(&self, receiver: &syn::Expr, name: &str) -> Vec<usize> {
        let place = self.place(receiver);
        let Some(owner) = place.as_ref().and_then(|p| self.place_type(p)) else {
            return Vec::new();
        };
        self.nearest(name, |f| f.owner.as_deref() == Some(owner))
    }

    /// The fns called `name` that `lands` accepts: those in this fn's own
    /// crate, when there are any.
    fn nearest(&self, name: &str, lands: impl Fn(&FnInfo) -> bool) -> Vec<usize> {
        let fns = &self.tree.fns;
        let named = self.tree.by_name.get(name).into_iter().flatten().copied();
        let hits: Vec<usize> = named.filter(|&i| lands(&fns[i])).collect();
        let own = hits.iter().copied().filter(|&i| fns[i].dir == self.me.dir);
        let own: Vec<usize> = own.collect();
        if own.is_empty() {
            hits
        } else {
            own
        }
    }

    /// A call of a fn in the tree, with the places its arguments name.
    fn tree_call(&self, e: &syn::Expr) -> Option<TreeCall> {
        let (targets, args) = match e {
            syn::Expr::Call(c) => {
                let syn::Expr::Path(p) = &*c.func else {
                    return None;
                };
                let args = c.args.iter().map(|a| self.place(a)).collect();
                (self.path_targets(&p.path), args)
            }
            syn::Expr::MethodCall(m) => {
                let args = std::iter::once(&*m.receiver).chain(&m.args);
                let args = args.map(|a| self.place(a)).collect();
                (
                    self.method_targets(&m.receiver, &m.method.to_string()),
                    args,
                )
            }
            _ => return None,
        };
        (!targets.is_empty()).then_some(TreeCall { targets, args })
    }

    /// The pools that every fn a call can land on takes a connection from.
    fn taken_by(&self, call: &TreeCall) -> BTreeSet<Place> {
        let of = |t: &usize| -> BTreeSet<Place> {
            let takes = self.tree.fns[*t].takes.iter();
            takes
                .filter_map(|(i, rest)| {
                    let mut p = call.args.get(*i)?.clone()?;
                    p.extend(rest.iter().cloned());
                    Some(p)
                })
                .collect()
        };
        let mut sets = call.targets.iter().map(of);
        let first = sets.next().unwrap_or_default();
        sets.fold(first, |a, b| a.intersection(&b).cloned().collect())
    }

    // ── holders ──

    /// The pool the value of `e` holds a connection of, and whether `e` is
    /// the holder itself and not a `Result` around it. `awaited`: `e` is the
    /// operand of an `.await`.
    fn opened(&self, e: &syn::Expr, awaited: bool) -> Option<(Place, bool)> {
        match e {
            syn::Expr::Paren(p) => self.opened(&p.expr, awaited),
            syn::Expr::Group(g) => self.opened(&g.expr, awaited),
            syn::Expr::Try(t) => self.opened(&t.expr, false).map(|(p, _)| (p, true)),
            // `match pool.begin().await { Ok(tx) => tx, Err(e) => return … }`
            syn::Expr::Match(m) => {
                let hands_out = |a: &syn::Arm| {
                    unwraps(arm_pat(a)) && bound_name(arm_pat(a)) == bare_ident(&a.body)
                };
                let (pool, _) = self.opened(&m.expr, false)?;
                m.arms.iter().any(hands_out).then_some((pool, true))
            }
            syn::Expr::Await(a) => self.opened(&a.base, true),
            syn::Expr::MethodCall(m) => {
                let name = m.method.to_string();
                let name = name.as_str();
                if !awaited {
                    let (pool, open) = self.opened(&m.receiver, false)?;
                    let out = UNWRAPPING.contains(&name);
                    return (!open && (out || KEEPING.contains(&name))).then_some((pool, out));
                }
                if let Some(p) = self.pool_at(&m.receiver) {
                    return OPENERS.contains(&name).then_some((p, false));
                }
                if ADAPTORS.contains(&name) {
                    return self.opened(&m.receiver, true);
                }
                self.opened_in_tree(e)
            }
            syn::Expr::Call(_) if awaited => self.opened_in_tree(e),
            _ => None,
        }
    }

    /// `begin_scoped(&self.pool, …)`: a fn of the tree that returns a
    /// transaction, and the one pool it takes it from.
    fn opened_in_tree(&self, e: &syn::Expr) -> Option<(Place, bool)> {
        let call = self.tree_call(e)?;
        let fns = &self.tree.fns;
        if !call.targets.iter().all(|&t| fns[t].returns_holder) {
            return None;
        }
        let mut pools = self.taken_by(&call);
        let one = pools.pop_first()?;
        pools.is_empty().then_some((one, false))
    }

    /// `name` was moved, or ended itself.
    fn release(&mut self, name: &str) -> Option<Held> {
        let i = self.flow.held.iter().rposition(|h| h.name == name)?;
        Some(self.flow.held.remove(i))
    }

    fn release_moved(&mut self, e: &syn::Expr) -> Option<Held> {
        self.release(&bare_ident(e)?)
    }

    /// Bind `pat` to the value of `init`, which has been evaluated. `moved`
    /// is the holder `init` named whole (`let conn = tx;`).
    fn bind(&mut self, pat: &syn::Pat, init: Option<&syn::Expr>, moved: Option<Held>) {
        let place = init.and_then(|e| self.place(e));
        // `let App { pool, .. } = self;`
        if let (syn::Pat::Struct(s), Some(base)) = (pat, &place) {
            for f in &s.fields {
                if let (Some(name), syn::Member::Named(field)) = (bound_name(&f.pat), &f.member) {
                    let mut p = base.clone();
                    p.push(field.to_string());
                    self.flow.names.insert(name, p);
                }
            }
            return;
        }
        let Some(name) = bound_name(pat) else { return };
        let line = init.map_or_else(|| line_of(pat), line_of);
        let holds = match (moved, init.and_then(|e| self.opened(e, false))) {
            (Some(h), _) => Some((h.pool, h.line)),
            (None, Some((pool, open))) if open || unwraps(pat) => Some((pool, line)),
            _ => None,
        };
        // A wrapper other than `Ok`/`Some` hands out a part, not the place.
        let whole = !matches!(pat, syn::Pat::TupleStruct(_)) || unwraps(pat);
        match place.filter(|_| whole) {
            // `let pool = pool.clone();` is the same pool still.
            Some(p) => {
                self.flow.names.insert(name.clone(), p);
            }
            None => {
                // A new value: not whatever else went by the name.
                let own = format!("{name}@{line}");
                let declared = match pat {
                    syn::Pat::Type(t) => core_type(&t.ty),
                    _ => init.and_then(constructed),
                };
                if let Some(t) = declared {
                    self.flow.types.insert(own.clone(), t);
                }
                self.flow.names.insert(name.clone(), vec![own]);
            }
        }
        let depth = self.depth;
        self.flow.depths.insert(name.clone(), depth);
        if let Some((pool, line)) = holds {
            self.flow.held.push(Held {
                name,
                pool,
                line,
                depth,
            });
        }
    }

    // ── awaits ──

    /// `e` is being awaited: does it take a connection?
    fn awaited(&mut self, e: &syn::Expr, line: usize) {
        let (name, args) = match e {
            syn::Expr::Paren(p) => return self.awaited(&p.expr, line),
            syn::Expr::Group(g) => return self.awaited(&g.expr, line),
            syn::Expr::Reference(r) => return self.awaited(&r.expr, line),
            syn::Expr::MethodCall(m) => {
                let name = m.method.to_string();
                if let Some(pool) = self.pool_at(&m.receiver) {
                    if !NOT_TAKING.contains(&name.as_str()) {
                        let call = format!("`{}.{name}(…)` asks", shown(&pool));
                        self.take(&pool, &call, line);
                    }
                    return;
                }
                (name, &m.args)
            }
            syn::Expr::Call(c) => match &*c.func {
                syn::Expr::Path(p) => (path_to_string(&p.path), &c.args),
                _ => return,
            },
            _ => return,
        };
        let pools: Vec<Place> = args.iter().filter_map(|a| self.pool_at(a)).collect();
        for p in &pools {
            let call = format!("`{name}(…)` is given `{}` and asks", shown(p));
            self.take(p, &call, line);
        }
        if !pools.is_empty() {
            return;
        }
        match e {
            syn::Expr::MethodCall(m) if ADAPTORS.contains(&name.as_str()) => {
                self.awaited(&m.receiver, line);
            }
            syn::Expr::Call(_) if WAITERS.contains(&last_segment(&name)) => {
                for a in args {
                    self.awaited(a, line);
                }
            }
            _ => self.helped(e, &name, line),
        }
    }

    /// One connection taken from `pool` by an awaited call that has it.
    fn take(&mut self, pool: &Place, call: &str, line: usize) {
        let params = &self.me.params;
        if let Some(i) = params.iter().position(|(name, _)| *name == pool[0]) {
            if self.spawned == 0 {
                self.takes.insert((i, pool[1..].to_vec()));
            }
        }
        self.report("given", GIVEN, pool, call, line);
    }

    /// The awaited call is of a fn in the tree that takes a connection from a
    /// pool one of its arguments holds.
    fn helped(&mut self, e: &syn::Expr, name: &str, line: usize) {
        let Some(call) = self.tree_call(e) else {
            return;
        };
        for pool in self.taken_by(&call) {
            let call = format!("`{name}(…)` uses `{}` itself and asks", shown(&pool));
            self.report("helper", HELPER, &pool, &call, line);
        }
        if self.spawned == 0 {
            self.calls.push(call);
        }
    }

    fn report(&mut self, kind: &'static str, score: f64, pool: &Place, call: &str, line: usize) {
        if self.flow.ended {
            return;
        }
        let Some(h) = self.flow.held.iter().rev().find(|h| h.pool == *pool) else {
            return;
        };
        self.found.push(SecondTake {
            kind,
            score,
            file: display_path(&self.files[self.me.file].path),
            line,
            label: self.me.label.clone(),
            detail: format!(
                "{call} for a second connection while `{}` (line {}) holds one",
                h.name, h.line
            ),
        });
    }

    // ── control flow ──

    /// Run `f` as one block: what it declares ends with it.
    fn scoped(&mut self, f: impl FnOnce(&mut Self)) {
        let names = self.flow.names.clone();
        let depths = self.flow.depths.clone();
        self.depth += 1;
        f(self);
        self.depth -= 1;
        let depth = self.depth;
        self.flow.held.retain(|h| h.depth <= depth);
        self.flow.names = names;
        self.flow.depths = depths;
    }

    /// Run `f` from `from` and return the state it ends in; `self.flow` is
    /// left as it was.
    fn branch(&mut self, from: Flow, f: impl FnOnce(&mut Self)) -> Flow {
        let saved = std::mem::replace(&mut self.flow, from);
        self.scoped(f);
        std::mem::replace(&mut self.flow, saved)
    }

    /// A loop body, run once. Afterwards the state is any `break`'s and, when
    /// the loop can end by itself, the one before it or at the body's end.
    fn looped(&mut self, ends_itself: bool, f: impl FnOnce(&mut Self)) {
        self.breaks.push(Vec::new());
        let end = self.branch(self.flow.clone(), f);
        let breaks = self.breaks.pop().unwrap_or_default();
        if ends_itself {
            self.flow.meet(end);
        } else {
            self.flow.ended = true;
        }
        let depth = self.depth;
        for mut b in breaks {
            b.held.retain(|h| h.depth <= depth);
            self.flow.meet(b);
        }
    }

    /// A closure's or `async` block's body: run where it stands when it is
    /// awaited in place, later otherwise, with only the holders it names.
    fn deferred(&mut self, moves: bool, body: &dyn ToTokens, run: impl FnOnce(&mut Self)) {
        let in_place = std::mem::take(&mut self.in_place);
        let mut names = HashSet::new();
        token_idents(body.to_token_stream(), &mut names);
        let mut inside = self.flow.clone();
        inside.held.retain(|h| in_place || names.contains(&h.name));
        let breaks = std::mem::take(&mut self.breaks);
        let end = self.branch(inside, run);
        self.breaks = breaks;
        self.flow.held.retain(|h| {
            let ended_inside = !end.ended && !end.held.contains(h);
            !(names.contains(&h.name) && (moves || ended_inside))
        });
    }

    /// An operand that is only named: borrowed, called on, matched on. A bare
    /// path there does not move the value.
    fn borrowed(&mut self, e: &syn::Expr) {
        if bare_ident(e).is_none() {
            self.visit_expr(e);
        }
    }

    /// The arguments of a call named `callee`, noting those of a `spawn`.
    fn arguments<'e>(&mut self, callee: &str, args: impl Iterator<Item = &'e syn::Expr>) {
        let spawns = usize::from(callee.starts_with("spawn"));
        self.spawned += spawns;
        for a in args {
            self.visit_expr(a);
        }
        self.spawned -= spawns;
    }

    fn macro_body(&mut self, m: &syn::Macro) {
        let name = path_last(&m.path);
        for e in crate::macro_scan::macro_exprs(m) {
            match (&e, name.as_str()) {
                // `x = fut => …` in a `select!`, whose bodies are branches.
                (syn::Expr::Assign(a), "select") => {
                    self.borrowed(&a.right);
                    self.awaited(&a.right, line_of(&*a.right));
                }
                (_, "select") => {
                    let after = self.branch(self.flow.clone(), |b| b.visit_expr(&e));
                    self.flow.meet(after);
                }
                (_, "join" | "try_join") => {
                    self.borrowed(&e);
                    self.awaited(&e, line_of(&e));
                }
                _ => self.borrowed(&e),
            }
        }
        let never = ["panic", "bail", "unreachable", "todo", "unimplemented"];
        self.flow.ended |= never.contains(&name.as_str());
    }

    fn condition(&mut self, i: &syn::ExprIf) {
        let mut otherwise = self.flow.clone();
        let then = self.branch(self.flow.clone(), |s| {
            s.visit_expr(&i.cond);
            // What the condition moved is gone on both sides; what its `let`
            // bound is there on this one only.
            otherwise.held = s.flow.held.clone();
            otherwise.held.retain(|h| h.depth < s.depth);
            s.visit_block(&i.then_branch);
        });
        self.flow = match &i.else_branch {
            Some((_, e)) => self.branch(otherwise, |s| s.visit_expr(e)),
            None => otherwise,
        };
        self.flow.meet(then);
    }

    fn arms(&mut self, m: &syn::ExprMatch) {
        self.borrowed(&m.expr);
        let mut after: Option<Flow> = None;
        for arm in &m.arms {
            let end = self.branch(self.flow.clone(), |s| {
                s.bind(arm_pat(arm), Some(&m.expr), None);
                if let Some(g) = arm_guard(arm) {
                    s.visit_expr(g);
                }
                s.visit_expr(&arm.body);
            });
            match &mut after {
                Some(a) => a.meet(end),
                None => after = Some(end),
            }
        }
        if let Some(a) = after {
            self.flow = a;
        }
    }

    /// `tx = pool.begin().await?` gives the old one back and holds a new one.
    fn assigned(&mut self, a: &syn::ExprAssign) {
        self.visit_expr(&a.right);
        let Some(name) = bare_ident(&a.left) else {
            return self.borrowed(&a.left);
        };
        self.release(&name);
        if let Some((pool, true)) = self.opened(&a.right, false) {
            self.flow.held.push(Held {
                depth: self.flow.depths.get(&name).copied().unwrap_or(0),
                name,
                pool,
                line: line_of(&*a.right),
            });
        }
    }
}

/// A local's own mark (`pool@12`) taken off its name.
fn plain(segment: &str) -> &str {
    segment.split('@').next().unwrap_or(segment)
}

/// How a place reads in a message.
fn shown(p: &Place) -> String {
    p.iter().map(|s| plain(s)).collect::<Vec<_>>().join(".")
}

/// `App { … }` and `App::new(…)` are an `App`, `PgPool::connect(…).await?` a
/// `PgPool`: the type a fresh local most likely has.
fn constructed(e: &syn::Expr) -> Option<String> {
    match e {
        syn::Expr::Try(t) => constructed(&t.expr),
        syn::Expr::Await(a) => constructed(&a.base),
        syn::Expr::Struct(s) => Some(path_last(&s.path)),
        syn::Expr::Call(c) => {
            let syn::Expr::Path(p) = &*c.func else {
                return None;
            };
            let before = p.path.segments.iter().rev().nth(1)?.ident.to_string();
            let made = ["new", "connect", "connect_lazy", "default"];
            (before.starts_with(char::is_uppercase) && made.contains(&path_last(&p.path).as_str()))
                .then_some(before)
        }
        _ => None,
    }
}

impl<'ast> Visit<'ast> for BodyWalk<'_, '_> {
    // A fn in a fn is read on its own.
    fn visit_item(&mut self, _: &'ast syn::Item) {}

    fn visit_block(&mut self, b: &'ast syn::Block) {
        self.scoped(|s| visit::visit_block(s, b));
    }

    fn visit_local(&mut self, l: &'ast syn::Local) {
        let Some(init) = &l.init else {
            return self.bind(&l.pat, None, None);
        };
        let moved = self.release_moved(&init.expr);
        self.borrowed(&init.expr);
        if let Some((_, diverge)) = &init.diverge {
            // It never comes back: only its rows matter.
            self.branch(self.flow.clone(), |s| s.visit_expr(diverge));
        }
        self.bind(&l.pat, Some(&init.expr), moved);
    }

    fn visit_stmt_macro(&mut self, m: &'ast syn::StmtMacro) {
        self.macro_body(&m.mac);
    }

    fn visit_expr(&mut self, e: &'ast syn::Expr) {
        match e {
            syn::Expr::Path(_) => {
                self.release_moved(e);
            }
            syn::Expr::Reference(r) => self.borrowed(&r.expr),
            syn::Expr::Unary(u) => self.borrowed(&u.expr),
            syn::Expr::Field(f) => self.borrowed(&f.base),
            syn::Expr::Index(i) => {
                self.borrowed(&i.expr);
                self.visit_expr(&i.index);
            }
            syn::Expr::Await(a) => {
                self.in_place = matches!(peel_grouping(&a.base), syn::Expr::Async(_));
                self.visit_expr(&a.base);
                self.in_place = false;
                self.awaited(&a.base, line_of(e));
            }
            syn::Expr::MethodCall(m) => {
                let name = m.method.to_string();
                self.borrowed(&m.receiver);
                self.arguments(&name, m.args.iter());
                if ENDING.contains(&name.as_str()) {
                    self.release_moved(&m.receiver);
                }
            }
            syn::Expr::Call(c) => {
                self.borrowed(&c.func);
                let callee = match &*c.func {
                    syn::Expr::Path(p) => path_last(&p.path),
                    _ => String::new(),
                };
                self.arguments(&callee, c.args.iter());
            }
            syn::Expr::Assign(a) => self.assigned(a),
            syn::Expr::Let(l) => {
                self.borrowed(&l.expr);
                self.bind(&l.pat, Some(&l.expr), None);
            }
            syn::Expr::If(i) => self.condition(i),
            syn::Expr::Match(m) => self.arms(m),
            syn::Expr::Loop(l) => self.looped(false, |s| s.visit_block(&l.body)),
            syn::Expr::While(w) => self.looped(true, |s| {
                s.visit_expr(&w.cond);
                s.visit_block(&w.body);
            }),
            syn::Expr::ForLoop(f) => {
                self.visit_expr(&f.expr);
                self.looped(true, |s| s.visit_block(&f.body));
            }
            syn::Expr::Return(_) | syn::Expr::Break(_) | syn::Expr::Continue(_) => {
                visit::visit_expr(self, e);
                let here = self.flow.clone();
                if let (syn::Expr::Break(_), Some(open)) = (e, self.breaks.last_mut()) {
                    open.push(here);
                }
                self.flow.ended = true;
            }
            syn::Expr::Async(a) => {
                self.deferred(a.capture.is_some(), &a.block, |s| s.visit_block(&a.block));
            }
            syn::Expr::Closure(c) => {
                self.deferred(c.capture.is_some(), &c.body, |s| s.visit_expr(&c.body));
            }
            syn::Expr::Macro(m) => self.macro_body(&m.mac),
            _ => visit::visit_expr(self, e),
        }
    }
}

// ── the run ───────────────────────────────────────────────────────────────

/// Give each fn the connections its awaited callees take, as reached from its
/// own parameters, until nothing changes.
fn close_over(tree: &mut PoolTree<'_>, calls: &[(usize, Vec<TreeCall>)]) {
    // A recursive fn could grow a path for ever; no real one is this long.
    const LONGEST: usize = 5;
    let mut grown = true;
    while grown {
        grown = false;
        for (me, call) in calls
            .iter()
            .flat_map(|(me, c)| c.iter().map(move |c| (*me, c)))
        {
            let fns = &tree.fns;
            let (first, others) = match call.targets.split_first() {
                Some((f, o)) => (&fns[*f], o),
                None => continue,
            };
            let agreed = first
                .takes
                .iter()
                .filter(|t| others.iter().all(|&o| fns[o].takes.contains(t)));
            let more: Vec<FromParam> = agreed
                .filter_map(|(i, rest)| {
                    let arg = call.args.get(*i)?.as_ref()?;
                    let p = fns[me].params.iter().position(|(n, _)| *n == arg[0])?;
                    let place: Place = arg[1..].iter().chain(rest).cloned().collect();
                    (place.len() <= LONGEST).then_some((p, place))
                })
                .collect();
            for m in more {
                grown |= tree.fns[me].takes.insert(m);
            }
        }
    }
}

fn second_takes(ctx: &AnalysisCtx) -> Vec<SecondTake> {
    let mut tree = PoolTree::of(ctx.files, ctx.spans);
    let awaiting: Vec<usize> = (0..tree.fns.len())
        .filter(|&i| ctx.files[tree.fns[i].file].mentions("await"))
        .collect();
    let read = |tree: &PoolTree<'_>, me: usize| {
        let mut b = BodyWalk::new(tree, ctx.files, &tree.fns[me]);
        b.visit_block(tree.fns[me].block);
        (b.takes, b.calls, b.found)
    };
    // Twice: what each fn takes, then, knowing that, what is held meanwhile.
    let mut calls = Vec::new();
    for &me in &awaiting {
        let (takes, made, _) = read(&tree, me);
        tree.fns[me].takes = takes;
        calls.push((me, made));
    }
    close_over(&mut tree, &calls);
    awaiting.iter().flat_map(|&me| read(&tree, me).2).collect()
}

pub fn run(ctx: &AnalysisCtx, min_score: f64) -> anyhow::Result<usize> {
    Ok(run_counted(ctx, min_score)?.total)
}

pub fn run_counted(ctx: &AnalysisCtx, min_score: f64) -> anyhow::Result<Counts> {
    let mut found = second_takes(ctx);
    ctx.retain_changed(&mut found, |f| f.file.as_str());
    let waived = ctx.retain_unsuppressed_tiered(
        "pool-in-transaction",
        &mut found,
        |f| crate::suppress::Site::keyed(f.file.as_str(), f.line, f.kind),
        |f| f.score >= min_score && f.score >= GATING_SCORE,
    );
    found.retain(|f| f.score >= min_score);
    found.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.detail.cmp(&b.detail))
    });
    if !ctx.summary {
        let today = crate::suppress::Date::today();
        for f in &found {
            row!(
                ctx.out,
                "kind" => f.kind,
                "score" => format!("{:.2}", f.score),
                "at" => site(&f.file, f.line),
                "in" => f.label.clone(),
                "detail" => f.detail.clone(),
            );
            ctx.suggest(
                "pool-in-transaction",
                Some(f.kind),
                today,
                (&f.file, f.line),
            );
        }
    }
    let gating = found.iter().filter(|f| f.score >= GATING_SCORE).count();
    ctx.out.summary(&format!(
        "({} await(s) that want a second connection of a pool one is held from: {} given the \
         pool (gating), {} through a helper (best effort, a lead){}; explain: \
         pool-in-transaction)",
        found.len(),
        gating,
        found.len() - gating,
        ctx.waived_note(waived)
    ));
    Ok(Counts {
        total: found.len(),
        gating,
    })
}
