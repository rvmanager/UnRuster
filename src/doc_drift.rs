//! `doc-drift` — the documentation and the code disagreeing.
//!
//! # The surface nothing was checking
//!
//! This tool has always indexed doc comments ([`crate::index`] stores a summary
//! for every item) and never *checked* one. That is the cheapest untouched
//! surface it has, and it matters more than it used to: prose is the part of a
//! codebase an agent trusts most and can verify least. A `# Panics` section
//! that survived the refactor which removed the panic is a sentence that will
//! be believed for years.
//!
//! # Four classes, and why each is checkable
//!
//! | kind | the disagreement | precision |
//! |---|---|---|
//! | `panics-doc-unbacked` | a `# Panics` section over a body that cannot panic | APPROXIMATE |
//! | `panics-undocumented` | a documented `pub` fn that panics *explicitly*, with no `# Panics` | APPROXIMATE |
//! | `errors-doc-unbacked` | an `# Errors` section over a fn returning no `Result` | EXACT |
//! | `stale-name` | the docs name an identifier that no longer exists | APPROXIMATE |
//!
//! # `stale-name`, and what measuring it changed
//!
//! `stale-name` is what a rename leaves behind: the signature moves, the
//! sentence above it does not, and the next reader is told to pass a parameter
//! the function has never had.
//!
//! The first cut fired on any backticked bare identifier that was not in the
//! signature and not an item in the tree. Run over *this* codebase it produced
//! **205 rows, essentially all of them wrong** — `` `trait` ``, `` `let` ``,
//! `` `awk` ``, `` `saturating_add` ``, `` `Mask` ``: keywords, tools, and
//! other projects' APIs, because a doc comment is prose and prose backticks
//! everything. The premise that a backticked identifier is probably a parameter
//! is simply false.
//!
//! Two changes followed, and both are the measurement rather than a guess:
//!
//! * The identifier must sit in a doc that **already backticks at least one
//!   real parameter of this function**. That is the evidence that this author
//!   backticks parameters here, which is the only thing that makes a
//!   *non*-parameter in the same doc suspicious. Plus: lower-case only (a
//!   `Type`-shaped name in prose is somebody else's API), three characters or
//!   more, never a Rust keyword, and never a **local binding of the body** — a
//!   doc that explains its own implementation is documentation working.
//! * The class is **off by default** (`--names` opts in) and `audit` does not
//!   run it. A class that cannot survive its own codebase does not get to hold
//!   an agent loop open.
//!
//! # Why the panic predicate here is not `panics`
//!
//! [`crate::panics`] ranks its sites and hides the idiomatic ones — a
//! poisoned-lock `unwrap`, an assertion over a source literal — because those
//! are not the crashes it hunts. That filtering is exactly wrong for a doc
//! check: a `# Panics` section should be *backed* by a lock unwrap too, even
//! though it is not *demanded* by one. So [`Panic`] below is its own predicate,
//! tiered rather than ranked, and the tier each class requires is the asymmetry
//! documented there.

use syn::visit::{self, Visit};

use crate::ast::{doc_lines, fn_visits, line_of, scope_visits, ScopeTracker};
use crate::context::{AnalysisCtx, Counts};
use crate::emit::{row, site};
use crate::parse::{display_path, ParsedFile};

/// The score at or above which a row is a gating `audit` finding.
///
/// Set so the gate is the two classes where the code is the evidence: a section
/// heading with nothing behind it. The undocumented-panic and stale-name
/// classes are advisory — the first is a documentation gap rather than a
/// contradiction, and the second is a heuristic over prose.
pub const GATING_SCORE: f64 = 0.70;

/// Identifiers a doc comment may name that are not items: Rust's own
/// vocabulary. Kept short on purpose — anything longer starts hiding real
/// stale names behind a plausible-looking allow-list.
const RUST_WORDS: &[&str] = &[
    // Keywords. Prose about Rust names these constantly, and every one of them
    // was a row in the first run.
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "static", "struct", "super", "trait", "true", "type", "union",
    "unsafe", "use", "where", "while",
    // Primitives and the std vocabulary a signature may not mention.
    "str", "bool", "char", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64",
    "i128", "isize", "f32", "f64",
];

#[derive(Debug)]
struct Hit {
    /// `panics-doc-unbacked` | `panics-undocumented` | `errors-doc-unbacked` |
    /// `stale-name`
    kind: &'static str,
    /// The fn the row is about.
    item: String,
    /// The offending name, for `stale-name`; empty otherwise. Also the waiver key.
    key: String,
    detail: String,
    file: String,
    line: usize,
    score: f64,
}

/// How a body can abort, if it can.
///
/// The distinction exists because the two panic classes need different
/// evidence, and running both off one predicate produced fifteen wrong rows on
/// this codebase. `glob_match` slices with a length it just computed;
/// `Date::parse` slices a string it has already checked is ten ASCII bytes;
/// `NameIndex::lookup` indexes by an index it stored itself. Demanding a
/// `# Panics` section from each of those is a style opinion about indexing, not
/// a disagreement between the docs and the code.
///
/// The same reasoning covers `Mutex::lock().unwrap()`, which is the universal
/// Rust idiom and which [`crate::panics`] already declines to report;
/// [`crate::panics::receiver_is_lock`] is shared rather than re-derived here.
///
/// And it covers `.expect("…")`, which is the one that mattered. A run over a
/// 4800-item codebase produced **33 `panics-undocumented` rows of which 32 were
/// noise**, every one of them an `.expect` naming its own invariant —
/// `.expect("u32 fits usize")`, `.expect("cache was just filled")`. That is the
/// invariant *already written down*, at the site, where a reader of the code
/// meets it; demanding a second copy under a `# Panics` heading is
/// documentation churn, and the reader of that run said so. `crate::panics`
/// scores `.expect` lowest of all the aborting kinds (0.20) for exactly this
/// reason — "the author wrote down what must hold" — so the two checks now
/// agree about it. The 33rd row was a bare `panic!` on a reachable input, and
/// it survives.
///
/// A bare `.unwrap()` stays [`Panic::Explicit`]: it records nothing, so the
/// doc comment is the only place the invariant could live.
///
/// So:
/// * `panics-undocumented` requires [`Panic::Explicit`] — a bare `unwrap`,
///   `panic!` or an assertion, naming nothing at the site and nothing in the
///   docs either.
/// * `panics-doc-unbacked` accepts either tier, because a `# Panics` section is
///   very often *about* an index or a lock, and calling such a section unbacked
///   would be the same mistake pointed the other way.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Panic {
    /// Nothing in the body can abort.
    None,
    /// A real panic path that is either provably fine at the site or already
    /// documents itself: an index or slice, a poisoned-lock unwrap, an
    /// `.expect("…")` whose message states the invariant.
    Incidental,
    /// `unwrap` on something other than a lock, or `panic!` / `unreachable!` /
    /// `todo!` / `assert*!` — an abort that names nothing at the site.
    Explicit,
}

fn panics(block: &syn::Block) -> Panic {
    struct V(Panic);
    impl<'ast> Visit<'ast> for V {
        fn visit_expr_method_call(&mut self, e: &'ast syn::ExprMethodCall) {
            let m = e.method.to_string();
            if m == "unwrap" || m == "expect" || m == "unwrap_err" || m == "expect_err" {
                // `.expect("…")` carries its own invariant; a lock unwrap is the
                // idiom. Neither demands a heading, both back one.
                let self_documenting =
                    m.starts_with("expect") || crate::panics::receiver_is_lock(&e.receiver);
                self.0 = self.0.max(if self_documenting {
                    Panic::Incidental
                } else {
                    Panic::Explicit
                });
            }
            visit::visit_expr_method_call(self, e);
        }
        fn visit_macro(&mut self, m: &'ast syn::Macro) {
            if let Some(last) = m.path.segments.last() {
                if matches!(
                    last.ident.to_string().as_str(),
                    "panic"
                        | "unreachable"
                        | "todo"
                        | "unimplemented"
                        | "assert"
                        | "assert_eq"
                        | "assert_ne"
                ) {
                    self.0 = Panic::Explicit;
                }
            }
            visit::visit_macro(self, m);
        }
        // Indexing can panic, and a `# Panics` section is often written for
        // exactly that — so it is recorded, at the weaker tier. It never
        // upgrades an `Explicit` finding back down.
        fn visit_expr_index(&mut self, e: &'ast syn::ExprIndex) {
            self.0 = self.0.max(Panic::Incidental);
            visit::visit_expr_index(self, e);
        }
    }
    let mut v = V(Panic::None);
    v.visit_block(block);
    v.0
}

/// Is `ty` a `Result`/`Option` — something an `# Errors` section can describe?
fn is_fallible(sig: &syn::Signature, aliases: &std::collections::HashSet<String>) -> bool {
    let syn::ReturnType::Type(_, t) = &sig.output else {
        return false;
    };
    type_is_fallible(t, aliases)
}

/// `Result<…>`, `Option<…>`, `io::Result<…>`, or the tree's own alias of one
/// (`type Res<T = ()> = Result<T, Refused>`, FIELD_REPORTS 2026-12-08 #58).
fn type_is_fallible(t: &syn::Type, aliases: &std::collections::HashSet<String>) -> bool {
    let text = crate::ast::type_to_string(t);
    text.starts_with("Result")
        || text.starts_with("Option")
        || text.contains("Result<")
        || matches!(t, syn::Type::Path(p)
            if p.path.segments.last().is_some_and(|s| aliases.contains(&s.ident.to_string())))
}

/// The names of the tree's type aliases that stand for a fallible type,
/// aliases of aliases included.
fn fallible_aliases(files: &[ParsedFile]) -> std::collections::HashSet<String> {
    struct V(Vec<(String, syn::Type)>);
    impl<'ast> Visit<'ast> for V {
        fn visit_item_type(&mut self, t: &'ast syn::ItemType) {
            self.0.push((t.ident.to_string(), (*t.ty).clone()));
        }
    }
    let mut v = V(Vec::new());
    for f in files {
        v.visit_file(&f.ast);
    }
    let mut out = std::collections::HashSet::new();
    loop {
        let before = out.len();
        for (name, ty) in &v.0 {
            if !out.contains(name) && type_is_fallible(ty, &out) {
                out.insert(name.clone());
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

/// Does the doc have a `# <heading>` section?
fn has_section(docs: &[String], heading: &str) -> bool {
    docs.iter().any(|l| {
        let t = l.trim();
        t.strip_prefix('#')
            .map(|r| {
                r.trim_start_matches('#')
                    .trim()
                    .eq_ignore_ascii_case(heading)
            })
            .unwrap_or(false)
    })
}

/// Backticked single identifiers in a doc comment.
///
/// Only `` `name` `` — never `` `Type::method` ``, `` `foo()` `` or a whole
/// code span. A qualified path or a call is prose about an API, where a bare
/// identifier in backticks is almost always this function's own parameter, and
/// that is the one this check can be right about.
fn backticked_idents(docs: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for line in docs {
        // A fenced or indented code block is example code, not a claim about
        // this signature; every identifier in one would be a false positive.
        let t = line.trim_start();
        if t.starts_with("```") || line.starts_with("    ") {
            continue;
        }
        let mut rest = line.as_str();
        while let Some(open) = rest.find('`') {
            let after = &rest[open + 1..];
            let Some(close) = after.find('`') else { break };
            let inner = &after[..close];
            rest = &after[close + 1..];
            if inner.is_empty() || inner.len() > 40 {
                continue;
            }
            let ok = inner.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && inner
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphabetic() || c == '_');
            if ok && !out.iter().any(|x: &String| x == inner) {
                out.push(inner.to_string());
            }
        }
    }
    out
}

/// Every name the body binds: `let`s, closure arguments, match-arm bindings,
/// loop patterns.
///
/// A doc that explains its own implementation — "without the `seen_names` set a
/// cyclic call graph re-enqueued forever" — is naming a local, and that is
/// documentation working, not drifting. Five of the nine rows that survived the
/// first tightening on this codebase were exactly this.
fn local_bindings(block: &syn::Block) -> std::collections::BTreeSet<String> {
    struct V(std::collections::BTreeSet<String>);
    impl<'ast> Visit<'ast> for V {
        fn visit_pat_ident(&mut self, p: &'ast syn::PatIdent) {
            self.0.insert(p.ident.to_string());
            visit::visit_pat_ident(self, p);
        }
    }
    let mut v = V(Default::default());
    v.visit_block(block);
    v.0
}

/// The parameter names alone — the set `stale-name` compares a doc against.
fn param_names(sig: &syn::Signature) -> Vec<String> {
    let mut out = Vec::new();
    for a in &sig.inputs {
        if let syn::FnArg::Typed(t) = a {
            let mut binds = std::collections::BTreeSet::new();
            crate::callers::pat_idents(&t.pat, &mut binds);
            out.extend(binds);
        }
    }
    out
}

/// Every identifier the signature itself mentions: parameter names, and every
/// segment of every type and generic in it.
fn signature_names(sig: &syn::Signature) -> Vec<String> {
    let mut out = vec![sig.ident.to_string()];
    for g in &sig.generics.params {
        if let syn::GenericParam::Type(t) = g {
            out.push(t.ident.to_string());
        }
    }
    for a in &sig.inputs {
        match a {
            syn::FnArg::Receiver(_) => out.push("self".to_string()),
            syn::FnArg::Typed(t) => {
                let mut binds = std::collections::BTreeSet::new();
                crate::callers::pat_idents(&t.pat, &mut binds);
                out.extend(binds);
                out.extend(type_words(&crate::ast::type_to_string(&t.ty)));
            }
        }
    }
    if let syn::ReturnType::Type(_, t) = &sig.output {
        out.extend(type_words(&crate::ast::type_to_string(t)));
    }
    out
}

/// Identifier-ish fragments of a rendered type.
fn type_words(t: &str) -> Vec<String> {
    t.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

struct DocVisitor<'a> {
    file: &'a str,
    scope: ScopeTracker,
    idx: &'a crate::index::NameIndex,
    check_names: bool,
    /// Which fns call something that can panic. See [`PanicReach`].
    reach: &'a PanicReach,
    /// The tree's aliases of a fallible type. See [`fallible_aliases`].
    aliases: &'a std::collections::HashSet<String>,
    hits: Vec<Hit>,
}

impl DocVisitor<'_> {
    fn check(
        &mut self,
        attrs: &[syn::Attribute],
        sig: &syn::Signature,
        body: Option<&syn::Block>,
        is_pub: bool,
    ) {
        let docs = doc_lines(attrs);
        if docs.is_empty() {
            // An undocumented fn is undocumented, not drifted. There is no
            // claim here to contradict.
            return;
        }
        let name = sig.ident.to_string();
        let item = self.scope.qualify(&name);
        let line = line_of(&sig.ident);
        let can_panic = body.map(panics).unwrap_or(Panic::None);

        if has_section(&docs, "Panics")
            && body.is_some()
            && !self.reach.backed(self.file, line)
            && can_panic == Panic::None
        {
            self.hits.push(Hit {
                kind: "panics-doc-unbacked",
                item: item.clone(),
                key: "Panics".to_string(),
                detail: "documents a `# Panics` section over a body with no panic, \
                         index, or assertion site"
                    .to_string(),
                file: self.file.to_string(),
                line,
                score: 0.80,
            });
        }
        if is_pub && can_panic == Panic::Explicit && !has_section(&docs, "Panics") {
            self.hits.push(Hit {
                kind: "panics-undocumented",
                item: item.clone(),
                key: "Panics".to_string(),
                detail: "a documented `pub` fn that can panic, with no `# Panics` section"
                    .to_string(),
                file: self.file.to_string(),
                line,
                score: 0.45,
            });
        }
        if has_section(&docs, "Errors") && !is_fallible(sig, self.aliases) {
            self.hits.push(Hit {
                kind: "errors-doc-unbacked",
                item: item.clone(),
                key: "Errors".to_string(),
                detail: format!(
                    "documents an `# Errors` section, but returns {}",
                    match &sig.output {
                        syn::ReturnType::Default => "nothing".to_string(),
                        syn::ReturnType::Type(_, t) => crate::ast::type_to_string(t),
                    }
                ),
                file: self.file.to_string(),
                line,
                score: 0.85,
            });
        }
        if self.check_names {
            let known = signature_names(sig);
            let params = param_names(sig);
            let ticked = backticked_idents(&docs);
            // The discriminator the first cut lacked: unless this doc already
            // backticks a real parameter, there is no evidence the author
            // backticks parameters at all, and every identifier in it is prose.
            if !ticked.iter().any(|t| params.contains(t)) {
                return;
            }
            let own: Vec<String> = crate::concepts::words_of(&name);
            let locals = body.map(local_bindings).unwrap_or_default();
            for id in ticked {
                // Upper case anywhere means a type or a constant, which is
                // somebody's API and not this function's parameter.
                if id.chars().count() < 3
                    || id.chars().any(|c| c.is_uppercase())
                    || known.contains(&id)
                    || RUST_WORDS.contains(&id.as_str())
                    || own.contains(&id.to_lowercase())
                    || locals.contains(&id)
                    || self.idx.knows_name(&id)
                {
                    continue;
                }
                self.hits.push(Hit {
                    kind: "stale-name",
                    item: item.clone(),
                    key: id.clone(),
                    detail: format!(
                        "docs name `{}`, which is not in the signature and not an item \
                         in the scanned tree",
                        id
                    ),
                    file: self.file.to_string(),
                    line,
                    score: 0.50,
                });
            }
        }
    }
}

impl<'ast> Visit<'ast> for DocVisitor<'_> {
    scope_visits!(item_mod, item_impl, item_trait);

    fn_visits!(before check; item_fn, impl_item_fn);

    /// Written out rather than generated, because the argument it passes is a
    /// decision this check makes and the macro must not make for it: a trait
    /// method's doc describes the *contract*, and its default body is one
    /// implementation of that contract. So `# Panics` over a defaulted method
    /// that does not itself panic is a statement about implementors, not a
    /// contradiction — and the body is deliberately withheld (`None`).
    fn visit_trait_item_fn(&mut self, i: &'ast syn::TraitItemFn) {
        self.check(&i.attrs, &i.sig, None, true);
        visit::visit_trait_item_fn(self, i);
    }
}

pub struct Opts {
    /// Run the `stale-name` class. **Off** by default — see the module header
    /// for the measurement that decided it.
    pub names: bool,
    pub min_score: f64,
}

pub fn run(ctx: &AnalysisCtx, opts: &Opts) -> anyhow::Result<usize> {
    Ok(run_counted(ctx, opts)?.total)
}

pub fn run_counted(ctx: &AnalysisCtx, opts: &Opts) -> anyhow::Result<Counts> {
    let mut hits: Vec<Hit> = Vec::new();
    let reach = PanicReach::of(ctx.files);
    let aliases = fallible_aliases(ctx.files);
    for f in ctx.files {
        let mut v = DocVisitor {
            file: &display_path(&f.path),
            scope: ScopeTracker::new(f.module.as_str()).with_spans(ctx.spans),
            idx: ctx.idx,
            check_names: opts.names,
            reach: &reach,
            aliases: &aliases,
            hits: Vec::new(),
        };
        v.visit_file(&f.ast);
        hits.extend(v.hits);
    }
    let scanned = documented_fns(ctx.files);

    ctx.retain_changed(&mut hits, |h| h.file.as_str());
    // The tier `audit` gates on is applied below — after this retain, because a
    // suppressed row must not be counted at all. Telling the ledger which side
    // of it each hit falls on is what makes `hits` mean "suppressed something
    // the audit battery would have gated on", which is what the column claims.
    let waived = ctx.retain_unsuppressed_tiered(
        "doc-drift",
        &mut hits,
        |h| crate::suppress::Site::keyed(h.file.as_str(), h.line, &h.key),
        |h| h.score >= opts.min_score && h.score >= GATING_SCORE,
    );
    let below = {
        let n = hits.len();
        hits.retain(|h| h.score >= opts.min_score);
        n - hits.len()
    };

    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.key.cmp(&b.key))
    });

    if !ctx.summary {
        let today = crate::suppress::Date::today();
        for h in &hits {
            row!(
                ctx.out,
                "kind" => h.kind,
                "score" => format!("{:.2}", h.score),
                "at" => site(&h.file, h.line),
                "fn" => h.item.clone(),
                "detail" => h.detail.clone(),
            );
            ctx.suggest("doc-drift", Some(&h.key), today, (&h.file, h.line));
        }
    }

    let gating = hits.iter().filter(|h| h.score >= GATING_SCORE).count();
    let mut by_kind: std::collections::BTreeMap<&str, usize> = Default::default();
    for h in &hits {
        *by_kind.entry(h.kind).or_insert(0) += 1;
    }
    ctx.out.summary(&format!(
        "({} doc/code disagreement(s){}{}; {}; {} documented fn(s) scanned{}; \
         explain: doc-drift)",
        hits.len(),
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
        if by_kind.is_empty() {
            "no classes fired".to_string()
        } else {
            by_kind
                .iter()
                .map(|(k, n)| format!("{}={}", k, n))
                .collect::<Vec<_>>()
                .join(", ")
        },
        scanned,
        ctx.waived_note(waived)
    ));
    Ok(Counts {
        total: hits.len(),
        gating,
    })
}

/// A call, as far as the code says which fn it reaches.
enum Callee {
    /// `Type::f(…)`, `Self::f(…)`, or `x.f(…)` where `x`'s type is written
    /// down (`self`, a field of `self`, a parameter): the type's own `f`, when
    /// the tree declares one, else `f` by name.
    Typed { ty: String, name: String },
    /// `f(…)`, `module::f(…)`, or a method on a receiver of unknown type.
    Named(String),
    /// A path that resolves, through the file's `use` lines, to a crate
    /// outside the tree and the standard library: `token::mint_keyed(…)` with
    /// `use fleetcrypt::token`. Its source is not read, so it may panic.
    Outside,
}

/// One fn of the tree: whether it panics on its own (a panic site, or a
/// `# Panics` section saying so) and what it calls.
struct FnNode {
    file: String,
    line: usize,
    /// `Type::f` for a fn in an `impl Type`, `None` otherwise.
    typed: Option<String>,
    name: String,
    panics_here: bool,
    calls: Vec<Callee>,
}

/// Which fns call something that can panic, through any depth of calls.
///
/// A `# Panics` section over a body that calls a panicking fn is backed:
/// `new` whose whole body is `Node::with_snapshot(..)`, which asserts, panics
/// as its section says (FIELD_REPORTS 2026-12-07 #49). And so is one reached
/// two calls down (`Key32::generate()` → `random::array()` → `random::fill`'s
/// `panic!`), or through a method on a typed field or parameter
/// (`self.key.sign(…)`, `signer.sign(…)` with `signer: &CmsSigner`), where
/// the type picks the one `sign` of five (FIELD_REPORTS 2026-12-09 #89).
///
/// A call the code does not tie to a declaration counts by name, and only
/// when every declaration of the name can panic, so a call is evidence only
/// when the name means one thing.
struct PanicReach {
    /// `(file, line of the fn's name)` of every fn whose body calls a fn that
    /// can panic.
    backed: std::collections::HashSet<(String, usize)>,
}

impl PanicReach {
    fn of(files: &[ParsedFile]) -> Self {
        let fields = struct_fields(files);
        let tree = tree_names(files);
        let mut nodes: Vec<FnNode> = Vec::new();
        for f in files {
            let imports = import_heads(&f.ast);
            let mut v = FnCollector {
                file: display_path(&f.path),
                fields: &fields,
                tree: &tree,
                imports: &imports,
                impls: Vec::new(),
                out: &mut nodes,
            };
            v.visit_file(&f.ast);
        }
        let typed_known: std::collections::HashSet<&str> =
            nodes.iter().filter_map(|n| n.typed.as_deref()).collect();
        let mut panics: Vec<bool> = nodes.iter().map(|n| n.panics_here).collect();
        loop {
            // A name is evidence when every declaration of it can panic.
            let mut by_name: std::collections::HashMap<&str, bool> = Default::default();
            let mut by_type: std::collections::HashSet<&str> = Default::default();
            for (n, &p) in nodes.iter().zip(&panics) {
                by_name
                    .entry(n.name.as_str())
                    .and_modify(|all| *all &= p)
                    .or_insert(p);
                if p {
                    if let Some(t) = n.typed.as_deref() {
                        by_type.insert(t);
                    }
                }
            }
            let reaches = |c: &Callee| match c {
                Callee::Typed { ty, name } => {
                    let key = format!("{ty}::{name}");
                    if typed_known.contains(key.as_str()) {
                        by_type.contains(key.as_str())
                    } else {
                        by_name.get(name.as_str()).copied().unwrap_or(false)
                    }
                }
                Callee::Named(name) => by_name.get(name.as_str()).copied().unwrap_or(false),
                // Backs the fn that makes the call, and goes no further: a
                // dependency is not known to panic, and propagating "may"
                // through the graph would back every section in the tree.
                Callee::Outside => false,
            };
            let next: Vec<bool> = nodes
                .iter()
                .zip(&panics)
                .map(|(n, &p)| p || n.calls.iter().any(reaches))
                .collect();
            if next == panics {
                let backed = nodes
                    .iter()
                    .filter(|n| {
                        n.calls
                            .iter()
                            .any(|c| matches!(c, Callee::Outside) || reaches(c))
                    })
                    .map(|n| (n.file.clone(), n.line))
                    .collect();
                return Self { backed };
            }
            panics = next;
        }
    }

    /// Does the fn named at `file:line` call something that can panic?
    fn backed(&self, file: &str, line: usize) -> bool {
        self.backed.contains(&(file.to_string(), line))
    }
}

/// The type a written type stands for, by its last segment, through
/// references and the smart pointers that only hold it.
fn type_name(t: &syn::Type) -> Option<String> {
    match t {
        syn::Type::Reference(r) => type_name(&r.elem),
        syn::Type::Paren(p) => type_name(&p.elem),
        syn::Type::Path(p) => {
            let last = p.path.segments.last()?;
            let id = last.ident.to_string();
            if matches!(id.as_str(), "Box" | "Arc" | "Rc") {
                if let syn::PathArguments::AngleBracketed(a) = &last.arguments {
                    if let Some(syn::GenericArgument::Type(inner)) = a.args.first() {
                        return type_name(inner);
                    }
                }
            }
            Some(id)
        }
        _ => None,
    }
}

/// Every module and package name of the tree, hyphens as underscores: the
/// path heads that are not another crate.
fn tree_names(files: &[ParsedFile]) -> std::collections::HashSet<String> {
    struct V(std::collections::HashSet<String>);
    impl<'ast> Visit<'ast> for V {
        fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
            self.0.insert(m.ident.to_string());
            visit::visit_item_mod(self, m);
        }
    }
    let mut v = V(Default::default());
    for f in files {
        v.0.extend(f.module.split("::").map(|s| s.replace('-', "_")));
        v.visit_file(&f.ast);
    }
    v.0
}

/// A file's `use`d names → the first segment of the path each one names:
/// `use fleetcrypt::token::{self, mint_keyed}` gives `token` and
/// `mint_keyed` → `fleetcrypt`.
fn import_heads(file: &syn::File) -> std::collections::HashMap<String, String> {
    fn walk(
        t: &syn::UseTree,
        first: Option<&str>,
        last: Option<&str>,
        out: &mut std::collections::HashMap<String, String>,
    ) {
        match t {
            syn::UseTree::Path(p) => {
                let seg = p.ident.to_string();
                walk(&p.tree, Some(first.unwrap_or(&seg)), Some(&seg), out);
            }
            syn::UseTree::Name(n) => {
                let id = n.ident.to_string();
                if id == "self" {
                    if let (Some(f), Some(l)) = (first, last) {
                        out.insert(l.to_string(), f.to_string());
                    }
                } else {
                    out.insert(id.clone(), first.unwrap_or(&id).to_string());
                }
            }
            syn::UseTree::Rename(r) => {
                let id = r.ident.to_string();
                let head = if id == "self" {
                    last
                } else {
                    Some(id.as_str())
                };
                if let Some(h) = first.or(head) {
                    out.insert(r.rename.to_string(), h.to_string());
                }
            }
            syn::UseTree::Group(g) => {
                for t in &g.items {
                    walk(t, first, last, out);
                }
            }
            syn::UseTree::Glob(_) => {}
        }
    }
    struct V(std::collections::HashMap<String, String>);
    impl<'ast> Visit<'ast> for V {
        fn visit_item_use(&mut self, u: &'ast syn::ItemUse) {
            walk(&u.tree, None, None, &mut self.0);
        }
    }
    let mut v = V(Default::default());
    v.visit_file(file);
    v.0
}

/// Struct name → its named fields' types.
type Fields = std::collections::HashMap<String, std::collections::HashMap<String, String>>;

fn struct_fields(files: &[ParsedFile]) -> Fields {
    struct V(Fields);
    impl<'ast> Visit<'ast> for V {
        fn visit_item_struct(&mut self, s: &'ast syn::ItemStruct) {
            let fields = s
                .fields
                .iter()
                .filter_map(|f| Some((f.ident.as_ref()?.to_string(), type_name(&f.ty)?)))
                .collect();
            self.0.insert(s.ident.to_string(), fields);
            visit::visit_item_struct(self, s);
        }
    }
    let mut v = V(Fields::new());
    for f in files {
        v.visit_file(&f.ast);
    }
    v.0
}

struct FnCollector<'a> {
    file: String,
    fields: &'a Fields,
    /// Every module and package name of the tree, hyphens as underscores.
    tree: &'a std::collections::HashSet<String>,
    /// This file's `use`d names → the first segment of the path they name.
    imports: &'a std::collections::HashMap<String, String>,
    /// The `Self` type of each enclosing `impl`, innermost last.
    impls: Vec<Option<String>>,
    out: &'a mut Vec<FnNode>,
}

impl FnCollector<'_> {
    fn note(&mut self, attrs: &[syn::Attribute], sig: &syn::Signature, body: Option<&syn::Block>) {
        let self_ty = self.impls.last().cloned().flatten();
        let mut params: std::collections::HashMap<String, String> = Default::default();
        for a in &sig.inputs {
            if let syn::FnArg::Typed(t) = a {
                if let (syn::Pat::Ident(i), Some(ty)) = (&*t.pat, type_name(&t.ty)) {
                    params.insert(i.ident.to_string(), ty);
                }
            }
        }
        let calls = body
            .map(|b| {
                let mut c = CallCollector {
                    self_ty: self_ty.as_deref(),
                    fields: self.fields,
                    tree: self.tree,
                    imports: self.imports,
                    params: &params,
                    out: Vec::new(),
                };
                c.visit_block(b);
                c.out
            })
            .unwrap_or_default();
        let name = sig.ident.to_string();
        self.out.push(FnNode {
            file: self.file.clone(),
            line: line_of(&sig.ident),
            typed: self_ty.as_ref().map(|t| format!("{t}::{name}")),
            name,
            panics_here: body.is_some_and(|b| panics(b) != Panic::None)
                || has_section(&doc_lines(attrs), "Panics"),
            calls,
        });
    }
}

impl<'ast> Visit<'ast> for FnCollector<'_> {
    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        self.impls.push(type_name(&i.self_ty));
        visit::visit_item_impl(self, i);
        self.impls.pop();
    }
    fn visit_item_trait(&mut self, i: &'ast syn::ItemTrait) {
        self.impls.push(None);
        visit::visit_item_trait(self, i);
        self.impls.pop();
    }
    fn visit_item_fn(&mut self, i: &'ast syn::ItemFn) {
        // A free fn nested in a method is not the impl's.
        self.impls.push(None);
        self.note(&i.attrs, &i.sig, Some(&i.block));
        visit::visit_item_fn(self, i);
        self.impls.pop();
    }
    fn visit_impl_item_fn(&mut self, i: &'ast syn::ImplItemFn) {
        self.note(&i.attrs, &i.sig, Some(&i.block));
        visit::visit_impl_item_fn(self, i);
    }
    fn visit_trait_item_fn(&mut self, i: &'ast syn::TraitItemFn) {
        self.note(&i.attrs, &i.sig, i.default.as_ref());
        visit::visit_trait_item_fn(self, i);
    }
}

struct CallCollector<'a> {
    self_ty: Option<&'a str>,
    fields: &'a Fields,
    tree: &'a std::collections::HashSet<String>,
    imports: &'a std::collections::HashMap<String, String>,
    params: &'a std::collections::HashMap<String, String>,
    out: Vec<Callee>,
}

impl CallCollector<'_> {
    /// Does a call path start in a crate outside the tree and the standard
    /// library? Its head is resolved through the file's `use` lines first, so
    /// `token::mint_keyed` with `use fleetcrypt::token` and a bare `mint_keyed`
    /// with `use fleetcrypt::token::mint_keyed` both are.
    fn is_outside(&self, segs: &[String]) -> bool {
        let Some(head) = segs.first() else {
            return false;
        };
        let first = match self.imports.get(head) {
            Some(f) => f.as_str(),
            // A bare name nothing imports is a fn of this module.
            None if segs.len() == 1 => return false,
            None => head.as_str(),
        };
        first.starts_with(|c: char| c.is_ascii_lowercase())
            && !matches!(
                first,
                "crate"
                    | "self"
                    | "super"
                    | "std"
                    | "core"
                    | "alloc"
                    | "u8"
                    | "u16"
                    | "u32"
                    | "u64"
                    | "u128"
                    | "usize"
                    | "i8"
                    | "i16"
                    | "i32"
                    | "i64"
                    | "i128"
                    | "isize"
                    | "f32"
                    | "f64"
                    | "bool"
                    | "char"
                    | "str"
            )
            && !self.tree.contains(first)
    }

    /// The written type of a receiver: `self`, `self.field`, a parameter.
    fn receiver_type(&self, e: &syn::Expr) -> Option<String> {
        match e {
            syn::Expr::Paren(p) => self.receiver_type(&p.expr),
            syn::Expr::Reference(r) => self.receiver_type(&r.expr),
            syn::Expr::Path(p) => {
                let id = p.path.get_ident()?.to_string();
                if id == "self" {
                    self.self_ty.map(str::to_string)
                } else {
                    self.params.get(&id).cloned()
                }
            }
            syn::Expr::Field(f) => {
                let owner = self.receiver_type(&f.base)?;
                let syn::Member::Named(m) = &f.member else {
                    return None;
                };
                self.fields.get(&owner)?.get(&m.to_string()).cloned()
            }
            _ => None,
        }
    }
}

impl<'ast> Visit<'ast> for CallCollector<'_> {
    fn visit_expr_call(&mut self, c: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = &*c.func {
            let segs: Vec<String> = p
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect();
            if let Some(name) = segs.last().cloned() {
                let owner = segs.len().checked_sub(2).map(|i| segs[i].as_str());
                let ty = match owner {
                    Some("Self") => self.self_ty.map(str::to_string),
                    Some(t) if t.starts_with(|ch: char| ch.is_ascii_uppercase()) => {
                        Some(t.to_string())
                    }
                    _ => None,
                };
                self.out.push(match ty {
                    Some(ty) => Callee::Typed { ty, name },
                    None if self.is_outside(&segs) => Callee::Outside,
                    None => Callee::Named(name),
                });
            }
        }
        visit::visit_expr_call(self, c);
    }
    fn visit_expr_method_call(&mut self, c: &'ast syn::ExprMethodCall) {
        let name = c.method.to_string();
        self.out.push(match self.receiver_type(&c.receiver) {
            Some(ty) => Callee::Typed { ty, name },
            None => Callee::Named(name),
        });
        visit::visit_expr_method_call(self, c);
    }
}

/// How many fns carry a doc comment — the denominator this check works over.
/// Reported so a zero result reads as "nothing disagreed" rather than
/// "nothing was looked at".
fn documented_fns(files: &[ParsedFile]) -> usize {
    struct V(usize);
    impl V {
        fn count(
            &mut self,
            attrs: &[syn::Attribute],
            _sig: &syn::Signature,
            _body: Option<&syn::Block>,
            _is_pub: bool,
        ) {
            self.0 += usize::from(!doc_lines(attrs).is_empty());
        }
    }
    impl<'ast> Visit<'ast> for V {
        fn_visits!(before count; item_fn, impl_item_fn, trait_item_fn);
    }
    let mut v = V(0);
    for f in files {
        v.visit_file(&f.ast);
    }
    v.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits_of(src: &str, names: bool) -> Vec<Hit> {
        let ast = syn::parse_file(src).expect("parse");
        let pf = ParsedFile {
            path: std::path::PathBuf::from("src/t.rs"),
            ast,
            module: "t".into(),
            derived: Default::default(),
        };
        let files = vec![pf];
        let idx = crate::index::NameIndex::build(&files);
        let reach = PanicReach::of(&files);
        let aliases = fallible_aliases(&files);
        let mut v = DocVisitor {
            file: "src/t.rs",
            scope: ScopeTracker::new("t"),
            idx: &idx,
            check_names: names,
            reach: &reach,
            aliases: &aliases,
            hits: Vec::new(),
        };
        v.visit_file(&files[0].ast);
        v.hits
    }

    fn kinds(src: &str, names: bool) -> Vec<&'static str> {
        hits_of(src, names).into_iter().map(|h| h.kind).collect()
    }

    /// The sentence that survives the refactor that removed the panic.
    #[test]
    fn a_panics_section_over_a_body_that_cannot_panic_is_reported() {
        assert_eq!(
            kinds(
                "/// Does a thing.\n///\n/// # Panics\n///\n/// Never, actually.\n\
                 pub fn f(x: u32) -> u32 { x + 1 }",
                false
            ),
            ["panics-doc-unbacked"]
        );
    }

    /// FIELD_REPORTS 2026-12-07 #49: a body that is one call of a sibling
    /// that asserts is backed; a call of a name that cannot panic is not.
    #[test]
    fn a_panics_section_over_a_call_of_a_panicking_sibling_is_backed() {
        let src = "pub struct Node;\n\
             impl Node {\n\
             /// A node as it starts.\n///\n/// # Panics\n///\n/// On a term after the stored one.\n\
             pub fn new(t: u64) -> Node { Node::with_snapshot(t, None) }\n\
             /// A node with its snapshot.\n///\n/// # Panics\n///\n/// On a term after the stored one.\n\
             pub fn with_snapshot(t: u64, s: Option<u64>) -> Node { assert!(s.is_none_or(|s| s <= t)); Node }\n\
             /// A node that never fails.\n///\n/// # Panics\n///\n/// Never, actually.\n\
             pub fn quiet(t: u64) -> Node { Node::plain(t) }\n\
             pub fn plain(_t: u64) -> Node { Node }\n\
             }";
        let hits = hits_of(src, false);
        let unbacked: Vec<&str> = hits
            .iter()
            .filter(|h| h.kind == "panics-doc-unbacked")
            .map(|h| h.item.as_str())
            .collect();
        assert_eq!(unbacked, ["t::Node::quiet"], "{unbacked:?}");
    }

    /// FIELD_REPORTS 2026-12-09 #89: a panic two calls down, or through a
    /// method on a typed field or parameter, backs the section; the type
    /// picks one `sign` of several, so a field whose `sign` cannot panic
    /// does not.
    #[test]
    fn a_panic_reached_through_a_typed_receiver_or_two_calls_down_is_backed() {
        let src = "mod random {\n\
             pub fn fill(b: &mut [u8]) { if b.is_empty() { panic!(\"rng\") } }\n\
             pub fn array() -> [u8; 32] { let mut a = [0; 32]; fill(&mut a); a }\n\
             }\n\
             pub struct Key32([u8; 32]);\n\
             impl Key32 { pub fn generate() -> Self { Self(random::array()) } }\n\
             pub struct SessionKey(Key32);\n\
             impl SessionKey {\n\
             /// A fresh key.\n///\n/// # Panics\n///\n/// If the rng fails.\n\
             pub fn generate() -> Self { Self(Key32::generate()) }\n\
             }\n\
             pub struct Es256Key;\n\
             impl Es256Key { pub fn sign(&self, c: &str) -> String { if c.is_empty() { panic!(\"x\") } c.into() } }\n\
             pub struct Hmac;\n\
             impl Hmac { pub fn sign(&self, c: &str) -> String { c.into() } }\n\
             pub struct ProviderToken { key: Es256Key, mac: Hmac }\n\
             impl ProviderToken {\n\
             /// A token.\n///\n/// # Panics\n///\n/// If signing fails.\n\
             pub fn token(&self) -> String { self.key.sign(\"c\") }\n\
             /// A tag.\n///\n/// # Panics\n///\n/// Never, actually.\n\
             pub fn tag(&self) -> String { self.mac.sign(\"c\") }\n\
             }\n\
             /// Signs.\n///\n/// # Panics\n///\n/// If signing fails.\n\
             pub fn sign_detached(signer: &Es256Key) -> String { signer.sign(\"c\") }\n";
        let hits = hits_of(src, false);
        let unbacked: Vec<&str> = hits
            .iter()
            .filter(|h| h.kind == "panics-doc-unbacked")
            .map(|h| h.item.as_str())
            .collect();
        assert_eq!(unbacked, ["t::ProviderToken::tag"], "{unbacked:?}");
    }

    /// FIELD_REPORTS 2026-12-10 #91: a call into a dependency, whose source
    /// is not read, may panic, so it backs the section over the fn that makes
    /// it; a call into `std` does not, and neither does a tree helper that
    /// makes such a call, since "may" is not propagated.
    #[test]
    fn a_direct_call_into_a_dependency_backs_a_panics_section() {
        let src = "use fleetcrypt::token::{self, KeyedPrefix};\n\
             use fleetcrypt::random::array;\n\
             /// Issues.\n///\n/// # Panics\n///\n/// If the rng fails.\n\
             pub fn issue(p: &KeyedPrefix) -> String { token::mint_keyed(p) }\n\
             /// Bytes.\n///\n/// # Panics\n///\n/// If the rng fails.\n\
             pub fn bytes() -> [u8; 32] { array() }\n\
             /// Reads.\n///\n/// # Panics\n///\n/// Never, actually.\n\
             pub fn load() -> Vec<u8> { std::fs::read(\"x\").unwrap_or_default() }\n\
             /// Wraps.\n///\n/// # Panics\n///\n/// Never, actually.\n\
             pub fn wraps() -> [u8; 32] { helper() }\n\
             fn helper() -> [u8; 32] { array() }\n";
        let hits = hits_of(src, false);
        let unbacked: Vec<&str> = hits
            .iter()
            .filter(|h| h.kind == "panics-doc-unbacked")
            .map(|h| h.item.as_str())
            .collect();
        assert_eq!(unbacked, ["t::load", "t::wraps"], "{unbacked:?}");
    }

    #[test]
    fn a_panics_section_with_a_real_panic_is_clean() {
        assert!(kinds(
            "/// Does a thing.\n///\n/// # Panics\n///\n/// On empty input.\n\
             pub fn f(v: &[u32]) -> u32 { v[0] }",
            false
        )
        .is_empty());
    }

    #[test]
    fn a_documented_pub_fn_that_panics_without_saying_so_is_reported() {
        assert_eq!(
            kinds(
                "/// Reads it.\npub fn f(v: &[u32]) -> u32 { *v.first().unwrap() }",
                false
            ),
            ["panics-undocumented"]
        );
    }

    /// The asymmetry, measured: fifteen rows on this codebase were fns that
    /// slice with a length they just computed. Demanding a `# Panics` section
    /// from those is an opinion about indexing, not a doc/code disagreement.
    #[test]
    fn indexing_alone_does_not_demand_a_panics_section() {
        assert!(kinds("/// Reads it.\npub fn f(v: &[u32]) -> u32 { v[0] }", false).is_empty());
    }

    /// The class that made this check 97% noise on a real codebase: an
    /// `.expect` naming its own invariant is the invariant written down, and a
    /// `# Panics` heading repeating it is churn.
    #[test]
    fn an_expect_naming_its_invariant_does_not_demand_a_panics_section() {
        assert!(kinds(
            "/// Converts it.\npub fn f(n: usize) -> u32 { u32::try_from(n).expect(\"u32 fits usize\") }",
            false
        )
        .is_empty());
        // …but the bare form records nothing, so the doc is the only place the
        // invariant could live.
        assert_eq!(
            kinds(
                "/// Converts it.\npub fn f(n: usize) -> u32 { u32::try_from(n).unwrap() }",
                false
            ),
            ["panics-undocumented"]
        );
        // …and an `.expect` still *backs* a heading somebody wrote.
        assert!(kinds(
            "/// Converts it.\n///\n/// # Panics\n///\n/// Never on 64-bit.\n\
             pub fn f(n: usize) -> u32 { u32::try_from(n).expect(\"fits\") }",
            false
        )
        .is_empty());
    }

    /// And the poisoned-lock idiom, which `panics` also declines to report.
    #[test]
    fn a_poisoned_lock_unwrap_does_not_demand_a_panics_section() {
        assert!(kinds(
            "/// Reads it.\npub fn f() -> usize { *STATE.lock().unwrap() }",
            false
        )
        .is_empty());
        // …but an unwrap on anything else still does.
        assert_eq!(
            kinds(
                "/// Reads it.\npub fn f(s: &str) -> u8 { s.parse().unwrap() }",
                false
            ),
            ["panics-undocumented"]
        );
    }

    /// …but it still backs a `# Panics` section somebody wrote, or the same
    /// mistake fires in the other direction.
    #[test]
    fn indexing_does_back_a_panics_section() {
        assert!(kinds(
            "/// Reads it.\n///\n/// # Panics\n///\n/// On empty input.\n\
             pub fn f(v: &[u32]) -> u32 { v[0] }",
            false
        )
        .is_empty());
    }

    /// An undocumented fn is undocumented, not drifted. There is no claim to
    /// contradict, and flagging it would turn this into a style lint.
    #[test]
    fn an_undocumented_fn_is_not_a_doc_drift_finding() {
        assert!(kinds("pub fn f(v: &[u32]) -> u32 { v[0] }", false).is_empty());
    }

    /// FIELD_REPORTS 2026-12-08 #58: the crate's own alias of `Result`, and
    /// an alias of that alias, back an `# Errors` section; an alias of a
    /// plain type does not.
    #[test]
    fn an_errors_section_over_an_alias_of_result_is_backed() {
        let src = "pub struct Refused;\n\
             pub type Res<T = ()> = Result<T, Refused>;\n\
             pub type Again<T> = Res<T>;\n\
             pub type Count = u32;\n\
             /// A name.\n///\n/// # Errors\n///\n/// When empty.\npub fn name(n: &str) -> Res<String> { Ok(n.into()) }\n\
             /// A name.\n///\n/// # Errors\n///\n/// When empty.\npub fn again(n: &str) -> Again<String> { Ok(n.into()) }\n\
             /// A count.\n///\n/// # Errors\n///\n/// Never.\npub fn count() -> Count { 1 }\n";
        let unbacked: Vec<String> = hits_of(src, false)
            .into_iter()
            .filter(|h| h.kind == "errors-doc-unbacked")
            .map(|h| h.item)
            .collect();
        assert_eq!(unbacked, ["t::count"], "{unbacked:?}");
    }

    #[test]
    fn an_errors_section_on_an_infallible_fn_is_reported() {
        assert_eq!(
            kinds(
                "/// Does it.\n///\n/// # Errors\n///\n/// Never.\npub fn f() -> u32 { 1 }",
                false
            ),
            ["errors-doc-unbacked"]
        );
        assert!(kinds(
            "/// Does it.\n///\n/// # Errors\n///\n/// On IO failure.\n\
             pub fn f() -> Result<u32, E> { Ok(1) }",
            false
        )
        .is_empty());
    }

    /// What a rename leaves behind.
    #[test]
    fn a_doc_naming_a_parameter_that_no_longer_exists_is_reported() {
        let h = hits_of(
            "/// Splits on `sep` and keeps `limit` pieces.\n\
             pub fn split(text: &str, sep: char) -> Vec<&str> { Vec::new() }",
            true,
        );
        assert_eq!(
            h.len(),
            1,
            "{:?}",
            h.iter().map(|x| &x.key).collect::<Vec<_>>()
        );
        assert_eq!(h[0].key, "limit");
    }

    #[test]
    fn a_doc_naming_a_real_parameter_or_a_real_item_is_clean() {
        assert!(kinds(
            "pub struct Splitter;\n\
             /// Splits `text` on `sep` using a `Splitter`.\n\
             pub fn split(text: &str, sep: char) -> Vec<&str> { Vec::new() }",
            true
        )
        .is_empty());
    }

    /// Example code inside a doc test names whatever it likes.
    #[test]
    fn identifiers_inside_a_code_block_are_not_stale_names() {
        assert!(kinds(
            "/// Splits.\n///\n/// ```\n/// let whatever_local = 1;\n/// ```\n\
             pub fn split(text: &str) -> Vec<&str> { Vec::new() }",
            true
        )
        .is_empty());
    }

    /// A doc that explains its own implementation is documentation working.
    #[test]
    fn a_doc_naming_a_local_of_its_own_body_is_clean() {
        assert!(kinds(
            "/// Splits `text`, and without the `seen` set it would loop.\n\
             pub fn split(text: &str) -> usize { let seen = 1; seen }",
            true
        )
        .is_empty());
    }

    /// The evidence that makes a non-parameter suspicious at all: this author
    /// backticks parameters here. Without it, every doc comment in a
    /// prose-heavy codebase is a finding — 205 of them on this one.
    #[test]
    fn a_doc_that_backticks_no_parameter_is_not_read_for_stale_names() {
        assert!(kinds(
            "/// Uses `saturating_add` because of how `awk` handles it.\n\
             pub fn inc(x: u32) -> u32 { x + 1 }",
            true
        )
        .is_empty());
    }

    #[test]
    fn a_qualified_path_in_backticks_is_prose_not_a_parameter() {
        assert!(kinds(
            "/// See `Foo::bar` and `baz()` for details.\npub fn f(x: u32) -> u32 { x }",
            true
        )
        .is_empty());
    }

    #[test]
    fn a_trait_methods_default_body_does_not_back_its_panics_section() {
        // The doc describes the contract implementors must meet; the default
        // body is one implementation of it, so there is nothing to contradict.
        assert!(kinds(
            "pub trait T {\n/// Does it.\n///\n/// # Panics\n///\n/// On bad input.\n\
             fn f(&self, x: u32) -> u32 { x }\n}",
            false
        )
        .is_empty());
    }
}
