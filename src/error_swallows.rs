use std::collections::HashSet;

use syn::visit::{self, Visit};

use crate::ast::{
    line_of, line_of_span, pat_is_variant, peel_grouping, scope_visits, ScopeTracker,
};
use crate::context::{AnalysisCtx, Counts};
use crate::emit::{row, site};
use crate::parse::display_path;
use crate::pure_fns::PureFns;
use crate::semantic::UseMap;

#[derive(Debug)]
struct Hit {
    /// Method-call swallows:
    ///   ".ok" | ".err" | ".unwrap_or_default" | ".unwrap_or_else" |
    ///   ".unwrap_or" | ".map_err(|_|...)"
    /// Syntactic swallows:
    ///   "match-err-wild" | "match-err-return" | "if-let-ok" | "while-let-ok" |
    ///   "let-else-ok" | "let-_"
    kind: &'static str,
    file: String,
    line: usize,
    context: String,
    /// True when the site is one of the two families that are idiomatic rather
    /// than defective: an infallible in-memory write, or a fallback that logs.
    /// Kept as a flag rather than dropped at scan time so the summary can say
    /// how many were filtered and `--include-*` can restore them.
    benign: Option<&'static str>,
    /// What the discarded `Result` was reporting on. See [`Effect`].
    effect: Effect,
    /// The fallback puts a value from *somewhere else* in place of the one that
    /// failed, rather than a type default. See [`fallback_substitutes`].
    substitutes: bool,
    /// A `.map_err(|_| …)` whose Result goes back to the caller (under `?`,
    /// `return`ed, or the fn's tail): the failure is reported, only its
    /// cause is replaced, so what failed weighs no more than a decode
    /// (FIELD_REPORTS 2026-12-12 #100).
    cause_only: bool,
}

impl Hit {
    /// How much this site deserves a reader's attention, 0.0–1.0.
    ///
    /// Two independent questions, added:
    ///
    /// * **What failed** ([`Effect`]) — an external mutation that nobody
    ///   checked is a different animal from a base64 decode that returned
    ///   `None`, even though both are `.ok()`.
    /// * **How completely the failure vanished** (the swallow kind) — `let _ =`
    ///   drops the error *and* continues; `.map_err(|_|)` replaces the cause but
    ///   still propagates the failure, so the caller can act.
    ///
    /// The second term is why the crypto-sanitization family sorts to the
    /// bottom on its own: those sites collapse causes deliberately and the
    /// failure still travels. That family was 13 of the 89 rows on the codebase
    /// this ranking was built against, all correct, all previously
    /// indistinguishable from the money bug.
    fn score_unrounded(&self) -> f64 {
        // Ordered by the axis, highest first, because they used not to be:
        // `.unwrap_or_default` sat *below* `.ok`, which reads the scale
        // backwards. `.ok()` hands the caller an `Option` — the failure is
        // still in the type and the next reader can act on it;
        // `.unwrap_or_default()` hands back a value indistinguishable from
        // success and there is nothing left to act on. The inversion cost a
        // real bug: `ZoneServiceImpl::display_name` (`.ok`, io) scored 0.55 and
        // gated, its sibling `looks` (`.unwrap_or_default`, io) scored 0.50 and
        // did not — the same failure in the same impl, one fixed and one left
        // silent, found later by hand.
        let kind = match self.kind {
            // Error and value both gone, control continues on the happy path.
            "let-_" | "match-err-wild" => 0.30,
            // A substituted value: execution continues as if it had succeeded,
            // and the caller cannot tell that it did not. As complete a
            // vanishing as `let _`, less the tell that a discard is written
            // down at the site.
            ".unwrap_or_default" | ".unwrap_or_else" | ".unwrap_or" => 0.25,
            // The failure becomes a `None` the caller may or may not check —
            // still in the type, so it can still be acted on.
            ".ok" | ".err" | "if-let-ok" | "while-let-ok" | "let-else-ok" => 0.20,
            // Cause replaced, failure still propagates — the sanitization shape.
            ".map_err(|_|)" | "match-err-return" => 0.05,
            _ => 0.15,
        };
        // A site the benign classifier already cleared contributes no effect
        // risk: it has answered the question the effect term is asking.
        //
        // Without this, `let _ = write!(buf, "{c}")` into an in-memory `String`
        // scored 0.90 — `write` reads as a mutation — and led the standalone
        // list, above every real finding, while `audit` hid it as benign. The
        // two views disagreed about the single most important row, and the
        // standalone one is what `--suggest-waivers` is run against.
        let effect = if self.benign.is_some() {
            0.0
        } else if self.cause_only {
            self.effect.weight().min(Effect::Decode.weight())
        } else {
            self.effect.weight()
        };
        // Third term: the fallback substituted a value from elsewhere.
        //
        // Added because the two swallows a 200-defect evaluation confirmed as
        // real bugs both scored *below* the gate — 0.40 and 0.35 — so the
        // ranking buried its own true positives. Both were the same shape:
        // `.unwrap_or_else(|_| dist.install_path.clone())`, where the fallback
        // is not a default but a *different value of the same type*. The
        // failure vanishes and the program carries on holding data that looks
        // valid, which is why the defect (an absolute path silently becoming a
        // relative one) survived review.
        //
        // Effect alone could not see it: the receiver was a project-specific
        // call, so it classified `Unknown` (0.20) and no combination of
        // `Unknown` with a fallback kind reaches 0.55. Raising `Unknown`
        // instead would have promoted every unrecognised chain in the tree.
        let substitution = if self.substitutes && self.benign.is_none() {
            SUBSTITUTION_WEIGHT
        } else {
            0.0
        };
        (effect + kind + substitution).min(1.0)
    }

    /// The score, rounded to the two decimals every row prints. A tiered gate
    /// compares this value and the row budget reads the printed one; rounded
    /// once here they cannot disagree, as 0.745 shown as "0.75" did
    /// (FIELD_REPORTS 2026-12-06 #25).
    fn score(&self) -> f64 {
        crate::emit::round2(self.score_unrounded())
    }
}

/// Weight of the value-substitution term. Tuned to the boundary it exists to
/// cross: `.unwrap_or_else` (0.25) on an `Unknown` effect (0.20) is 0.45, and
/// 0.55 is the gate — so a substituting fallback on an unrecognised call gates,
/// and a defaulting one still does not. That boundary is what the number is
/// for; the margin either side of it is not tuned, which is why raising the
/// fallback kinds from 0.15 to 0.25 moved no verdict here and this stayed put.
const SUBSTITUTION_WEIGHT: f64 = 0.20;

/// What the discarded `Result` was reporting on — the single feature that
/// separated the real defects from the correct-by-design sites on the codebase
/// this was calibrated against.
///
/// Classified from the swallowed expression's call chain, so it is a
/// BEST-EFFORT signal: a project that wraps its database in `fn persist()`
/// reads as `Unknown`, not `Mutation`. It ranks, it does not adjudicate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// External state was changed — a row written, a message sent, a file
    /// replaced. If this `Result` is dropped, the only record that the effect
    /// did or did not happen is gone with it. `let _ = sqlx::query("DELETE
    /// FROM stripe_events …").execute(&db).await` is this class, and it was a
    /// permanent loss of Stripe payment confirmations.
    Mutation,
    /// An external interaction that only reads — a fetch, a query, a file read.
    /// Dropping it degrades behaviour but leaves the world consistent.
    Io,
    /// A pure transformation of data already in hand: parse, decode, convert.
    /// Nothing outside the process was touched, and on a validation path
    /// "it didn't parse" is frequently the whole answer.
    Decode,
    /// The chain named nothing recognizable.
    Unknown,
}

impl Effect {
    fn weight(self) -> f64 {
        match self {
            Effect::Mutation => 0.60,
            Effect::Io => 0.35,
            Effect::Unknown => 0.20,
            Effect::Decode => 0.05,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Effect::Mutation => "mutation",
            Effect::Io => "io",
            Effect::Decode => "decode",
            Effect::Unknown => "unknown",
        }
    }
}

/// Verbs that are external state changes on sight — no other Rust API spells
/// them, so seeing one anywhere in the chain settles the question.
const STRONG_MUTATION_VERBS: &[&str] = &[
    "execute",
    "commit",
    "rollback",
    "publish",
    "upsert",
    "persist",
    "write_all",
    "flush",
    "sync_all",
    "sync_data",
    "set_permissions",
    "set_len",
    "create_dir",
    "create_dir_all",
    "remove_file",
    "remove_dir",
    "remove_dir_all",
    "hard_link",
    "symlink",
    "spawn",
    "kill",
    "commit_async",
    "bind_execute",
];

/// Verbs that name an external mutation *in an external context* and an
/// ordinary in-memory operation everywhere else.
///
/// This distinction is the difference between a check that gates on real
/// defects and one that gates on `HashMap::insert`. Treating these as external
/// on sight scored four idiomatic lines —
///
/// ```ignore
/// let _ = self.map.insert(k, v);      // returns the PREVIOUS value, an Option
/// let _ = self.seen.insert(k);        // returns bool
/// let _ = self.order.remove(0);       // returns T
/// self.rename(from, to).unwrap_or_else(…)   // an in-memory model edit
/// ```
///
/// — at 0.75–0.90, all four above the gate, on code with nothing wrong with it.
/// A weak verb needs [`IO_ROOTS`] corroboration in the same chain to count.
const WEAK_MUTATION_VERBS: &[&str] = &[
    "write", "send", "insert", "remove", "delete", "update", "create", "rename", "copy", "save",
    "store", "emit", "dispatch", "notify", "ack", "truncate", "wait",
];

/// Path segments and receiver names that mark a chain as reaching outside the
/// process. Presence of one promotes a [`WEAK_MUTATION_VERBS`] hit to
/// [`Effect::Mutation`]; absence leaves it `Unknown`.
///
/// Matched against every path segment and method receiver in the chain, so
/// `std::fs::write(…)` and `self.db.insert(…)` both qualify while
/// `self.map.insert(…)` does not.
const IO_ROOTS: &[&str] = &[
    "fs",
    "File",
    "OpenOptions",
    "Path",
    "PathBuf",
    "io",
    "net",
    "process",
    "Command",
    "sqlx",
    "diesel",
    "reqwest",
    "hyper",
    "client",
    "conn",
    "connection",
    "db",
    "pool",
    "socket",
    "stream",
    "writer",
    "sink",
    "producer",
    "publisher",
    "transaction",
    "session",
    "storage",
    "bucket",
    "s3",
    "redis",
    "cache_dir",
    "tokio",
    // `tx` and `channel` are deliberately absent. `tx` reads as "transaction"
    // but in Rust it is overwhelmingly an `mpsc::Sender`, and
    // `let _ = tx.send(v)` — whose failure means only that the receiver was
    // dropped — scored 0.90 and gated on a GUI codebase where the very next
    // line matched on `rx.recv()`. An in-process channel is not the outside.
];

/// Verbs that reach outside the process without changing it.
const IO_VERBS: &[&str] = &[
    "fetch",
    "fetch_one",
    "fetch_all",
    "fetch_optional",
    "query",
    "query_as",
    "query_scalar",
    "get",
    "post",
    "put",
    "patch",
    "head",
    "request",
    "call",
    "connect",
    "read",
    "read_to_string",
    "read_to_end",
    "read_dir",
    "load",
    "open",
    "metadata",
    "canonicalize",
    "lock",
    "acquire",
    "begin",
    // `recv` and `poll` are deliberately absent: `mpsc::Receiver::recv` and
    // `Future::poll` are in-process, and `wgpu::Device::poll` is a synchronous
    // wait. A socket read spells itself `read`/`read_to_end`, which stay.
];

/// Zero-argument methods that only guard in-process data.
const LOCK_METHODS: &[&str] = &["lock", "read", "write", "try_lock", "try_read", "try_write"];

/// IO verbs that, called with no arguments, are as often an accessor
/// (`uri.query()`, `map.get()`) as a request. I/O only when awaited or on a
/// receiver in [`IO_ROOTS`].
const ACCESSOR_IO_VERBS: &[&str] = &[
    "get", "query", "load", "head", "call", "request", "fetch", "acquire", "begin", "open",
];

/// Verbs that only reshape data the process already holds.
const DECODE_VERBS: &[&str] = &[
    "parse",
    "parse_str",
    "from_str",
    "from_slice",
    "from_bytes",
    "from_utf8",
    "decode",
    "deserialize",
    "try_into",
    "try_from",
    "into",
    "to_str",
    "as_str",
    "encode",
    "serialize",
    "to_string",
    "strip_prefix",
    "strip_suffix",
    "split_once",
    "from_hex",
    "to_vec",
];

/// Is `name` one of the conversion verbs, by the same rule
/// [`classify_effect`] uses?
///
/// Exposed for [`crate::panics`], which has to find *which* call in a chain
/// was the fallible conversion before it can ask where that conversion's input
/// came from. Sharing the predicate is the point: a provenance rule keyed off a
/// second, hand-copied verb list would go quiet the moment either list moved.
pub fn names_a_decode_verb(name: &str) -> bool {
    verb_matches(name, DECODE_VERBS)
}

/// As [`names_a_decode_verb`], plus the IO verbs.
///
/// The question it answers is "could this call have brought data in from
/// outside the process" — asked of a local fn before its return type is trusted
/// as in-process.
pub fn names_a_decode_or_io_verb(name: &str) -> bool {
    verb_matches(name, DECODE_VERBS) || verb_matches(name, IO_VERBS)
}

/// Does `name` name one of `verbs`, either exactly or as its leading word?
fn verb_matches(name: &str, verbs: &[&str]) -> bool {
    verbs.iter().any(|v| {
        name == *v
            || name
                .strip_prefix(v)
                .is_some_and(|rest| rest.starts_with('_'))
    })
}

/// Classify the swallowed expression by the strongest effect anywhere in its
/// call chain.
///
/// The whole subtree is walked rather than just the outermost call: the effect
/// in `sqlx::query(…).bind(id).execute(&mut *tx).await` sits three links down,
/// and `query` alone would read as a plain read. Mutation wins over IO wins
/// over decode, because a chain that both queries and executes did mutate.
pub fn classify_effect(expr: &syn::Expr) -> Effect {
    classify_effect_in(expr, &HashSet::new(), &PureFns::default(), None)
}

/// Does `name` mark a chain as leaving the process? See [`IO_ROOTS`].
pub fn is_io_root(name: &str) -> bool {
    IO_ROOTS.contains(&name)
}

/// Methods that read a reactive value already in memory — a Leptos signal,
/// memo, resource or the router's params/query map. On such a receiver they
/// are not the I/O their names suggest (FIELD_REPORTS 2026-12-06 #5, #17).
const REACTIVE_READS: &[&str] = &[
    "get",
    "get_untracked",
    "try_get",
    "try_get_untracked",
    "read",
    "read_untracked",
    "with",
    "with_untracked",
    "try_read",
    "try_with",
];

/// As [`classify_effect`], knowing which local names hold reactive values: a
/// [`REACTIVE_READS`] method on one of them is not an effect at all; and which
/// workspace fns are pure: a call to one is a conversion of data in hand,
/// whatever its name says (FIELD_REPORTS 2026-12-07 #36).
fn classify_effect_in(
    expr: &syn::Expr,
    reactive: &HashSet<String>,
    pure: &PureFns,
    uses: Option<&UseMap>,
) -> Effect {
    // The Result dropped is the outermost call's. When that call is a sync
    // decode method (`form.get("m").trim().parse()`), its receiver is the
    // text it decodes, not a Result, so nothing earlier in the chain is what
    // failed: a `get` that fetched the text is not the effect (FIELD_REPORTS
    // 2026-12-12 #98).
    if let syn::Expr::MethodCall(c) = peel_grouping(expr) {
        if DECODE_VERBS.contains(&c.method.to_string().as_str()) && !contains_await(expr) {
            return Effect::Decode;
        }
    }
    struct V<'r> {
        reactive: &'r HashSet<String>,
        pure: &'r PureFns,
        uses: Option<&'r UseMap>,
        strong: bool,
        weak: bool,
        io_root: bool,
        io: bool,
        /// A zero-argument read-shaped accessor (`query()`, `get()`): I/O
        /// only when awaited or on a receiver that leaves the process.
        io_weak: bool,
        awaited: bool,
        decode: bool,
        /// Walk into call arguments. Only an awaited chain can carry its
        /// effect in an argument (`timeout(d, client.get(u).send()).await`);
        /// a sync call's arguments are values computed before it runs, so a
        /// `q.get("why")` among them is not what failed (FIELD_REPORTS
        /// 2026-12-07 #40).
        args: bool,
    }
    impl V<'_> {
        fn note(&mut self, name: &str) {
            if verb_matches(name, STRONG_MUTATION_VERBS) {
                self.strong = true;
            } else if verb_matches(name, WEAK_MUTATION_VERBS) {
                self.weak = true;
            } else if verb_matches(name, IO_VERBS) {
                self.io = true;
            } else if verb_matches(name, DECODE_VERBS) {
                self.decode = true;
            }
        }
        /// Any path segment or receiver name that says "this leaves the
        /// process". Checked separately from the verb so `std::fs::write` and
        /// `map.write` are told apart.
        fn note_root(&mut self, name: &str) {
            if IO_ROOTS.contains(&name) {
                self.io_root = true;
            }
        }
    }
    /// `.create(true)` / `.append(true)` / `.write(true)` — a builder flag, not
    /// an action.
    ///
    /// `OpenOptions::new().create(true).append(true).open(p)` names two weak
    /// mutation verbs and an IO root, so it classified as an external mutation
    /// and gated — on a fn whose whole job is to *try* to open a log. The
    /// action in that chain is `open`; `create` and `append` are arguments to
    /// it that happen to be spelled as methods. A single boolean literal is the
    /// tell: a real `write` takes bytes, a configuring `write` takes `true`.
    fn is_builder_flag(c: &syn::ExprMethodCall) -> bool {
        c.args.len() == 1
            && matches!(
                c.args.first(),
                Some(syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Bool(_),
                    ..
                }))
            )
    }

    impl<'ast> Visit<'ast> for V<'_> {
        fn visit_expr_method_call(&mut self, c: &'ast syn::ExprMethodCall) {
            let method = c.method.to_string();
            let reactive_read = REACTIVE_READS.contains(&method.as_str())
                && matches!(peel_grouping(&c.receiver), syn::Expr::Path(p)
                    if p.path.get_ident().is_some_and(|i| self.reactive.contains(&i.to_string())));
            // A zero-argument `lock()`/`read()`/`write()` is a mutex or an
            // RwLock, never I/O, whatever the poisoned guard's fallback does
            // (FIELD_REPORTS 2026-12-06 #29). `http::Uri::query()` and the
            // like are accessors: zero arguments, nothing awaited (#30).
            let zero_arg = c.args.is_empty();
            let lock = zero_arg && LOCK_METHODS.contains(&method.as_str());
            let accessor = zero_arg && ACCESSOR_IO_VERBS.contains(&method.as_str());
            // `.get(key)`, `.get_object(id)`: a lookup in something the process
            // holds (a map, a parsed PDF `Dictionary`) as often as a request.
            // Like a zero-argument accessor it is I/O only when awaited or on a
            // receiver that leaves the process (`client.get(url)`); a path call
            // (`ureq::get(url)`) still names the request (FIELD_REPORTS
            // 2026-12-16 #107).
            let lookup = !zero_arg && verb_matches(&method, &["get"]);
            if accessor || lookup {
                self.io_weak = true;
            } else if !is_builder_flag(c) && !reactive_read && !lock {
                self.note(&method);
            }
            // `self.db.insert(…)` — the receiver names the destination.
            if let syn::Expr::Field(f) = &*c.receiver {
                if let syn::Member::Named(n) = &f.member {
                    self.note_root(&n.to_string());
                }
            }
            if let syn::Expr::Path(p) = &*c.receiver {
                for seg in &p.path.segments {
                    self.note_root(&seg.ident.to_string());
                }
            }
            if self.args {
                visit::visit_expr_method_call(self, c);
            } else {
                self.visit_expr(&c.receiver);
            }
        }
        fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
            if let syn::Expr::Path(p) = &*c.func {
                // `starts::read(start)` on a workspace fn proved pure: its
                // name is not evidence, its body was.
                if self.pure.call_is_pure(&p.path, self.uses) {
                    self.decode = true;
                    if self.args {
                        visit::visit_expr_call(self, c);
                    }
                    return;
                }
                if let Some(seg) = p.path.segments.last() {
                    self.note(&seg.ident.to_string());
                }
                // `std::fs::write(…)` — every segment but the verb itself.
                for seg in p.path.segments.iter().rev().skip(1) {
                    self.note_root(&seg.ident.to_string());
                }
            }
            if self.args {
                visit::visit_expr_call(self, c);
            } else {
                self.visit_expr(&c.func);
            }
        }
        fn visit_macro(&mut self, m: &'ast syn::Macro) {
            // `let _ = writeln!(file, …)` is a write; the benign filter already
            // spares the in-memory buffers.
            if let Some(seg) = m.path.segments.last() {
                self.note(&seg.ident.to_string());
            }
            for e in crate::macro_scan::macro_exprs(m) {
                self.visit_expr(&e);
            }
        }
        // A closure inside the chain is the *handler*, not the effect — it is
        // what runs when the thing failed. Walking into it would let a
        // `.unwrap_or_else(|| String::new())` read as whatever the fallback does.
        fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
        fn visit_expr_await(&mut self, e: &'ast syn::ExprAwait) {
            self.awaited = true;
            visit::visit_expr_await(self, e);
        }
    }
    let mut v = V {
        reactive,
        pure,
        uses,
        strong: false,
        weak: false,
        io_root: false,
        io: false,
        io_weak: false,
        awaited: false,
        decode: false,
        args: contains_await(expr),
    };
    v.visit_expr(expr);
    // A weak verb with no external context is left `Unknown` rather than
    // promoted: at 0.20 it lands below the gate, so it is still reported and
    // still ranked above a plain decode, but it does not hold the loop open.
    if v.io_weak && (v.awaited || v.io_root) {
        v.io = true;
    }
    if v.strong || (v.weak && v.io_root) {
        Effect::Mutation
    } else if v.io {
        Effect::Io
    } else if v.weak {
        // A mutation verb we could not place. Not `Decode` — something was
        // being changed — but not evidence of an external effect either.
        Effect::Unknown
    } else if v.decode {
        Effect::Decode
    } else {
        Effect::Unknown
    }
}

/// Does `expr` await anything outside a closure?
fn contains_await(expr: &syn::Expr) -> bool {
    struct A(bool);
    impl<'ast> Visit<'ast> for A {
        fn visit_expr_await(&mut self, _: &'ast syn::ExprAwait) {
            self.0 = true;
        }
        fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
    }
    let mut a = A(false);
    a.visit_expr(expr);
    a.0
}

struct SwallowVisitor<'a> {
    include_unwrap_or: bool,
    file: &'a str,
    scope: ScopeTracker,
    /// Whether the expression being visited sits in a closure's tail position.
    /// `filter_map(|t| t.parse().ok())` turns a Result into an Option *so the
    /// iterator can filter on it* — the error is the predicate, not something
    /// dropped. On one real codebase this idiom was most of the `.ok` bucket.
    closure_tail: Vec<bool>,
    /// Spans of `.ok()` / `.err()` calls that sit directly under a `?`.
    /// `parse().ok()?` discards the error *value* but propagates the failure —
    /// control never continues past it, so nothing is silently swallowed. On
    /// this codebase six of the seven `.ok` rows were this idiom.
    propagated: HashSet<(usize, usize)>,
    options: OptionOracle<'a>,
    /// This file's names bound to a reactive value. See [`REACTIVE_READS`].
    reactive: HashSet<String>,
    /// Crate fns declared `-> !` (every declaration of the name).
    diverging: &'a HashSet<String>,
    /// Workspace fns proved to touch nothing outside the process.
    pure: &'a PureFns,
    /// This file's `use` lines, to resolve a bare callee against `pure`.
    uses: Option<&'a UseMap>,
    /// Per block being walked, innermost last: does it end in `return Err(…)`
    /// (or an `Err(…)` tail)? See [`block_returns_err`].
    err_blocks: Vec<bool>,
    /// Fns called only as statements of blocks that return `Err`. See
    /// [`cleanup_helpers`].
    cleanup: &'a HashSet<String>,
    /// Source lines of every `fn drop` in an `impl Drop for …` of this file.
    drop_bodies: Vec<(usize, usize)>,
    /// Workspace fn name → the argument positions every declaration of the
    /// name types `Option<…>`.
    option_args: &'a std::collections::HashMap<String, Vec<usize>>,
    /// Method spans of `.ok()` calls passed as such an argument.
    passed_absent: HashSet<(usize, usize)>,
    /// Fns of this file that have called `mkstemp` so far.
    made_temps: HashSet<String>,
    /// Source lines of the tail expression of every fn of this file whose
    /// doc states a fallback. See [`documented_fallback_fns`].
    documented: Vec<(usize, usize)>,
    /// Method spans of `.ok()` calls whose `Option` the same chain ends in a
    /// fallback for: `read(p).ok().and_then(parse).unwrap_or_else(|| uid())`.
    fallback_oks: HashSet<(usize, usize)>,
    /// Per fn body (its line range), the locals whose `Err` it inspected and
    /// the line of the first such look. See [`inspected_results`].
    inspected: Vec<FnLooks>,
    /// Method calls, by method span, whose value a fn returns: its tail
    /// expression or a `return`'s. See [`returned_calls`].
    returned: HashSet<(usize, usize)>,
    /// `(fn, local)` pairs bound to a terminal handle:
    /// `let mut out = stdout().lock();` (FIELD_REPORTS 2026-12-09 #81).
    terminal_locals: HashSet<(String, String)>,
    hits: Vec<Hit>,
}

/// Macros whose `Result` is infallible when the target is an in-memory
/// `String`/`Vec` — `write!`/`writeln!` into a `fmt::Write` buffer cannot fail,
/// so `let _ = write!(s, …)` is the idiomatic spelling, not a swallowed error.
/// These dominated the `let-_` bucket on a real codebase (a large majority of
/// 116 rows) while producing no defects.
const INFALLIBLE_WRITE_MACROS: &[&str] = &["write", "writeln"];

/// Does this `let _ = …;` discard an infallible in-memory write?
fn is_infallible_write(init: &syn::Expr) -> bool {
    let syn::Expr::Macro(m) = init else {
        return false;
    };
    let Some(name) = m.mac.path.segments.last() else {
        return false;
    };
    INFALLIBLE_WRITE_MACROS.contains(&name.ident.to_string().as_str())
}

/// Does a fallback closure body make the failure observable — a log, a warn, a
/// debug macro, an `eprintln!`? `\u{2e}unwrap_or_else(|| { log!(…); default })`
/// is a *handled* fallback: the error was noticed and a policy applied. Rows
/// like these were ~half the `.unwrap_or_else` bucket and none were defects.
fn fallback_is_logged(e: &syn::ExprMethodCall) -> bool {
    e.args.iter().any(crate::ast::mentions_logging)
}

/// Methods that yield `Option` and have no `Result` counterpart. Reaching one
/// while walking back up a call chain proves the chain's value is an `Option`.
const OPTION_SOURCES: &[&str] = &[
    "last",
    "first",
    "get",
    "get_mut",
    "next",
    "next_back",
    "find",
    "find_map",
    "pop",
    "peek",
    "position",
    "rposition",
    "strip_prefix",
    "strip_suffix",
    "file_name",
    "file_stem",
    "extension",
    "parent",
    "to_str",
    "checked_add",
    "checked_sub",
    "checked_mul",
    "checked_div",
    "chars_next",
    "front",
    "back",
    "iter_next",
];

/// Combinators that pass the Option/Result shape through unchanged, so the walk
/// can look past them for the source.
const SHAPE_PRESERVING: &[&str] = &[
    "map", "filter", "cloned", "copied", "as_ref", "as_deref", "as_mut", "take", "or", "or_else",
    "and_then", "flatten", "inspect",
];

/// What the visitor can tell about which values are `Option`s — the question
/// every `.unwrap_or_*` row turns on, since an `Option` has no error to
/// swallow.
///
/// The check infers no types. It reads the evidence the source writes down:
/// the method a chain bottoms out in, the declared return type of a crate fn,
/// the declared type of a parameter or field, and the arity of the fallback a
/// call is handed. BEST-EFFORT throughout — names are matched by last segment
/// and a name declared two ways is dropped as ambiguous, so the answer is
/// "provably an `Option`" or "no claim", never a guess in the other direction.
struct OptionOracle<'a> {
    sigs: &'a crate::semantic::FnSigIndex,
    /// Crate fn last-name → takes no arguments (receiverless, no params).
    /// A name declared both ways is absent.
    nullary_fns: &'a std::collections::HashMap<String, bool>,
    /// This file's local bindings, by enclosing fn and position: whether the
    /// name in scope at a use is a `let name = || …` / `move || …` closure.
    nullary_locals: LocalBindings,
    /// This file's parameter names declared `Option<…>` and never declared
    /// otherwise.
    option_params: HashSet<String>,
}

/// Zero-argument fns outside the tree that are passed to `.unwrap_or_else` by
/// name: the clock, fresh ids, empty values. None of them could be handed an
/// error, so a fallback naming one is an `Option`'s.
const KNOWN_NULLARY: &[&str] = &[
    "now", "now_v7", "now_v1", "new_v4", "new_v7", "new", "default", "today", "nil", "empty",
];

/// Fallbacks that consume one `Option`/`Result` layer: a value that is
/// defaulted *again* after one of them is the inner `Option` the first one
/// left (`.unwrap_or_else(|e| { warn!(..); None }).map(..).unwrap_or_default()`).
const FALLBACKS: &[&str] = &["unwrap_or_else", "unwrap_or", "unwrap_or_default"];

impl OptionOracle<'_> {
    /// Is this expression's value definitively an `Option`?
    ///
    /// `.unwrap_or_default()` on an `Option` is not error swallowing — there
    /// is no error. Nine of twenty-two rows on the codebase this was first
    /// built against were `path.segments.last().map(…).unwrap_or_default()`;
    /// the later shapes are each a field report (FIELD_REPORTS 2026-12-06 #5,
    /// #6, #12): a branch whose arms are lookups, the `Option` left after `?`,
    /// a crate fn declared `-> Option<…>`, a parameter declared `Option<…>`.
    fn is_option(&self, e: &syn::Expr) -> bool {
        self.is_option_at(e, 0)
    }

    fn is_option_at(&self, e: &syn::Expr, depth: usize) -> bool {
        if depth > 8 {
            return false;
        }
        let d = depth + 1;
        match peel_grouping(e) {
            syn::Expr::MethodCall(mc) => {
                let name = mc.method.to_string();
                OPTION_SOURCES.contains(&name.as_str())
                    || FALLBACKS.contains(&name.as_str())
                    || self.sigs.return_type(&name) == Some("Option")
                    || (SHAPE_PRESERVING.contains(&name.as_str())
                        && self.is_option_at(&mc.receiver, d))
            }
            // `….await?` — the error went to the caller; what is left is the
            // success value, and defaulting it is defaulting an `Option`.
            syn::Expr::Try(_) => true,
            syn::Expr::Await(a) => self.is_option_at(&a.base, d),
            syn::Expr::Call(c) => {
                let syn::Expr::Path(p) = peel_grouping(&c.func) else {
                    return false;
                };
                // A local closure answers by its body: `let get = |n|
                // attrs.iter().find(..)` yields an `Option`, whatever its name
                // (FIELD_REPORTS 2026-12-07 #46).
                if let Some(body) = self.local_closure(p) {
                    return self.is_option_at(body, d);
                }
                p.path.segments.last().is_some_and(|s| {
                    s.ident == "Some"
                        || self.sigs.return_type(&s.ident.to_string()) == Some("Option")
                })
            }
            syn::Expr::Path(p) => p
                .path
                .get_ident()
                .is_some_and(|i| self.option_params.contains(&i.to_string())),
            // A field whose every declaration in the tree is `Option<…>`.
            // A field of the value `?` left: the error already went to the
            // caller, so defaulting it defaults absence (FIELD_REPORTS
            // 2026-12-06 #31).
            syn::Expr::Field(f) if matches!(peel_grouping(&f.base), syn::Expr::Try(_)) => true,
            syn::Expr::Field(f) => match &f.member {
                syn::Member::Named(n) => {
                    let name = n.to_string();
                    let mut decls = self
                        .sigs
                        .field_types
                        .iter()
                        .filter(|((_, f), _)| *f == name)
                        .peekable();
                    decls.peek().is_some() && decls.all(|(_, ty)| ty == "Option")
                }
                syn::Member::Unnamed(_) => false,
            },
            syn::Expr::If(i) => match &i.else_branch {
                Some((_, els)) => {
                    self.block_is_option(&i.then_branch, d) && self.is_option_at(els, d)
                }
                None => false,
            },
            syn::Expr::Block(b) => self.block_is_option(&b.block, d),
            syn::Expr::Match(m) => {
                !m.arms.is_empty() && m.arms.iter().all(|a| self.is_option_at(&a.body, d))
            }
            _ => false,
        }
    }

    /// The body of the local closure a one-segment path names, where it is
    /// used.
    fn local_closure(&self, p: &syn::ExprPath) -> Option<&syn::Expr> {
        let i = p.path.get_ident()?;
        let at = i.span().start();
        self.nullary_locals
            .closure_body_at(&i.to_string(), (at.line, at.column))
    }

    fn block_is_option(&self, b: &syn::Block, depth: usize) -> bool {
        matches!(b.stmts.last(), Some(syn::Stmt::Expr(tail, None)) if self.is_option_at(tail, depth))
    }

    /// `Option::unwrap_or_else` takes `||`; `Result::unwrap_or_else` receives
    /// the error as `|e|`. The arity alone settles which one this is — the same
    /// free discriminator that distinguishes `.ok()?` from a bare `.ok()`. A
    /// fallback passed by name has an arity too: a local `let value = move ||
    /// …`, a crate fn with no parameters (`Self::defaults`), or the clock
    /// (`Utc::now`) could not be handed an error.
    fn fallback_is_nullary(&self, e: &syn::ExprMethodCall) -> bool {
        match e.args.first().map(peel_grouping) {
            Some(syn::Expr::Closure(c)) => c.inputs.is_empty(),
            Some(syn::Expr::Path(p)) => {
                let Some(last) = p.path.segments.last().map(|s| s.ident.to_string()) else {
                    return false;
                };
                if p.path.segments.len() == 1 {
                    let at = p.path.segments[0].ident.span().start();
                    if let Some(nullary) =
                        self.nullary_locals.nullary_at(&last, (at.line, at.column))
                    {
                        return nullary;
                    }
                }
                match self.nullary_fns.get(&last) {
                    Some(nullary) => *nullary,
                    None => KNOWN_NULLARY.contains(&last.as_str()),
                }
            }
            _ => false,
        }
    }
}

/// A source position, `(line, column)`.
type Pos = (usize, usize);

/// One file's local bindings — parameters and `let`s — by the fn they sit in,
/// so a name is resolved where it is used: the latest binding before the use,
/// in the innermost enclosing fn. A `let value = move || …` that shadows a
/// parameter `value` is the closure at every use after it, and a parameter of
/// that name in another fn of the file says nothing about it (FIELD_REPORTS
/// 2026-12-07 #41; the file-wide lookup it replaces dropped every name bound
/// two ways anywhere in the file). BEST-EFFORT: block scopes inside a fn and
/// closure parameters are not tracked.
#[derive(Default)]
struct LocalBindings {
    /// Every fn's span.
    fns: Vec<(Pos, Pos)>,
    /// `(name, position, index into fns, is a nullary closure)`.
    bindings: Vec<(String, Pos, usize, bool)>,
    /// Per entry of `fns`: is it an `extern "…"` fn, whose return value is
    /// the only channel its failures have (FIELD_REPORTS 2026-12-07 #51)?
    externs: Vec<bool>,
    /// The body of each binding that is a closure, by its index in
    /// `bindings`: a call of the name is read by what the body returns, not by
    /// what the name sounds like (FIELD_REPORTS 2026-12-07 #46).
    closure_bodies: std::collections::HashMap<usize, syn::Expr>,
}

impl LocalBindings {
    fn of(file: &syn::File) -> Self {
        use syn::spanned::Spanned;
        struct V {
            out: LocalBindings,
            stack: Vec<usize>,
        }
        fn pos(s: proc_macro2::Span) -> Pos {
            (s.start().line, s.start().column)
        }
        impl V {
            fn enter(&mut self, span: proc_macro2::Span, sig: &syn::Signature) {
                self.out
                    .fns
                    .push((pos(span), (span.end().line, span.end().column)));
                self.out.externs.push(sig.abi.is_some());
                self.stack.push(self.out.fns.len() - 1);
            }
            fn bind(&mut self, pat: &syn::Pat, nullary: bool, body: Option<&syn::Expr>) {
                let Some(&f) = self.stack.last() else {
                    return;
                };
                let mut idents = Vec::new();
                collect_pat_idents(pat, &mut idents);
                for i in idents {
                    if let Some(b) = body {
                        self.out
                            .closure_bodies
                            .insert(self.out.bindings.len(), b.clone());
                    }
                    self.out
                        .bindings
                        .push((i.to_string(), pos(i.span()), f, nullary));
                }
            }
        }
        impl<'ast> Visit<'ast> for V {
            fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
                self.enter(f.span(), &f.sig);
                visit::visit_item_fn(self, f);
                self.stack.pop();
            }
            fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
                self.enter(f.span(), &f.sig);
                visit::visit_impl_item_fn(self, f);
                self.stack.pop();
            }
            fn visit_trait_item_fn(&mut self, f: &'ast syn::TraitItemFn) {
                self.enter(f.span(), &f.sig);
                visit::visit_trait_item_fn(self, f);
                self.stack.pop();
            }
            fn visit_fn_arg(&mut self, a: &'ast syn::FnArg) {
                if let syn::FnArg::Typed(pt) = a {
                    self.bind(&pt.pat, false, None);
                }
                visit::visit_fn_arg(self, a);
            }
            fn visit_local(&mut self, l: &'ast syn::Local) {
                // The initialiser runs before the name exists: visit it first,
                // so a binding inside it is not taken for this one.
                if let Some(init) = &l.init {
                    self.visit_expr(&init.expr);
                    if let Some((_, els)) = &init.diverge {
                        self.visit_expr(els);
                    }
                }
                let closure = match (&l.pat, l.init.as_ref().map(|i| peel_grouping(&i.expr))) {
                    (syn::Pat::Ident(_), Some(syn::Expr::Closure(c))) => Some(c),
                    _ => None,
                };
                let nullary = closure.is_some_and(|c| c.inputs.is_empty());
                self.bind(&l.pat, nullary, closure.map(|c| &*c.body));
            }
        }
        let mut v = V {
            out: LocalBindings::default(),
            stack: Vec::new(),
        };
        v.visit_file(file);
        v.out
    }

    /// Is `name`, used at `at`, a nullary local closure? `None` when no
    /// binding of the enclosing fn precedes the use: the name is not a local.
    fn nullary_at(&self, name: &str, at: Pos) -> Option<bool> {
        self.binding_at(name, at).map(|i| self.bindings[i].3)
    }

    /// The body of the local closure `name` names at `at`, if the binding in
    /// scope there is one.
    fn closure_body_at(&self, name: &str, at: Pos) -> Option<&syn::Expr> {
        self.binding_at(name, at)
            .and_then(|i| self.closure_bodies.get(&i))
    }

    /// Is the innermost fn around `at` an `extern "…"` fn?
    fn in_extern_fn(&self, at: Pos) -> bool {
        self.fn_at(at).is_some_and(|f| self.externs[f])
    }

    /// The innermost fn whose span holds `at`, as an index into `fns`.
    fn fn_at(&self, at: Pos) -> Option<usize> {
        self.fns
            .iter()
            .enumerate()
            .filter(|(_, (start, end))| *start <= at && at <= *end)
            .max_by_key(|(_, (start, _))| *start)
            .map(|(f, _)| f)
    }

    /// The index of the binding of `name` in scope at `at`: the latest one
    /// before it in the innermost enclosing fn.
    fn binding_at(&self, name: &str, at: Pos) -> Option<usize> {
        let f = self.fn_at(at)?;
        self.bindings
            .iter()
            .enumerate()
            .filter(|(_, (n, p, bf, _))| n == name && *bf == f && *p < at)
            .max_by_key(|(_, (_, p, _, _))| *p)
            .map(|(i, _)| i)
    }
}

/// Every identifier a pattern binds.
fn collect_pat_idents(p: &syn::Pat, out: &mut Vec<proc_macro2::Ident>) {
    struct V<'a>(&'a mut Vec<proc_macro2::Ident>);
    impl<'ast> Visit<'ast> for V<'_> {
        fn visit_pat_ident(&mut self, i: &'ast syn::PatIdent) {
            self.0.push(i.ident.clone());
            visit::visit_pat_ident(self, i);
        }
    }
    V(out).visit_pat(p);
}

/// Every crate fn's last name → whether it takes no arguments at all. A name
/// declared with and without arguments maps to `false`, so only an
/// unambiguous nullary fn reads as one.
fn nullary_fns(files: &[crate::parse::ParsedFile]) -> std::collections::HashMap<String, bool> {
    struct V<'a>(&'a mut std::collections::HashMap<String, bool>);
    impl<'ast> Visit<'ast> for V<'_> {
        fn visit_signature(&mut self, sig: &'ast syn::Signature) {
            let nullary = sig.inputs.is_empty();
            self.0
                .entry(sig.ident.to_string())
                .and_modify(|n| *n &= nullary)
                .or_insert(nullary);
        }
    }
    let mut out = std::collections::HashMap::new();
    for f in files {
        V(&mut out).visit_file(&f.ast);
    }
    out
}

/// One file's `Option`-typed parameters, each name kept only if it is never
/// bound another way in the file, and its names bound to a reactive value.
/// File-wide rather than per fn: a name bound two ways is dropped, which is
/// the safe direction. (Nullary local closures are resolved per fn instead:
/// see [`LocalBindings`].)
fn file_option_names(file: &syn::File) -> (HashSet<String>, HashSet<String>) {
    #[derive(Default)]
    struct V {
        option: HashSet<String>,
        other: HashSet<String>,
        reactive: HashSet<String>,
    }
    impl<'ast> Visit<'ast> for V {
        fn visit_local(&mut self, l: &'ast syn::Local) {
            if l.init.as_ref().is_some_and(|i| is_reactive_ctor(&i.expr)) {
                let mut names = Vec::new();
                pat_idents(&l.pat, &mut names);
                self.reactive.extend(names);
            }
            if let syn::Pat::Ident(p) = &l.pat {
                self.other.insert(p.ident.to_string());
            }
            visit::visit_local(self, l);
        }
        fn visit_fn_arg(&mut self, a: &'ast syn::FnArg) {
            if let syn::FnArg::Typed(pt) = a {
                if let syn::Pat::Ident(p) = &*pt.pat {
                    let name = p.ident.to_string();
                    if crate::ast::type_last_segment(&pt.ty).as_deref() == Some("Option") {
                        self.option.insert(name);
                    } else {
                        self.other.insert(name);
                    }
                }
            }
            visit::visit_fn_arg(self, a);
        }
    }
    let mut v = V::default();
    v.visit_file(file);
    let mut option = v.option;
    option.retain(|n| !v.other.contains(n));
    (option, v.reactive)
}

/// Calls that make a reactive value: Leptos signals, memos, resources and the
/// router's params and query maps. BEST-EFFORT, by name.
fn is_reactive_ctor(e: &syn::Expr) -> bool {
    let syn::Expr::Call(c) = peel_grouping(e) else {
        return false;
    };
    let syn::Expr::Path(p) = peel_grouping(&c.func) else {
        return false;
    };
    let segs: Vec<String> = p
        .path
        .segments
        .iter()
        .map(|s| s.ident.to_string())
        .collect();
    let last = segs.last().map(String::as_str).unwrap_or("");
    let owner = segs.iter().rev().nth(1).map(String::as_str).unwrap_or("");
    matches!(
        last,
        "use_params"
            | "use_params_map"
            | "use_query"
            | "use_query_map"
            | "create_memo"
            | "create_signal"
            | "create_rw_signal"
            | "signal"
            | "create_resource"
    ) || (matches!(last, "new" | "derive" | "new_blocking")
        && matches!(
            owner,
            "Memo"
                | "RwSignal"
                | "Signal"
                | "ArcRwSignal"
                | "Resource"
                | "LocalResource"
                | "ArcMemo"
        ))
}

fn pat_idents(p: &syn::Pat, out: &mut Vec<String>) {
    match p {
        syn::Pat::Ident(i) => out.push(i.ident.to_string()),
        syn::Pat::Tuple(t) => t.elems.iter().for_each(|e| pat_idents(e, out)),
        syn::Pat::Type(t) => pat_idents(&t.pat, out),
        syn::Pat::Paren(p) => pat_idents(&p.pat, out),
        syn::Pat::Guard(g) => pat_idents(&g.pat, out),
        _ => {}
    }
}

/// Crate fns every declaration of which returns `!` — `fn fail(..) -> !`.
fn diverging_fns(files: &[crate::parse::ParsedFile]) -> HashSet<String> {
    struct V(std::collections::HashMap<String, bool>);
    impl<'ast> Visit<'ast> for V {
        fn visit_signature(&mut self, sig: &'ast syn::Signature) {
            let never = matches!(&sig.output, syn::ReturnType::Type(_, t) if matches!(**t, syn::Type::Never(_)));
            self.0
                .entry(sig.ident.to_string())
                .and_modify(|n| *n &= never)
                .or_insert(never);
        }
    }
    let mut v = V(std::collections::HashMap::new());
    for f in files {
        v.visit_file(&f.ast);
    }
    v.0.into_iter()
        .filter(|(_, n)| *n)
        .map(|(k, _)| k)
        .collect()
}

/// Does this fallback never produce a value — a closure whose body ends in a
/// `-> !` crate fn, `process::exit`, or `panic!`/`unreachable!`/`todo!`/
/// `unimplemented!`, or such a fn passed by name? It is `.expect()` with a
/// message of its own (FIELD_REPORTS 2026-12-06 #16).
fn fallback_diverges(e: &syn::ExprMethodCall, diverging: &HashSet<String>) -> bool {
    fn diverges(e: &syn::Expr, diverging: &HashSet<String>) -> bool {
        match peel_grouping(e) {
            syn::Expr::Call(c) => match peel_grouping(&c.func) {
                syn::Expr::Path(p) => {
                    let segs: Vec<String> = p
                        .path
                        .segments
                        .iter()
                        .map(|s| s.ident.to_string())
                        .collect();
                    let last = segs.last().map(String::as_str).unwrap_or("");
                    diverging.contains(last)
                        || (last == "exit" && segs.iter().any(|s| s == "process"))
                }
                _ => false,
            },
            syn::Expr::Macro(m) => m.mac.path.segments.last().is_some_and(|s| {
                matches!(
                    s.ident.to_string().as_str(),
                    "panic" | "unreachable" | "todo" | "unimplemented"
                )
            }),
            syn::Expr::Block(b) => match b.block.stmts.last() {
                Some(syn::Stmt::Expr(tail, _)) => diverges(tail, diverging),
                Some(syn::Stmt::Macro(m)) => m.mac.path.segments.last().is_some_and(|s| {
                    matches!(
                        s.ident.to_string().as_str(),
                        "panic" | "unreachable" | "todo" | "unimplemented"
                    )
                }),
                _ => false,
            },
            _ => false,
        }
    }
    match e.args.first().map(peel_grouping) {
        Some(syn::Expr::Closure(c)) => diverges(&c.body, diverging),
        Some(syn::Expr::Path(p)) => p
            .path
            .segments
            .last()
            .is_some_and(|s| diverging.contains(&s.ident.to_string())),
        _ => false,
    }
}

/// Does every path out of this block leave the enclosing function or loop?
/// Only the last statement is inspected: an early `return` buried mid-block
/// still leaves a joining tail, which is the case that genuinely drops the
/// failure.
fn block_diverges(b: &syn::Block) -> bool {
    let Some(last) = b.stmts.last() else {
        return false;
    };
    let e = match last {
        syn::Stmt::Expr(e, _) => e,
        _ => return false,
    };
    matches!(
        peel_grouping(e),
        syn::Expr::Return(_) | syn::Expr::Break(_) | syn::Expr::Continue(_)
    ) || matches!(peel_grouping(e), syn::Expr::Macro(m)
    if m.mac.path.segments.last().is_some_and(|s| {
        let n = s.ident.to_string();
        n == "panic" || n == "unreachable" || n == "todo"
    }))
}

impl<'a> SwallowVisitor<'a> {
    fn enclosing(&self) -> String {
        self.scope.enclosing()
    }

    /// Is this `.ok()` / `.err()` the operand of a `?`, i.e. propagation
    /// rather than a silent drop?
    /// Was `receiver`, a plain local, inspected for its `Err` earlier in the
    /// innermost fn holding `line`? See [`inspected_results`].
    fn inspected_before(&self, receiver: &syn::Expr, line: usize) -> bool {
        let syn::Expr::Path(p) = peel_grouping(receiver) else {
            return false;
        };
        let Some(name) = p.path.get_ident().map(ToString::to_string) else {
            return false;
        };
        self.inspected
            .iter()
            .filter(|(a, b, _)| *a <= line && line <= *b)
            .min_by_key(|(a, b, _)| b - a)
            .is_some_and(|(_, _, looks)| looks.iter().any(|(n, at)| *n == name && *at < line))
    }

    fn is_propagated(&self, method: &syn::Ident) -> bool {
        let s = method.span().start();
        self.propagated.contains(&(s.line, s.column))
    }

    fn record(&mut self, kind: &'static str, line: usize, swallowed: &syn::Expr) {
        self.record_tagged(kind, line, None, swallowed, false);
    }

    /// `swallowed` is the expression whose `Result` is being dropped — the
    /// method receiver, the `let` initialiser, the match scrutinee. It is the
    /// only thing that distinguishes a discarded DELETE from a discarded
    /// base64 decode, so every record path has to supply it.
    ///
    /// `substitutes` is the fallback's verdict from [`fallback_substitutes`];
    /// only the two `.unwrap_or*` paths can answer it, and every other record
    /// path passes false because it produces no replacement value.
    fn record_tagged(
        &mut self,
        kind: &'static str,
        line: usize,
        benign: Option<&'static str>,
        swallowed: &syn::Expr,
        substitutes: bool,
    ) {
        let ctx = self.enclosing();
        self.hits.push(Hit {
            kind,
            file: self.file.to_string(),
            line,
            context: ctx,
            benign,
            effect: classify_effect_in(swallowed, &self.reactive, self.pure, self.uses),
            substitutes,
            cause_only: false,
        });
    }
}

/// True for `_` and underscore-prefixed bindings (`_`, `_e`, `_err`) — the
/// convention for "intentionally discarded." A bare `e` returns false because
/// it may be referenced in the body.
fn pat_is_discarded(p: &syn::Pat) -> bool {
    match p {
        syn::Pat::Wild(_) => true,
        syn::Pat::Ident(i) => i.subpat.is_none() && i.ident.to_string().starts_with('_'),
        syn::Pat::Reference(r) => pat_is_discarded(&r.pat),
        syn::Pat::Paren(p) => pat_is_discarded(&p.pat),
        _ => false,
    }
}

/// Does this fallback substitute a value from elsewhere, rather than fall back
/// to a default?
///
/// The distinction the [`Hit::score`] substitution term turns on:
///
/// ```ignore
/// .unwrap_or_default()                                  // default — no
/// .unwrap_or_else(|_| String::new())                     // default — no
/// .unwrap_or(0)                                          // default — no
/// .unwrap_or_else(|_| dist.install_path.clone())         // substitution — yes
/// .unwrap_or_else(|_| self.fallback_index())             // substitution — yes
/// ```
///
/// A default says "there was nothing"; a substitution says "there was
/// *this* instead", and downstream code cannot tell the difference. Answers
/// BEST-EFFORT: it reads the fallback's shape, not its meaning, so a `fn
/// empty_path()` helper reads as a substitution.
fn fallback_substitutes(kind: &str, e: &syn::ExprMethodCall) -> bool {
    // `.unwrap_or_default()` is the default by construction; `.ok`/`.err`/
    // `.map_err` produce no replacement value at all.
    let expr = match kind {
        ".unwrap_or" => e.args.first(),
        ".unwrap_or_else" => match e.args.first() {
            Some(syn::Expr::Closure(c)) if fallback_yields_err(&c.body) => {
                // A failure handed on as another `Err` replaces nothing a
                // caller will take for success (#62).
                return false;
            }
            Some(syn::Expr::Closure(c)) => {
                // A fallback built *out of the error* is not a substitution:
                // it is the "inspects" tier of the `divergence --handling`
                // care scale, one step more careful than a bare default.
                // `.unwrap_or_else(|e| e.into_inner())` — the poisoned-lock
                // recovery idiom — is this shape, and without the exemption
                // the substitution term promoted every one of them.
                if closure_uses_its_error(c) {
                    return false;
                }
                Some(&*c.body)
            }
            other => other,
        },
        _ => None,
    };
    let Some(expr) = expr else { return false };
    expr_is_substitute(expr)
}

/// Does this fallback closure read the error it was handed?
///
/// The parameter has to bind something real (`|e|`, `|(r, _)|`, `|e: Error|`;
/// not `|_|`, `|_e|` or `||`) and the body has to mention one of the names it
/// binds. A closure that names its error and never uses it is discarding it
/// just as completely as `|_|`. A pattern that takes the error apart is
/// reading it: `|(r, _)| r` is `|e| e.0` spelled in the parameter
/// (FIELD_REPORTS 2026-12-07 #42).
fn closure_uses_its_error(c: &syn::ExprClosure) -> bool {
    let Some(param) = c.inputs.first() else {
        return false;
    };
    let mut idents = Vec::new();
    collect_pat_idents(param, &mut idents);
    let names: Vec<String> = idents
        .iter()
        .map(|i| i.to_string())
        .filter(|n| !n.starts_with('_'))
        .collect();
    if names.is_empty() {
        return false;
    }
    struct Uses<'a> {
        names: &'a [String],
        found: bool,
    }
    impl<'ast> Visit<'ast> for Uses<'_> {
        fn visit_ident(&mut self, i: &'ast syn::Ident) {
            if self.names.iter().any(|n| i == n) {
                self.found = true;
            }
        }
        // `format!("bind {addr}: {e}")` names the error inside the format
        // string, and `format!("{}", e)` as an argument; both consult it
        // (FIELD_REPORTS 2026-12-06 #16).
        fn visit_macro(&mut self, m: &'ast syn::Macro) {
            if self.names.iter().any(|n| tokens_name(&m.tokens, n)) {
                self.found = true;
            }
        }
    }
    fn tokens_name(ts: &proc_macro2::TokenStream, name: &str) -> bool {
        ts.clone().into_iter().any(|tt| match tt {
            proc_macro2::TokenTree::Ident(i) => i == name,
            proc_macro2::TokenTree::Literal(l) => {
                let s = l.to_string();
                s.starts_with('"')
                    && (s.contains(&format!("{{{name}}}")) || s.contains(&format!("{{{name}:")))
            }
            proc_macro2::TokenTree::Group(g) => tokens_name(&g.stream(), name),
            proc_macro2::TokenTree::Punct(_) => false,
        })
    }
    let mut v = Uses {
        names: &names,
        found: false,
    };
    v.visit_expr(&c.body);
    v.found
}

/// True when `e` names existing program state rather than an empty value.
fn expr_is_substitute(e: &syn::Expr) -> bool {
    match peel_grouping(e) {
        // A block's answer is its tail expression; a block with no tail
        // (`{ log!(…); }`) yields `()` and replaces nothing.
        syn::Expr::Block(b) => match b.block.stmts.last() {
            Some(syn::Stmt::Expr(tail, None)) => expr_is_substitute(tail),
            _ => false,
        },
        // Literals, `None`, empty collections and `Default::default()` are the
        // "there was nothing" family — and so is anything built entirely out of
        // literals, however many calls it takes to spell: `"/tmp".to_string()`
        // is a constant, not a value from elsewhere.
        _ if crate::ast::is_literal_only(e) => false,
        syn::Expr::Lit(_) => false,
        syn::Expr::Array(a) => !a.elems.is_empty(),
        syn::Expr::Tuple(t) => !t.elems.is_empty(),
        syn::Expr::Unary(u) => expr_is_substitute(&u.expr),
        syn::Expr::Reference(r) => expr_is_substitute(&r.expr),
        syn::Expr::Path(p) => {
            let last = p.path.segments.last().map(|s| s.ident.to_string());
            !matches!(last.as_deref(), Some("None"))
        }
        syn::Expr::Call(c) => {
            // `String::new()`, `Vec::new()`, `Default::default()`,
            // `HashMap::with_capacity(0)` — constructors of the empty value.
            // With arguments, a call is building something out of live data.
            if !c.args.is_empty() {
                return true;
            }
            let syn::Expr::Path(p) = peel_grouping(&c.func) else {
                return true;
            };
            let last = p.path.segments.last().map(|s| s.ident.to_string());
            !matches!(last.as_deref(), Some("new") | Some("default"))
        }
        // A method call, a field read, an index: all of them reach for a value
        // the program already has.
        syn::Expr::MethodCall(_)
        | syn::Expr::Field(_)
        | syn::Expr::Index(_)
        | syn::Expr::Binary(_)
        | syn::Expr::Try(_)
        | syn::Expr::Await(_) => true,
        // Anything unrecognised: no claim. The term only ever adds score, so
        // the conservative answer is the one that adds none.
        _ => false,
    }
}

/// `.map_err(|_| …)` / `.map_err(|_e| …)` — the closure's first arg is a
/// discard binding, so the error contents are intentionally dropped.
fn map_err_discards(e: &syn::ExprMethodCall) -> bool {
    let Some(syn::Expr::Closure(c)) = e.args.first() else {
        return false;
    };
    c.inputs.first().map(pat_is_discarded).unwrap_or(false)
}

/// Does this match arm's value carry an error onward: `return Err(…)`,
/// `Err(…)` as the arm's value, `bail!(…)`, or a block ending in one of them?
/// Such an arm drops the cause, not the failure.
/// Is a fallback closure's value an `Err(…)`, or `Some(Err(…))`: the failure
/// handed on in the value rather than replaced by a success?
fn fallback_yields_err(body: &syn::Expr) -> bool {
    match peel_grouping(body) {
        syn::Expr::Call(c)
            if c.args.len() == 1
                && matches!(peel_grouping(&c.func), syn::Expr::Path(p)
                    if p.path.segments.last().is_some_and(|s| s.ident == "Some")) =>
        {
            arm_yields_err(&c.args[0])
        }
        syn::Expr::Block(b) => match b.block.stmts.last() {
            Some(syn::Stmt::Expr(tail, None)) => fallback_yields_err(tail),
            _ => false,
        },
        other => arm_yields_err(other),
    }
}

/// Is a match arm's body a `panic!`, `unreachable!`, `unimplemented!` or
/// `todo!`, alone or as the one statement of a block?
fn arm_panics(body: &syn::Expr) -> bool {
    let panics = |m: &syn::Macro| {
        m.path.segments.last().is_some_and(|s| {
            matches!(
                s.ident.to_string().as_str(),
                "panic" | "unreachable" | "unimplemented" | "todo"
            )
        })
    };
    match peel_grouping(body) {
        syn::Expr::Macro(m) => panics(&m.mac),
        syn::Expr::Block(b) => match b.block.stmts.as_slice() {
            [syn::Stmt::Macro(m)] => panics(&m.mac),
            [syn::Stmt::Expr(e, _)] => arm_panics(e),
            _ => false,
        },
        _ => false,
    }
}

fn arm_yields_err(body: &syn::Expr) -> bool {
    fn is_err_call(e: &syn::Expr) -> bool {
        matches!(peel_grouping(e), syn::Expr::Call(c)
            if matches!(peel_grouping(&c.func), syn::Expr::Path(p)
                if p.path.segments.last().is_some_and(|s| s.ident == "Err")))
    }
    match peel_grouping(body) {
        e if is_err_call(e) => true,
        syn::Expr::Return(r) => r.expr.as_deref().is_some_and(is_err_call),
        syn::Expr::Macro(m) => m
            .mac
            .path
            .segments
            .last()
            .is_some_and(|s| s.ident == "bail"),
        syn::Expr::Block(b) => match b.block.stmts.last() {
            Some(syn::Stmt::Expr(tail, None)) => arm_yields_err(tail),
            // With a `;` only a `return` still carries the value out.
            Some(syn::Stmt::Expr(tail @ syn::Expr::Return(_), Some(_))) => arm_yields_err(tail),
            Some(syn::Stmt::Macro(m)) => m
                .mac
                .path
                .segments
                .last()
                .is_some_and(|s| s.ident == "bail"),
            _ => false,
        },
        _ => false,
    }
}

/// `Err(_)` / `Err(_e)` — the error contents are discarded by the pattern.
/// `Err(e)` is NOT flagged because the body may reference `e`.
fn pat_is_err_swallow(p: &syn::Pat) -> bool {
    match p {
        syn::Pat::TupleStruct(ts) => {
            let last = ts
                .path
                .segments
                .last()
                .map(|s| s.ident.to_string())
                .unwrap_or_default();
            last == "Err" && ts.elems.iter().all(pat_is_discarded)
        }
        syn::Pat::Or(o) => o.cases.iter().any(pat_is_err_swallow),
        syn::Pat::Reference(r) => pat_is_err_swallow(&r.pat),
        syn::Pat::Paren(p) => pat_is_err_swallow(&p.pat),
        syn::Pat::Guard(g) => pat_is_err_swallow(&g.pat),
        _ => false,
    }
}

impl<'ast, 'a> Visit<'ast> for SwallowVisitor<'a> {
    scope_visits!(
        item_mod,
        item_impl,
        item_trait,
        item_fn,
        impl_item_fn,
        trait_item_fn,
        expr_closure_tail
    );

    fn visit_block(&mut self, b: &'ast syn::Block) {
        self.err_blocks.push(block_returns_err(b));
        visit::visit_block(self, b);
        self.err_blocks.pop();
    }

    fn visit_expr_try(&mut self, e: &'ast syn::ExprTry) {
        // Runs before the child method call is visited, so the mark is in
        // place by the time the `.ok` arm asks about it.
        if let syn::Expr::MethodCall(mc) = &*e.expr {
            let s = mc.method.span().start();
            self.propagated.insert((s.line, s.column));
        }
        visit::visit_expr_try(self, e);
    }

    fn visit_expr_method_call(&mut self, e: &'ast syn::ExprMethodCall) {
        let m = e.method.to_string();
        let kind: Option<&'static str> = match m.as_str() {
            "ok" if e.args.is_empty() => Some(".ok"),
            "err" if e.args.is_empty() => Some(".err"),
            "unwrap_or_default" if e.args.is_empty() => Some(".unwrap_or_default"),
            "unwrap_or_else" => Some(".unwrap_or_else"),
            "unwrap_or" if self.include_unwrap_or => Some(".unwrap_or"),
            "map_err" if map_err_discards(e) => Some(".map_err(|_|)"),
            _ => None,
        };
        if FALLBACKS.contains(&m.as_str()) {
            if let Some(ok) = ok_feeding_fallback(&e.receiver) {
                let s = ok.method.span().start();
                self.fallback_oks.insert((s.line, s.column));
            }
        }
        if let Some(k) = kind {
            let line = line_of(&e.method);
            let documented = self.documented.iter().any(|&(a, b)| a <= line && line <= b);
            let benign = if matches!(k, ".unwrap_or_else" | ".unwrap_or_default")
                && (self.options.fallback_is_nullary(e) || self.options.is_option(&e.receiver))
            {
                // An Option has no error to swallow.
                Some("option-default")
            } else if k == ".unwrap_or_else" && fallback_diverges(e, self.diverging) {
                Some("diverges")
            } else if k == ".unwrap_or_else" && fallback_is_logged(e) {
                Some("logged-fallback")
            } else if k == ".unwrap_or_else"
                && matches!(e.args.first(), Some(syn::Expr::Closure(c)) if fallback_yields_err(&c.body))
            {
                // `.unwrap_or_else(|_| Err(io::Error::from(TimedOut)))` turns
                // the outer failure into the inner one: the error is still in
                // the value, where the caller matches and logs it. A
                // conversion, as `map_err` is (FIELD_REPORTS 2026-12-08 #62).
                Some("converts-to-err")
            } else if k == ".unwrap_or_else"
                && (matches!(e.args.first(), Some(syn::Expr::Closure(c)) if closure_uses_its_error(c))
                    // `.unwrap_or_else(PoisonError::into_inner)` — the same
                    // recovery, passed by name (FIELD_REPORTS 2026-12-06 #29).
                    || matches!(e.args.first(), Some(syn::Expr::Path(p))
                        if p.path.segments.last().is_some_and(|s| s.ident == "into_inner")))
            {
                // The fallback was computed *from* the error, so the error was
                // consulted rather than dropped — the "inspects" tier of the
                // care scale `divergence --handling` ranks on, one step above a
                // bare default. [`fallback_substitutes`] already exempts this
                // shape for the same reason; this is the other half of it.
                //
                // The family that makes it worth a name is the poisoned-lock
                // recovery, `.lock().unwrap_or_else(|e| e.into_inner())`: the
                // guard is the data, intact, and `into_inner` is what the std
                // docs prescribe. Seven of ten `io` fallbacks on this crate are
                // that one line, and without this they would lead a gating tier
                // that had nothing wrong in it.
                Some("error-used")
            } else if k == ".unwrap_or_default" && lists_through_maps(&e.receiver) {
                // `read_dir(d).map(|d| names(d)).unwrap_or_default()`: a
                // directory that cannot be listed has no entries, the
                // defined answer (FIELD_REPORTS 2026-12-09 #70).
                Some("unlisted-skip")
            } else if matches!(k, ".ok" | ".err") && self.is_propagated(&e.method) {
                Some("propagated")
            } else if k == ".ok" && {
                let s = e.method.span().start();
                self.passed_absent.contains(&(s.line, s.column))
            } {
                Some("passed-as-absent")
            } else if k == ".ok" && self.closure_tail.last().copied().unwrap_or(false) {
                Some("combinator-ok")
            } else if documented
                && (matches!(k, ".unwrap_or_else" | ".unwrap_or_default" | ".unwrap_or")
                    || (k == ".ok" && {
                        let s = e.method.span().start();
                        self.fallback_oks.contains(&(s.line, s.column))
                    }))
            {
                // The error selects the value the fn's doc names ("the login
                // uid, else the real uid"): a designed fallback, stated where a
                // caller reads it, not a lost failure (FIELD_REPORTS
                // 2026-12-09 #88).
                Some("documented-fallback")
            } else if matches!(k, ".unwrap_or_else" | ".unwrap_or_default" | ".unwrap_or")
                && self.inspected_before(&e.receiver, line)
            {
                // `let https_refused = roots.as_ref().err().map(…)` then
                // `roots.unwrap_or_else(|_| Roots::webpki())`: the failure
                // was read one statement up and became the fn's own; the
                // fallback only fills the value the refused path never uses
                // (FIELD_REPORTS 2026-12-12 #99).
                Some("inspected-before")
            } else {
                None
            };
            // The receiver, not the whole call: the closure argument of
            // `.map_err(|_| …)` / `.unwrap_or_else(|| …)` is the handler that
            // runs on failure, not the thing that failed.
            self.record_tagged(
                k,
                line_of(&e.method),
                benign,
                &e.receiver,
                fallback_substitutes(k, e),
            );
            if k == ".map_err(|_|)" && {
                let s = e.method.span().start();
                self.is_propagated(&e.method) || self.returned.contains(&(s.line, s.column))
            } {
                if let Some(h) = self.hits.last_mut() {
                    h.cause_only = true;
                }
            }
        }
        // A closure passed as an argument is not in *this* call's tail slot.
        self.closure_tail.push(false);
        visit::visit_expr_method_call(self, e);
        self.closure_tail.pop();
    }

    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        // `read_cookie(fs::read_to_string(p).ok().as_deref(), …)` hands the
        // failure on as an absent value to a fn that takes one: the callee's
        // `None` arm is the defined answer (FIELD_REPORTS 2026-12-09 #78).
        if let syn::Expr::Path(p) = peel_grouping(&c.func) {
            if p.path.segments.last().is_some_and(|s| {
                matches!(
                    s.ident.to_string().as_str(),
                    "mkstemp" | "mkostemp" | "mkstemps"
                )
            }) {
                if let Some(f) = self.scope.fn_stack.last() {
                    self.made_temps.insert(f.clone());
                }
            }
            let positions = p
                .path
                .segments
                .last()
                .and_then(|s| self.option_args.get(&s.ident.to_string()));
            if let Some(positions) = positions {
                for (i, a) in c.args.iter().enumerate() {
                    if positions.contains(&i) {
                        if let Some(at) = ok_passed_as_is(a) {
                            self.passed_absent.insert(at);
                        }
                    }
                }
            }
        }
        visit::visit_expr_call(self, c);
    }

    fn visit_expr_match(&mut self, e: &'ast syn::ExprMatch) {
        for arm in &e.arms {
            if pat_is_err_swallow(crate::ast::arm_pat(arm)) {
                // `Err(_) => unreachable!("HMAC takes a key of any length")`
                // drops no failure: it turns it into a panic, which `panics`
                // reports (FIELD_REPORTS 2026-12-08 #61).
                if arm_panics(&arm.body) {
                    break;
                }
                let line = line_of_span(arm.fat_arrow_token.spans[0]);
                // `Err(_) => return Err(Unreadable(name))` replaces the cause
                // and propagates the failure — `.map_err(|_| …)?` spelled as a
                // match, and scored like it (FIELD_REPORTS 2026-12-06 #2).
                let kind = if arm_yields_err(&arm.body) {
                    "match-err-return"
                } else {
                    "match-err-wild"
                };
                let at = e.match_token.span.start();
                // `Err(_) => 0` in curl's write callback: an `extern "C"` fn
                // reports failure by what it returns, and returning fewer
                // bytes is how curl learns of it (FIELD_REPORTS 2026-12-09 #77).
                let benign = (arm_is_sentinel(&arm.body)
                    && self
                        .options
                        .nullary_locals
                        .in_extern_fn((at.line, at.column)))
                .then_some("returns-sentinel");
                self.record_tagged(kind, line, benign, &e.expr, false);
                break; // one report per match site
            }
        }
        visit::visit_expr_match(self, e);
    }

    fn visit_expr_if(&mut self, e: &'ast syn::ExprIf) {
        if e.else_branch.is_none() {
            if let syn::Expr::Let(le) = &*e.cond {
                if pat_is_variant(&le.pat, "Ok") {
                    // `if let Ok(v) = … { return v }` is a strategy in a
                    // cascade: control diverges on success, so *falling
                    // through is the error handler*, not a silent drop. Only a
                    // body that runs on and joins the normal path discards the
                    // failure. Four of eight surviving rows on this codebase
                    // were the diverging shape, all in one parse-fallback chain.
                    let benign = if block_diverges(&e.then_branch) {
                        Some("fallthrough-is-handler")
                    } else if is_listing_read(&le.expr) {
                        // `if let Ok(dir) = read_dir(p) { … }`, C's `if ((dir =
                        // opendir(p)))`: no directory, no entries (#70).
                        Some("unlisted-skip")
                    } else {
                        None
                    };
                    self.record_tagged("if-let-ok", line_of(&e.if_token), benign, &le.expr, false);
                }
            }
        }
        visit::visit_expr_if(self, e);
    }

    fn visit_expr_while(&mut self, e: &'ast syn::ExprWhile) {
        if let syn::Expr::Let(le) = &*e.cond {
            if pat_is_variant(&le.pat, "Ok") {
                self.record("while-let-ok", line_of(&e.while_token), &le.expr);
            }
        }
        visit::visit_expr_while(self, e);
    }

    // Every sibling site-scanner walks macro bodies; without this, swallows
    // inside macro args (e.g. `.ok()` in a `writeln!`) were invisible —
    // flagged by `cohort-callees visit_macro`.
    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        for expr in crate::macro_scan::macro_exprs(m) {
            self.visit_expr(&expr);
        }
    }

    fn visit_local(&mut self, l: &'ast syn::Local) {
        // `let mut out = stdout().lock();`: a later `out.write_all(…)` writes
        // the terminal. Any other binding of the name ends that.
        if let (Some(init), syn::Pat::Ident(id)) = (&l.init, peel_pat_type(&l.pat)) {
            let key = (
                self.scope.fn_stack.last().cloned().unwrap_or_default(),
                id.ident.to_string(),
            );
            if is_terminal_handle(&init.expr) {
                self.terminal_locals.insert(key);
            } else {
                self.terminal_locals.remove(&key);
            }
        }
        // `let Ok(x) = expr else { continue };` drops the `Err` exactly as
        // `if let Ok(x) = expr { … }` does — and a rewrite from one to the
        // other used to silence the check (FIELD_REPORTS 2026-12-06 #34). The
        // `else` can never see the error, so the only handling it can do is
        // to log; a logged `else` is the logged-fallback family.
        if let Some(init) = &l.init {
            if let Some((_, els)) = &init.diverge {
                if pat_is_variant(&l.pat, "Ok") {
                    // An `else` that does anything before it leaves — logs,
                    // notes, records a refusal — has made the failure
                    // observable; a bare `else { continue }` has not.
                    let handled = matches!(&**els, syn::Expr::Block(b) if b.block.stmts.len() > 1);
                    let at = l.let_token.span.start();
                    let benign = if crate::ast::mentions_logging(els) {
                        Some("logged-fallback")
                    } else if handled {
                        Some("handled-else")
                    } else if returns_a_sentinel(els)
                        && self
                            .options
                            .nullary_locals
                            .in_extern_fn((at.line, at.column))
                    {
                        // An `extern "C"` fn can only say it failed by what it
                        // returns: a null pointer or a status constant is the
                        // failure passed on, not dropped (#51).
                        Some("returns-sentinel")
                    } else if is_listing_read(&init.expr)
                        && (is_bare_continue(els) || returns_empty(els))
                    {
                        // `let Ok(entries) = read_dir(dir) else { continue }`
                        // in a search: a directory that cannot be listed holds
                        // no match, which is the defined answer (glibc `glob`
                        // without `GLOB_ERR`, FIELD_REPORTS 2026-12-08 #65).
                        Some("unlisted-skip")
                    } else if is_open(&init.expr)
                        && returns_an_answer(els)
                        && self
                            .scope
                            .fn_stack
                            .last()
                            .is_some_and(|f| names_an_optional_read(f))
                    {
                        // `let Ok(fp) = CFile::open(path, "r") else { return
                        // Ok(false) }` in `try_to_use_cached_solvfile`: a cache
                        // that cannot be opened is not used, the function's
                        // defined answer (FIELD_REPORTS 2026-12-08 #68).
                        Some("cache-miss")
                    } else {
                        None
                    };
                    self.record_tagged(
                        "let-else-ok",
                        line_of(&l.let_token),
                        benign,
                        &init.expr,
                        false,
                    );
                }
            }
        }
        // `let _ = expr;` with init — explicit discard.
        let is_wild = match &l.pat {
            syn::Pat::Wild(_) => true,
            syn::Pat::Type(pt) => matches!(*pt.pat, syn::Pat::Wild(_)),
            _ => false,
        };
        if is_wild {
            if let Some(init) = &l.init {
                let line = line_of(&l.let_token);
                let benign = if is_infallible_write(&init.expr) {
                    Some("infallible-write")
                } else if is_terminal_write(&init.expr, &self.terminal_handles()) {
                    // `stdout().lock().write_all(msg).and_then(|()| out.flush())`
                    // is the terminal `writeln!(stdout)` writes, which is
                    // already hidden: nobody to report a failure to
                    // (FIELD_REPORTS 2026-12-09 #79).
                    Some("terminal-write")
                } else if matches!(peel_grouping(&init.expr), syn::Expr::Try(_)) {
                    // `let _ = call().map_err(..)?;` — the `?` sent the error
                    // to the caller; `let _` drops only the success value
                    // (FIELD_REPORTS 2026-12-06 #13).
                    Some("propagated")
                } else if is_removal(&init.expr)
                    && (self.err_blocks.last() == Some(&true)
                        || self
                            .scope
                            .fn_stack
                            .last()
                            .is_some_and(|f| self.cleanup.contains(f)))
                {
                    // Removing a temporary on a path that returns the real
                    // error: best-effort cleanup, whose own failure would
                    // only replace the cause (FIELD_REPORTS 2026-12-08 #67).
                    Some("error-path-cleanup")
                } else if is_removal(&init.expr)
                    && self
                        .drop_bodies
                        .iter()
                        .any(|&(a, b)| (a..=b).contains(&line))
                {
                    // A guard removing its temporary in `Drop::drop`: there
                    // is no caller to report to, and the real outcome was
                    // already returned (FIELD_REPORTS 2026-12-09 #76).
                    Some("drop-cleanup")
                } else if is_removal(&init.expr)
                    && self
                        .scope
                        .fn_stack
                        .last()
                        .is_some_and(|f| self.made_temps.contains(f))
                {
                    // `fd = mkstemp(t); unlink(t);`: the unlinked temp file,
                    // gone when the descriptor closes; a failed unlink only
                    // leaves a temp file behind (FIELD_REPORTS 2026-12-09 #82).
                    Some("unlinked-temp")
                } else {
                    None
                };
                self.record_tagged("let-_", line, benign, &init.expr, false);
            }
        }
        visit::visit_local(self, l);
    }
}

/// The score at or above which a swallow is a gating audit finding.
///
/// Placed so that the class it admits is "an external effect happened and the
/// only report of whether it worked was discarded" — mutation at any kind,
/// plus IO that vanished completely (`let _`, `match … Err(_) =>`). On the
/// workspace this was calibrated against that is ~8 rows out of 89, and the two
/// highest were both real production defects: a dropped `DELETE FROM
/// stripe_events` that permanently lost payment confirmations, and a dropped
/// dead-APNs-token delete whose sibling arm logged.
///
/// Deliberately above `Unknown + let-_` (0.50). An unrecognised call chain is
/// the common case in a codebase with its own wrappers, and gating on it would
/// reproduce the unranked list this score exists to replace.
pub const GATING_SCORE: f64 = 0.55;

/// Is this `else` a bare `return` of a failure sentinel: a null pointer
/// (`ptr::null_mut()`, `ptr::null()`), a literal, or a constant
/// (`FAB_ERR_NULL_ARGUMENT`)?
/// A read that lists or looks up a path and changes nothing: `read_dir`,
/// `metadata`, `symlink_metadata`, as a fn (`std::fs::read_dir(d)`) or a
/// method (`dir.read_dir()`).
fn is_listing_read(e: &syn::Expr) -> bool {
    const LISTING: &[&str] = &["read_dir", "metadata", "symlink_metadata"];
    match peel_grouping(e) {
        syn::Expr::Call(c) => matches!(peel_grouping(&c.func), syn::Expr::Path(p)
            if p.path.segments.last().is_some_and(|s| LISTING.contains(&s.ident.to_string().as_str()))),
        syn::Expr::MethodCall(m) => LISTING.contains(&m.method.to_string().as_str()),
        _ => false,
    }
}

/// An open of a path: a fn or method named `open` (`File::open(p)`,
/// `CFile::open(p, "r")`, `opts.open(p)`).
fn is_open(e: &syn::Expr) -> bool {
    match peel_grouping(e) {
        syn::Expr::Call(c) => matches!(peel_grouping(&c.func), syn::Expr::Path(p)
            if p.path.segments.last().is_some_and(|s| s.ident == "open")),
        syn::Expr::MethodCall(m) => m.method == "open",
        _ => false,
    }
}

/// Is `els` a `return` of a defined answer rather than of a failure:
/// `Ok(false)`, `Ok(0)`, `Ok(None)`, `None`, or `false`?
fn returns_an_answer(els: &syn::Expr) -> bool {
    fn answer(e: &syn::Expr) -> bool {
        match peel_grouping(e) {
            syn::Expr::Lit(l) => matches!(l.lit, syn::Lit::Bool(_) | syn::Lit::Int(_)),
            syn::Expr::Path(p) => p.path.is_ident("None"),
            _ => false,
        }
    }
    let ret = match peel_grouping(els) {
        syn::Expr::Block(b) => match b.block.stmts.as_slice() {
            [syn::Stmt::Expr(syn::Expr::Return(r), _)] => r.expr.as_deref(),
            _ => None,
        },
        syn::Expr::Return(r) => r.expr.as_deref(),
        _ => None,
    };
    match ret.map(peel_grouping) {
        Some(syn::Expr::Call(c)) => {
            c.args.len() == 1
                && matches!(peel_grouping(&c.func), syn::Expr::Path(p) if p.path.is_ident("Ok"))
                && answer(&c.args[0])
        }
        Some(e) => answer(e),
        None => false,
    }
}

/// Does a fn's name say the read it does may find nothing: `try_…`,
/// `…cached…`, `maybe_…`, `…if_present`, `…if_exists`, `optional…`?
fn names_an_optional_read(name: &str) -> bool {
    let words: Vec<String> = name.split('_').map(str::to_lowercase).collect();
    words.iter().any(|w| {
        matches!(
            w.as_str(),
            "try" | "cached" | "cache" | "maybe" | "optional"
        )
    }) || name.ends_with("if_present")
        || name.ends_with("if_exists")
}

/// A removal of a path: `remove_file`, `remove_dir`, `remove_dir_all`, as a
/// fn or a method.
fn is_removal(e: &syn::Expr) -> bool {
    const REMOVAL: &[&str] = &["remove_file", "remove_dir", "remove_dir_all"];
    match peel_grouping(e) {
        syn::Expr::Call(c) => matches!(peel_grouping(&c.func), syn::Expr::Path(p)
            if p.path.segments.last().is_some_and(|s| REMOVAL.contains(&s.ident.to_string().as_str()))),
        syn::Expr::MethodCall(m) => REMOVAL.contains(&m.method.to_string().as_str()),
        _ => false,
    }
}

/// Does `b` end by returning an `Err`: `return Err(…);`, an `Err(…)` tail,
/// or `bail!`?
fn block_returns_err(b: &syn::Block) -> bool {
    match b.stmts.last() {
        Some(syn::Stmt::Expr(tail, None)) => arm_yields_err(tail),
        Some(syn::Stmt::Expr(tail @ syn::Expr::Return(_), Some(_))) => arm_yields_err(tail),
        Some(syn::Stmt::Macro(m)) => m
            .mac
            .path
            .segments
            .last()
            .is_some_and(|s| s.ident == "bail"),
        _ => false,
    }
}

/// The tree's fns that are called only as statements of blocks that return
/// an `Err` (`unlink(&tmp); return Err(msg);`) or of an error handler that
/// passes its error on (`|e| { unlink(&tmp); e }`): cleanup helpers, whose
/// discarded removals are part of the error path (#67).
fn cleanup_helpers(files: &[crate::parse::ParsedFile]) -> HashSet<String> {
    struct V {
        total: std::collections::HashMap<String, usize>,
        in_err: std::collections::HashMap<String, usize>,
        /// Inside a closure that hands back the error it was given.
        error_closure: usize,
        /// The tree's own names a path may start with: modules, packages.
        roots: HashSet<String>,
    }
    /// The bare name a path calls, unless the path is written through
    /// another crate (`libc::unlink`), which can never reach the tree's
    /// own `unlink` (FIELD_REPORTS 2026-12-09 #74).
    fn own_name(p: &syn::Path, roots: &HashSet<String>) -> Option<String> {
        let last = p.segments.last()?.ident.to_string();
        if p.segments.len() > 1 {
            let first = p.segments[0].ident.to_string();
            let outside = !matches!(first.as_str(), "crate" | "self" | "super" | "Self")
                && first.starts_with(|c: char| c.is_ascii_lowercase())
                && !roots.contains(&first);
            if outside {
                return None;
            }
        }
        Some(last)
    }
    /// `|e: String, …| { …; e }`: a closure whose tail is a parameter named
    /// as an error, an error handler that passes the failure on.
    fn passes_its_error(c: &syn::ExprClosure) -> bool {
        let tail = match peel_grouping(&c.body) {
            syn::Expr::Block(b) => match b.block.stmts.last() {
                Some(syn::Stmt::Expr(e, None)) => e,
                _ => return false,
            },
            e => e,
        };
        let syn::Expr::Path(p) = peel_grouping(tail) else {
            return false;
        };
        let Some(name) = p.path.get_ident().map(|i| i.to_string()) else {
            return false;
        };
        let erring = name == "e" || name.contains("err");
        erring
            && c.inputs.iter().any(|i| {
                let pat = match i {
                    syn::Pat::Type(t) => &*t.pat,
                    other => other,
                };
                matches!(pat, syn::Pat::Ident(id) if id.ident == name)
            })
    }
    fn callee(e: &syn::Expr, roots: &HashSet<String>) -> Option<String> {
        match peel_grouping(e) {
            syn::Expr::Call(c) => match peel_grouping(&c.func) {
                syn::Expr::Path(p) => own_name(&p.path, roots),
                _ => None,
            },
            _ => None,
        }
    }
    impl<'ast> Visit<'ast> for V {
        fn visit_block(&mut self, b: &'ast syn::Block) {
            if self.error_closure > 0 || block_returns_err(b) {
                for st in &b.stmts {
                    if let syn::Stmt::Expr(e, Some(_)) = st {
                        if let Some(name) = callee(e, &self.roots) {
                            *self.in_err.entry(name).or_default() += 1;
                        }
                    }
                }
            } else {
                // `remove_any(&dir); DirBuilder::new().create(&dir).map_err(…)?;`
                // clears the way for a create or rename whose own failure is
                // propagated: a removal that failed is still reported, by the
                // next step (FIELD_REPORTS 2026-12-09 #76). Also when the
                // removal sits in an `if` with no `else` just before it, and
                // past `let`s that only name the next step's paths.
                for (i, st) in b.stmts.iter().enumerate() {
                    let cleared = b.stmts[i + 1..]
                        .iter()
                        .find(|n| !matches!(n, syn::Stmt::Local(_)) || recreates_or_fails(n))
                        .is_some_and(recreates_or_fails);
                    if !cleared {
                        continue;
                    }
                    let calls: Vec<&syn::Expr> = match st {
                        syn::Stmt::Expr(syn::Expr::If(x), _) if x.else_branch.is_none() => x
                            .then_branch
                            .stmts
                            .iter()
                            .filter_map(|s| match s {
                                syn::Stmt::Expr(e, Some(_)) => Some(e),
                                _ => None,
                            })
                            .collect(),
                        syn::Stmt::Expr(e, Some(_)) => vec![e],
                        _ => Vec::new(),
                    };
                    for e in calls {
                        if let Some(name) = callee(e, &self.roots) {
                            *self.in_err.entry(name).or_default() += 1;
                        }
                    }
                }
            }
            visit::visit_block(self, b);
        }
        fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
            if let syn::Expr::Path(p) = peel_grouping(&c.func) {
                if let Some(name) = own_name(&p.path, &self.roots) {
                    *self.total.entry(name).or_default() += 1;
                }
            }
            visit::visit_expr_call(self, c);
        }
        fn visit_expr_loop(&mut self, l: &'ast syn::ExprLoop) {
            // `loop { match op() { Ok(v) => break v, Err(BadGpg) => {
            // import_keys()?; remove_any(&repodata); } Err(e) => return
            // Err(e) } }`: an `Err` arm that falls through retries the
            // operation, whose own failure is what the loop reports; a
            // removal there clears the way for the retry (#82).
            for st in &l.body.stmts {
                let syn::Stmt::Expr(syn::Expr::Match(m), _) = st else {
                    continue;
                };
                for arm in &m.arms {
                    let syn::Expr::Block(b) = peel_grouping(&arm.body) else {
                        continue;
                    };
                    if !pat_is_variant(crate::ast::arm_pat(arm), "Err") || block_diverges(&b.block)
                    {
                        continue;
                    }
                    for st in &b.block.stmts {
                        if let syn::Stmt::Expr(e, Some(_)) = st {
                            if let Some(name) = callee(e, &self.roots) {
                                *self.in_err.entry(name).or_default() += 1;
                            }
                        }
                    }
                }
            }
            visit::visit_expr_loop(self, l);
        }
        fn visit_expr_closure(&mut self, c: &'ast syn::ExprClosure) {
            let erring = passes_its_error(c);
            self.error_closure += usize::from(erring);
            visit::visit_expr_closure(self, c);
            self.error_closure -= usize::from(erring);
        }
        fn visit_expr_path(&mut self, p: &'ast syn::ExprPath) {
            // A fn passed by name may run anywhere.
            if let Some(name) = own_name(&p.path, &self.roots) {
                *self.total.entry(name).or_default() += 1;
            }
            visit::visit_expr_path(self, p);
        }
    }
    let mut v = V {
        total: Default::default(),
        in_err: Default::default(),
        error_closure: 0,
        roots: tree_roots(files),
    };
    for f in files {
        v.visit_file(&f.ast);
    }
    v.in_err
        .into_iter()
        .filter(|(name, n)| {
            // A call `unlink(&tmp)` counts once as a call and once as the
            // path `unlink`: called only from error paths when the totals
            // are twice the error-path count.
            v.total.get(name) == Some(&(2 * n))
        })
        .map(|(name, _)| name)
        .collect()
}

/// The names a path written in the tree may start with and still mean the
/// tree's own item: every module (file-derived or inline `mod`), every
/// package name, hyphens as underscores. A first segment outside this set,
/// such as `libc` or `std`, is another crate.
fn tree_roots(files: &[crate::parse::ParsedFile]) -> HashSet<String> {
    struct Mods<'r>(&'r mut HashSet<String>);
    impl<'ast> Visit<'ast> for Mods<'_> {
        fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
            self.0.insert(m.ident.to_string());
            visit::visit_item_mod(self, m);
        }
    }
    let mut roots = HashSet::new();
    for f in files {
        roots.extend(f.module.split("::").map(|s| s.replace('-', "_")));
        if let Some(p) = crate::parse::crate_name_of(&f.path) {
            roots.insert(p.replace('-', "_"));
        }
        Mods(&mut roots).visit_file(&f.ast);
    }
    roots
}

/// A statement that creates or renames a path and propagates its failure
/// with `?`: `fs::rename(a, b).map_err(…)?;`, `DirBuilder::new().create(d)?;`.
fn recreates_or_fails(st: &syn::Stmt) -> bool {
    const CREATES: &[&str] = &[
        "create",
        "create_dir",
        "create_dir_all",
        "create_new",
        "rename",
        "write",
        "copy",
        "symlink",
        "hard_link",
        "persist",
    ];
    #[derive(Default)]
    struct V {
        tried: bool,
        creates: bool,
    }
    impl<'ast> Visit<'ast> for V {
        fn visit_expr_try(&mut self, t: &'ast syn::ExprTry) {
            self.tried = true;
            visit::visit_expr_try(self, t);
        }
        fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
            self.creates |= CREATES.contains(&m.method.to_string().as_str());
            visit::visit_expr_method_call(self, m);
        }
        fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
            if let syn::Expr::Path(p) = peel_grouping(&c.func) {
                self.creates |= p
                    .path
                    .segments
                    .last()
                    .is_some_and(|s| CREATES.contains(&s.ident.to_string().as_str()));
            }
            visit::visit_expr_call(self, c);
        }
        fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
    }
    let mut v = V::default();
    match st {
        syn::Stmt::Expr(e, _) => v.visit_expr(e),
        syn::Stmt::Local(l) => v.visit_local(l),
        _ => return false,
    }
    v.tried && v.creates
}

/// `read_dir(d)`, or it under `.map(…)` calls only: the `Err` of the listing
/// is still the one the chain carries.
fn lists_through_maps(e: &syn::Expr) -> bool {
    match peel_grouping(e) {
        syn::Expr::MethodCall(m) if m.method == "map" => lists_through_maps(&m.receiver),
        other => is_listing_read(other),
    }
}

/// Is `els` a `return` of an empty answer: `return;`, `return Ok(())`, or
/// `return` of (an `Ok` of) `Vec::new()`, `vec![]`, `String::new()`,
/// `Default::default()` or another empty constructor?
fn returns_empty(els: &syn::Expr) -> bool {
    fn empty(e: &syn::Expr) -> bool {
        match peel_grouping(e) {
            syn::Expr::Tuple(t) => t.elems.is_empty(),
            syn::Expr::Macro(m) => {
                m.mac.path.segments.last().is_some_and(|s| s.ident == "vec")
                    && m.mac.tokens.is_empty()
            }
            syn::Expr::Call(c) if c.args.is_empty() => {
                matches!(peel_grouping(&c.func), syn::Expr::Path(p)
                if p.path.segments.last().is_some_and(|s| s.ident == "new" || s.ident == "default"))
            }
            syn::Expr::Call(c) if c.args.len() == 1 => {
                matches!(peel_grouping(&c.func), syn::Expr::Path(p) if p.path.is_ident("Ok"))
                    && empty(&c.args[0])
            }
            _ => false,
        }
    }
    let ret = match peel_grouping(els) {
        syn::Expr::Block(b) => match b.block.stmts.as_slice() {
            [syn::Stmt::Expr(syn::Expr::Return(r), _)] => r,
            _ => return false,
        },
        syn::Expr::Return(r) => r,
        _ => return false,
    };
    ret.expr.as_deref().is_none_or(empty)
}

/// `continue`, alone or as the one statement of a block.
fn is_bare_continue(els: &syn::Expr) -> bool {
    match peel_grouping(els) {
        syn::Expr::Continue(_) => true,
        syn::Expr::Block(b) => match b.block.stmts.as_slice() {
            [syn::Stmt::Expr(e, _)] => is_bare_continue(e),
            _ => false,
        },
        _ => false,
    }
}

fn returns_a_sentinel(els: &syn::Expr) -> bool {
    let syn::Expr::Block(b) = els else {
        return false;
    };
    let ret = match b.block.stmts.as_slice() {
        [syn::Stmt::Expr(syn::Expr::Return(r), _)] => r,
        _ => return false,
    };
    let Some(value) = ret.expr.as_deref().map(peel_grouping) else {
        return false;
    };
    is_sentinel(value)
}

/// A failure sentinel: a literal, a null pointer, or a SCREAMING constant.
fn is_sentinel(e: &syn::Expr) -> bool {
    fn sentinel(e: &syn::Expr) -> bool {
        match peel_grouping(e) {
            syn::Expr::Lit(_) => true,
            syn::Expr::Unary(u) => sentinel(&u.expr),
            syn::Expr::Cast(c) => sentinel(&c.expr),
            syn::Expr::Call(c) if c.args.is_empty() => matches!(peel_grouping(&c.func),
                syn::Expr::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "null_mut" || s.ident == "null")),
            syn::Expr::Path(p) => p.path.segments.last().is_some_and(|s| {
                let n = s.ident.to_string();
                n.chars().any(|c| c.is_ascii_uppercase())
                    && n.chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            }),
            _ => false,
        }
    }
    sentinel(e)
}

/// A match arm whose value is a failure sentinel: `0`, `{ -1 }`,
/// `return ptr::null_mut()`.
fn arm_is_sentinel(body: &syn::Expr) -> bool {
    match peel_grouping(body) {
        syn::Expr::Block(b) => match b.block.stmts.as_slice() {
            [syn::Stmt::Expr(e, _)] => arm_is_sentinel(e),
            _ => false,
        },
        syn::Expr::Return(r) => r.expr.as_deref().is_some_and(is_sentinel),
        e => is_sentinel(e),
    }
}

/// The span of an `.ok()` passed on as is, or through `.as_deref()` /
/// `.as_ref()`: `read(p).ok()`, `read(p).ok().as_deref()`.
fn ok_passed_as_is(a: &syn::Expr) -> Option<(usize, usize)> {
    match peel_grouping(a) {
        syn::Expr::MethodCall(m) if m.method == "ok" && m.args.is_empty() => {
            let s = m.method.span().start();
            Some((s.line, s.column))
        }
        syn::Expr::MethodCall(m)
            if (m.method == "as_deref" || m.method == "as_ref") && m.args.is_empty() =>
        {
            ok_passed_as_is(&m.receiver)
        }
        _ => None,
    }
}

/// Workspace fn name → the argument positions that every declaration of
/// that name types `Option<…>` (receivers not counted).
fn option_args(
    files: &[crate::parse::ParsedFile],
) -> std::collections::HashMap<String, Vec<usize>> {
    struct V(std::collections::HashMap<String, Vec<usize>>);
    impl<'ast> Visit<'ast> for V {
        fn visit_signature(&mut self, sig: &'ast syn::Signature) {
            let positions: Vec<usize> = sig
                .inputs
                .iter()
                .filter(|a| matches!(a, syn::FnArg::Typed(_)))
                .enumerate()
                .filter(|(_, a)| match a {
                    syn::FnArg::Typed(t) => matches!(&*t.ty, syn::Type::Path(p)
                        if p.path.segments.last().is_some_and(|s| s.ident == "Option")),
                    syn::FnArg::Receiver(_) => false,
                })
                .map(|(i, _)| i)
                .collect();
            self.0
                .entry(sig.ident.to_string())
                .and_modify(|seen| seen.retain(|i| positions.contains(i)))
                .or_insert(positions);
        }
    }
    let mut v = V(Default::default());
    for f in files {
        v.visit_file(&f.ast);
    }
    v.0.retain(|_, p| !p.is_empty());
    v.0
}

/// Source lines of each `fn drop` in an `impl Drop for …`.
fn drop_bodies(file: &syn::File) -> Vec<(usize, usize)> {
    struct V(Vec<(usize, usize)>);
    impl<'ast> Visit<'ast> for V {
        fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
            let is_drop = i
                .trait_
                .as_ref()
                .is_some_and(|(p, _)| p.segments.last().is_some_and(|s| s.ident == "Drop"));
            if is_drop {
                for it in &i.items {
                    if let syn::ImplItem::Fn(f) = it {
                        if f.sig.ident == "drop" {
                            let sp = syn::spanned::Spanned::span(f);
                            self.0.push((sp.start().line, sp.end().line));
                        }
                    }
                }
            }
            visit::visit_item_impl(self, i);
        }
    }
    let mut v = V(Vec::new());
    v.visit_file(file);
    v.0
}

/// The `.ok()` whose `Option` a fallback consumes, looking down the chain
/// through the combinators that keep it an `Option`:
/// `read(p).ok().and_then(|d| d.parse().ok())` → the outer `.ok()`.
fn ok_feeding_fallback(e: &syn::Expr) -> Option<&syn::ExprMethodCall> {
    let syn::Expr::MethodCall(m) = peel_grouping(e) else {
        return None;
    };
    match m.method.to_string().as_str() {
        "ok" if m.args.is_empty() => Some(m),
        "and_then" | "map" | "filter" | "or" | "or_else" | "flatten" | "as_deref" | "zip"
        | "xor" | "inspect" | "copied" | "cloned" => ok_feeding_fallback(&m.receiver),
        _ => None,
    }
}

/// Source lines of the tail expression of the fns whose doc states what
/// they answer when the first source fails: "else", "otherwise", "falls
/// back", "fallback", "defaults to". The tail only: the doc describes the
/// fn's answer, so a fallback deep in a long body is not what it states (an
/// 88-line fn whose doc says "else" of something else). BEST-EFFORT: it
/// reads the prose, not its meaning.
/// One fn body's line range, and the locals whose `Err` it looks at with the
/// line of the first look. See [`inspected_results`].
type FnLooks = (usize, usize, Vec<(String, usize)>);

/// Per fn body, the locals whose `Err` the body looks at: `r.is_err()`,
/// `r.as_ref().err()`, `r.as_ref().is_err()`, `if let Err(..) = &r`, `match
/// &r { Err(..) => … }`, with the line of the first look. A later fallback
/// unwrap of the same local drops nothing the fn has not already seen
/// (FIELD_REPORTS 2026-12-12 #99).
fn inspected_results(file: &syn::File) -> Vec<FnLooks> {
    /// The local a `&r` / `r.as_ref()` / `r` expression reads, if any.
    fn local_of(e: &syn::Expr) -> Option<String> {
        match peel_grouping(e) {
            syn::Expr::Reference(r) => local_of(&r.expr),
            syn::Expr::MethodCall(m) if m.method == "as_ref" && m.args.is_empty() => {
                local_of(&m.receiver)
            }
            syn::Expr::Path(p) => p.path.get_ident().map(ToString::to_string),
            _ => None,
        }
    }
    fn names_err(p: &syn::Pat) -> bool {
        match p {
            syn::Pat::TupleStruct(t) => t.path.segments.last().is_some_and(|s| s.ident == "Err"),
            syn::Pat::Or(o) => o.cases.iter().any(names_err),
            syn::Pat::Reference(r) => names_err(&r.pat),
            syn::Pat::Paren(p) => names_err(&p.pat),
            syn::Pat::Guard(g) => names_err(&g.pat),
            _ => false,
        }
    }
    fn by_ref(e: &syn::Expr) -> bool {
        matches!(peel_grouping(e), syn::Expr::Reference(_))
            || matches!(peel_grouping(e), syn::Expr::MethodCall(m) if m.method == "as_ref")
    }
    /// The looks, and the parameters of the closures around the visit: a
    /// closure's own `r` is not the fn's `r` (`.filter(|r| r.is_err())` and
    /// `.map(|r| r.unwrap_or_default())` are two bindings), while a closure
    /// reading an outer local (`or_else(|| roots.as_ref().err())`) still
    /// looks at it.
    #[derive(Default)]
    struct Looks(Vec<(String, usize)>, Vec<Vec<String>>);
    impl Looks {
        fn note(&mut self, name: String, line: usize) {
            if self.1.iter().any(|ps| ps.contains(&name)) {
                return;
            }
            if !self.0.iter().any(|(n, _)| *n == name) {
                self.0.push((name, line));
            }
        }
    }
    impl<'ast> Visit<'ast> for Looks {
        fn visit_expr_closure(&mut self, c: &'ast syn::ExprClosure) {
            let mut params = std::collections::BTreeSet::new();
            for p in &c.inputs {
                crate::callers::pat_idents(p, &mut params);
            }
            self.1.push(params.into_iter().collect());
            visit::visit_expr_closure(self, c);
            self.1.pop();
        }
        fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
            let method = m.method.to_string();
            let looks = (method == "is_err" && m.args.is_empty())
                || (method == "err"
                    && m.args.is_empty()
                    && matches!(peel_grouping(&m.receiver), syn::Expr::MethodCall(r) if r.method == "as_ref"));
            if looks {
                if let Some(n) = local_of(&m.receiver) {
                    self.note(n, line_of(&m.method));
                }
            }
            visit::visit_expr_method_call(self, m);
        }
        fn visit_expr_let(&mut self, l: &'ast syn::ExprLet) {
            if names_err(&l.pat) && by_ref(&l.expr) {
                if let Some(n) = local_of(&l.expr) {
                    self.note(n, line_of_span(l.let_token.span));
                }
            }
            visit::visit_expr_let(self, l);
        }
        fn visit_expr_match(&mut self, m: &'ast syn::ExprMatch) {
            if by_ref(&m.expr) && m.arms.iter().any(|a| names_err(crate::ast::arm_pat(a))) {
                if let Some(n) = local_of(&m.expr) {
                    self.note(n, line_of_span(m.match_token.span));
                }
            }
            visit::visit_expr_match(self, m);
        }
    }
    struct V(Vec<FnLooks>);
    impl V {
        fn take(&mut self, body: &syn::Block) {
            let mut l = Looks::default();
            l.visit_block(body);
            if !l.0.is_empty() {
                let span = syn::spanned::Spanned::span(body);
                self.0.push((span.start().line, span.end().line, l.0));
            }
        }
    }
    impl<'ast> Visit<'ast> for V {
        fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
            self.take(&f.block);
            visit::visit_item_fn(self, f);
        }
        fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
            self.take(&f.block);
            visit::visit_impl_item_fn(self, f);
        }
    }
    let mut v = V(Vec::new());
    v.visit_file(file);
    v.0
}

/// The method calls a fn returns as its value: the body's tail expression,
/// or the operand of a `return`, by method span. A `.map_err(|_| …)` there
/// hands the failure to the caller (FIELD_REPORTS 2026-12-12 #100).
fn returned_calls(file: &syn::File) -> HashSet<(usize, usize)> {
    fn mark(e: &syn::Expr, out: &mut HashSet<(usize, usize)>) {
        if let syn::Expr::MethodCall(m) = peel_grouping(e) {
            let s = m.method.span().start();
            out.insert((s.line, s.column));
        }
    }
    struct V(HashSet<(usize, usize)>);
    impl V {
        fn take(&mut self, body: &syn::Block) {
            if let Some(syn::Stmt::Expr(tail, None)) = body.stmts.last() {
                mark(tail, &mut self.0);
            }
        }
    }
    impl<'ast> Visit<'ast> for V {
        fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
            self.take(&f.block);
            visit::visit_item_fn(self, f);
        }
        fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
            self.take(&f.block);
            visit::visit_impl_item_fn(self, f);
        }
        fn visit_trait_item_fn(&mut self, f: &'ast syn::TraitItemFn) {
            if let Some(b) = &f.default {
                self.take(b);
            }
            visit::visit_trait_item_fn(self, f);
        }
        // A closure's `return` is the closure's.
        fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}
        fn visit_expr_return(&mut self, r: &'ast syn::ExprReturn) {
            if let Some(e) = &r.expr {
                mark(e, &mut self.0);
            }
            visit::visit_expr_return(self, r);
        }
    }
    let mut v = V(HashSet::new());
    v.visit_file(file);
    v.0
}

fn documented_fallback_fns(file: &syn::File) -> Vec<(usize, usize)> {
    fn states_fallback(attrs: &[syn::Attribute]) -> bool {
        let doc = crate::ast::doc_lines(attrs).join(" ").to_lowercase();
        let words: Vec<&str> = doc
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        words
            .iter()
            .any(|w| matches!(*w, "else" | "otherwise" | "fallback"))
            || words.windows(2).any(|p| {
                matches!(
                    (p[0], p[1]),
                    ("falls" | "fall" | "falling", "back") | ("defaults", "to")
                )
            })
    }
    struct V(Vec<(usize, usize)>);
    impl V {
        fn take(&mut self, attrs: &[syn::Attribute], body: &syn::Block) {
            if !states_fallback(attrs) {
                return;
            }
            if let Some(syn::Stmt::Expr(tail, None)) = body.stmts.last() {
                let span = syn::spanned::Spanned::span(tail);
                self.0.push((span.start().line, span.end().line));
            }
        }
    }
    impl<'ast> Visit<'ast> for V {
        fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
            self.take(&f.attrs, &f.block);
            visit::visit_item_fn(self, f);
        }
        fn visit_impl_item_fn(&mut self, f: &'ast syn::ImplItemFn) {
            self.take(&f.attrs, &f.block);
            visit::visit_impl_item_fn(self, f);
        }
        fn visit_trait_item_fn(&mut self, f: &'ast syn::TraitItemFn) {
            if let Some(b) = &f.default {
                self.take(&f.attrs, b);
            }
            visit::visit_trait_item_fn(self, f);
        }
    }
    let mut v = V(Vec::new());
    v.visit_file(file);
    v.0
}

/// `let x: T = …` or `let x = …`: the ident pattern under a type ascription.
fn peel_pat_type(p: &syn::Pat) -> &syn::Pat {
    match p {
        syn::Pat::Type(t) => &t.pat,
        other => other,
    }
}

/// `stdout()`, `std::io::stderr().lock()`: a terminal handle and nothing else.
fn is_terminal_handle(e: &syn::Expr) -> bool {
    match peel_grouping(e) {
        syn::Expr::MethodCall(m) if m.method == "lock" && m.args.is_empty() => {
            is_terminal_handle(&m.receiver)
        }
        syn::Expr::Call(c) if c.args.is_empty() => matches!(peel_grouping(&c.func),
            syn::Expr::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "stdout" || s.ident == "stderr")),
        _ => false,
    }
}

impl SwallowVisitor<'_> {
    /// The locals of the current fn bound to a terminal handle.
    fn terminal_handles(&self) -> HashSet<String> {
        let f = self.scope.fn_stack.last().cloned().unwrap_or_default();
        self.terminal_locals
            .iter()
            .filter(|(g, _)| *g == f)
            .map(|(_, n)| n.clone())
            .collect()
    }
}

/// A write to the terminal and nothing else: the expression calls
/// `stdout()`/`stderr()`, or writes through a local bound to one, and
/// otherwise only locks, writes and flushes
/// (`stdout().lock().write_all(m).and_then(|()| out.flush())`).
fn is_terminal_write(init: &syn::Expr, handles: &HashSet<String>) -> bool {
    struct V<'h> {
        terminal: bool,
        other: bool,
        handles: &'h HashSet<String>,
    }
    impl<'ast> Visit<'ast> for V<'_> {
        fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
            match peel_grouping(&c.func) {
                syn::Expr::Path(p)
                    if p.path
                        .segments
                        .last()
                        .is_some_and(|s| s.ident == "stdout" || s.ident == "stderr") =>
                {
                    self.terminal = true
                }
                _ => self.other = true,
            }
            visit::visit_expr_call(self, c);
        }
        fn visit_expr_method_call(&mut self, m: &'ast syn::ExprMethodCall) {
            const TERMINAL: &[&str] = &[
                "lock",
                "write_all",
                "write",
                "write_fmt",
                "flush",
                "and_then",
                "as_bytes",
                "as_str",
                "as_ref",
            ];
            if !TERMINAL.contains(&m.method.to_string().as_str()) {
                self.other = true;
            }
            if let syn::Expr::Path(p) = peel_grouping(&m.receiver) {
                if p.path
                    .get_ident()
                    .is_some_and(|i| self.handles.contains(&i.to_string()))
                {
                    self.terminal = true;
                }
            }
            visit::visit_expr_method_call(self, m);
        }
    }
    let mut v = V {
        terminal: false,
        other: false,
        handles,
    };
    v.visit_expr(init);
    v.terminal && !v.other
}

/// Does a hit survive the `--include-*` filters for its benign family?
///
/// One policy, read twice — by the waiver retain (which must agree with it, or
/// a waiver's hit count stops meaning "suppressed something audit would have
/// gated on") and by the row retain. It was two copies of the same match, which
/// is the shape `near-clones` reports and the shape where one side gets a new
/// family and the other does not.
fn benign_kept(benign: Option<&str>, opts: SwallowOpts) -> bool {
    match benign {
        Some("infallible-write") => opts.include_infallible,
        Some("logged-fallback")
        | Some("combinator-ok")
        | Some("propagated")
        | Some("option-default")
        | Some("fallthrough-is-handler")
        | Some("error-used")
        | Some("diverges")
        | Some("handled-else")
        | Some("returns-sentinel")
        | Some("converts-to-err")
        | Some("unlisted-skip")
        | Some("error-path-cleanup")
        | Some("cache-miss")
        | Some("drop-cleanup")
        | Some("unlinked-temp")
        | Some("passed-as-absent")
        | Some("documented-fallback")
        | Some("inspected-before")
        | Some("terminal-write") => opts.include_logged,
        _ => true,
    }
}

/// Which families of swallow site to report.
#[derive(Clone, Copy)]
pub struct SwallowOpts {
    /// `.unwrap_or(…)` with any argument. Noisy; off by default.
    pub include_unwrap_or: bool,
    /// `let _ = write!(buf, …)` into an in-memory buffer.
    pub include_infallible: bool,
    /// `.unwrap_or_else(|| { log!(…); default })` — failure already observable.
    pub include_logged: bool,
    /// Drop rows scoring below this. 0.0 keeps everything.
    ///
    /// This check ranks its own rows and gates on the top tier, and was the
    /// only ranked check in the tool with no way to ask for that tier: the
    /// sibling drift checks all take `--min-score`, and the answer here was
    /// "read all 665 rows, or pipe them through `awk`".
    pub min_score: f64,
}

impl Default for SwallowOpts {
    /// The bare `error-swallows` command keeps every family: the dedicated
    /// command is where someone goes to see everything. `audit` opts out of
    /// the benign families, since it is read for defects.
    fn default() -> Self {
        SwallowOpts {
            include_unwrap_or: false,
            include_infallible: true,
            include_logged: true,
            min_score: 0.0,
        }
    }
}

pub fn run(ctx: &AnalysisCtx, opts: SwallowOpts) -> anyhow::Result<usize> {
    Ok(run_counted(ctx, opts)?.total)
}

/// As [`run`], but also reporting how many rows clear [`GATING_SCORE`] — the
/// split `audit` gates on. Every row is still printed; the tier only decides
/// which ones hold the loop open.
pub fn run_counted(ctx: &AnalysisCtx, opts: SwallowOpts) -> anyhow::Result<Counts> {
    let mut counts = Counts::default();
    let include_unwrap_or = opts.include_unwrap_or;
    let files = ctx.files;
    let summary = ctx.summary;
    let mut all: Vec<Hit> = Vec::new();
    let nullary = nullary_fns(files);
    let diverging = diverging_fns(files);
    let pure = PureFns::build(files, ctx.sem);
    let cleanup = cleanup_helpers(files);
    let option_args = option_args(files);
    for f in files {
        let (option_params, reactive) = file_option_names(&f.ast);
        let nullary_locals = LocalBindings::of(&f.ast);
        let mut v = SwallowVisitor {
            include_unwrap_or,
            file: &display_path(&f.path),
            scope: ScopeTracker::new(f.module.as_str()).with_spans(ctx.spans),
            closure_tail: Vec::new(),
            propagated: HashSet::new(),
            options: OptionOracle {
                sigs: &ctx.sem.fn_sigs,
                nullary_fns: &nullary,
                nullary_locals,
                option_params,
            },
            reactive,
            diverging: &diverging,
            pure: &pure,
            uses: ctx.sem.uses_for(&f.path),
            err_blocks: Vec::new(),
            cleanup: &cleanup,
            drop_bodies: drop_bodies(&f.ast),
            option_args: &option_args,
            passed_absent: HashSet::new(),
            terminal_locals: HashSet::new(),
            made_temps: HashSet::new(),
            documented: documented_fallback_fns(&f.ast),
            fallback_oks: HashSet::new(),
            inspected: inspected_results(&f.ast),
            returned: returned_calls(&f.ast),
            hits: Vec::new(),
        };
        v.visit_file(&f.ast);
        all.extend(v.hits);
    }
    ctx.retain_changed(&mut all, |h| &h.file);
    // Keyed by swallow kind (`let-_`, `.ok`, …) so a waiver written for the
    // `let _ =` on a line doesn't also cover a `.unwrap_or_default()` on it.
    // The tier `audit` gates on is applied below — after this retain, because a
    // suppressed row must not be counted at all. Telling the ledger which side
    // of it each hit falls on is what makes `hits` mean "suppressed something
    // the audit battery would have gated on", which is what the column claims.
    let waived = ctx.retain_unsuppressed_tiered(
        "error-swallows",
        &mut all,
        |h| crate::suppress::Site::keyed(h.file.as_str(), h.line, h.kind),
        |h| benign_kept(h.benign, opts) && h.score() >= opts.min_score && h.score() >= GATING_SCORE,
    );
    let before = all.len();
    all.retain(|h| benign_kept(h.benign, opts));
    let benign_hidden = before - all.len();
    // Before the counts are taken: `--min-score` is a different question from
    // `--top`. A cap says "show me fewer of these"; a floor says "these are
    // not findings", so the summary must not go on counting them.
    let below_floor = if opts.min_score > 0.0 {
        let n = all.len();
        all.retain(|h| h.score() >= opts.min_score);
        n - all.len()
    } else {
        0
    };
    let benign_shown = all.iter().filter(|h| h.benign.is_some()).count();
    // Ranked, not alphabetical. This list runs to ~90 rows on a mid-size
    // workspace and converts at a few percent; sorted by kind, the one row that
    // was losing money sat at position 62, wedged between `db_clean` cleanup
    // noise, and the only way to find it was to read all 89 sites and their
    // surrounding source. Score first, then file/line so a given score is
    // stable to read and to diff.
    all.sort_by(|a, b| {
        b.score()
            .partial_cmp(&a.score())
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.kind.cmp(b.kind))
    });
    // Counts describe the whole result set; the cap only bounds what is
    // listed. Taken before truncating so `--top 5` still reports "42 sites".
    use std::collections::BTreeMap;
    let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
    for h in &all {
        *by_kind.entry(h.kind).or_insert(0) += 1;
    }
    let breakdown: Vec<String> = by_kind
        .iter()
        .map(|(k, n)| format!("{}={}", k, n))
        .collect();
    let top_tier = all.iter().filter(|h| h.score() >= GATING_SCORE).count();
    counts.total = all.len();
    counts.gating = top_tier;
    let total = all.len();
    if !summary {
        let today = crate::suppress::Date::today();
        for h in &all {
            row!(
                ctx.out,
                "kind" => h.kind,
                "score" => format!("{:.2}", h.score()),
                "effect" => h.effect.as_str(),
                "in_fn" => h.context.clone(),
                "at" => site(&h.file, h.line),
            );
            ctx.suggest("error-swallows", Some(h.kind), today, (&h.file, h.line));
        }
    }
    let substituting = all
        .iter()
        .filter(|h| h.substitutes && h.benign.is_none())
        .count();
    ctx.out.summary(&format!(
        "({} swallow site(s){}{}{}; {}; include_unwrap_or={}{}{}; explain: silent-fallbacks)",
        total,
        if top_tier > 0 {
            format!(
                ", {} at score >= {:.2} (discarded external effects — the tier \
                 `audit` gates on)",
                top_tier, GATING_SCORE
            )
        } else {
            String::new()
        },
        // Named because it is the term that moved a row above the gate, and a
        // reader comparing two `unknown`-effect rows has no other way to see
        // why one outranks the other.
        if substituting > 0 {
            format!(
                ", {} whose fallback substitutes another value rather than a default",
                substituting
            )
        } else {
            String::new()
        },
        if below_floor > 0 {
            format!("; {} below --min-score {:.2}", below_floor, opts.min_score)
        } else {
            String::new()
        },
        breakdown.join(", "),
        include_unwrap_or,
        ctx.waived_note(waived),
        if benign_hidden > 0 {
            format!(
                "; {} benign site(s) hidden (infallible writes / logged fallbacks / \
                 fallbacks built from the error — `--include-infallible` / \
                 `--include-logged` to restore)",
                benign_hidden
            )
        } else if benign_shown > 0 {
            // The converse matters just as much. This command shows every
            // family by default while `audit` drops the benign ones, so after
            // fixing a site the count here does not move and the fix reads as
            // ineffective. Say which rows are already accounted for.
            format!(
                "; {} of these are benign (Option defaults, propagated `?`, logged \
                 fallbacks, fallbacks built from the error, fallbacks that exit, \
                 failure sentinels an extern fn returns, fallbacks that are an `Err`, \
                 directories that cannot be listed, read as having no entries, temporaries removed on a path \
                 that returns the real error, retries or in `Drop`, unlinked `mkstemp` \
                 files, caches a `try_`/`cached` fn \
                 cannot open and answers without, reads handed on as absent to a fn \
                 taking an `Option`, fallbacks the fn's doc states, fallbacks of a \
                 result whose error the fn already read, terminal writes, \
                 infallible writes) and are \
                 hidden in `audit`",
                benign_shown
            )
        } else {
            String::new()
        }
    ));
    Ok(counts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn effect_of(expr_src: &str) -> Effect {
        let e: syn::Expr = syn::parse_str(expr_src).expect("parse");
        classify_effect(&e)
    }

    /// The distinction the ranking exists to draw. Both of these are a
    /// discarded `Result`; only one of them can lose a payment.
    #[test]
    fn effect_separates_external_mutation_from_local_decode() {
        assert_eq!(
            effect_of(
                r#"sqlx::query("DELETE FROM stripe_events WHERE id = $1").bind(id).execute(&mut *tx).await"#
            ),
            Effect::Mutation
        );
        assert_eq!(
            effect_of("std::fs::remove_dir_all(&self.dir)"),
            Effect::Mutation
        );
        assert_eq!(effect_of("client.send(&payload).await"), Effect::Mutation);

        assert_eq!(
            effect_of(r#"sqlx::query_scalar("SELECT 1").fetch_one(&db).await"#),
            Effect::Io
        );
        assert_eq!(effect_of("std::fs::read_to_string(path)"), Effect::Io);

        assert_eq!(
            effect_of("Uuid::from_slice(&scanned.snagpin_id)"),
            Effect::Decode
        );
        assert_eq!(effect_of("s.parse::<u32>()"), Effect::Decode);
        assert_eq!(effect_of("base64::decode(token)"), Effect::Decode);

        assert_eq!(
            effect_of("self.require_business(sponsor).await"),
            Effect::Unknown
        );
    }

    /// The regression this whole strong/weak split exists to prevent.
    ///
    /// Every one of these is idiomatic Rust over in-memory state, none is even
    /// fallible — `HashMap::insert` returns the previous value, `HashSet::insert`
    /// a bool, `Vec::remove` a `T` — and all four were scored as external
    /// mutations at 0.75–0.90 and *gated* `audit`, holding an agent loop open
    /// on correct code.
    #[test]
    fn in_memory_mutations_are_not_external_effects() {
        for src in [
            "self.map.insert(k, v)",
            "self.seen.insert(k)",
            "self.order.remove(0)",
            "self.rename(from, to)",
            "buf.write(bytes)",
            "list.update(i, v)",
        ] {
            assert_eq!(effect_of(src), Effect::Unknown, "{src}");
            assert!(
                hit("let-_", effect_of(src)).score() < GATING_SCORE,
                "{src} must not gate"
            );
        }
    }

    /// The other direction: an external mutation still has to be unmistakable,
    /// whether it is named by a strong verb or by a weak one in an `fs`/db
    /// context.
    #[test]
    fn external_mutations_still_classify_and_gate() {
        for src in [
            "std::fs::write(p, b)",
            "std::fs::rename(a, b)",
            "std::fs::remove_dir_all(&dir)",
            "f.write_all(bytes)",
            "f.flush()",
            "sqlx::query(\"DELETE FROM t\").bind(id).execute(&mut *tx).await",
            "self.db.insert(id, row)",
        ] {
            assert_eq!(effect_of(src), Effect::Mutation, "{src}");
            assert!(
                hit("let-_", effect_of(src)).score() >= GATING_SCORE,
                "{src} must gate"
            );
        }
    }

    /// A site the benign classifier already cleared must not lead the list.
    /// `let _ = write!(buf, …)` into a `String` scored 0.90 and outranked every
    /// real finding in the standalone view, while `audit` hid it entirely.
    #[test]
    fn benign_sites_sort_below_real_ones() {
        let benign = Hit {
            benign: Some("infallible-write"),
            ..hit("let-_", Effect::Mutation)
        };
        let real = hit(".unwrap_or_default", Effect::Io);
        assert!(benign.score() < real.score());
        assert!(benign.score() < GATING_SCORE, "a benign site must not gate");
    }

    /// In-process plumbing is not the outside world.
    ///
    /// All five gating rows on one real GUI codebase were this shape, and all
    /// five were false positives: a channel send whose result the next line
    /// matches on, a `Device::poll` that is a synchronous wait, and an
    /// `OpenOptions` builder whose `create(true)` flag read as an action.
    #[test]
    fn in_process_plumbing_is_not_external() {
        for src in [
            "tx.send(value)",
            "rx.recv()",
            "device.poll(Maintain::Wait)",
            "future.poll(cx)",
        ] {
            assert_eq!(effect_of(src), Effect::Unknown, "{src}");
            assert!(
                hit("let-_", effect_of(src)).score() < GATING_SCORE,
                "{src} must not gate"
            );
        }
    }

    /// A builder flag is an argument, not an action. `.create(true)` and
    /// `.append(true)` are how you *describe* an open, and reading them as two
    /// mutation verbs gated a fn whose whole job is to try to open a log file.
    #[test]
    fn builder_flags_are_not_actions() {
        assert_eq!(
            effect_of(r#"std::fs::OpenOptions::new().create(true).append(true).open(p)"#),
            Effect::Io,
            "the action in that chain is `open`, not `create`"
        );
        // A real write still takes bytes, and still counts.
        assert_eq!(effect_of("f.write(buf)"), Effect::Unknown);
        assert_eq!(effect_of("f.write_all(buf)"), Effect::Mutation);
    }

    /// A keyed `get` on something the process holds is a lookup: a lopdf
    /// `Dictionary`, a parsed `Document` (FIELD_REPORTS 2026-12-16 #107).
    /// Awaited, or on a receiver that leaves the process, it is still a
    /// request; so is a path call that names one.
    #[test]
    fn a_keyed_get_is_a_lookup_unless_it_leaves_the_process() {
        assert_ne!(
            effect_of("type0.get(b\"Subtype\").and_then(Object::as_name)"),
            Effect::Io
        );
        assert_ne!(
            effect_of("doc.get_object(holder).and_then(Object::as_dict)"),
            Effect::Io
        );
        // A request stays a request: `send` makes it a mutation, which gates
        // higher still; what matters is that it is never demoted to a lookup.
        for request in [
            "self.http.get(url).send().await",
            "client.get(url).send()",
            "ureq::get(url).call()",
            "self.http.get(url).await",
            "client.get(url)",
        ] {
            assert!(
                matches!(effect_of(request), Effect::Io | Effect::Mutation),
                "{request}: {:?}",
                effect_of(request)
            );
        }
    }

    /// A chain that both reads and writes has written. `query(...).execute()`
    /// must not read as a plain query because `query` came first.
    #[test]
    fn mutation_outranks_io_within_one_chain() {
        assert_eq!(
            effect_of(r#"sqlx::query("UPDATE t SET a = 1").execute(&db).await"#),
            Effect::Mutation
        );
    }

    /// The closure is what runs *because* the thing failed. Classifying by it
    /// would let the fallback's verbs stand in for the effect's.
    #[test]
    fn handler_closures_do_not_contribute_effect() {
        // `.unwrap_or_else(|| fs::remove_dir_all(p))` — the receiver decodes,
        // the handler mutates. Only the receiver is passed in, but guard the
        // visitor directly too.
        let e: syn::Expr =
            syn::parse_str("foo.map(|x| std::fs::remove_dir_all(x))").expect("parse");
        assert_eq!(classify_effect(&e), Effect::Unknown);
    }

    fn hit(kind: &'static str, effect: Effect) -> Hit {
        Hit {
            kind,
            file: "f.rs".into(),
            line: 1,
            context: "f".into(),
            benign: None,
            effect,
            substitutes: false,
            cause_only: false,
        }
    }

    /// A fallback that hands downstream code a *different value* rather than a
    /// default. Both swallows a 200-defect evaluation confirmed as real bugs
    /// were this shape and both scored below the gate.
    fn substituting_hit(kind: &'static str, effect: Effect) -> Hit {
        Hit {
            substitutes: true,
            cause_only: false,
            ..hit(kind, effect)
        }
    }

    fn call(src: &str) -> syn::ExprMethodCall {
        match syn::parse_str::<syn::Expr>(src).expect("parse") {
            syn::Expr::MethodCall(c) => c,
            other => panic!("not a method call: {:?}", other),
        }
    }

    /// The regression the substitution term exists for: uv PR #18176 replaced
    /// `.unwrap_or_else(|_| dist.install_path.clone())`, which quietly turned an
    /// absolute lockfile path into a relative one. It scored 0.35 — below the
    /// gate — so `audit` ranked its own true positive into the tail.
    #[test]
    fn a_substituting_fallback_on_an_unknown_call_gates() {
        let defect = substituting_hit(".unwrap_or_else", Effect::Unknown);
        assert!(
            defect.score() >= GATING_SCORE,
            "score {:.2} must gate",
            defect.score()
        );
        // …and the same site falling back to a default still must not, or the
        // term has promoted the whole family rather than one shape.
        assert!(hit(".unwrap_or_else", Effect::Unknown).score() < GATING_SCORE);
    }

    #[test]
    fn defaults_are_not_substitutions() {
        for src in [
            "x.unwrap_or_else(|_| String::new())",
            "x.unwrap_or_else(|_| Vec::new())",
            "x.unwrap_or_else(|_| Default::default())",
            "x.unwrap_or(0)",
            r#"x.unwrap_or("")"#,
            "x.unwrap_or_else(|_| None)",
            // A block whose tail is not an expression yields `()`.
            "x.unwrap_or_else(|_| { log(); })",
            // Built out of the error: the `divergence --handling` scale calls
            // this "inspects", one step more careful than a default. The
            // poisoned-lock recovery idiom is this shape.
            "x.unwrap_or_else(|e| e.into_inner())",
            "x.unwrap_or_else(|e| Recovered::from(e))",
        ] {
            assert!(
                !fallback_substitutes(".unwrap_or_else", &call(src))
                    && !fallback_substitutes(".unwrap_or", &call(src)),
                "{} is a default, not a substitution",
                src
            );
        }
    }

    #[test]
    fn values_from_elsewhere_are_substitutions() {
        for src in [
            "x.unwrap_or_else(|_| dist.install_path.clone())",
            "x.unwrap_or_else(|_| self.fallback_index())",
            "x.unwrap_or_else(|_| other[0])",
            "x.unwrap_or_else(|_| { warn(); previous.clone() })",
            // A closure that names its error and ignores it anyway.
            "x.unwrap_or_else(|e| cached.clone())",
        ] {
            assert!(
                fallback_substitutes(".unwrap_or_else", &call(src)),
                "{} substitutes a value",
                src
            );
        }
        assert!(fallback_substitutes(
            ".unwrap_or",
            &call("x.unwrap_or(cached)")
        ));
        // The kinds that produce no replacement value cannot substitute.
        assert!(!fallback_substitutes(".ok", &call("x.ok()")));
        assert!(!fallback_substitutes(
            ".unwrap_or_default",
            &call("x.unwrap_or_default()")
        ));
    }

    /// The row that was losing money must outrank the rows that were correct
    /// by design. This is the whole point of the score, stated as an ordering.
    #[test]
    fn discarded_mutation_outranks_deliberate_sanitization() {
        // `let _ = sqlx::query("DELETE …").execute(&db).await;`
        let webhook = hit("let-_", Effect::Mutation);
        // `Uuid::from_slice(b).map_err(|_| QrError::Malformed)?`
        let sanitize = hit(".map_err(|_|)", Effect::Decode);
        assert!(webhook.score() > sanitize.score());
        assert!(webhook.score() >= GATING_SCORE, "the defect must gate");
        assert!(
            sanitize.score() < GATING_SCORE,
            "collapsing crypto causes must not gate — it is correct and there \
             were 13 of them"
        );
    }

    /// `.map_err(|_|)` still propagates the failure, so it is the mildest
    /// swallow at equal effect. That is what put the sanitization family at the
    /// bottom without needing a special case for it.
    #[test]
    fn propagating_kinds_rank_below_vanishing_ones() {
        for e in [
            Effect::Mutation,
            Effect::Io,
            Effect::Decode,
            Effect::Unknown,
        ] {
            assert!(hit(".map_err(|_|)", e).score() < hit("let-_", e).score());
        }
    }

    /// An unrecognised call chain is the common case in a codebase with its own
    /// wrappers. Gating on it would rebuild the flat list.
    #[test]
    fn unknown_chains_do_not_gate() {
        assert!(hit("let-_", Effect::Unknown).score() < GATING_SCORE);
        assert!(hit(".unwrap_or_default", Effect::Unknown).score() < GATING_SCORE);
    }

    /// The kind scale measures *how completely the failure vanished*, and it
    /// used to contradict itself: `.unwrap_or_default` scored below `.ok`, so a
    /// value nothing can tell from a success ranked under an `Option` the caller
    /// can still branch on.
    ///
    /// This assertion used to live — inverted — inside `unknown_chains_do_not
    /// _gate`, where `Effect::Io` is not an unknown chain and never was. It cost
    /// a real bug: `ZoneServiceImpl::display_name` (`.ok`, io) gated at 0.55 and
    /// was fixed; its sibling `looks` (`.unwrap_or_default`, io) scored 0.50,
    /// did not gate, and stayed silent through the same outage.
    #[test]
    fn a_substituted_value_vanishes_more_completely_than_an_option() {
        for e in [
            Effect::Mutation,
            Effect::Io,
            Effect::Decode,
            Effect::Unknown,
        ] {
            assert!(
                hit(".unwrap_or_default", e).score() > hit(".ok", e).score(),
                "{e:?}: a substituted value outranks an Option"
            );
            assert!(
                hit("let-_", e).score() > hit(".unwrap_or_default", e).score(),
                "{e:?}: and a bare discard outranks both"
            );
        }
        // The pair that motivated it, on the same side of the gate at last.
        assert!(hit(".ok", Effect::Io).score() >= GATING_SCORE);
        assert!(hit(".unwrap_or_default", Effect::Io).score() >= GATING_SCORE);
    }
}
