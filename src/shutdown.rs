//! `shutdown` — a process that will not stop when it is asked to.
//!
//! Written for a defect found in production rather than in review: a gRPC
//! service ran `serve_with_shutdown`, caught SIGTERM, stopped accepting — and
//! then waited, for ninety seconds, until systemd sent SIGKILL. One of its
//! endpoints was a server-streaming RPC (a revocation stream that clients hold
//! open for as long as they run), and graceful shutdown waits for every open
//! response to finish. That stream never finished, because nothing in it
//! watched the stop signal. Every line of it compiled and passed its tests;
//! the only symptom was a slow `systemctl stop` and a journal line saying
//! "Killing process … with signal SIGKILL".
//!
//! The rule worth knowing: **without a SIGTERM handler a process does not
//! hang — the kernel ends it at once.** A hang needs a handler that runs and
//! then something that keeps the process alive afterwards. So the rules split
//! into two groups:
//!
//! * a stop that *waits forever*: `stream-holds-shutdown` (a long-lived
//!   response that never watches the stop signal, under a graceful shutdown),
//!   `stop-blind-loop` (an awaiting `loop` in a fn that holds a stop signal
//!   and never consults it), `blocking-forever` (a `spawn_blocking` body that
//!   loops with no exit — dropping a tokio runtime waits for it);
//! * a stop that *does not drain*: `sigint-only` (a server that handles Ctrl-C
//!   and not SIGTERM, which is what `systemctl stop` sends — it works on a
//!   laptop and cuts requests off under systemd) and `no-signal` (a server
//!   that handles no signal at all).
//!
//! BEST-EFFORT throughout: this reads tokens, not types. "Watches the stop
//! signal" means an identifier such as `stop`, `shutdown`, `cancel` or
//! `take_until` appears, and a call is followed by name across the tree. Both
//! approximations err the quiet way — a name collision makes a fn look *more*
//! careful, never less — so a row is a lead to read, and a clean run is not a
//! proof. The proof is a test that sends the binary SIGTERM and times its exit.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use quote::ToTokens;
use syn::visit::{self, Visit};

use crate::ast::{fn_span, line_of, scope_visits, trait_fn_span, type_short, ScopeTracker};
use crate::concepts::words_of;
use crate::context::{AnalysisCtx, Counts};
use crate::emit::{row, site};
use crate::parse::display_path;

/// Rows at or above this score gate `audit`. The two that reach it are the
/// stops that hang with nothing to bound them (`stream-holds-shutdown` with no
/// deadline) and the server whose author wrote a graceful path systemd never
/// triggers (`sigint-only`).
pub const GATING_SCORE: f64 = 0.8;

/// Below this the rows are leads a reader can rarely act on without running
/// the binary (a loop that *does* have an exit, just not on stop). `audit`
/// hides them; the bare command shows them.
pub const AUDIT_MIN_SCORE: f64 = 0.4;

// ── tokens ────────────────────────────────────────────────────────────────

/// One token of a flattened stream. Groups become `Open`/`Close` pairs so the
/// adjacency questions below (`a :: b`, `name (`) are linear scans, and so a
/// macro body — `tokio::select! { … }`, which `syn` cannot see into — is read
/// exactly like ordinary code.
#[derive(Clone, Debug)]
enum StopTok {
    Ident(String, usize),
    Punct(char),
    Lit,
    Open(Delimiter),
    Close,
}

#[derive(Default)]
struct StopToks(Vec<StopTok>);

impl StopToks {
    fn of<T: ToTokens + ?Sized>(t: &T) -> Self {
        let mut v = Vec::new();
        flatten_into(t.to_token_stream(), &mut v);
        StopToks(v)
    }

    fn idents(&self) -> impl Iterator<Item = (&str, usize)> {
        self.0.iter().filter_map(|t| match t {
            StopTok::Ident(s, l) => Some((s.as_str(), *l)),
            _ => None,
        })
    }

    fn ident_line(&self, name: &str) -> Option<usize> {
        self.idents().find(|(s, _)| *s == name).map(|(_, l)| l)
    }

    fn has(&self, name: &str) -> bool {
        self.ident_line(name).is_some()
    }

    /// The line of `a :: b`, anywhere in the stream (a longer path that ends
    /// in it, `tokio::net::TcpListener::bind`, matches too).
    fn path_pair(&self, a: &str, b: &str) -> Option<usize> {
        self.0.windows(4).find_map(|w| match w {
            [StopTok::Ident(x, l), StopTok::Punct(':'), StopTok::Punct(':'), StopTok::Ident(y, _)]
                if x == a && y == b =>
            {
                Some(*l)
            }
            _ => None,
        })
    }

    /// The calls worth following, each in the shape that says where it can
    /// land (see [`Call`]). A method call on anything but `self` is dropped:
    /// `tx.send(…)` names no fn this tree can resolve.
    fn calls(&self) -> Vec<Call> {
        let t = &self.0;
        let mut out: Vec<Call> = Vec::new();
        for i in 0..t.len().saturating_sub(1) {
            let (StopTok::Ident(name, _), StopTok::Open(Delimiter::Parenthesis)) =
                (&t[i], &t[i + 1])
            else {
                continue;
            };
            if is_keyword(name) {
                continue;
            }
            let at = |k: usize| i.checked_sub(k).map(|j| &t[j]);
            let call = match (at(1), at(2), at(3), at(4)) {
                // `self.f(`, but not `self.x.f(` or `a.self.f(`.
                (Some(StopTok::Punct('.')), Some(StopTok::Ident(recv, _)), before, _)
                    if recv == "self" && !matches!(before, Some(StopTok::Punct('.'))) =>
                {
                    Some(Call::Method(name.clone()))
                }
                (Some(StopTok::Punct('.')), ..) => None,
                // `Seg::f(` — a type (`Self` included) or a module path.
                (
                    Some(StopTok::Punct(':')),
                    Some(StopTok::Punct(':')),
                    Some(StopTok::Ident(seg, _)),
                    _,
                ) => Some(if seg.starts_with(|c: char| c.is_uppercase()) {
                    Call::Assoc(seg.clone(), name.clone())
                } else {
                    Call::Free(name.clone())
                }),
                // `<T as Trait>::f(`: a path with no name to resolve. A lone
                // `:` or `>` is not a path — `field: f(…)`, `x => f(…)` are
                // ordinary calls, and treating them as paths lost `main`'s
                // dispatch to `serve` in a `match`.
                (Some(StopTok::Punct(':')), Some(StopTok::Punct(':')), ..) => None,
                _ => Some(Call::Free(name.clone())),
            };
            out.extend(call);
        }
        out.sort();
        out.dedup();
        out
    }

    /// Does anything here look at a stop signal? See [`is_observer`].
    fn observes(&self) -> bool {
        self.idents().any(|(s, _)| is_observer(s))
    }

    /// `break`, `return` or `?`: some way out of a loop other than the stop
    /// signal the row is about.
    fn has_exit(&self) -> bool {
        self.0.iter().any(|t| match t {
            StopTok::Ident(s, _) => s == "break" || s == "return",
            StopTok::Punct('?') => true,
            _ => false,
        })
    }
}

/// One call, in the shape that says which fns it can land on.
///
/// Resolution is by shape because resolution by bare name failed both ways on
/// real trees. Following `ReceiverStream::new(…)` and `tx.send(…)` by name
/// reached every `new` and `send` in a workspace, and one of them mentioned
/// `stop` — so the revocation stream this check was written for looked careful.
/// Dropping `Type::f(…)` instead lost `Shutdown::on_signal()`, the one call
/// through which a server reached its SIGTERM handler.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Call {
    /// `f(…)` or `module::f(…)`: a free fn.
    Free(String),
    /// `self.f(…)`: a method on the caller's own type.
    Method(String),
    /// `Type::f(…)` (`Self::f(…)` too): a fn in an impl of `Type`. A library
    /// type has none in the tree, so `ReceiverStream::new` resolves to nothing.
    Assoc(String, String),
}

fn flatten_into(ts: TokenStream, out: &mut Vec<StopTok>) {
    for tt in ts {
        match tt {
            TokenTree::Ident(i) => out.push(StopTok::Ident(i.to_string(), i.span().start().line)),
            TokenTree::Punct(p) => out.push(StopTok::Punct(p.as_char())),
            TokenTree::Literal(_) => out.push(StopTok::Lit),
            TokenTree::Group(g) => {
                out.push(StopTok::Open(g.delimiter()));
                flatten_into(g.stream(), out);
                out.push(StopTok::Close);
            }
        }
    }
}

fn is_keyword(s: &str) -> bool {
    matches!(
        s,
        "if" | "match"
            | "while"
            | "for"
            | "in"
            | "return"
            | "loop"
            | "let"
            | "move"
            | "fn"
            | "where"
            | "as"
            | "else"
    )
}

/// The words that say "this code knows the process is stopping". Matched per
/// word of an identifier ([`words_of`] splits on `_` and on case), so
/// `stop_rx`, `ShutdownSignal`, `CancellationToken` and `is_cancelled` all
/// count and `stopwatch` does not.
const OBSERVER_WORDS: &[&str] = &[
    "stop",
    "stopping",
    "stopped",
    "shutdown",
    "cancel",
    "cancelled",
    "canceled",
    "cancellation",
    "drain",
    "draining",
    "closing",
    "quit",
    "terminate",
    "terminated",
    "halt",
    "signal",
];

fn is_observer(ident: &str) -> bool {
    // `changed`: a `watch::Receiver<bool>` stop flag is read with
    // `.changed()` whatever the binding is called (`sd`, `rx`).
    if matches!(
        ident,
        "take_until" | "changed" | "ctrl_c" | "SIGTERM" | "SIGINT"
    ) {
        return true;
    }
    words_of(ident.trim_start_matches("r#"))
        .iter()
        .any(|w| OBSERVER_WORDS.contains(&w.as_str()))
}

// ── per-fn facts ──────────────────────────────────────────────────────────

/// What one fn does about stopping, read off its tokens.
struct FnFacts {
    name: String,
    label: String,
    file: String,
    line: usize,
    pkg: usize,
    /// The type whose impl (or the trait whose default) this fn is in.
    owner: Option<String>,
    calls: Vec<Call>,
    /// Something here keeps running: a loop, a channel or broadcast receiver,
    /// a subscription, a client stream as input. A stream built from none of
    /// these yields what it has and ends on its own.
    live: bool,
    /// A top-level `fn main`: the root of one binary's call graph.
    is_main: bool,
    /// Line of a SIGTERM registration (`SignalKind::terminate()`, `SIGTERM`).
    term: Option<usize>,
    /// Line of a SIGINT registration (`ctrl_c()`, `ctrlc::set_handler`).
    int: Option<usize>,
    /// `ctrlc::set_handler` specifically: SIGTERM too when the package enables
    /// the crate's `termination` feature.
    ctrlc: bool,
    /// actix-web's `HttpServer` installs its own SIGTERM handling unless told
    /// `disable_signals()`.
    actix: bool,
    /// A server starting: (line, what).
    serve: Option<(usize, &'static str)>,
    /// Line of a graceful-shutdown call.
    graceful: Option<usize>,
    /// The fn bounds its wait (`timeout`, `shutdown_timeout`).
    deadline: bool,
    observes: bool,
}

/// The calls that start a server, as `Type :: method` pairs.
const SERVER_STARTS: &[(&str, &str, &str)] = &[
    ("TcpListener", "bind", "TcpListener::bind"),
    ("UnixListener", "bind", "UnixListener::bind"),
    ("axum", "serve", "axum::serve"),
    ("warp", "serve", "warp::serve"),
    ("axum_server", "bind", "axum_server::bind"),
    ("Server", "builder", "Server::builder"),
    ("Server", "bind", "Server::bind"),
    ("HttpServer", "new", "HttpServer::new"),
];

const GRACEFUL: &[&str] = &[
    "with_graceful_shutdown",
    "serve_with_shutdown",
    "serve_with_incoming_shutdown",
    "graceful_shutdown",
];

/// What bounds a graceful wait: a timeout around it, or — Moothall's repair —
/// a task that sleeps out a deadline after the stop and then `exit`s.
const DEADLINES: &[&str] = &["timeout", "timeout_at", "shutdown_timeout", "exit"];

/// Where one fn sits, for its row.
struct FnPlace<'a> {
    name: String,
    label: String,
    file: &'a str,
    line: usize,
    pkg: usize,
    owner: Option<String>,
}

/// The identifiers that say a response keeps producing: a loop that feeds it,
/// a receiver it drains, a subscription, or a client stream it answers.
const LIVE_SOURCES: &[&str] = &[
    "loop",
    "while",
    "ReceiverStream",
    "UnboundedReceiverStream",
    "BroadcastStream",
    "WatchStream",
    "IntervalStream",
    "Streaming",
    "subscribe",
    "listen",
    "recv",
    "interval",
];

impl FnFacts {
    fn read(at: FnPlace<'_>, t: &StopToks) -> Self {
        let term = t
            .ident_line("SIGTERM")
            .or_else(|| t.path_pair("SignalKind", "terminate"));
        let ctrlc = t
            .path_pair("ctrlc", "set_handler")
            .or_else(|| t.path_pair("ctrlc", "try_set_handler"));
        let int = t
            .ident_line("ctrl_c")
            .or_else(|| t.ident_line("SIGINT"))
            .or_else(|| t.path_pair("SignalKind", "interrupt"))
            .or(ctrlc);
        let serve = SERVER_STARTS
            .iter()
            .find_map(|(a, b, what)| t.path_pair(a, b).map(|l| (l, *what)));
        FnFacts {
            is_main: false,
            term,
            int,
            ctrlc: ctrlc.is_some(),
            actix: t.has("HttpServer") && !t.has("disable_signals"),
            serve,
            graceful: GRACEFUL.iter().find_map(|g| t.ident_line(g)),
            deadline: DEADLINES.iter().any(|d| t.has(d)),
            observes: t.observes(),
            live: LIVE_SOURCES.iter().any(|s| t.has(s)),
            calls: t.calls(),
            owner: at.owner,
            name: at.name,
            label: at.label,
            file: at.file.to_string(),
            line: at.line,
            pkg: at.pkg,
        }
    }
}

/// A response that stays open for as long as the client wants it.
struct Producer {
    fn_idx: usize,
    kind: &'static str,
}

#[derive(Debug, Clone)]
struct Hazard {
    kind: &'static str,
    score: f64,
    file: String,
    line: usize,
    label: String,
    detail: String,
}

// ── walking ───────────────────────────────────────────────────────────────

struct FnWalker<'a> {
    file: &'a str,
    pkg: usize,
    scope: ScopeTracker,
    fns: &'a mut Vec<FnFacts>,
    producers: &'a mut Vec<Producer>,
    hazards: &'a mut Vec<Hazard>,
    /// For each enclosing impl, whether it implements a trait — where a
    /// tonic service's RPCs live.
    trait_impls: Vec<bool>,
}

impl FnWalker<'_> {
    fn at_top(&self) -> bool {
        self.scope.mod_stack.is_empty()
            && self.scope.impl_stack.is_empty()
            && self.scope.trait_stack.is_empty()
            && self.scope.fn_stack.len() == 1
    }

    /// One fn: its facts, whether it is a streaming producer, and the loops in
    /// its body.
    fn fn_body(&mut self, item: &dyn ToTokens, sig: &syn::Signature, block: &syn::Block) {
        let toks = StopToks::of(item);
        let label = self.scope.enclosing();
        let mut facts = FnFacts::read(
            FnPlace {
                name: sig.ident.to_string(),
                label: label.clone(),
                file: self.file,
                line: line_of(&sig.ident),
                pkg: self.pkg,
                owner: self
                    .scope
                    .impl_stack
                    .last()
                    .or(self.scope.trait_stack.last())
                    .map(|t| bare_type(t).to_string()),
            },
            &toks,
        );
        // Calls come from the body alone: the signature `fn main(` reads as a
        // call to `main`, which joined every binary's graph to every other's.
        facts.calls = StopToks::of(block).calls();
        // Likewise what the fn holds: its parameters and body, not its name. A
        // fn called `drain` read as holding a stop signal, and its batch loop
        // as ignoring it.
        facts.observes = StopToks::of(&sig.inputs).observes() || StopToks::of(block).observes();
        facts.is_main = sig.ident == "main" && self.at_top();
        let idx = self.fns.len();

        // A server-streaming RPC: a trait-impl fn returning `Response<…Stream>`,
        // whether the stream is tonic's associated `Self::WatchStream`, a type
        // alias (`EventStream`) or a library type (`ReceiverStream<…>`).
        let output = StopToks::of(&sig.output);
        let streams = self.trait_impls.last() == Some(&true)
            && output.has("Response")
            && output.idents().any(|(s, _)| s.ends_with("Stream"));
        let kind = if streams {
            Some("grpc-stream")
        } else if toks.path_pair("Sse", "new").is_some() {
            Some("sse")
        } else if toks.has("on_upgrade") {
            Some("websocket")
        } else {
            None
        };
        if let Some(kind) = kind {
            self.producers.push(Producer { fn_idx: idx, kind });
        }

        let mut loops = LoopVisitor::default();
        loops.visit_block(block);
        let observing: Vec<bool> = loops
            .loops
            .iter()
            .map(|l| StopToks::of(&l.body).observes())
            .collect();
        for l in &loops.loops {
            // An inner loop is covered when a loop around it checks the stop
            // signal every pass: a batch drain inside a select-on-stop loop.
            let covered =
                std::iter::successors(l.outer, |&o| loops.loops[o].outer).any(|o| observing[o]);
            if covered {
                continue;
            }
            if let Some(h) = judge_loop(l, facts.observes) {
                self.hazards.push(Hazard {
                    file: self.file.to_string(),
                    line: l.line,
                    label: label.clone(),
                    ..h
                });
            }
        }
        self.fns.push(facts);
    }
}

/// The verdict on one loop, without its location (the caller fills it in).
fn judge_loop(l: &FoundLoop, fn_observes: bool) -> Option<Hazard> {
    let body = StopToks::of(&l.body);
    let blank = |kind, score, detail: String| Hazard {
        kind,
        score,
        file: String::new(),
        line: 0,
        label: String::new(),
        detail,
    };
    if l.blocking {
        return (!body.has_exit() && !body.observes()).then(|| {
            blank(
                "blocking-forever",
                0.7,
                "a `spawn_blocking` body loops with no exit; dropping the tokio runtime \
                 waits for blocking tasks, so the process never exits"
                    .to_string(),
            )
        });
    }
    // A spawned task does not hold the process: when `main` returns, the
    // runtime cancels it at its next `.await`. Only a loop on the path the
    // process waits on can make a stop wait.
    if l.spawned || !fn_observes || !body.has("await") || body.observes() {
        return None;
    }
    let exits = body.has_exit();
    Some(blank(
        "stop-blind-loop",
        if exits { 0.3 } else { 0.5 },
        format!(
            "this `loop` awaits{} and never consults the stop signal its fn holds, so a \
             shutdown waits for it",
            if exits {
                " (it has an exit, but not on stop)"
            } else {
                " with no exit"
            }
        ),
    ))
}

impl<'ast> Visit<'ast> for FnWalker<'_> {
    scope_visits!(item_mod, item_trait);

    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        self.trait_impls.push(i.trait_.is_some());
        self.scope.enter_impl(type_short(&i.self_ty));
        visit::visit_item_impl(self, i);
        self.scope.leave_impl();
        self.trait_impls.pop();
    }

    fn visit_item_fn(&mut self, i: &'ast syn::ItemFn) {
        self.scope
            .enter_fn(i.sig.ident.to_string(), fn_span(&i.sig, &i.block));
        self.fn_body(i, &i.sig, &i.block);
        visit::visit_item_fn(self, i);
        self.scope.leave_fn();
    }

    fn visit_impl_item_fn(&mut self, i: &'ast syn::ImplItemFn) {
        self.scope
            .enter_fn(i.sig.ident.to_string(), fn_span(&i.sig, &i.block));
        self.fn_body(i, &i.sig, &i.block);
        visit::visit_impl_item_fn(self, i);
        self.scope.leave_fn();
    }

    fn visit_trait_item_fn(&mut self, i: &'ast syn::TraitItemFn) {
        if let Some(block) = &i.default {
            self.scope
                .enter_fn(i.sig.ident.to_string(), trait_fn_span(i));
            self.fn_body(i, &i.sig, block);
            visit::visit_trait_item_fn(self, i);
            self.scope.leave_fn();
        }
    }
}

struct FoundLoop {
    line: usize,
    body: syn::Block,
    /// Inside a `spawn_blocking` closure.
    blocking: bool,
    /// Inside a `spawn(…)` call: a task the runtime cancels on exit.
    spawned: bool,
    /// The index of the loop this one is nested in, if any.
    outer: Option<usize>,
}

/// Collects the `loop`s of one fn body, noting which run on the blocking pool.
/// Stops at nested fn items and impls: those are recorded as fns of their own.
#[derive(Default)]
struct LoopVisitor {
    loops: Vec<FoundLoop>,
    in_blocking: usize,
    in_spawn: usize,
    /// Indices of the loops currently being walked, innermost last.
    open: Vec<usize>,
}

impl LoopVisitor {
    /// Walk a call's arguments, counting whether they run on the blocking
    /// pool (`spawn_blocking`) or as a cancellable task (`spawn`).
    fn args_of<'e>(&mut self, callee: &str, args: impl Iterator<Item = &'e syn::Expr>) {
        let blocking = callee == "spawn_blocking";
        let spawned = callee == "spawn";
        self.in_blocking += usize::from(blocking);
        self.in_spawn += usize::from(spawned);
        for a in args {
            self.visit_expr(a);
        }
        self.in_blocking -= usize::from(blocking);
        self.in_spawn -= usize::from(spawned);
    }
}

impl<'ast> Visit<'ast> for LoopVisitor {
    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
    fn visit_item_impl(&mut self, _: &'ast syn::ItemImpl) {}

    fn visit_expr_loop(&mut self, e: &'ast syn::ExprLoop) {
        self.loops.push(FoundLoop {
            line: line_of(&e.loop_token),
            body: e.body.clone(),
            blocking: self.in_blocking > 0,
            spawned: self.in_spawn > 0,
            outer: self.open.last().copied(),
        });
        self.open.push(self.loops.len() - 1);
        visit::visit_expr_loop(self, e);
        self.open.pop();
    }

    fn visit_expr_call(&mut self, e: &'ast syn::ExprCall) {
        let callee = match &*e.func {
            syn::Expr::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()),
            _ => None,
        };
        self.visit_expr(&e.func);
        self.args_of(callee.as_deref().unwrap_or(""), e.args.iter());
    }

    fn visit_expr_method_call(&mut self, e: &'ast syn::ExprMethodCall) {
        self.visit_expr(&e.receiver);
        self.args_of(&e.method.to_string(), e.args.iter());
    }
}

// ── packages ──────────────────────────────────────────────────────────────

/// Files grouped by the nearest `Cargo.toml` above them, so a binary is judged
/// on the servers its own package starts.
#[derive(Default)]
struct Manifests {
    dirs: Vec<PathBuf>,
    by_dir: HashMap<PathBuf, usize>,
}

impl Manifests {
    fn package_of(&mut self, file: &Path) -> usize {
        let mut dir = file.parent();
        while let Some(d) = dir {
            let probe = if d.as_os_str().is_empty() {
                Path::new(".")
            } else {
                d
            };
            if probe.join("Cargo.toml").is_file() {
                return self.intern(probe.to_path_buf());
            }
            dir = d.parent();
        }
        self.intern(PathBuf::new())
    }

    fn intern(&mut self, d: PathBuf) -> usize {
        if let Some(&i) = self.by_dir.get(&d) {
            return i;
        }
        self.dirs.push(d.clone());
        self.by_dir.insert(d, self.dirs.len() - 1);
        self.dirs.len() - 1
    }

    /// The package turns on `ctrlc`'s `termination` feature, under which
    /// `set_handler` catches SIGTERM as well.
    fn ctrlc_terminates(&self, pkg: usize) -> bool {
        std::fs::read_to_string(self.dirs[pkg].join("Cargo.toml"))
            .is_ok_and(|t| t.contains("termination"))
    }
}

// ── the rules ─────────────────────────────────────────────────────────────

/// `Foo<T>` → `Foo`, `crate::a::Foo` → `Foo`: the name a `Foo::f(…)` call uses.
fn bare_type(t: &str) -> &str {
    let t = t.split('<').next().unwrap_or(t).trim();
    t.rsplit("::").next().unwrap_or(t)
}

/// Where each [`Call`] can land, indexed once per run.
struct CallGraph<'f> {
    fns: &'f [FnFacts],
    /// `owner::name` → fns; a free fn's key is `::name`.
    by_key: HashMap<String, Vec<usize>>,
    /// name → every method of that name, for a `self.f(…)` whose caller's
    /// own type is unknown.
    methods: HashMap<String, Vec<usize>>,
}

fn call_key(owner: Option<&str>, name: &str) -> String {
    format!("{}::{}", owner.unwrap_or(""), name)
}

impl<'f> CallGraph<'f> {
    fn new(fns: &'f [FnFacts]) -> Self {
        let mut by_key: HashMap<String, Vec<usize>> = HashMap::new();
        let mut methods: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, f) in fns.iter().enumerate() {
            by_key
                .entry(call_key(f.owner.as_deref(), &f.name))
                .or_default()
                .push(i);
            if f.owner.is_some() {
                methods.entry(f.name.clone()).or_default().push(i);
            }
        }
        CallGraph {
            fns,
            by_key,
            methods,
        }
    }

    fn targets(&self, caller: usize, call: &Call) -> &[usize] {
        let own = self.fns[caller].owner.as_deref();
        let hit = match call {
            Call::Free(f) => self.by_key.get(&call_key(None, f)),
            Call::Method(f) => match own {
                Some(o) => self.by_key.get(&call_key(Some(o), f)),
                None => self.methods.get(f),
            },
            Call::Assoc(t, f) => {
                let ty = if t == "Self" { own } else { Some(t.as_str()) };
                ty.and_then(|ty| self.by_key.get(&call_key(Some(ty), f)))
            }
        };
        hit.map(Vec::as_slice).unwrap_or(&[])
    }

    /// Every fn reachable from `start`.
    fn reachable(&self, start: usize) -> Vec<usize> {
        let mut seen: HashSet<usize> = HashSet::from([start]);
        let mut todo = vec![start];
        while let Some(i) = todo.pop() {
            for c in &self.fns[i].calls {
                for &j in self.targets(i, c) {
                    if seen.insert(j) {
                        todo.push(j);
                    }
                }
            }
        }
        let mut v: Vec<usize> = seen.into_iter().collect();
        v.sort_unstable();
        v
    }

    /// Does fn `i`, or anything it calls within `depth` hops, satisfy `pred`?
    /// A producer often hands the stream to a helper (`pump`, `handle_socket`)
    /// that does the looping, or the watching.
    fn within(&self, i: usize, depth: usize, pred: impl Fn(&FnFacts) -> bool) -> bool {
        let mut frontier = vec![i];
        let mut seen: HashSet<usize> = HashSet::from([i]);
        for hop in 0..=depth {
            if frontier.iter().any(|&j| pred(&self.fns[j])) {
                return true;
            }
            if hop == depth {
                break;
            }
            let mut next = Vec::new();
            for &j in &frontier {
                for c in &self.fns[j].calls {
                    next.extend(self.targets(j, c).iter().filter(|&&k| seen.insert(k)));
                }
            }
            frontier = next;
        }
        false
    }
}

/// The binaries that start a server and do not stop it on SIGTERM.
fn signal_hazards(graph: &CallGraph<'_>, pkgs: &Manifests) -> Vec<Hazard> {
    let fns = graph.fns;
    let mut out = Vec::new();
    for (m, main) in fns.iter().enumerate().filter(|(_, f)| f.is_main) {
        let reach: Vec<&FnFacts> = graph.reachable(m).into_iter().map(|i| &fns[i]).collect();
        let Some((serve_fn, (serve_line, what))) = reach
            .iter()
            .filter(|f| f.pkg == main.pkg)
            .find_map(|f| f.serve.map(|s| (*f, s)))
        else {
            continue;
        };
        let handles_term = reach
            .iter()
            .any(|f| f.term.is_some() || f.actix || (f.ctrlc && pkgs.ctrlc_terminates(f.pkg)));
        if handles_term {
            continue;
        }
        out.push(match reach.iter().find_map(|f| f.int.map(|l| (*f, l))) {
            Some((int_fn, int_line)) => Hazard {
                kind: "sigint-only",
                score: 0.9,
                file: int_fn.file.clone(),
                line: int_line,
                label: int_fn.label.clone(),
                detail: format!(
                    "handles Ctrl-C (SIGINT) but not SIGTERM, which is what `systemctl stop` \
                     sends; the server started at {} is killed mid-request instead of \
                     draining",
                    format_args!("{}:{}", serve_fn.file, serve_line),
                ),
            },
            None => Hazard {
                kind: "no-signal",
                score: 0.6,
                file: serve_fn.file.clone(),
                line: serve_line,
                label: serve_fn.label.clone(),
                detail: format!(
                    "starts a server (`{}`) and nothing `{}` reaches handles a stop signal; \
                     SIGTERM kills it mid-request",
                    what, main.label
                ),
            },
        });
    }
    out
}

/// Long-lived responses that never watch the stop signal, under a graceful
/// shutdown that will wait for them.
fn stream_hazards(graph: &CallGraph<'_>, producers: &[Producer]) -> Vec<Hazard> {
    let fns = graph.fns;
    let graceful: Vec<&FnFacts> = fns.iter().filter(|f| f.graceful.is_some()).collect();
    let Some(&first) = graceful.first() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for p in producers {
        let f = &fns[p.fn_idx];
        // A stream that yields what it has and ends (a one-shot reply) holds
        // a shutdown no longer than a unary call does.
        if !graph.within(p.fn_idx, 2, |g| g.live) || graph.within(p.fn_idx, 2, |g| g.observes) {
            continue;
        }
        // The graceful shutdown that would wait: the same package's if there
        // is one, else the first in the tree (the service may be a library the
        // binary serves).
        let g = graceful
            .iter()
            .copied()
            .find(|g| g.pkg == f.pkg)
            .unwrap_or(first);
        out.push(Hazard {
            kind: "stream-holds-shutdown",
            score: if g.deadline { 0.6 } else { 0.9 },
            file: f.file.clone(),
            line: f.line,
            label: f.label.clone(),
            detail: format!(
                "{} `{}` never watches a stop signal, so the graceful shutdown at {} waits \
                 for every open one{}",
                p.kind,
                f.name,
                format_args!("{}:{}", g.file, g.graceful.unwrap_or(g.line)),
                if g.deadline {
                    " until its deadline"
                } else {
                    " with no deadline — under systemd that ends in SIGKILL"
                }
            ),
        });
    }
    out
}

pub fn run(ctx: &AnalysisCtx, min_score: f64) -> anyhow::Result<usize> {
    Ok(run_counted(ctx, min_score)?.total)
}

pub fn run_counted(ctx: &AnalysisCtx, min_score: f64) -> anyhow::Result<Counts> {
    let mut pkgs = Manifests::default();
    let mut fns: Vec<FnFacts> = Vec::new();
    let mut producers: Vec<Producer> = Vec::new();
    let mut hazards: Vec<Hazard> = Vec::new();
    for f in ctx.files {
        let file = display_path(&f.path);
        let mut w = FnWalker {
            file: &file,
            pkg: pkgs.package_of(&f.path),
            scope: ScopeTracker::new(f.module.as_str()).with_spans(ctx.spans),
            fns: &mut fns,
            producers: &mut producers,
            hazards: &mut hazards,
            trait_impls: Vec::new(),
        };
        w.visit_file(&f.ast);
    }
    let graph = CallGraph::new(&fns);
    hazards.extend(signal_hazards(&graph, &pkgs));
    hazards.extend(stream_hazards(&graph, &producers));

    ctx.retain_changed(&mut hazards, |h| h.file.as_str());
    let waived = ctx.retain_unsuppressed_tiered(
        "shutdown",
        &mut hazards,
        |h| crate::suppress::Site::keyed(h.file.as_str(), h.line, h.kind),
        |h| h.score >= min_score && h.score >= GATING_SCORE,
    );
    let below = {
        let n = hazards.len();
        hazards.retain(|h| h.score >= min_score);
        n - hazards.len()
    };
    hazards.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.kind.cmp(b.kind))
    });

    if !ctx.summary {
        let today = crate::suppress::Date::today();
        for h in &hazards {
            row!(
                ctx.out,
                "kind" => h.kind,
                "score" => format!("{:.2}", h.score),
                "at" => site(&h.file, h.line),
                "in" => h.label.clone(),
                "detail" => h.detail.clone(),
            );
            ctx.suggest("shutdown", Some(h.kind), today, (&h.file, h.line));
        }
    }

    let gating = hazards.iter().filter(|h| h.score >= GATING_SCORE).count();
    let mut by_kind: std::collections::BTreeMap<&str, usize> = Default::default();
    for h in &hazards {
        *by_kind.entry(h.kind).or_insert(0) += 1;
    }
    let binaries = fns.iter().filter(|f| f.is_main).count();
    let graceful = fns.iter().filter(|f| f.graceful.is_some()).count();
    ctx.out.summary(&format!(
        "({} shutdown hazard(s){}{}; {}; {} binar{}, {} graceful-shutdown site(s), {} \
         long-lived response(s) scanned; BEST-EFFORT — prove a fix with a test that sends \
         SIGTERM and times the exit{}{}; explain: shutdown)",
        hazards.len(),
        if gating > 0 {
            format!(
                ", {} at score >= {:.2} (the tier `audit` gates on)",
                gating, GATING_SCORE
            )
        } else {
            String::new()
        },
        if below > 0 {
            format!("; {} below --min-score {:.2}", below, min_score)
        } else {
            String::new()
        },
        if by_kind.is_empty() {
            "no rules fired".to_string()
        } else {
            by_kind
                .iter()
                .map(|(k, n)| format!("{}={}", k, n))
                .collect::<Vec<_>>()
                .join(", ")
        },
        binaries,
        if binaries == 1 { "y" } else { "ies" },
        graceful,
        producers.len(),
        ctx.threshold_note(min_score, AUDIT_MIN_SCORE),
        ctx.waived_note(waived)
    ));
    Ok(Counts {
        total: hazards.len(),
        gating,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(src: &str) -> StopToks {
        StopToks::of(&syn::parse_str::<syn::Expr>(src).expect("parse"))
    }

    #[test]
    fn observer_words_match_whole_words_only() {
        assert!(is_observer("stop"));
        assert!(is_observer("shutdown_rx"));
        assert!(is_observer("CancellationToken"));
        assert!(is_observer("is_cancelled"));
        assert!(is_observer("take_until"));
        // A word that merely contains one is not a stop signal.
        assert!(!is_observer("stopwatch"));
        assert!(!is_observer("recv"));
    }

    #[test]
    fn path_pairs_match_inside_longer_paths() {
        let t = toks("tokio::net::TcpListener::bind(a)");
        assert!(t.path_pair("TcpListener", "bind").is_some());
        assert!(t.path_pair("UnixListener", "bind").is_none());
        assert_eq!(
            t.calls(),
            [Call::Assoc("TcpListener".into(), "bind".into())]
        );
    }

    /// `syn` cannot see into `tokio::select!`, which is where a stop signal is
    /// most often consulted. Reading tokens is what lets this check see it.
    #[test]
    fn select_macro_bodies_are_read_as_tokens() {
        let t = toks("tokio::select! { _ = stop.changed() => {}, x = rx.recv() => {} }");
        assert!(t.observes());
        assert!(!toks("rx.recv()").observes());
    }

    #[test]
    fn a_question_mark_is_an_exit() {
        assert!(toks("{ let x = rx.recv().await?; }").has_exit());
        assert!(!toks("{ let x = rx.recv().await; }").has_exit());
    }
}
