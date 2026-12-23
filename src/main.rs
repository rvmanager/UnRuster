use std::path::PathBuf;

use anyhow::Result;
use clap::{Args, Parser, Subcommand};

mod arith_drift;
mod ast;
mod audit;
mod baseline;
mod builder_drift;
mod cache;
mod callers;
mod cascade;
mod casts;
mod catch_all;
mod cfg_eval;
mod clones;
mod concepts;
mod config_drift;
mod context;
mod contract_drift;
mod conversion_pairs;
mod conversions;
mod corpus;
mod crate_advice;
mod crate_versions;
mod dead_code;
mod divergence;
mod doc_drift;
mod emit;
mod error_swallows;
mod explain;
mod facts;
mod field_uses;
mod fields;
mod fingerprint;
mod gate;
mod hook;
mod impls;
mod index;
mod inventory;
mod macro_scan;
mod markup;
mod metrics;
mod module_uses;
mod near_clones;
mod oracle;
mod orphans;
mod outline;
mod panics;
mod parallel_matches;
mod parse;
mod pass_through;
mod pool_tx;
mod pure_fns;
mod self_check;
mod semantic;
mod show;
mod shutdown;
mod similar;
mod stringly;
mod suppress;
mod takes_mut;
mod tests_cmd;
mod type_refs;
mod uuid_not_v7;
mod validation;
mod variants;
mod vocabulary;
mod waivers_cmd;
mod workspace;

use crate::emit::row;

use context::AnalysisCtx;
use emit::Format;
use parse::Scope;

#[derive(Parser)]
#[command(
    name = "unruster",
    about = "Query a Rust codebase: inventory, callers/callees, field uses, variants, impls, metrics, dead-code.",
    // The 294-line design playbook used to live here. clap prints long_about
    // *before* the command list, which pushed `Commands:` to line 297 of a
    // 364-line help — past where any reader (or agent running `help | head`)
    // ever looked, so half the tool was undiscoverable. The playbook now has
    // its own subcommand; this is a ~40-line orientation instead.
    long_about = include_str!("quickstart.txt"),
    version
)]
struct Cli {
    /// Root directory (or file) to scan. Respects .gitignore.
    // `global` like every other flag here. Without it `unruster metrics -r
    // Warden` is a hard clap error ("unexpected argument '-r' found") while
    // the quickstart lists `-r/--root` under GLOBAL FLAGS — so the help was
    // wrong about the one flag people reach for first.
    #[arg(long, short = 'r', global = true, default_value = ".")]
    root: PathBuf,

    /// Cap how many rows each section lists. The summary still counts every
    /// finding, and the cap announces itself — a silent truncation reads as
    /// "that is all there is".
    ///
    /// `--top 0` lifts the cap, the same way `--max-lines 0` does. It used to
    /// mean "cap at zero" here and "all of it" in `contract-drift`, so the same
    /// flag emptied one command's output and filled another's. Nothing wanted
    /// the literal reading — `--summary` is how you ask for no rows.
    ///
    /// Global because it was 23 per-command copies that had drifted into three
    /// behaviours: uncapped, capped-at-20 (`metrics`), and absent from
    /// `error-swallows`, the highest-volume check in the tool.
    #[arg(long, global = true, value_name = "N")]
    top: Option<usize>,

    /// Test-code scope: production (default), tests, or all.
    /// Aliases: `prod` = production, `test` = tests. `tests` holds test files
    /// and crates whole, and the test code of production files: an inline
    /// `#[cfg(test)] mod tests { … }`, a `#[test]` or `#[cfg(test)]` item, a
    /// file only a `#[cfg(test)] mod x;` line reaches.
    ///
    /// The usage queries — `callers`, `callees`, `co-call`, `field-uses`,
    /// `type-refs`, `takes-mut`, `module-uses`, `variants` — default to `all`
    /// instead: "who uses this" asked before a signature changes wants the
    /// tests in the answer, and the note that used to say so was followed by
    /// a `--scope all` rerun nearly every time it appeared.
    #[arg(long, global = true, value_enum, default_value = "production")]
    scope: Scope,

    /// `--cfg KEY` or `--cfg KEY=VALUE` (repeatable). Items whose cfg
    /// evaluates to definitively False under this env are stripped. Unknown
    /// keys (no `--cfg` provided) leave the item in (best-effort).
    #[arg(long, global = true)]
    cfg: Vec<String>,

    /// Exclude files matching this glob, relative to the root (repeatable),
    /// e.g. `--exclude 'vendor/**'`. Applied on top of .gitignore.
    #[arg(long, global = true)]
    exclude: Vec<String>,

    /// Skip per-row output; print only the summary line on stderr.
    #[arg(long, global = true)]
    summary: bool,

    /// Render each row's enclosing-fn label as `name@start-end` source lines,
    /// so the relevant body can be read directly (`sed -n 'start,endp'`).
    ///
    /// `outline` and `at` print spans with or without it: those two are read
    /// *from* rather than scanned, and an entry without its end line sends the
    /// reader back to guessing the range.
    #[arg(long, global = true)]
    spans: bool,

    /// Keep only rows in files changed vs this git ref (e.g. `HEAD~1`,
    /// `main`); untracked files count as changed. Applies to site-listing
    /// commands (incl. everything `audit` runs); git is the only state read.
    #[arg(long, global = true, value_name = "GIT_REF")]
    changed_since: Option<String>,

    /// Print ±N source lines beneath each finding row (`>` marks the site),
    /// so small findings need no follow-up file reads.
    #[arg(long, global = true, value_name = "N")]
    context: Option<usize>,

    /// Output shape. `tsv` (default) streams tab-separated rows; `json` emits
    /// one document with `file`/`line` and numeric columns as real fields, so
    /// cross-row filtering and ranking need no `awk`.
    ///
    /// The enclosing function of a site is `in_fn`. It was `context` until
    /// 0.1.83, which collided with `--context`'s snippet lines and cost a
    /// reader's first grouping script a `KeyError: 'item'` — the name said
    /// "surrounding text" where the value is a qualified path.
    #[arg(long, global = true, value_enum, default_value = "tsv")]
    format: Format,

    /// Shorthand for `--format json`.
    #[arg(long, global = true, conflicts_with = "format")]
    json: bool,

    /// Send the summary line to stdout instead of stderr, so one redirect
    /// captures the whole run. Notes are on stdout already — they say what
    /// the rows leave out, and `2>/dev/null` used to erase them.
    #[arg(long, global = true)]
    all_stdout: bool,

    /// Ignore `// unruster: ok` waiver comments and report every site.
    #[arg(long, global = true)]
    no_suppress: bool,

    /// Print the exact `// unruster: ok(…)` comment that would retire each
    /// row — right check, right key, today's date filled in. Paste it above
    /// the item (item scope) or on the line (site scope).
    #[arg(long, global = true)]
    suggest_waivers: bool,

    /// Add the stable `fp` column to TSV rows. A fingerprint identifies a
    /// finding without its line number, so two runs can be compared across an
    /// edit — `--json` always carries it. Off by default for TSV because a new
    /// column breaks existing `awk`.
    #[arg(long, global = true)]
    fingerprints: bool,

    /// Exit 1 when the command reports one or more findings (0 = clean,
    /// 2 = error/unknown target). For scripted/agent loops:
    /// `until unruster --fail-on-findings <cmd>; do fix; done`.
    #[arg(long, global = true)]
    fail_on_findings: bool,

    /// Do not read or write `~/.unruster_cache`.
    ///
    /// The cache holds per-file derived facts keyed by the *content hash* of
    /// the file, so a hit is by construction the same bytes that produced it
    /// and can change no answer — it exists so `gate` can run in front of an
    /// edit without re-parsing the tree. This flag is for proving that: a run
    /// with it and a run without it must agree, and `self-check` says so.
    #[arg(long, global = true)]
    no_cache: bool,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// One-shot ranked sweep: run the whole check battery (divergence,
    /// enum-coverage --all, dead-code, conversion-pairs, uuid-not-v7, error-swallows,
    /// shutdown, pool-in-transaction, clones, config-drift, builder-drift, data-loss casts, stringly, god
    /// fns, pass-through) as severity-ordered sections. Exits 1 while gating
    /// findings remain — the agent-loop entry point:
    /// `until unruster audit; do <fix>; done`. `error-swallows` and `clones`
    /// gate on their top-scoring rows only; `--strict` promotes every advisory
    /// row to gating.
    Audit(AuditArgs),
    /// Sibling builder chains, one missing a step. `config-drift` for method
    /// chains: groups every `Type::ctor(args).a().b()` by constructor *and its
    /// constant arguments*, then reports the calls some chains make and others
    /// omit. Ranks a single missing call between two chains in one function
    /// above a broad difference across the tree.
    BuilderDrift(BuilderDriftArgs),
    /// Same struct, built two ways. Groups every `Foo { … }` literal by type
    /// and reports the fields whose constant values disagree across sites —
    /// the `divergence` thesis applied to configuration rather than enum
    /// dispatch. Ranks a one-field disagreement between two configurations
    /// above a broad one, and demotes literals that vary on purpose.
    ConfigDrift(ConfigDriftArgs),
    /// The same function body written out more than once. Groups every fn by
    /// its body after alpha-renaming locals — so a copy-paste that renamed the
    /// variables still groups — and ranks by how much is duplicated, how many
    /// times, and whether the copies share a name and a directory. Called names
    /// and literals are compared verbatim, so a group is functions that do the
    /// same thing to the same APIs, not merely functions of the same shape.
    Clones(ClonesArgs),
    /// One concept, declared more than once — the noun axis of duplication.
    /// Every other check here compares what code *does*; this one compares what
    /// data *is*: newtypes over one primitive, structs with one field-type
    /// multiset, enums whose variants coincide, cognate fns with one signature,
    /// items documented with one sentence. A cluster only forms when the
    /// declarations also share a *word* of their names — `UserId`/`OrderId`
    /// share `Id` and cluster, `Meters`/`Celsius` share nothing and do not —
    /// which is what separates a duplicated concept from a fact about Rust.
    /// `--kind` runs one view. Deliberate families are demoted rather than
    /// reported and the `via` column says so: `taxonomy` for six or more
    /// members, `family` for a private single-module set of cognate fns (a
    /// dispatch table — what splitting a god function produces), `roles` for
    /// same-named structs one per module with no field in common. A demoted
    /// cluster never gates. None is tunable by flag; see `explain
    /// concept-drift`. (explain: concept-drift)
    Concepts(ConceptsArgs),
    /// Two bodies that were one body until somebody edited one. `clones` is
    /// EXACT and so goes quiet exactly when copies start to diverge — which is
    /// when they become a defect. This groups bodies by their *skeleton*
    /// (structure with idents and literals elided) and reports the pairs whose
    /// remaining leaves differ in at most `--max-diff` positions, ranked so the
    /// closest pair sorts first. The `delta` column names the difference
    /// (`users→orders`), so a row is checkable without opening either file.
    NearClones(NearClonesArgs),
    /// Bodies that share most of their code without sharing a shape — the
    /// edited copy `clones` and `near-clones` both go quiet on once one side
    /// gains or loses a statement. Scores each pair by the exact Jaccard index
    /// of their 5-token windows (locals alpha-renamed) and finds the pairs
    /// with MinHash banding, so it stays near-linear on a large tree.
    /// Deterministic, offline, advisory: never gates. Pairs `clones` or
    /// `near-clones` already report are left to them.
    Similar(SimilarArgs),
    /// What already exists that a proposed item might be — asked *before* the
    /// code is written, which is the one thing every other check cannot do.
    /// Reduces a proposal to the same facts an on-disk file produces, then
    /// looks it up five ways: name taken, near-spelling, same shape, same
    /// signature under a cognate name, same doc sentence, same body.
    /// `gate --hook` reads a Claude Code `PreToolUse` event on stdin and
    /// answers on the tool's own protocol — see `explain pre-write-gate`.
    Gate(GateArgs),
    /// Ask before adding a crate: the fleet's version of it from the list
    /// `unruster.kdl` names, and the newest one published (cargo's local
    /// index cache, no network). `--need <v>` above the list's version prints
    /// the upgrade path: the list line to change and every repository on the
    /// list that locks an older version, with the command that moves it; for a
    /// git crate `<v>` is its tag or rev, and the path also names the crates
    /// fetched from elsewhere that pin the old tag and move first. For a
    /// crate the list does not name: the listed crates that do the same job
    /// (shared crates.io categories, keywords and description words), where
    /// the fleet already builds it, and the line that registers it.
    /// `gate --hook` asks this for every crate a `Cargo.toml` edit adds.
    Crate(CrateArgs),
    /// The documentation and the code disagreeing. Four classes: a `# Panics`
    /// section over a body that cannot panic, a documented `pub` fn that panics
    /// without one, an `# Errors` section over a fn returning no `Result`, and
    /// a doc that names an identifier which is neither in the signature nor an
    /// item anywhere in the tree — what a rename leaves behind. Doc comments
    /// were indexed by this tool from the start and checked by nothing.
    /// (explain: doc-drift)
    DocDrift(DocDriftArgs),
    /// Every place this codebase states a condition it requires: assertion
    /// macros, `ensure!`, and `if <cond> { return Err(…) }` guards. `?`,
    /// `.ok_or` and `.expect` are deliberately excluded — they propagate a
    /// failure someone else detected rather than deciding what to accept.
    /// `--by fn|file|module` to group. (explain: validation-drift)
    Asserts(AssertsArgs),
    /// Sibling functions where most check their inputs and one does not.
    /// `arith-drift`'s thesis pointed at validation: a cohort is one impl or
    /// module plus one shared word of the members' names, and a lone unchecked
    /// sibling among three checked ones outranks an even split — the first is
    /// someone who missed a line, the second is two different jobs.
    /// (explain: validation-drift)
    ValidationDrift(ValidationDriftArgs),
    /// The concepts this codebase has *declared*, and where they leak.
    /// `/// unruster: concept(user.id)` on an item names it the canonical home
    /// of that concept; this reports the three ways that claim can be wrong —
    /// two items claiming one concept (`duplicate`), an item that `concepts`
    /// groups with a declared one while claiming nothing (`undeclared`), and
    /// `concept()` with no name in it (`malformed`). `--all` also lists the
    /// healthy claims, so it doubles as the ledger; `--coverage` reports
    /// look-alike clusters no declaration covers. The positive counterpart of
    /// `waivers`: a marker nothing can contradict is worse than no marker.
    /// (explain: vocabulary)
    Vocabulary(VocabularyArgs),
    /// Inspect or clear `~/.unruster_cache` — per-file derived facts, keyed by
    /// content hash so an entry is never stale, only absent. Written by every
    /// run, read by `gate`.
    Cache(CacheArgs),
    /// The macro bodies no check could read — where this tool is blind.
    ///
    /// Every run already reports the *count*; this says where. A bare "45 macro
    /// bodies could not be parsed" is a caveat nobody can act on: on a real
    /// codebase it left the reader writing "a `dbg_log!`-heavy region could be
    /// hiding something none of this saw" with no way to check which region.
    /// Rows are `macro, at` — read them as "the checks did not look here".
    BlindSpots,
    /// List all top-level items (struct, enum, trait, fn, impl, ...).
    /// Under `--spans` the `at` column becomes `file:start-end`.
    Inventory(InventoryArgs),
    /// Print one item's exact source, resolved by name through the AST:
    /// `show draft_regions`, `show Window::parse`, `show geom::window::Window`.
    /// Takes several names at once — `show a b c` parses the tree once where
    /// three separate calls parse it three times.
    /// Prints from the doc comment through the closing brace — no `+N` line
    /// budget to guess, no `^fn` anchor to miss an indented method. `--part
    /// sig` drops the body, `--hide-doc` drops the doc comment, `--part sig
    /// --hide-doc` is the signature alone, and `--part span` is just
    /// `file:start-end`. A name that doesn't resolve answers with the near
    /// names, not silence.
    Show(ShowArgs),
    /// AST table of contents for one or more files: every item with
    /// `file:start-end`, indented by scope. `outline src/trace.rs`, or several
    /// at once — `outline a.rs b.rs`, `outline src/render`. Complete where a
    /// `grep -n '^pub fn'` anchor is not — it sees private items, indented
    /// methods and multi-line signatures — and every row says where the item
    /// ends, so the follow-up read is exact rather than a 150-line window.
    Outline(OutlineArgs),
    /// Which item owns a line: `at src/trace.rs:2111`. The reverse lookup, for
    /// when the line number came from somewhere else — a compiler error, a
    /// stack trace, a `grep -n` hit, a review comment. Prints the whole
    /// containing chain outermost first (mod, impl, fn), because a bare method
    /// name is half an answer when four types have one. A line inside no item
    /// says which items it sits between rather than nothing.
    At(AtArgs),
    /// Find call sites of a function, method, or macro.
    Callers(CallersArgs),
    /// List callees made from inside a function or method.
    Callees(CalleesArgs),
    /// Paired-action invariant check: for a coupled pair (A, B) where calling
    /// one without the other leaks an invariant, list the asymmetric callers —
    /// fns that call A but not B (`A-only`) or B but not A (`B-only`). Both-
    /// callers are the canonical pattern (counted, not listed). Each row is a
    /// candidate; some asymmetries are correct, so a human filters.
    CoCall(CoCallArgs),
    /// Find read/write sites of a field on a given type.
    FieldUses(FieldUsesArgs),

    /// List fields of a struct with read/write/init counts per field.
    Fields(FieldsArgs),
    /// List enum variants and their construction + match sites.
    Variants(VariantsArgs),
    /// List `impl` blocks; filter by self-type or by trait.
    Impls(ImplsArgs),
    /// Find every site that names a given type (coupling footprint), labelled by
    /// position; `--role ret` lists the fns that return it.
    TypeRefs(TypeRefsArgs),
    /// Find fns whose signature takes `&mut <Type>`.
    TakesMut(TakesMutArgs),
    /// What the rest of the tree takes from one module — the coupling surface a
    /// removal has to pay for. `type-refs` answers this for one type and
    /// `callers` for one fn; neither answers it for a module, which is the unit
    /// a removal is scoped by. The `via` column separates real linkage
    /// (`path`, `use`, `name`) from doc-comment prose (`doc`), which a grep for
    /// `mod::` cannot do and which a rename breaks silently. `--by file` ranks
    /// the items reached, `--by module` the modules reaching them.
    ModuleUses(ModuleUsesArgs),
    /// Rank fns by LOC, params, cyclomatic complexity, or nesting depth;
    /// structs by field count; enums by variant count. Use `--threshold N` to
    /// filter by the sort metric.
    Metrics(MetricsArgs),

    /// List fns with no caller in the scanned tree (heuristic; pub items may have external callers).
    DeadCode(DeadCodeArgs),
    /// Dispatch sites on an enum that carry a wildcard `_ =>` arm — the sites a
    /// new variant falls through on. One of three views over the same scan:
    /// `catch-all-arms` filters to wildcard arms, `parallel-matches` groups
    /// every site by the variant set it covers, and `enum-coverage` keeps only
    /// the non-exhaustive sites and scores them. Omit the enum to sweep the
    /// tree; every view emits an `enum` column either way.
    CatchAllArms(CatchAllArgs),
    /// Dispatch sites on an enum grouped by which variants they cover — two
    /// groups on one enum is shotgun surgery waiting to happen. The unfiltered
    /// view of the three (see `catch-all-arms`): it keeps exhaustive sites too,
    /// since the point is to compare variant sets rather than to judge any one
    /// site. `--hide-exhaustive` drops the compiler-protected ones,
    /// `--rank-by-gap` sorts by coverage ratio, `--show-missing` lists the
    /// uncovered variants, `--include-matches-macro` also scans `matches!()`.
    ParallelMatches(ParallelMatchesArgs),
    /// Non-exhaustive dispatch sites on an enum, scored by coverage
    /// (gap = covered/total) and sorted descending. Top rows are the predicates
    /// closest to exhaustive — the ones a newly-added variant would silently
    /// mis-bind. The scored view of the three (see `catch-all-arms`): it drops
    /// exhaustive sites, adds `gap`/`covered`/`missing` columns, and is the one
    /// `audit` gates on. `--hide-trait-routed` drops rows whose `_` arm calls a
    /// method on the scrutinee (structurally safe, so a false positive here).
    EnumCoverage(EnumCoverageArgs),
    /// Sibling paths that disagree. Pairs up dispatch sites on one enum whose
    /// enclosing fns look like siblings (same scope and/or a shared name word)
    /// but cover different variant sets, and ranks them by how deliberate the
    /// omission looks — a one-variant gap between twins outranks a wide gap.
    /// `--handling` switches to the error-handling axis: one callee treated
    /// with different care (`.expect` vs `.ok()`) by sibling fns.
    /// Highest-yield check in the tool; start here.
    Divergence(DivergenceArgs),
    /// One function's implementation against the contract its callers assume.
    /// Every other check compares siblings to each other; this one is vertical,
    /// and the reasoning is yours: it prints the callers with the target's
    /// signature but *not* its body or doc comment, so the expectation you
    /// write from them is evidence rather than a description of code you have
    /// already read. `--reveal` then prints the implementation to compare
    /// against. `--candidates` ranks the fns worth the exercise.
    ContractDrift(ContractDriftArgs),
    /// Hold the tool's own answers against each other and against an
    /// independent token-level oracle. Reports on *unruster*, not on your code:
    /// a violation is a bug in a command, not a finding about the tree. Runs
    /// cross-mechanism invariants (the AST call-site walk against `dead-code`'s
    /// identifier sink against a raw token scan) and metamorphic ones (two
    /// spellings of one item must select the same sites). Exits 1 on any
    /// violation, so it gates a release.
    SelfCheck(SelfCheckArgs),
    /// Print the full design-audit playbook (themes, signals, repair recipes).
    /// `explain <topic>` prints one section instead.
    Playbook,
    /// Cohort divergence matrix: for a name-pattern cohort of fns (e.g.
    /// `wrap_in_*`), show a (callee × function) grid. A callee called by most
    /// of the cohort but missing from one column is a divergence candidate —
    /// the sibling that forgot to call a shared helper.
    CohortCallees(CohortCalleesArgs),
    /// Find Result/Option error-swallowing patterns. Detects method calls
    /// (`.ok()`, `.err()`, `.unwrap_or_default()`, `.unwrap_or_else(...)`,
    /// `.map_err(|_|...)`) and syntactic forms (`match { Err(_) => ... }`,
    /// `if let Ok(...)` with no else, `while let Ok(...)`, `let _ = expr;`).
    /// Each row carries a `kind` label so you can grep by category. Some hits
    /// are intentional (e.g. `let _ =` of a Drop guard) — review per site.
    ErrorSwallows(ErrorSwallowsArgs),
    /// Find sites that abort the process instead of reporting a failure:
    /// `.unwrap()`, `.expect(…)`, `panic!`, `unreachable!`, `todo!`,
    /// `unimplemented!`. The mirror of `error-swallows` — that check finds
    /// Results that were discarded, this one finds Results that were asserted.
    /// Ranked so `.unwrap()` on a parse of data from outside the process (a
    /// CLI argument, a response, a file) sorts above an `.expect` on an
    /// in-process call, because that is the crash someone else can trigger.
    Panics(PanicsArgs),
    /// Find raw arithmetic operators among checked siblings: a `+` in a fn
    /// where the neighbouring terms use `saturating_add`. Ranked by how
    /// outnumbered the raw one is — three-to-one is someone who missed a line,
    /// one-to-one is two different jobs in one scope.
    ArithDrift(ArithDriftArgs),
    /// Find processes that will not stop when asked: a streaming endpoint
    /// (gRPC server stream, SSE, WebSocket) that never watches the stop signal
    /// while a graceful shutdown waits for it, a server that handles Ctrl-C
    /// but not SIGTERM (what `systemctl stop` sends), an awaiting `loop` that
    /// ignores the stop signal its fn holds, a `spawn_blocking` loop with no
    /// exit. BEST-EFFORT: prove a fix with a test that sends SIGTERM.
    Shutdown(ShutdownArgs),
    /// Find a second pool connection awaited while a transaction is open:
    /// between `let tx = pool.begin().await?` and the commit, rollback or
    /// drop of `tx`, an awaited call that is given the same pool or made on
    /// it. With as many such tasks as the pool has connections, each waits
    /// for the others until the acquire timeout. A `pool.acquire()`
    /// connection counts like a transaction. A call that reaches the pool
    /// itself (`self.audit(…)`) is a `helper` row: BEST-EFFORT, not gating.
    PoolInTransaction(PoolInTransactionArgs),
    /// Find pass-through wrappers: fns whose body is a single call/expression.
    PassThrough(PassThroughArgs),
    /// Print one design-audit playbook section (repair recipe) by topic,
    /// e.g. `explain partial-enumeration`, `explain stringly`. Without a
    /// topic, lists all topics. Cheaper than the full --help for agent loops.
    Explain(ExplainArgs),

    /// Find `as` casts; classifies narrowing / signed-flip / pointer / float-int /
    /// usize-cross. Many casts in one fn = shape-juggling design smell:
    /// pick one type at the boundary, cast once, pass the typed value through.
    Casts(CastsArgs),
    /// Find conversion method/fn calls (.into / .to_string / Type::from / ...).
    /// Use `--by fn --top 10` to find conversion-heavy fns — a fn with many
    /// conversion calls is reshaping the same value repeatedly, usually a sign
    /// the wrong type was chosen at the boundary.
    Conversions(ConversionsArgs),
    /// Find bidirectional `From<A> for B` + `From<B> for A` pairs — same
    /// concept in two shapes, prime merge candidates: collapse to one type,
    /// or make one a view (`AsRef`) of the other.
    ConversionPairs,
    /// Find UUIDs minted with a version that is not time-ordered
    /// (`Uuid::new_v4()`, `Uuid::new_v1()`, `Uuid::now_v1()`) where
    /// `Uuid::now_v7()` belongs: a random key scatters every insert across the
    /// btree. Values headed for a secret-named binding (`token`, `nonce`,
    /// `key`, …) are left as v4. Gating in `audit`.
    UuidNotV7,
    /// Check the locked crate versions of every `Cargo.lock` under the root
    /// against the fleet's master list, named by `crates "<path>"` in the
    /// repository's `unruster.kdl`: a crate locked at a version the list does
    /// not give, or locked twice, gates in `audit`; a direct dependency the
    /// list does not name, and a feature it does not name, are advisory.
    /// Waivers go in `unruster.kdl`. Lock files only: no network, no
    /// `cargo metadata`.
    CrateVersions,
    /// Find stringly-typed code: branching/matching on string literals.
    /// Catches `x == "lit"`, `x.eq("lit")`, `match x { "lit" => ... }`,
    /// `assert_eq!(x, "lit")`. Each row = candidate for an enum or newtype
    /// (e.g. `pub struct ActionId(&'static str)`) so the compiler catches
    /// typos and missing cases.
    ///
    /// `match-wild-list` rows lead and are a defect rather than a candidate: a
    /// `for` loop over a literal list whose `match` names fewer members than
    /// the list holds, so the trailing `_` is serving the rest and a new member
    /// silently takes its arm.
    Stringly(StringlyArgs),
    /// List `#[test]`/`#[bench]`/`#[tokio::test]` fns with their
    /// `file:start-end` and name. Always scans the full tree (ignores --scope)
    /// since test code is the whole point. Use `--with-hint` to include the
    /// `args(...)` body fingerprint; use `--by subcommand` to group tests by
    /// which CLI subcommand they invoke (assert_cmd-style: looks at
    /// `.args([...])`), then `--subcommand <name>` to list the tests behind
    /// one of those counts — with `--context N` to read their bodies.
    Tests(TestsArgs),
    /// List, audit, and clean up in-source `// unruster: ok(…)` waivers.
    /// Every row reports how many findings it actually suppresses, so a
    /// broad item-scoped waiver can't hide its own reach. `--orphaned`
    /// finds waivers earning nothing in `audit` — the summary says how many
    /// of those suppress nothing at all (the finding is gone; the comment now
    /// lies) rather than only below its thresholds (still true, still
    /// working), `--stale N` those older than N days, `--remove` strips them
    /// (dry-run unless `--write`), `--upgrade` rewrites legacy waivers with
    /// the check that actually hit them.
    Waivers(WaiversArgs),
}

#[derive(Args)]
struct WaiversArgs {
    /// Only waivers for this check (`divergence`, `casts`, …). Legacy waivers
    /// always match — they waive every check, which is the point of listing
    /// them under one.
    #[arg(long)]
    check: Option<String>,

    /// Only waivers at least N days old. Undated waivers always qualify:
    /// they cannot be shown to be fresh.
    #[arg(long, value_name = "DAYS")]
    stale: Option<i64>,

    /// Only waivers earning nothing in `audit` — nothing at all, or only rows
    /// below its thresholds. The summary line splits those two, and only the
    /// first means the comment now lies; `--remove` skips the second unless
    /// `--include-below-audit`. Mechanical, unlike `--stale`.
    #[arg(long)]
    orphaned: bool,

    /// Only waivers written in the pre-grammar spelling (no check name).
    #[arg(long)]
    legacy: bool,

    /// Only waivers carrying no date. The summary counts them; this lists
    /// them, so nobody has to re-implement the waiver grammar as a regex or
    /// reach for `--stale 9999`.
    #[arg(long)]
    undated: bool,

    /// Strip the matching waiver comments from source. Previews unless
    /// `--write` is also given.
    #[arg(long, conflicts_with = "upgrade")]
    remove: bool,

    /// Rewrite legacy waivers as `ok(<check>) <today>`, keeping the reason.
    /// Only touches waivers hit by exactly one check — anything ambiguous is
    /// reported and left alone. Previews unless `--write` is also given.
    #[arg(long)]
    upgrade: bool,

    /// Insert waiver comments from a TSV of verified judgments; `-` reads
    /// stdin. Columns: `file`, `line`, `check`, `key`, `scope`, `reason`.
    /// `key` may be empty or `-`; `scope` is `site` (a trailing comment on that
    /// line) or `item` (a standalone comment above it, which requires `line` to
    /// be an item's declaration line). Nothing is inferred — a row the tool
    /// cannot place is refused and named. Previews unless `--write` is given.
    ///
    ///   unruster panics --json --suggest-waivers \
    ///     | jq -r '.sections[].rows[] | select(.waiver_check)
    ///              | [.file, .line, .waiver_check, .waiver_key, "site", "WHY"] | @tsv' \
    ///     | unruster waivers --apply -
    #[arg(long, value_name = "FILE", conflicts_with_all = ["remove", "upgrade"])]
    apply: Option<String>,

    /// Actually modify files. Without it `--remove` / `--upgrade` print the
    /// diff and change nothing.
    #[arg(long)]
    write: bool,

    /// Widen `--orphaned` (and `--remove`) to the waivers they otherwise leave
    /// alone: the ones whose finding still exists but scores below audit's
    /// gating tier. Those record a judgment that is still true, so removing
    /// them re-exposes a real site the moment a threshold moves — which is why
    /// it takes saying so. Use it when clearing a ledger wholesale rather than
    /// pruning dead entries.
    #[arg(long)]
    include_below_audit: bool,

    /// Exit 1 if any waiver is undated or at least N days old. For CI, in the
    /// shape of `--fail-on-findings`.
    #[arg(long, value_name = "DAYS")]
    fail_on_stale: Option<i64>,

    /// Treat this date as today (`YYYY-MM-DD`). The clock is the only
    /// non-deterministic input in the tool; this pins it for tests and for
    /// reproducible CI output.
    #[arg(long, value_name = "YYYY-MM-DD")]
    today: Option<String>,
}

/// The subcommand's CLI name, for the `command` field of `--json` output.
/// Exhaustive (no `_`) for the same reason as `implies_fail_on_findings`: a new
/// command must state its own name rather than inherit a wrong one.
/// Checks that consult `// unruster: ok(…)` waivers. Kept next to `cmd_name`
/// because the strings must match its output exactly — `--suggest-waivers`
/// warns when it is invoked on anything not in this list, and `audit` gates on
/// four of these five.
fn cmd_name(cmd: &Cmd) -> &'static str {
    match cmd {
        Cmd::Audit(_) => "audit",
        Cmd::BuilderDrift(_) => "builder-drift",
        Cmd::ConfigDrift(_) => "config-drift",
        Cmd::Clones(_) => "clones",
        Cmd::Concepts(_) => "concepts",
        Cmd::NearClones(_) => "near-clones",
        Cmd::Similar(_) => "similar",
        Cmd::Gate(_) => "gate",
        Cmd::Crate(_) => "crate",
        Cmd::DocDrift(_) => "doc-drift",
        Cmd::Asserts(_) => "asserts",
        Cmd::ValidationDrift(_) => "validation-drift",
        Cmd::Vocabulary(_) => "vocabulary",
        Cmd::Cache(_) => "cache",
        Cmd::BlindSpots => "blind-spots",
        Cmd::Inventory(_) => "inventory",
        Cmd::Show(_) => "show",
        Cmd::Outline(_) => "outline",
        Cmd::At(_) => "at",
        Cmd::ModuleUses(_) => "module-uses",
        Cmd::Callers(_) => "callers",
        Cmd::Callees(_) => "callees",
        Cmd::CoCall(_) => "co-call",
        Cmd::FieldUses(_) => "field-uses",
        Cmd::Fields(_) => "fields",
        Cmd::Variants(_) => "variants",
        Cmd::Impls(_) => "impls",
        Cmd::TypeRefs(_) => "type-refs",
        Cmd::TakesMut(_) => "takes-mut",
        Cmd::Metrics(_) => "metrics",
        Cmd::DeadCode(_) => "dead-code",
        Cmd::CatchAllArms(_) => "catch-all-arms",
        Cmd::ParallelMatches(_) => "parallel-matches",
        Cmd::EnumCoverage(_) => "enum-coverage",
        Cmd::Divergence(_) => "divergence",
        Cmd::ContractDrift(_) => "contract-drift",
        Cmd::SelfCheck(_) => "self-check",
        Cmd::Playbook => "playbook",
        Cmd::CohortCallees(_) => "cohort-callees",
        Cmd::ErrorSwallows(_) => "error-swallows",
        Cmd::Panics(_) => "panics",
        Cmd::ArithDrift(_) => "arith-drift",
        Cmd::Shutdown(_) => "shutdown",
        Cmd::PoolInTransaction(_) => "pool-in-transaction",
        Cmd::PassThrough(_) => "pass-through",
        Cmd::Explain(_) => "explain",
        Cmd::Casts(_) => "casts",
        Cmd::Conversions(_) => "conversions",
        Cmd::ConversionPairs => "conversion-pairs",
        Cmd::UuidNotV7 => "uuid-not-v7",
        Cmd::CrateVersions => "crate-versions",
        Cmd::Stringly(_) => "stringly",
        Cmd::Tests(_) => "tests",
        Cmd::Waivers(_) => "waivers",
    }
}

impl Cmd {
    /// Commands whose unnamed `--scope` means `all`: the usage queries, where
    /// a production-only answer to "who uses this" is confidently incomplete.
    /// Exhaustive so a new command decides.
    fn defaults_to_scope_all(&self) -> bool {
        match self {
            Cmd::Callers(_)
            | Cmd::Callees(_)
            | Cmd::CoCall(_)
            | Cmd::FieldUses(_)
            | Cmd::TypeRefs(_)
            | Cmd::TakesMut(_)
            | Cmd::ModuleUses(_)
            | Cmd::Variants(_) => true,
            Cmd::Audit(_)
            | Cmd::SelfCheck(_)
            | Cmd::BuilderDrift(_)
            | Cmd::ConfigDrift(_)
            | Cmd::Clones(_)
            | Cmd::Concepts(_)
            | Cmd::NearClones(_)
            | Cmd::Similar(_)
            | Cmd::Vocabulary(_)
            | Cmd::DocDrift(_)
            | Cmd::Asserts(_)
            | Cmd::ValidationDrift(_)
            | Cmd::Gate(_)
            | Cmd::Crate(_)
            | Cmd::Cache(_)
            | Cmd::BlindSpots
            | Cmd::Inventory(_)
            | Cmd::Show(_)
            | Cmd::Outline(_)
            | Cmd::At(_)
            | Cmd::Fields(_)
            | Cmd::Impls(_)
            | Cmd::Metrics(_)
            | Cmd::DeadCode(_)
            | Cmd::CatchAllArms(_)
            | Cmd::ParallelMatches(_)
            | Cmd::EnumCoverage(_)
            | Cmd::CohortCallees(_)
            | Cmd::Divergence(_)
            | Cmd::ContractDrift(_)
            | Cmd::Playbook
            | Cmd::ErrorSwallows(_)
            | Cmd::Panics(_)
            | Cmd::ArithDrift(_)
            | Cmd::Shutdown(_)
            | Cmd::PoolInTransaction(_)
            | Cmd::PassThrough(_)
            | Cmd::Explain(_)
            | Cmd::Casts(_)
            | Cmd::Conversions(_)
            | Cmd::ConversionPairs
            | Cmd::UuidNotV7
            | Cmd::CrateVersions
            | Cmd::Stringly(_)
            | Cmd::Tests(_)
            | Cmd::Waivers(_) => false,
        }
    }

    /// Commands that imply `--fail-on-findings`. Exhaustive (no `_`) so a new
    /// command must declare its agent-loop semantics — `unruster enum-coverage
    /// Cmd` flagged the previous `matches!(…, Cmd::Audit(_))` shortcut.
    fn implies_fail_on_findings(&self) -> bool {
        match self {
            Cmd::Audit(_) => true,
            // A violated invariant is a bug in this tool. Failing the run is
            // the whole point: it is meant to gate a release the way `audit`
            // gates a commit.
            Cmd::SelfCheck(_) => true,
            Cmd::BuilderDrift(_)
            | Cmd::ConfigDrift(_)
            | Cmd::Clones(_)
            | Cmd::Concepts(_)
            | Cmd::NearClones(_)
            | Cmd::Similar(_)
            | Cmd::Vocabulary(_)
            | Cmd::DocDrift(_)
            | Cmd::Asserts(_)
            | Cmd::ValidationDrift(_)
            // The gate is a *question*, and a question with an answer is not a
            // failure. Its exit code stays 0 so a shell wrapper can read the
            // rows without `|| true`; the hook path (`--hook`) has its own
            // protocol and decides there.
            | Cmd::Gate(_)
            | Cmd::Crate(_)
            | Cmd::Cache(_)
            | Cmd::BlindSpots
            | Cmd::Inventory(_)
            | Cmd::Show(_)
            | Cmd::Outline(_)
            | Cmd::At(_)
            | Cmd::Callers(_)
            | Cmd::Callees(_)
            | Cmd::CoCall(_)
            | Cmd::FieldUses(_)
            | Cmd::Fields(_)
            | Cmd::Variants(_)
            | Cmd::Impls(_)
            | Cmd::TypeRefs(_)
            | Cmd::TakesMut(_)
            | Cmd::ModuleUses(_)
            | Cmd::Metrics(_)
            | Cmd::DeadCode(_)
            | Cmd::CatchAllArms(_)
            | Cmd::ParallelMatches(_)
            | Cmd::EnumCoverage(_)
            | Cmd::CohortCallees(_)
            | Cmd::Divergence(_)
            // Emits material, not findings: there is no judgment here to fail
            // a build on. The reader supplies the verdict.
            | Cmd::ContractDrift(_)
            | Cmd::Playbook
            | Cmd::ErrorSwallows(_)
            | Cmd::Panics(_)
            | Cmd::ArithDrift(_)
            | Cmd::Shutdown(_)
            | Cmd::PoolInTransaction(_)
            | Cmd::PassThrough(_)
            | Cmd::Explain(_)
            | Cmd::Casts(_)
            | Cmd::Conversions(_)
            | Cmd::ConversionPairs
            | Cmd::UuidNotV7
            | Cmd::CrateVersions
            | Cmd::Stringly(_)
            | Cmd::Tests(_) => false,
            // `waivers` returns a count only for `--fail-on-stale`, which is
            // itself the opt-in; a plain listing must never fail a build.
            Cmd::Waivers(a) => a.fail_on_stale.is_some(),
        }
    }
}

#[derive(Args)]
struct AuditArgs {
    /// Compare against the tree as it was at this git ref (`HEAD~1`, `main`),
    /// reporting gone / new / moved. The ref is materialized with `git archive`
    /// and scanned in a temp dir, so nothing is written and a dirty working
    /// tree is fine. Git is the baseline — no state is kept between runs.
    #[arg(long, value_name = "GIT_REF", conflicts_with = "baseline")]
    since: Option<String>,

    /// Compare against a snapshot written by `--write-baseline`. For pinning a
    /// CI gate to a release rather than a commit.
    #[arg(long, value_name = "FILE")]
    baseline: Option<PathBuf>,

    /// Write this run's findings to FILE as a baseline and exit normally.
    #[arg(long, value_name = "FILE")]
    write_baseline: Option<PathBuf>,

    /// With `--since` / `--baseline`: exit 1 only when findings appeared that
    /// were not there before. The gate an agent actually wants — "did I make
    /// it worse" rather than "is it perfect".
    ///
    /// Counts the new rows that *gate*, as the plain audit does: a new
    /// advisory row is listed in the comparison but does not fail the run,
    /// and `--strict` counts those too. Counting every new row made this the
    /// strictest gate in the tool while being sold as the most lenient — one
    /// new `stringly` comparison failed a pre-commit hook that a plain
    /// `audit` would have passed.
    #[arg(long)]
    fail_on_new: bool,

    /// Advisory (candidate-class) findings gate the exit code too. By
    /// default only [high] deterministic defect classes do, so the agent
    /// loop converges on a healthy codebase.
    #[arg(long)]
    strict: bool,

    /// Now the default: sections that found nothing are omitted, and the
    /// closing line reports how many. Kept so scripts that pass it keep
    /// working; `--full` is the way to see the clean sections. The closing
    /// line no longer names it — a flag `--help` hides is a dead end for the
    /// reader who follows it, and that sentence was printed 49 times in one
    /// project's sessions and acted on none.
    #[arg(long, hide = true)]
    findings_only: bool,

    /// Print the `## gating` digest and the closing line, and nothing else.
    ///
    /// The battery still runs whole — counts, waiver ledger and `--since`
    /// baseline all need it — so this narrows the rendering and never the
    /// analysis. It exists because readers built it themselves: across one
    /// project's sessions 8 of 71 audit runs re-extracted the gate column with
    /// `| grep -E "^!"`, and 7 more ran the whole battery twice in one command
    /// to get the rows and the summary a pipe had eaten.
    #[arg(long, conflicts_with = "full")]
    gating_only: bool,

    /// With `--changed-since`: let findings the edit merely *touched* hold the
    /// exit code open too, as they used to.
    ///
    /// Off by default. `--changed-since HEAD` asks "did I make it worse", and
    /// a finding that was already there is not an answer to it — one session's
    /// loop was held open by a dead `pub fn` in a file it had opened for an
    /// unrelated reason. Pre-existing rows still print, are still marked `!`
    /// and are still counted in the digest; they just do not decide the exit.
    #[arg(long)]
    gate_pre_existing: bool,

    /// The long form: clean sections shown, and each section lists its own
    /// full row budget (40 for `divergence`, 20 for the ranked checks, …)
    /// instead of the default five. The default exists because the digest was
    /// consumed by its exit code alone — 52 of 181 audit calls in one
    /// project's sessions piped it to `tail -2` or `/dev/null`, and a 350-line
    /// report with one gating row in it was rerun eight times to find that row.
    #[arg(long, conflicts_with = "findings_only")]
    full: bool,

    /// Print the battery: every check's name and the standalone command that
    /// reproduces its section, with the arguments `audit` runs it under. Runs
    /// no check and reads no code.
    ///
    /// The names are what `--only` / `--skip` take and what `--json` carries as
    /// `"check"`. This exists because the alternative — a list written out in
    /// this help text — had drifted: it named fifteen of the twenty-one checks,
    /// and the six it omitted (`near-clones`, `concepts`, `vocabulary`,
    /// `doc-drift`, `validation-drift`, `metrics-params`) were accepted by
    /// `--only` all along.
    #[arg(long)]
    list_checks: bool,

    /// Run only these checks (repeatable, or comma-separated). Names are the
    /// ones in each section's `"check"` field — `--list-checks` prints all of
    /// them, with the command each section is running.
    #[arg(long, value_name = "CHECK", value_delimiter = ',')]
    only: Vec<String>,

    /// Run every check except these (repeatable, or comma-separated). The
    /// low-volume comparison checks are where this tool's signal is; on a large
    /// tree `--skip error-swallows,dead-code` is what makes the rest readable
    /// end to end. The closing line always names what was left out.
    #[arg(long, value_name = "CHECK", value_delimiter = ',')]
    skip: Vec<String>,
}

#[derive(Args)]
struct ClonesArgs {
    /// Ignore bodies smaller than this many canonical tokens. Two copies of a
    /// three-token accessor say something about Rust, not about the codebase.
    #[arg(long, default_value_t = clones::DEFAULT_MIN_TOKENS)]
    min_tokens: usize,

    /// Drop groups below this score. `--min-score 0.75` is the tier `audit`
    /// gates on. The sibling drift checks all took a `--min-score` and this
    /// one, which also ranks its rows, did not.
    #[arg(long, default_value_t = 0.0)]
    min_score: f64,

    /// Clones modulo clones: also unify the names of functions whose bodies
    /// are identical, then regroup, bottom-up to a fixed point. Three
    /// sections: `groups` (callers that differ only in which copy of a helper
    /// they call, with the `depth` it took), `near` (pairs that differ in a
    /// unified name plus at most `--max-diff` other leaves) and `seeds` (one
    /// body under several names, at any size, with how many rows above each
    /// `unlocks`). Every row names the pairs it `unified`. APPROXIMATE
    /// (callees resolve by name; ambiguous names are never unified) and
    /// advisory: these rows never gate.
    #[arg(long)]
    cascade: bool,

    /// With `--cascade`: how many leaves besides the unified names a `near`
    /// pair may still differ in.
    #[arg(long, default_value_t = near_clones::DEFAULT_MAX_DIFF, requires = "cascade")]
    max_diff: usize,
}

#[derive(Args)]
struct ConceptsArgs {
    /// Run one view instead of all five.
    #[arg(long, value_enum)]
    kind: Option<concepts::Kind>,

    /// Drop clusters below this score. `--min-score 0.70` is the tier `audit`
    /// gates on.
    #[arg(long, default_value_t = concepts::DEFAULT_MIN_SCORE)]
    min_score: f64,
}

#[derive(Args)]
struct SimilarArgs {
    /// Ignore bodies smaller than this many canonical tokens.
    #[arg(long, default_value_t = similar::DEFAULT_MIN_TOKENS)]
    min_tokens: usize,

    /// Smallest similarity reported: the Jaccard index of the two bodies'
    /// 5-token windows, from 0 (nothing shared) to 1 (identical).
    #[arg(long, default_value_t = similar::DEFAULT_THRESHOLD)]
    threshold: f64,
}

#[derive(Args)]
struct NearClonesArgs {
    /// Ignore bodies smaller than this many canonical tokens.
    #[arg(long, default_value_t = near_clones::DEFAULT_MIN_TOKENS)]
    min_tokens: usize,

    /// How many leaves (idents/literals) may differ before two bodies stop
    /// being versions of one body. `--max-diff 1` is the strictest reading:
    /// one edit apart.
    #[arg(long, default_value_t = near_clones::DEFAULT_MAX_DIFF)]
    max_diff: usize,

    /// Drop pairs below this score. `--min-score 0.75` is the tier `audit`
    /// gates on.
    #[arg(long, default_value_t = 0.0)]
    min_score: f64,
}

#[derive(Args)]
struct CrateArgs {
    /// The crate about to be added (its crates.io name).
    name: String,
    /// The version the work needs, when the list's is too old: prints the
    /// upgrade path for every repository on the list. A git crate's tag
    /// (`v0.10.0`) or rev.
    #[arg(long, value_name = "VERSION")]
    need: Option<String>,
}

#[derive(Args)]
struct GateArgs {
    /// The name about to be introduced, when there is no declaration to hand:
    /// `unruster gate UserId --kind struct`.
    #[arg(value_name = "NAME")]
    name: Option<String>,

    /// Item kind for a bare NAME query.
    #[arg(long, default_value = "struct")]
    kind: String,

    /// Rust source for the proposed item(s). A bodyless signature is accepted:
    /// `--snippet 'pub fn parse_user_id(s: &str) -> Result<UserId>'`.
    #[arg(long, conflicts_with = "name")]
    snippet: Option<String>,

    /// A file holding the proposed item(s).
    #[arg(long, conflicts_with_all = ["name", "snippet"])]
    file: Option<PathBuf>,

    /// Read a Claude Code `PreToolUse` event from stdin and answer on its
    /// protocol. Every failure path exits 0: a gate that blocks an edit
    /// because it could not read its own input is worse than no gate.
    #[arg(long, conflicts_with_all = ["name", "snippet", "file"])]
    hook: bool,

    /// Report only the answers nobody argues with — a taken name, a body
    /// already in the tree — and drop the `warn` tier.
    #[arg(long)]
    collisions_only: bool,
}

#[derive(Args)]
struct DocDriftArgs {
    /// Also run the `stale-name` class: docs naming an identifier that is
    /// neither a parameter nor an item in the tree. Off by default, and not in
    /// `audit` — it reads prose rather than structure, and prose backticks
    /// everything. `explain doc-drift` has the measurement.
    #[arg(long)]
    names: bool,

    /// Drop rows below this score. `--min-score 0.70` is the tier `audit`
    /// gates on.
    #[arg(long, default_value_t = 0.0)]
    min_score: f64,
}

#[derive(Args)]
struct AssertsArgs {
    /// Group counts by enclosing fn, file, or top-level module.
    #[arg(long, value_enum)]
    by: Option<context::GroupBy>,
}

#[derive(Args)]
struct ValidationDriftArgs {
    /// Drop rows below this score. `--min-score 0.70` is the tier `audit`
    /// gates on.
    #[arg(long, default_value_t = 0.0)]
    min_score: f64,
}

#[derive(Args)]
struct VocabularyArgs {
    /// Also list healthy, sole-claimant declarations.
    #[arg(long)]
    all: bool,

    /// Report look-alike clusters that no `concept(…)` covers. Advisory: a
    /// codebase that has not adopted the vocabulary must not fail its own gate
    /// on the first run.
    #[arg(long)]
    coverage: bool,
}

#[derive(Args)]
struct CacheArgs {
    /// Delete this project's cache directory.
    #[arg(long)]
    clear: bool,

    /// Print the directory path alone, for scripting.
    #[arg(long)]
    path: bool,
}

#[derive(Args)]
struct BuilderDriftArgs {
    /// Only chains rooted at this constructor path (e.g. `Command::new`).
    // The field is `ctor` because the arg id must differ from the global
    // `--root` (clap panics at access time, not definition time, when two args
    // share an id with different types). The *display* name was `ROOT` for the
    // same reason, which put `builder-drift [OPTIONS] [ROOT]` one line above
    // `-r, --root <ROOT>  Root directory to scan` — two unrelated things
    // spelled identically in one help screen, and the usage line reads as
    // though the positional is a directory.
    #[arg(value_name = "CTOR")]
    ctor: Option<String>,

    /// Drop rows scoring below this.
    #[arg(long, default_value_t = 0.05)]
    min_score: f64,
}

#[derive(Args)]
struct ConfigDriftArgs {
    /// Only this struct type (last segment).
    ty: Option<String>,

    /// Drop rows scoring below this. Raise to see only the loudest.
    #[arg(long, default_value_t = 0.05)]
    min_score: f64,
}

#[derive(Args)]
struct InventoryArgs {
    /// Filter to one kind (`fn` = free fns; methods are `impl-fn`).
    #[arg(long, short = 'k', value_enum)]
    kind: Option<inventory::ItemKind>,
    /// Filter by visibility.
    #[arg(long, value_enum)]
    vis: Option<inventory::VisFilter>,

    /// Keep only items whose name matches this glob (`*` = any run of chars,
    /// the only metacharacter). A bare pattern matches the last `::` segment;
    /// one containing `::` matches any qualified suffix, so
    /// `--name 'Document::*'` lists one type's members.
    ///
    /// **The whole path is one of those suffixes, so a leading glob narrows by
    /// crate or module**: `--name 'crates::fab-vcs::*'`, `--name 'audit::*'`.
    /// That is the workspace filter this listing looks like it lacks — on a
    /// 23-crate tree 13 of one project's 14 `inventory` calls were
    /// `inventory | grep <crate-name>` because nothing said so.
    ///
    /// Smartcase: an all-lowercase pattern matches case-insensitively, so
    /// `--name mask` finds `Mask`, `load_mask_for` and `MaskArgs` alike; any
    /// uppercase makes it exact.
    ///
    /// Without it the listing had no way to narrow by name, so the shape people
    /// wrote was `inventory | grep -i mask` — which throws away the item count
    /// and the `--top` cut along with the stderr it redirects, and matches the
    /// file path and the doc column as readily as the name.
    ///
    /// Several at once: `--name 'Mask|*stair*|Document::*'`, or the flag
    /// repeated. An item any of them selects is listed, and a pattern that
    /// selected nothing is named.
    #[arg(long, value_name = "GLOB", value_delimiter = '|')]
    name: Vec<String>,

    /// Shorthand for `--vis pub`: the tree's external surface.
    // The same pair `outline` and `dead-code` offer. `--vis` was here and this
    // was not, so the three vis-filtering commands each took a different subset
    // of one idea.
    #[arg(long, conflicts_with = "vis")]
    pub_only: bool,
    /// Row order: by kind (a census) or by source position (an outline).
    #[arg(long, value_enum, default_value = "kind")]
    sort: inventory::ItemSort,

    /// Append each item's doc-comment first line as a final column. The same
    /// flag `outline` carries, so the two listings differ in their defaults
    /// rather than in what they can show.
    #[arg(long, alias = "docs")]
    include_docs: bool,

    /// Group the flat listing under a per-module header with per-kind counts.
    /// The rows are the same rows; this adds headers, it does not replace the
    /// listing with a summary.
    #[arg(long)]
    tree: bool,
}

#[derive(Args)]
struct ShowArgs {
    /// The item(s): a bare name (`draft_regions`), a `Type::method`
    /// (`Window::parse`), or any qualified suffix
    /// (`geom::window::Window::parse`). Matching is on whole `::` segments, so
    /// a suffix that isn't one won't silently resolve to something else.
    ///
    /// Repeatable — `show a b c` resolves all three in one pass. The tree is
    /// parsed once per invocation, so a batch is dramatically cheaper than the
    /// same names one call at a time. A name that doesn't resolve is reported
    /// and the rest still run.
    #[arg(required_unless_present = "name_flag", num_args = 1..)]
    name: Vec<String>,

    /// The same as the positional name, spelled as a flag (repeatable).
    ///
    /// `outline` and `inventory` take `--name`, so `show --name amend` is the
    /// natural guess — and clap's answer to it was "a similar argument exists:
    /// '--number'", which prints line numbers and sent the session that hit it
    /// to `grep -n`. Here it is an exact name, not a glob: `show` prints items,
    /// and a glob that selected forty of them is `inventory --name`'s job.
    #[arg(long = "name", id = "name_flag", value_name = "NAME")]
    name_flag: Vec<String>,

    /// How much of the item to print. `full` = docs + signature + body;
    /// `sig` = docs + signature — a fn's through the return type, and for a
    /// struct/enum/const the whole declaration, since its fields, variants or
    /// value *are* the signature; `doc` = the doc comment and attributes alone;
    /// `span` = no source, just the `file:start-end` row for a reader that will
    /// seek there itself.
    #[arg(long, value_enum, default_value = "full")]
    part: show::Part,

    /// Only items of this kind, for the usual `Foo`-is-a-struct-and-an-impl
    /// case. Same vocabulary as `inventory --kind`.
    #[arg(long, short = 'k', value_enum)]
    kind: Option<inventory::ItemKind>,

    /// Print every match rather than listing them. Off by default: four fn
    /// bodies concatenated under one header is exactly the unreadable output
    /// this command exists to replace.
    #[arg(long)]
    all: bool,

    /// Omit the leading doc comment and attributes.
    #[arg(long, alias = "no-doc")]
    hide_doc: bool,

    /// Prefix each source line with its line number, so a follow-up edit can
    /// be addressed without counting.
    #[arg(long, short = 'n')]
    number: bool,

    /// Stop after N source lines per item and say how many were left.
    /// `--max-lines 0` prints all of it.
    ///
    /// Defaults to 240, so this command bounds its own output and there is no
    /// reason to wrap it in `| head -N`. That matters because the two cuts are
    /// not equivalent: this one names the lines it dropped and the flag that
    /// lifts it, while a pipe ends mid-expression in silence. In one measured
    /// session seventeen of twenty invocations were piped and five were cut
    /// mid-item — twice sending the reader back to a raw `sed -n 'A,Bp'` for
    /// the rest of a body this command had already located exactly.
    #[arg(long, value_name = "N")]
    max_lines: Option<usize>,
}

#[derive(Args)]
struct ModuleUsesArgs {
    /// The module, by path or by any trailing part of one: `build`,
    /// `geom::build` and `crate::geom::build` all resolve. Submodules count as
    /// inside it — a removal takes them along, so their traffic is internal.
    module: String,
    /// `fn` (default) lists every site; `file` ranks the module's items by how
    /// often they are reached; `module` ranks the modules doing the reaching.
    /// The two aggregations are the `sort | uniq -c | sort -rn` this replaces.
    #[arg(long, value_enum, default_value = "fn")]
    by: context::GroupBy,
    /// Keep only rows at or above this tier. `path` and `use` sites are
    /// `resolved`; a bare name matched because nothing else in the tree carries
    /// it, and every doc reference, are `inferred`.
    #[arg(long, value_enum)]
    min_confidence: Option<context::Confidence>,
    /// Drop the doc-comment references and report code linkage only.
    #[arg(long)]
    no_docs: bool,
}

#[derive(Args)]
struct AtArgs {
    /// `<file>:<line>` — the spelling `grep -n`, `outline` and rustc all print,
    /// so a location can be pasted straight in. The file resolves like
    /// `outline`'s: any trailing part of the path, on whole components.
    #[arg(value_name = "FILE:LINE")]
    target: String,
}

#[derive(Args)]
struct OutlineArgs {
    /// The file(s), each as a path or any trailing part of one:
    /// `src/geom/window.rs`, `geom/window.rs` and `window.rs` all resolve.
    /// Matching is on whole path components, so `dow.rs` does not.
    ///
    /// Repeatable, and a directory takes every scanned file under it:
    /// `outline plan.rs section.rs` or `outline src/render` is one pass over
    /// the tree. A path that matches nothing is explained and the rest still
    /// run.
    #[arg(required = true, num_args = 1.., value_name = "FILE")]
    file: Vec<String>,

    /// Only items of this kind.
    #[arg(long, short = 'k', value_enum)]
    kind: Option<inventory::ItemKind>,

    /// Keep only items of this visibility — the same filter and the same
    /// spelling as `inventory --vis`.
    #[arg(long, value_enum)]
    vis: Option<inventory::VisFilter>,

    /// Keep only items whose name matches this glob — the same flag, matcher
    /// and notes as `inventory --name`, so `--name 'EditOpState::*'` lists one
    /// type's members inside this file.
    ///
    /// It was the one filter the two listings did not share, and the shape
    /// that filled the gap was `outline <file> | grep -iE '<type>|<method>'`,
    /// which drops every member whose name the filter does not happen to name.
    ///
    /// Several at once, as `inventory --name`: `--name 'vocab|*stair*|*decal*'`
    /// or the flag repeated.
    #[arg(long, value_name = "GLOB", value_delimiter = '|')]
    name: Vec<String>,

    /// Shorthand for `--vis pub`: the file's external surface.
    #[arg(long, conflicts_with = "vis")]
    pub_only: bool,

    /// Append each item's doc-comment first line as a final column.
    #[arg(long, alias = "docs")]
    include_docs: bool,

    /// Print each item's signature under its row — a fn's through the return
    /// type, anything else's declaration line. Answers "what is in this file
    /// and what do these take" in one call instead of an outline and a
    /// `sed -n` per range.
    #[arg(long)]
    sig: bool,

    /// Row order: by source position (an outline) or by kind (a census). The
    /// same flag `inventory` carries; only the default differs.
    #[arg(long, value_enum, default_value = "source")]
    sort: inventory::ItemSort,

    /// Drop the nesting indent from the `name` column (friendlier to `awk`,
    /// harder to read).
    #[arg(long)]
    flat: bool,
}

#[derive(Args)]
struct CallersArgs {
    /// Function, method, or macro to look for. Forms:
    ///   bare name (e.g. `translate`)        — matches free fns, methods, and macros by last segment
    ///   `Type::method` (e.g. `Doc::write`)  — matches paths ending in `Type::method`
    ///   `.method` (e.g. `.write`)           — matches method calls only
    ///   `::name` (e.g. `::open`)            — matches free-fn paths only (skip methods/macros)
    ///   `name!` (e.g. `eprintln!`)          — matches macro invocations only
    ///
    /// Repeatable — `callers a b c` answers all three in one pass, the way
    /// `show a b c` does: the tree is parsed once, every row names its target,
    /// and a name that doesn't resolve is reported while the rest still run.
    #[arg(required = true, num_args = 1..)]
    name: Vec<String>,
    /// Include indirect callers via the static call graph (last-segment name matching).
    #[arg(long)]
    transitive: bool,
    /// Maximum transitive depth (default: unlimited).
    #[arg(long)]
    depth: Option<usize>,
    /// Group call sites by the calling fn, by file, or by top-level module.
    #[arg(long, value_enum)]
    by: Option<context::GroupBy>,
    /// Also list the `use` lines that bring this name into scope, as rows with
    /// `via=use`. A rename or a removal has to touch those too, and they are
    /// not call sites — without this the answer is complete about calls and
    /// silently partial about the edit. Adds a `via` column; the default output
    /// keeps its four.
    #[arg(long)]
    with_imports: bool,
    /// Keep only rows at or above this confidence tier
    /// (heuristic < inferred < resolved < exact).
    #[arg(long, value_enum)]
    min_confidence: Option<context::Confidence>,
    /// Cohort mode: invert the query. Instead of listing call sites, show which
    /// functions in this name-pattern cohort (last-segment glob, `*` = any run,
    /// e.g. `wrap_in_*`) call the named helper (✓) and which don't (✗). The ✗
    /// rows — siblings that skip a helper their cohort-mates use — are your
    /// divergence candidates.
    #[arg(long)]
    among: Option<String>,
}

#[derive(Args)]
struct CalleesArgs {
    /// Containing function (last-segment match: `translate` or `Doc::translate`).
    /// A name that selects several functions lists them instead of pooling
    /// their callees; re-run with a qualified name from the `fn` column.
    ///
    /// Repeatable — `callees a b c` answers each in one pass, as `show` and
    /// `callers` do.
    #[arg(required = true, num_args = 1..)]
    name: Vec<String>,
    /// Pool the callees of every function the name selects into one list —
    /// what a bare name used to do silently.
    #[arg(long)]
    all: bool,
}

#[derive(Args)]
struct CoCallArgs {
    /// First half of the coupled pair (the "A" action). Same target forms as
    /// `callers`: bare name, `Type::method`, `.method`, `::name`, `name!`.
    a: String,
    /// Second half of the coupled pair (the "B" action). Same forms as `a`.
    b: String,
}

#[derive(Args)]
struct FieldUsesArgs {
    /// Type name (last segment only, e.g. `Document`).
    ty: String,
    /// Field name.
    field: String,
    /// Also report non-self field accesses (noisier; no type inference).
    #[arg(long)]
    candidates: bool,
    /// Filter to one or more comma-separated access kinds (e.g. `read,write`).
    #[arg(long = "class", alias = "kind", value_enum, value_delimiter = ',')]
    class: Vec<field_uses::FieldKind>,
    /// (With --candidates) restrict hits to a substring of the receiver
    /// expression — e.g. `--via-receiver common` keeps `x.common.transform` but
    /// drops `node.transform`.
    #[arg(long)]
    via_receiver: Option<String>,
    /// Keep only rows at or above this confidence tier: `via` self/init =
    /// exact, ti = inferred, ? = heuristic.
    #[arg(long, value_enum)]
    min_confidence: Option<context::Confidence>,
}

#[derive(Args)]
struct FieldsArgs {
    /// Struct name (last segment, e.g. `Document`).
    ty: String,
    /// Add an `attrs` column: each field's attributes other than its doc
    /// comment, as written — `#[serde(skip_serializing_if = "Vec::is_empty")]`,
    /// `#[cfg(test)]`. `--json` always carries it.
    #[arg(long)]
    attrs: bool,
}

#[derive(Args)]
struct VariantsArgs {
    /// Enum name (last segment, e.g. `Token`). Omit to sweep every enum in the
    /// tree — the same contract as `catch-all-arms`, `enum-coverage` and
    /// `divergence`, which this command alone used to differ from.
    #[arg(value_name = "ENUM")]
    name: Option<String>,
    /// Match bare variant names too (e.g. `V1` in addition to `Enum::V1`).
    /// Useful when callers `use Enum::*;` — noisier.
    #[arg(long)]
    bare: bool,
}

#[derive(Args)]
struct ImplsArgs {
    /// Filter to impls of this self-type (last segment).
    #[arg(long)]
    of: Option<String>,
    /// Filter to impls of this trait (last segment).
    #[arg(long = "trait")]
    trait_: Option<String>,
}

#[derive(Args)]
struct TypeRefsArgs {
    /// Type name (last segment).
    ty: String,
    /// Keep only rows at or above this confidence tier (alias matches are
    /// `inferred`; name matches are `resolved` when the name has exactly one
    /// definition in the tree, else `heuristic`).
    #[arg(long, value_enum)]
    min_confidence: Option<context::Confidence>,
    /// Keep only references in these positions (repeatable, or
    /// comma-separated): `ret` — `type-refs ParentEdge --role ret` lists the
    /// fns that return one, `Option<ParentEdge>` included — `param`, `field`,
    /// `type` (anywhere else a type is written), `ctor` (construction).
    #[arg(long, value_enum, value_delimiter = ',')]
    role: Vec<type_refs::Role>,
}

#[derive(Args)]
struct TakesMutArgs {
    /// Type name (last segment). Omit to list the types with the largest
    /// `&mut` surface instead of erroring — the answer to "which type should I
    /// pass here?" is usually the point of running this bare.
    ty: Option<String>,
}

#[derive(Args)]
struct MetricsArgs {
    /// Sort fns by: `loc` (lines), `params`, `cyclo` (cyclomatic complexity),
    /// `nesting` (max control-flow nesting depth).
    #[arg(long, value_enum, default_value = "loc")]
    sort: metrics::SortKey,
    /// Only show fns where the sort metric is >= N. E.g. with
    /// `--sort cyclo --threshold 15`, only fns with cyclo >= 15. Under
    /// `--by file|module` it filters on the line count instead.
    #[arg(long)]
    threshold: Option<usize>,
    /// What to size: `fn` (default) ranks fns, structs and enums; `file` and
    /// `module` rank whole files and modules by line count, with their item and
    /// fn counts — the `wc -l src/*.rs | sort -rn` question, answered against
    /// the same parse the rest of the tool uses. `--sort` ranks fns and has no
    /// effect on the other two.
    #[arg(long, value_enum, default_value = "fn")]
    by: context::GroupBy,

    /// Compare against the tree as it was at this git ref (`HEAD`, `HEAD~1`,
    /// `main`): each row gains a trailing `was:N` cell with the same metric's
    /// value there, and the summary counts how many got worse, better or
    /// stayed. The ref is materialized with `git archive` and scanned in a
    /// temp dir, so nothing is written and a dirty working tree is fine.
    ///
    /// With `--threshold`, a fn that was above the bar is kept whatever it
    /// reads now — otherwise the fn you just cut from 60 to 19 is exactly the
    /// row the threshold hides, and "did it improve" answers with an empty
    /// table.
    ///
    /// Matching is by qualified path, so a fn that moves within its module
    /// still lines up; a rename reads as one `gone` and one `was:new`.
    #[arg(long, value_name = "GIT_REF", conflicts_with = "by")]
    since: Option<String>,
}

#[derive(Args)]
struct DeadCodeArgs {
    /// Keep only items of this visibility — the same filter and the same
    /// spelling as `inventory --vis`.
    #[arg(long, value_enum)]
    vis: Option<inventory::VisFilter>,
    /// Shorthand for `--vis pub`.
    #[arg(long, conflicts_with = "vis")]
    pub_only: bool,
    /// Also report trait-impl methods whose name is never called anywhere.
    /// Off by default: dyn-dispatch and generic calls are invisible to a
    /// syntactic scan, so these rows need per-site review.
    #[arg(long)]
    include_trait_impls: bool,
    /// Also report the orphans each deletion would expose — everything that
    /// only the dead rows reach. Deleting three dead `pub fn`s once exposed
    /// four more over four build-delete-rebuild rounds; this closes that loop
    /// in one command.
    ///
    /// Reachability from the roots, so a mutually recursive pair does not keep
    /// itself (and everything under it) off the list by naming itself. That
    /// was the shape that let a session delete a 1,098-line module on a run
    /// predicting no orphans and watch a `pub fn` in another crate go dead.
    ///
    /// Adds a `via` column (`direct` / `transitive after <item>`); the default
    /// output keeps its four. Transitive rows are conditional and do not gate.
    #[arg(long)]
    transitive: bool,
}

#[derive(Args)]
struct CatchAllArgs {
    /// Enum name (last segment). Omit to scan every enum (rows gain a leading
    /// enum column) — the same as `--all`, which is kept as an explicit
    /// spelling. Erroring on a bare invocation just cost a round-trip; naming
    /// an enum *and* passing `--all` is still a contradiction, so it errors.
    #[arg(value_name = "ENUM", conflicts_with = "all")]
    name: Option<String>,
    /// Scan every enum defined in the tree; rows gain a leading enum column.
    #[arg(long)]
    all: bool,
}

#[derive(Args)]
struct ParallelMatchesArgs {
    /// Enum name (last segment). Omit to scan every enum (group rows gain a
    /// leading enum column) — the same as `--all`, which is kept as an
    /// explicit spelling. Naming an enum *and* passing `--all` is a
    /// contradiction, so it errors.
    // Bare invocation used to be a hard error here while `catch-all-arms`,
    // `enum-coverage` and `divergence` all treated it as "every enum". Four
    // commands over one subject, and this was the only one that made you read
    // its help to run it.
    #[arg(value_name = "ENUM", conflicts_with = "all")]
    name: Option<String>,
    /// Scan every enum defined in the tree; group rows gain a leading enum
    /// column. The default when no name is given; accepted for symmetry with
    /// the sibling enum commands.
    #[arg(long)]
    all: bool,
    /// Hide exhaustive groups (variant set == the full enum). Exhaustive
    /// matches are compiler-protected; only partials can silently mis-bind a
    /// newly-added variant.
    #[arg(long, alias = "partial")]
    hide_exhaustive: bool,
    /// Sort groups by coverage ratio (covered/total) descending instead of by
    /// site count. A 7/8 predicate is a louder defect signal than a 1/8 one.
    /// Prefixes each group with `[covered/total]`.
    #[arg(long)]
    rank_by_gap: bool,
    /// For each group, also list the variants NOT covered.
    #[arg(long)]
    show_missing: bool,
    /// Also scan `matches!(x, Enum::V ...)` invocations. `matches!` carries an
    /// implicit no-match arm, so it's treated as a wildcard group — exactly the
    /// silent-misclassify risk. Off by default for back-compat; guaranteed-
    /// supported (not best-effort) when set. `enum-coverage` always includes it.
    #[arg(long)]
    include_matches_macro: bool,
    /// Also scan `if x == Enum::A { … } else if x == Enum::B { … }` dispatch
    /// chains (length ≥ 2). The implicit/explicit `else` silently re-bins a
    /// newly-added variant, exactly like a `match` with `_` or a partial
    /// `matches!`. Off by default for back-compat; guaranteed-supported when
    /// set. `enum-coverage` always includes it.
    #[arg(long)]
    include_if_chains: bool,
}

#[derive(Args)]
struct EnumCoverageArgs {
    /// Skip enums with fewer than N variants. Defaults to 3 when sweeping
    /// (a 1-of-2 `matches!` is an if/else, not partial dispatch) and 0 when
    /// an enum is named, since naming one means "tell me about this one".
    #[arg(long, value_name = "N")]
    min_variants: Option<usize>,

    /// Enum name (last segment). Omit to scan every enum — bare invocation is
    /// the same as `--all`. Naming an enum *and* passing `--all` contradicts
    /// itself and errors.
    #[arg(value_name = "ENUM", conflicts_with = "all")]
    name: Option<String>,
    /// Scan every enum defined in the tree; rows gain a leading enum column.
    #[arg(long)]
    all: bool,
    /// Keep only sites missing at most N variants. `--max-missing 1` isolates
    /// the "forgot exactly one" shape, which is where this check's real
    /// defects live.
    #[arg(long, value_name = "N")]
    max_missing: Option<usize>,
    /// Drop the covered/missing variant columns; print one header line per
    /// enum instead. On a wide enum the two columns restate the variant set on
    /// every row.
    #[arg(long)]
    compact: bool,
    /// One row per enum (partial-site count + worst gap) instead of one per
    /// site — "which enum should I look at first".
    #[arg(long)]
    rank_enums: bool,
    /// Hide rows whose catch-all / `_` arm routes through a method call on the
    /// matched scrutinee (e.g. `_ => node.paint_slots()`). Those sites are
    /// structurally safe — a newly-added variant must implement the trait
    /// method, so the catch-all picks up its behavior automatically — but the
    /// tool can't see through the call and would otherwise flag them. Cuts the
    /// noise; read the remaining rows' `_` arms to confirm.
    #[arg(long, alias = "hide-trait-routed-catchalls")]
    hide_trait_routed: bool,
}

#[derive(Args)]
struct DivergenceArgs {
    /// Enum name (last segment). Omit to scan every enum.
    #[arg(value_name = "ENUM")]
    name: Option<String>,
    /// Scan every enum — the default when no name is given. Accepted for
    /// symmetry with `enum-coverage --all` / `catch-all-arms --all`, which is
    /// what a reader coming from those commands will type.
    #[arg(long)]
    all: bool,
    /// Compare error-handling care instead of enum coverage: one callee that
    /// sibling fns treat differently (`.expect` in one, `.ok()` in another).
    /// Ignores the enum argument.
    #[arg(long)]
    handling: bool,
    /// Drop pairs scoring below this. Raise to see only the loudest.
    #[arg(long, default_value_t = 0.25)]
    min_score: f64,
    /// With `--handling`: minimum care distance between the two sides
    /// (0 = dropped, 1 = unwrap, 2 = default, 3 = fallback, 4 = expect).
    #[arg(long, default_value_t = 2)]
    min_care_gap: u8,
}

#[derive(Args)]
struct CohortCalleesArgs {
    /// Name pattern for the cohort (last-segment glob, `*` = any run). E.g.
    /// `wrap_in_*`, `*_handler`, `parse_*_token`.
    pattern: String,
}

#[derive(Args)]
struct ErrorSwallowsArgs {
    /// Include `.unwrap_or(...)` (any arg). Noisy; off by default.
    #[arg(long)]
    include_unwrap_or: bool,
    /// Hide `let _ = write!(buf, …)` into an in-memory buffer — infallible, so
    /// the discard is idiomatic rather than a swallowed error. Shown by
    /// default here; `audit` hides them.
    // Was `--include-infallible <BOOL>`. A value-taking switch sat next to
    // `--include-unwrap-or`, a bare one, on the same command with the opposite
    // default — so `--include-infallible` alone was a *parse error* while
    // `--include-unwrap-or` alone was the whole flag. The convention is that
    // the name states the direction and every switch is bare: `--include-X`
    // when X is off by default, `--hide-X` when it is on.
    #[arg(long, alias = "no-infallible")]
    hide_infallible: bool,
    /// Hide `.unwrap_or_else(|| { log!(…); … })` — the failure is already
    /// observable, so the fallback is a policy, not a silent drop. Shown by
    /// default here; `audit` hides them.
    #[arg(long, alias = "no-logged")]
    hide_logged: bool,
    /// Drop rows below this score. `--min-score 0.55` is the tier `audit`
    /// gates on: an external effect happened and the only report of whether it
    /// worked was discarded.
    ///
    /// This check ranks its rows and gates on the top tier, and was the only
    /// ranked check in the tool with no way to ask for that tier — on a large
    /// workspace it emits several hundred rows and the answer was `awk`.
    #[arg(long, default_value_t = 0.0)]
    min_score: f64,
}

#[derive(Args)]
struct PanicsArgs {
    /// Hide the idiomatic families: `Mutex::lock().unwrap()`, where the panic
    /// is the documented response to a poisoned lock, and assertions over
    /// source literals (`Regex::new("^a$").unwrap()`), whose input cannot vary
    /// at runtime. Shown by default here; `audit` hides them.
    // Bare switch named for its direction, per the convention set by
    // `--hide-infallible` on `error-swallows`: `--include-X` when X is off by
    // default, `--hide-X` when it is on.
    #[arg(long, alias = "no-idiomatic")]
    hide_idiomatic: bool,
    /// Drop rows below this score. `--min-score 0.55` is the tier `audit`
    /// gates on: asserted on data the process did not produce.
    #[arg(long, default_value_t = 0.0)]
    min_score: f64,
}

#[derive(Args)]
struct ArithDriftArgs {
    /// Drop rows below this score, where the score is checked-siblings over
    /// total. Default 0.5 keeps every scope where the checked spelling is at
    /// least as common as the raw one; `audit` uses 0.6, which needs a real
    /// majority.
    #[arg(long, default_value_t = 0.5)]
    min_score: f64,
}

#[derive(Args)]
struct PoolInTransactionArgs {
    /// Drop rows below this score. 0.8 is the tier `audit` gates on: the
    /// calls given the pool itself, without the `helper` leads.
    #[arg(long, default_value_t = 0.0)]
    min_score: f64,
}

#[derive(Args)]
struct ShutdownArgs {
    /// Drop rows below this score. `audit` uses 0.4, which hides the loops
    /// that have an exit of their own (just not on stop); 0.8 is the tier it
    /// gates on — a stream that holds a deadline-less graceful shutdown open,
    /// or a server that handles Ctrl-C and not SIGTERM.
    #[arg(long, default_value_t = 0.0)]
    min_score: f64,
}

#[derive(Args)]
struct ContractDriftArgs {
    /// The function, method, or macro whose contract to reconstruct. Same
    /// target forms as `callers`: bare name, `Type::method`, `.method`,
    /// `::name`, `name!`. Omit it only with `--candidates`.
    #[arg(required_unless_present = "candidates")]
    name: Option<String>,

    /// Phase 2: print the target's doc comment, body, and callees. Run it
    /// *after* writing the expectation the callers imply — an expectation
    /// written afterwards describes the code instead of testing it.
    #[arg(long, conflicts_with = "candidates")]
    reveal: bool,

    /// Rank the fns worth this exercise (enough callers, spread across enough
    /// modules, enough body, little enough written down) instead of running it
    /// on one. Takes no target. Pairs with `--changed-since`.
    #[arg(long)]
    candidates: bool,

    /// Emit the caller rows and the usage table without the caller bodies.
    /// The bodies are on by default because the expectation lives in what the
    /// caller does *after* the call, and fetching them one `show` at a time is
    /// the round-trip this command exists to remove.
    #[arg(long, conflicts_with = "candidates")]
    no_bodies: bool,

    /// Stop after N source lines per caller body and say how many were left.
    /// `0` lifts the bound. Defaults to 80 — lower than `show`'s, because this
    /// prints one body per caller rather than one per run.
    #[arg(long, value_name = "N")]
    max_lines: Option<usize>,

    /// `--candidates` only: the caller floor. Below three callers there is no
    /// consensus to derive a contract *from*, only one caller's opinion.
    #[arg(long, default_value_t = 3, value_name = "N")]
    min_callers: usize,

    /// Keep only callers at or above this confidence tier. A caller below
    /// `resolved` may not be calling this item at all, and one wrong caller
    /// poisons the expectation derived from the set.
    #[arg(long, value_enum)]
    min_confidence: Option<context::Confidence>,
}

#[derive(Args)]
struct SelfCheckArgs {
    /// How many items to probe. The probe set is ordered by how likely a shape
    /// is to break something — shared bare names first, then names that collide
    /// with std methods, then methods, then private items — so a small budget
    /// is not a small sample. `0` lifts the cap, matching `--top 0`.
    #[arg(long, default_value_t = 120, value_name = "N")]
    probes: usize,

    /// Also report token sightings the AST path dropped without a stated
    /// reason. Off by default: the oracle over-approximates deliberately, so
    /// this is a lead sheet rather than a defect list.
    #[arg(long)]
    leads: bool,
}

#[derive(Args)]
struct ExplainArgs {
    /// Topic words matched against playbook headings (e.g. `stringly`,
    /// `partial-enumeration`, `god function`). Omit to list topics.
    topic: Option<String>,
}

#[derive(Args)]
struct PassThroughArgs {
    /// Maximum body LOC to consider as pass-through (default 1).
    #[arg(long, default_value_t = 1)]
    max_loc: usize,
}

#[derive(Args)]
struct CastsArgs {
    /// Include `ptr` casts inside `unsafe` blocks / fns. Hidden by default:
    /// an FFI shim's `p as *const Method` has no safer spelling, so the rows
    /// are noise on every run.
    #[arg(long)]
    include_unsafe_ptr: bool,

    /// Filter to one or more comma-separated classes.
    #[arg(long, value_enum, value_delimiter = ',')]
    class: Vec<casts::CastClass>,
    /// Group + count: fn, file, or module.
    #[arg(long, value_enum)]
    by: Option<context::GroupBy>,
    /// Hide safe-widening rows (widen-int / widen-float).
    #[arg(long, alias = "no-widen")]
    hide_widen: bool,
}

#[derive(Args)]
struct TestsArgs {
    /// Include a compact fingerprint of the test body's first `.args([...])`
    /// call (the `--root <path>` / `--scope <val>` prefix is stripped).
    #[arg(long)]
    with_hint: bool,
    /// Group + count tests by which CLI subcommand each invokes (heuristic:
    /// scans `.args([...])` calls in the body for a known-subcommand-shaped
    /// string literal). Drops the per-test list, prints a histogram.
    // Was `--by <TestsBy>` over a single-variant enum — a boolean wearing an
    // enum's clothes, and the only `--by` in the tool that was not `GroupBy`.
    #[arg(long, conflicts_with = "subcommand")]
    by_subcommand: bool,
    /// List the tests that invoke this subcommand — the drill-in for a row of
    /// `--by-subcommand`, which counts them but cannot say which they are.
    /// `--subcommand none` lists the tests whose subcommand went undetected.
    /// Composes with `--with-hint` and with `--context N` to read the bodies.
    #[arg(long, value_name = "NAME")]
    subcommand: Option<String>,
    /// List only the tests whose body names this identifier — the blast radius
    /// of removing a type, fn or variant, before you remove it. Adds a `via`
    /// column: `ident` for `Kind::Circle` in code, `string` for the word inside
    /// a fixture literal (whole-word, so `rect` misses `rectangle`), `both` for
    /// a body that does each. Reads macro bodies too, where an AST walk stops —
    /// most assertions live inside `assert_eq!`.
    #[arg(long, value_name = "IDENT")]
    mentions: Option<String>,
}

#[derive(Args)]
struct StringlyArgs {
    /// Also flag `.starts_with("lit")` / `.ends_with("lit")` / `.contains("lit")`.
    /// Off by default — many legitimate text-processing uses.
    #[arg(long)]
    include_substring: bool,
    /// Also flag `map.get("lit")` / `.contains_key("lit")` / `.remove("lit")`.
    /// Off by default — many legitimate canonical-key map uses.
    #[arg(long)]
    include_map_keys: bool,
    /// Group + count: fn, file, or module.
    #[arg(long, value_enum)]
    by: Option<context::GroupBy>,
}

#[derive(Args)]
struct ConversionsArgs {
    /// Filter to one or more comma-separated kinds (e.g. `.into,::from`).
    #[arg(long = "class", alias = "kind", value_enum, value_delimiter = ',')]
    class: Vec<conversions::ConvKind>,
    /// Group + count: fn, file, or module. Without --by, lists every site.
    #[arg(long, value_enum)]
    by: Option<context::GroupBy>,
}

/// Derive the CLI's own grammar (subcommand names + which flags consume a
/// value) from clap introspection. `tests` uses this to classify test bodies
/// by the subcommand they invoke; deriving it here means the lists can never
/// drift when a subcommand or flag is added.
fn cli_grammar() -> tests_cmd::CliGrammar {
    use clap::CommandFactory;
    let cmd = Cli::command();
    let subcommands: Vec<String> = cmd
        .get_subcommands()
        .map(|c| c.get_name().to_string())
        .collect();
    let mut value_flags = std::collections::BTreeSet::new();
    let mut collect = |c: &clap::Command| {
        for a in c.get_arguments() {
            if !a.get_action().takes_values() {
                continue;
            }
            if let Some(l) = a.get_long() {
                value_flags.insert(format!("--{}", l));
            }
            if let Some(s) = a.get_short() {
                value_flags.insert(format!("-{}", s));
            }
        }
    };
    collect(&cmd);
    for sc in cmd.get_subcommands() {
        collect(sc);
    }
    tests_cmd::CliGrammar {
        subcommands,
        value_flags,
    }
}

/// Some subcommands (`dead-code`, `tests`) must reason over the FULL tree —
/// tests and `cfg(test)` items — regardless of the user's `--scope`. Re-parse
/// the tree under `Scope::All`, but skip the work when the production scan was
/// already `Scope::All` (the caller falls back to its own `files`). Returns
/// `None` in that case so the caller can reuse what it has.
fn full_tree_if_needed(
    root: &std::path::Path,
    scope: Scope,
    cfg: &[String],
    excludes: &[String],
) -> Result<Option<Vec<parse::ParsedFile>>> {
    if scope == Scope::All {
        Ok(None)
    } else {
        // A call source only: its orphans are out of this run's scope, and
        // the scoped scan already recorded the ones that are in it.
        Ok(Some(orphans::without_recording(|| {
            parse::parse_dir(root, Scope::All, cfg, excludes)
        })?))
    }
}

/// Report the macro blind-spot count, if any. Emitted on every path including
/// error exits: a reader must know what was *not* analyzed regardless of how
/// the run ended.
///
/// The number comes from `macro_scan::survey`, a single pass over the whole
/// scanned tree, so it is the same for every subcommand at a given commit and
/// scope. It used to accumulate as checks happened to reach macros, which made
/// it a fact about the check battery wearing the phrasing of a fact about the
/// code — one tree reported 21, 18 and 17 in the same session.
/// Does this command draw a conclusion from the code, or only say where the
/// code is?
///
/// Only the first kind can be wrong because a macro body was unreadable, and
/// only the first kind should therefore carry the blind-spot note. `show` and
/// `outline` report spans and print source: an unparseable `json!` changes
/// neither where a fn starts nor where it ends, so the warning is not merely
/// noise there — it answers a question the command never asked. Across one real
/// session it printed 38 times, each an unwrapped three-line paragraph under a
/// four-line function.
/// Every per-command trait, declared in one exhaustive match.
///
/// These used to be three `&[&str]` lists keyed on `cmd_name`'s output. Nothing
/// made a new command declare itself, so `contract-drift` — the command with
/// the most to lose from a scope gap, since its premise is "everything that
/// calls this" — was simply absent from `USAGE_COMMANDS` and the warning never
/// fired for it. It then grew a private note of its own that could not work.
///
/// A string list cannot be checked by the compiler; an exhaustive match over
/// `Cmd` can, and `implies_fail_on_findings` already argued exactly this:
/// "Exhaustive (no `_`) so a new command must declare its agent-loop
/// semantics". One match rather than four, so adding a command is one decision
/// in one place rather than four that drift apart.
#[derive(Clone, Copy)]
struct CmdTraits {
    /// Answers "where is this used", so a production-only scan is confidently
    /// incomplete and the scope gap must be reported.
    usage_query: bool,
    /// Consults the waiver ledger, so waiver hygiene and `--suggest-waivers`
    /// are meaningful here.
    waiver_aware: bool,
    /// Reads code rather than cataloguing it, so blind spots are worth naming.
    analyses_code: bool,
    /// Works from [`corpus::Corpus`], so the run must derive one. Deriving it
    /// is a pass over the whole tree plus a cache write per file, which is
    /// wasted on the navigation commands — a `show` that paid for it would be
    /// slower than the `grep` it replaces.
    needs_corpus: bool,
}

impl CmdTraits {
    const NONE: Self = Self {
        usage_query: false,
        waiver_aware: false,
        analyses_code: true,
        needs_corpus: false,
    };
    const fn corpus(self) -> Self {
        Self {
            needs_corpus: true,
            ..self
        }
    }
    const fn usage(self) -> Self {
        Self {
            usage_query: true,
            ..self
        }
    }
    const fn waivers(self) -> Self {
        Self {
            waiver_aware: true,
            ..self
        }
    }
    /// Catalogues rather than analyses: it can have no blind spot of its own.
    const fn catalogue(self) -> Self {
        Self {
            analyses_code: false,
            ..self
        }
    }
}

fn traits_of(cmd: &Cmd) -> CmdTraits {
    let t = CmdTraits::NONE;
    match cmd {
        Cmd::Audit(_) => t.waivers().corpus(),
        Cmd::Divergence(_) | Cmd::DeadCode(_) | Cmd::ConversionPairs => t.waivers(),
        Cmd::UuidNotV7 => t.waivers(),
        Cmd::CrateVersions => t.waivers(),
        Cmd::ConfigDrift(_) | Cmd::BuilderDrift(_) => t.waivers(),
        // Groups `facts` bodies by their canonical form, so it needs the corpus.
        Cmd::Clones(_) => t.waivers().corpus(),
        Cmd::Concepts(_) | Cmd::NearClones(_) | Cmd::Similar(_) => t.waivers().corpus(),
        Cmd::Vocabulary(_) => t.waivers().corpus(),
        Cmd::DocDrift(_) | Cmd::ValidationDrift(_) => t.waivers(),
        Cmd::Asserts(_) => t,
        Cmd::ErrorSwallows(_) | Cmd::Casts(_) | Cmd::Stringly(_) => t.waivers(),
        Cmd::EnumCoverage(_) => t.waivers().usage(),

        Cmd::Callers(_)
        | Cmd::Callees(_)
        | Cmd::CoCall(_)
        | Cmd::CohortCallees(_)
        | Cmd::ContractDrift(_)
        | Cmd::FieldUses(_)
        | Cmd::TypeRefs(_)
        | Cmd::TakesMut(_)
        | Cmd::ModuleUses(_)
        | Cmd::Variants(_)
        | Cmd::ParallelMatches(_)
        | Cmd::CatchAllArms(_) => t.usage(),

        // Catalogue and navigation: they report what is there, so an
        // unreadable macro body is not an answer they were ever giving.
        // `cache` reports on this tool's own state and reads no code at all.
        Cmd::Show(_) | Cmd::Outline(_) | Cmd::At(_) | Cmd::Cache(_) => t.catalogue(),

        // The gate answers "what already exists", which is a usage query
        // pointed at declarations rather than call sites — and it deliberately
        // scans the whole tree, tests included, so the scope note would be
        // wrong here rather than merely redundant.
        Cmd::Gate(_) => t.catalogue(),
        Cmd::Crate(_) => t.catalogue(),

        // `.corpus()` because `waivers` re-runs the battery to count hits, and
        // three of those checks (`clones`, `near-clones`, `concepts`) read
        // `ctx.corpus`. Without it the probe handed them an empty corpus, they
        // found nothing, and every waiver against them was reported as
        // "suppressing nothing" — advice to delete a working comment.
        Cmd::Waivers(_) => t.waivers().corpus(),

        // Reports on the tool. Neither a usage query nor a waiver consumer,
        // and its own blind spots are the thing it is looking for.
        Cmd::SelfCheck(_) => t,

        // These three consult the waiver ledger and print `--suggest-waivers`
        // lines like every other check; they were simply never marked. The
        // result was the tool contradicting itself in consecutive lines —
        // "`panics` does not support waivers, so --suggest-waivers has nothing
        // to offer here", immediately above the suggestion it had just offered.
        // A reader who believes the note goes off and invents a parallel
        // `// NOTE (unruster … false positive)` convention this tool cannot
        // read, which is exactly what happened on a real codebase.
        Cmd::Panics(_)
        | Cmd::ArithDrift(_)
        | Cmd::PassThrough(_)
        | Cmd::Shutdown(_)
        | Cmd::PoolInTransaction(_) => t.waivers(),

        Cmd::Inventory(_)
        | Cmd::Impls(_)
        | Cmd::Fields(_)
        | Cmd::Metrics(_)
        | Cmd::Tests(_)
        | Cmd::Conversions(_)
        | Cmd::BlindSpots
        | Cmd::Playbook
        | Cmd::Explain(_) => t,
    }
}

/// The waiver-aware command names, for the one message that lists them.
///
/// Behaviour comes from [`traits_of`]; this only renders. Kept in step by
/// `no_check_denies_the_waiver_support_it_has` and
/// `the_unsupported_note_lists_every_waivable_check` in `tests/cli.rs`, which
/// drive the binary rather than compare the two lists — this doc used to name a
/// `waiver_names_match_traits` test that was never written, and the two drifted
/// far enough that three checks denied waiver support they had.
const WAIVER_AWARE_NAMES: &[&str] = &[
    "arith-drift",
    "audit",
    "builder-drift",
    "casts",
    "clones",
    "concepts",
    "config-drift",
    "conversion-pairs",
    "crate-versions",
    "dead-code",
    "divergence",
    "doc-drift",
    "enum-coverage",
    "error-swallows",
    "near-clones",
    "panics",
    "pass-through",
    "pool-in-transaction",
    "shutdown",
    "similar",
    "stringly",
    "uuid-not-v7",
    "validation-drift",
    "vocabulary",
    "waivers",
];

/// Say that the default scope walked past the tests, on the commands where
/// that changes the answer.
///
/// `--scope production` is the right default for the checks — a lint about test
/// code is mostly noise — and the wrong one for "who uses this", which is the
/// question asked immediately before a signature changes. A real session
/// widening `trace::Options` by one field found its construction sites with
/// `grep -rn "trace::Options {" src/ tests/`; eight of the roughly fourteen
/// were in `tests/render.rs`. The AST answer would have been better in every
/// way except the one that mattered, since by default it would not have looked
/// there — and it would have said so nowhere. A wrong answer arriving from an
/// AST tool is worse than one arriving from grep, because it is believed.
fn report_scope_gap(out: &emit::Out, scope: Scope, traits: CmdTraits) {
    if scope != Scope::Production || !traits.usage_query {
        return;
    }
    let skipped = parse::scope_skipped();
    if skipped == 0 {
        return;
    }
    // Test-support crates are called out separately, and by name: they are
    // ordinary library code from the inside, so "it was a test file" is not an
    // explanation a reader can check by opening one. Naming them also makes
    // the classification falsifiable — a crate listed here that the reader
    // knows is production is a bug report, where a bare count is not.
    let in_test_crates = parse::scope_skipped_test_crates();
    let named = parse::test_support_crates();
    out.note(&format!(
        "(scope: production — `--scope all` adds {} test file(s){})",
        skipped,
        if in_test_crates == 0 {
            String::new()
        } else if named.is_empty() {
            // The graph had no opinion and the crate's *name* is what removed
            // it. Say so, because that rule is a convention and can be wrong.
            format!(", {} in crates named as test support", in_test_crates)
        } else {
            format!(
                ", {} in test-support crates: {}",
                in_test_crates,
                named.join(", ")
            )
        }
    ));
}

/// Say that a usage query was answered under `--scope all` because nobody
/// named a scope — the default that the old note asked for on every run.
fn report_scope_default(out: &emit::Out, traits: CmdTraits) {
    if !traits.usage_query {
        return;
    }
    // Advice, not a note: under `--scope all` nothing was left out, so the rows
    // are the whole answer without it. On stdout it rode every usage query into
    // every pipe — six copies in one session's single line of six `callers`.
    out.advice("(scope: all — tests included by default for a usage query; `--scope production` narrows it)");
}

/// Would a waiver change what this command prints?
///
/// True for the checks that consult `// unruster: ok(…)` — plus `waivers`
/// itself, which exists to audit them. Everything else (navigation, listings,
/// `explain`) is unaffected by a waiver, so telling it about a malformed one is
/// advice it cannot act on and did not ask for.
/// Report waivers that cannot do what they look like they do: ones with no
/// reason, ones naming a check that does not exist, and ones predating the
/// `ok(<check>)` grammar. Each is a comment that lies about the codebase, so
/// each is worth one line — to a reader who is running a check it could affect.
fn report_waiver_hygiene(
    out: &emit::Out,
    suppressions: &suppress::Suppressions,
    is_waivers_cmd: bool,
) {
    if suppressions.unexplained > 0 {
        out.note(&format!(
            "note: {} `// unruster: ok` waiver(s) carry no reason — a waiver \
             nobody can evaluate is worse than the finding it hides",
            suppressions.unexplained
        ));
    }
    // A waiver naming a check that does not exist waives nothing, silently.
    // That is the same dead-weight class `--orphaned` reports, but it is a
    // typo rather than drift and can be caught the moment the comment is read.
    let known = suppress::known_check_names();
    let mut unknown: Vec<String> = suppressions
        .all()
        .iter()
        .filter_map(|w| w.check.clone())
        .filter(|c| !known.contains(&c.as_str()))
        .collect();
    unknown.sort();
    unknown.dedup();
    if !unknown.is_empty() {
        out.note(&format!(
            "note: {} waiver(s) name a check this tool does not have ({}) and so waive \
             nothing — known checks and groups: {}",
            unknown.len(),
            unknown.join(", "),
            known.join(", ")
        ));
    }
    // A legacy waiver has no check name, so it silences every check on its
    // line. Say so once per run rather than per finding: the fix is one
    // `waivers --upgrade`, not a decision at each site. `waivers` itself lists
    // them in its own output, so it does not need the summary too.
    let legacy = suppressions.legacy_count();
    if legacy > 0 && !is_waivers_cmd {
        out.note(&format!(
            "note: {} waiver(s) predate the `ok(<check>)` grammar and waive every check \
             on their line — `unruster waivers --upgrade` qualifies the unambiguous ones",
            legacy
        ));
    }
}

/// `p` as the reader would type it: relative to the working directory when it
/// lies under it, `.` for the working directory itself, absolute otherwise.
fn from_cwd(p: &std::path::Path) -> String {
    let Ok(cwd) = std::env::current_dir().and_then(std::fs::canonicalize) else {
        return p.display().to_string();
    };
    match p.strip_prefix(&cwd) {
        Ok(rel) if rel.as_os_str().is_empty() => ".".to_string(),
        Ok(rel) => rel.display().to_string(),
        Err(_) => p.display().to_string(),
    }
}

/// Say when the scan root sits inside a Cargo workspace and leaves member
/// crates out of it.
///
/// A narrow root shrinks every answer this tool gives, silently and in the one
/// direction that reads as good news: fewer callers, no such item, a clean
/// audit. After a crate split moved half a project into `core/`, its
/// `justfile` kept running `unruster -r src audit` — which from then on covered
/// the shell and not the model, io or render layers, and said so nowhere. The
/// session that found it spent a call on
/// `inventory --kind struct | wc -l` under two roots to compare the counts.
///
/// Silent in the ordinary case, like [`report_scope_gap`]: a run from the
/// workspace directory leaves nothing out, and a crate that is not in a
/// workspace has nothing to leave out. It fires only where the answer is
/// already narrower than the reader probably thinks.
fn report_root_gap(out: &emit::Out, root: &std::path::Path, excludes: &[String]) {
    let Some(ws) = workspace::enclosing_workspace(root, CRATE_WALK_LEVELS) else {
        return;
    };
    let missed = workspace::Workspace::discover(&ws, excludes).packages_outside(root);
    if missed.is_empty() {
        return;
    }
    // Spelled from where the reader is standing. An absolute path is correct
    // and unusable: the point of the line is the `-r` they should have typed,
    // and `-r .` is what that usually is.
    let ws_shown = from_cwd(&ws);
    out.note(&format!(
        "(root: `{}` is inside the Cargo workspace at `{}`, and this scan leaves out {} \
         member crate(s): {}. `-r {}` covers the whole workspace.)",
        root.display(),
        ws_shown,
        missed.len(),
        missed.join(", "),
        ws_shown
    ));
}

/// `-r` names a file in no crate and outside the working directory, so its
/// items are named without a module and will not line up with a scan of the
/// tree it came from.
///
/// The shape that produces one is a copy taken to compare against: a session
/// ran `git show HEAD:<file> > scratch.rs`, then `metrics -r scratch.rs`, to
/// learn what a fn measured before its edit — which `metrics --since` and
/// `audit --changed-since` now answer from git directly. Advice, on stderr: the
/// rows are right for what was asked.
fn report_unanchored_file(out: &emit::Out, root: &std::path::Path) {
    if !parse::is_unanchored_file(root) {
        return;
    }
    out.advice(&format!(
        "(note: `{}` sits outside the working directory and any crate, so its items are \
         named without a module path. If it is a copy of a tracked file taken to compare \
         against, `metrics --since <ref>` and `audit --changed-since <ref>` read the ref \
         from git directly.)",
        root.display()
    ));
}

/// The caveat line: what this run could not read.
///
/// It names the macros and the files rather than a follow-up command. The line
/// used to end with "`unruster blind-spots` lists them", and it is printed on
/// every run that parses anything — so across one project's sessions it
/// appeared 21 times and `blind-spots` was run zero. A caveat that costs a
/// second command to act on is a caveat nobody acts on, and the whole payload
/// here is a handful of macro names; most of the value fits on the line that
/// was already going to be printed.
///
/// A query about one name gets it on stdout only when a dark body bears on
/// that name ([`macro_scan::blind_spots_naming`]), and then says which bodies.
/// Otherwise the line is advice on stderr: it was printed on every run, into
/// every pipe, identical from call to call — six copies in one session's line
/// of six `callers`, stripped with `grep -v '^('` in another — and a caveat
/// that is always there and never about the question is one readers learn to
/// skip, including on the run where it mattered.
fn report_blind_spots(out: &emit::Out, targets: Option<&[String]>, idx: &index::NameIndex) {
    let sites = macro_scan::blind_spot_sites();
    if sites.is_empty() {
        return;
    }
    let Some(targets) = targets else {
        out.note(&blind_spots_line(&sites));
        return;
    };
    let names: Vec<&str> = targets.iter().map(String::as_str).collect();
    // The items the query is about, so a dark body *inside* one counts even
    // when it does not spell the name (`callees f` reads all of `f`).
    let spans: Vec<(&str, usize, usize)> = idx
        .iter()
        .filter(|d| names.contains(&d.name.as_str()))
        .map(|d| (d.file.as_str(), d.line, d.end.max(d.line)))
        .collect();
    let hit = macro_scan::blind_spots_naming(&names, &spans);
    if hit.is_empty() {
        out.advice(&blind_spots_line(&sites));
        return;
    }
    let shown: Vec<String> = hit
        .iter()
        .take(BLIND_SPOT_FILES)
        .map(|(f, l, m)| format!("{} at {}:{}", m, f, l))
        .collect();
    out.note(&format!(
        "(blind spots: {} macro body(ies) no check could read name `{}` or sit inside it — \
         {}{}. What is in them may be missing from the rows above; `blind-spots` prints every one.)",
        hit.len(),
        names.join("`/`"),
        shown.join(", "),
        if hit.len() > shown.len() {
            format!(" and {} more", hit.len() - shown.len())
        } else {
            String::new()
        }
    ));
}

/// The names a targeted query is about — last segments, as the dark macro
/// bodies would spell them — or `None` for a sweep, which is about the whole
/// tree and so keeps the blind-spot line on stdout.
fn query_targets(cmd: &Cmd) -> Option<Vec<String>> {
    fn last(q: &str) -> String {
        crate::ast::last_segment(q.trim_start_matches('.').trim_end_matches('!')).to_string()
    }
    let names = match cmd {
        Cmd::Callers(a) => a.name.iter().map(|n| last(n)).collect(),
        Cmd::Callees(a) => a.name.iter().map(|n| last(n)).collect(),
        Cmd::CoCall(a) => vec![last(&a.a), last(&a.b)],
        Cmd::FieldUses(a) => vec![last(&a.ty), a.field.clone()],
        Cmd::Fields(a) => vec![last(&a.ty)],
        Cmd::TypeRefs(a) => vec![last(&a.ty)],
        Cmd::TakesMut(a) => vec![last(a.ty.as_deref()?)],
        Cmd::Variants(a) => vec![last(a.name.as_deref()?)],
        Cmd::ContractDrift(a) => vec![last(a.name.as_deref()?)],
        _ => return None,
    };
    Some(names)
}

/// The tree-wide caveat: how many macro bodies are dark, which macros, where.
fn blind_spots_line(sites: &[(String, usize, String)]) -> String {
    // `name ×n` for the macros, and the files they sit in — ranked, because
    // a single `lazy_static!` behaves very differently from forty `kdl!`s.
    let mut by_macro: Vec<(String, usize)> = Vec::new();
    let mut files: Vec<&str> = Vec::new();
    for (file, _, name) in sites {
        match by_macro.iter_mut().find(|(n, _)| n == name) {
            Some((_, c)) => *c += 1,
            None => by_macro.push((name.clone(), 1)),
        }
        if !files.contains(&file.as_str()) {
            files.push(file);
        }
    }
    by_macro.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let named: Vec<String> = by_macro
        .iter()
        .take(BLIND_SPOT_NAMES)
        .map(|(n, c)| {
            if *c > 1 {
                format!("{} ×{}", n, c)
            } else {
                n.clone()
            }
        })
        .collect();
    format!(
        "(blind spots: {} macro body(ies) not analyzed — {}{}; in {}{}. \
         `blind-spots` prints every site.)",
        sites.len(),
        named.join(", "),
        if by_macro.len() > named.len() {
            format!(" and {} more macro(s)", by_macro.len() - named.len())
        } else {
            String::new()
        },
        files
            .iter()
            .take(BLIND_SPOT_FILES)
            .copied()
            .collect::<Vec<_>>()
            .join(", "),
        if files.len() > BLIND_SPOT_FILES {
            format!(" and {} more file(s)", files.len() - BLIND_SPOT_FILES)
        } else {
            String::new()
        }
    )
}

/// Distinct macro names the blind-spot caveat names before summarising.
const BLIND_SPOT_NAMES: usize = 4;

/// Files the blind-spot caveat names before summarising.
const BLIND_SPOT_FILES: usize = 3;

/// Route one parsed subcommand to its implementation. Pure jump table —
/// extracted so `main` itself stays small (its own `metrics --sort cyclo`
/// flagged the combined fn at 47).
#[allow(clippy::too_many_arguments)]
fn dispatch(
    cmd: Cmd,
    ctx: &AnalysisCtx,
    files: &[parse::ParsedFile],
    root: &std::path::Path,
    scope: Scope,
    cfg: &[String],
    exclude: &[String],
    top: Option<usize>,
) -> Result<usize> {
    match cmd {
        Cmd::Audit(a) => {
            // Like dead-code, the call-set must come from the FULL tree.
            let all_files = full_tree_if_needed(root, scope, cfg, exclude)?;
            let call_source = all_files.as_deref().unwrap_or(files);
            let sel = audit::Selection::new(&a.only, &a.skip)?;
            // `--fail-on-new` with `--changed-since <ref>` and no `--since`:
            // the ref is the baseline. Asking for it twice is why the flag went
            // unused — 91 scoped audits in one project's sessions, none of them
            // with the gate they actually wanted.
            let since = a.since.clone().or_else(|| {
                (a.fail_on_new && a.baseline.is_none())
                    .then(|| ctx.changed.as_ref().map(|c| c.git_ref.clone()))
                    .flatten()
            });
            // The metrics sections' `was:N`, when the audit is scoped to a
            // diff. A failed snapshot costs only the column, so it is not an
            // error: the audit's own answer does not depend on it.
            let metrics_since = ctx
                .changed
                .as_ref()
                .filter(|c| !c.files.is_empty())
                .and_then(|c| audit_metrics_at_ref(&c.git_ref, root, scope, cfg, exclude).ok());
            let comparing = since.is_some() || a.baseline.is_some();
            if comparing || a.write_baseline.is_some() {
                ctx.out.start_recording();
            }
            let gating = audit::run(
                ctx,
                call_source,
                &audit::Opts {
                    top,
                    strict: a.strict,
                    full: a.full,
                    suggest_inline: ctx.suggest_waivers_named,
                    sel: &sel,
                    // The digest prints before the comparison runs, so it can
                    // only name the exit code when nothing downstream replaces
                    // it. `--fail-on-new` does.
                    gate_deferred: a.fail_on_new,
                    gating_only: a.gating_only,
                    gate_pre_existing: a.gate_pre_existing,
                    metrics_since: metrics_since.as_ref(),
                },
            )?;
            let current = ctx.out.take_recording();

            if let Some(p) = a.write_baseline.as_deref() {
                baseline::write(p, &current)?;
                ctx.out.note(&format!(
                    "note: wrote {} finding(s) to {} — compare a later run with \
                     `audit --baseline {}`",
                    current.len(),
                    p.display(),
                    p.display()
                ));
            }

            let Some((label, base)) = (match (&since, &a.baseline) {
                (Some(r), _) => Some((
                    r.clone(),
                    battery_at_ref(r, root, scope, cfg, exclude, &sel)?,
                )),
                (_, Some(p)) => Some((p.display().to_string(), baseline::read(p)?)),
                _ => None,
            }) else {
                return Ok(gating);
            };
            // The current side is scoped to the changed files, so `gone` has to
            // be judged against a baseline scoped the same way: unscoped, every
            // finding outside the diff read as gone — "372 gone, 0 new" on an
            // edit that fixed nothing.
            //
            // But `new` is judged against the *whole* baseline. A check keeps a
            // row when any of its sites changed, and a `concepts` cluster's row
            // carries only its first member's file — so scoping by that file
            // dropped a cluster from the baseline whenever only another
            // member's file changed, and an untouched cluster read as new.
            let full: std::collections::HashMap<String, usize> =
                base.iter().fold(Default::default(), |mut m, f| {
                    *m.entry(f.fp.clone()).or_insert(0) += 1;
                    m
                });
            let scoped: Vec<emit::Finding> =
                base.into_iter().filter(|f| ctx.in_scope(&f.file)).collect();
            let mut d = baseline::diff(&scoped, &current);
            if ctx.changed.is_some() {
                let mut seen: std::collections::HashMap<&str, usize> = Default::default();
                for f in &current {
                    *seen.entry(f.fp.as_str()).or_insert(0) += 1;
                }
                let before = d.new.len();
                d.new.retain(|f| {
                    // New only if the current run has more of this fingerprint
                    // than the whole baseline did.
                    seen.get(f.fp.as_str()).copied().unwrap_or(0)
                        > full.get(&f.fp).copied().unwrap_or(0)
                });
                d.unchanged += before - d.new.len();
            }
            audit::print_diff(ctx, &label, &d);
            // `--fail-on-new` asks "did I make it worse", which is the gate an
            // agent wants mid-change; the default keeps asking "is it clean".
            if a.fail_on_new {
                let gating_new = d.new.iter().filter(|f| f.gating).count();
                let advisory_new = d.new.len() - gating_new;
                if advisory_new > 0 {
                    ctx.out.note(&format!(
                        "note: --fail-on-new: {} new row(s) gate, {} new advisory row(s) are \
                         listed above and not counted (`--strict` counts them)",
                        gating_new, advisory_new
                    ));
                }
                return Ok(gating_new);
            }
            Ok(gating)
        }
        Cmd::BuilderDrift(a) => builder_drift::run(ctx, a.ctor.as_deref(), a.min_score),
        Cmd::Clones(a) if a.cascade => Ok(cascade::run(
            ctx,
            &near_clones::Opts {
                min_tokens: a.min_tokens,
                max_diff: a.max_diff,
                min_score: a.min_score,
            },
        )?
        .total),
        Cmd::Clones(a) => Ok(clones::run_counted(ctx, a.min_tokens, a.min_score)?.total),
        Cmd::Concepts(a) => concepts::run(
            ctx,
            ctx.corpus,
            &concepts::Opts {
                kind: a.kind,
                min_score: a.min_score,
            },
        ),
        Cmd::DocDrift(a) => doc_drift::run(
            ctx,
            &doc_drift::Opts {
                names: a.names,
                min_score: a.min_score,
            },
        ),
        Cmd::Asserts(a) => validation::run_asserts(ctx, a.by),
        Cmd::ValidationDrift(a) => validation::run_drift(ctx, a.min_score),
        Cmd::Vocabulary(a) => vocabulary::run(
            ctx,
            ctx.corpus,
            &vocabulary::Opts {
                all: a.all,
                coverage: a.coverage,
            },
        ),
        Cmd::Similar(a) => Ok(similar::run(
            ctx,
            &similar::Opts {
                min_tokens: a.min_tokens,
                threshold: a.threshold,
            },
        )?
        .total),
        Cmd::NearClones(a) => near_clones::run(
            ctx,
            ctx.corpus,
            &near_clones::Opts {
                min_tokens: a.min_tokens,
                max_diff: a.max_diff,
                min_score: a.min_score,
            },
        ),
        // Both run before the tree is parsed — see the early return in `main`.
        // The arms exist so the match stays exhaustive and a future command
        // cannot be added without deciding where it runs; reaching one means
        // that early return was removed, which is a bug worth naming rather
        // than a silent no-op.
        Cmd::Gate(_) | Cmd::Cache(_) | Cmd::Crate(_) => anyhow::bail!(
            "internal: `gate`/`cache` run before the tree scan and should have \
             returned in main"
        ),
        Cmd::ConfigDrift(a) => config_drift::run(ctx, a.ty.as_deref(), a.min_score),
        Cmd::BlindSpots => {
            let sites = macro_scan::blind_spot_sites();
            for (file, line, name) in &sites {
                row!(
                    ctx.out,
                    "macro" => name.clone(),
                    "at" => emit::site(file, *line),
                );
            }
            ctx.out.summary(&format!(
                "({} blind spot(s) — macro bodies no check could read; their \
                 contents were not analysed)",
                sites.len()
            ));
            let markup = macro_scan::markup_body_count();
            if markup > 0 {
                ctx.out.note(&format!(
                    "({} `view!`/`json!` body(ies) read BEST-EFFORT as markup: the Rust \
                     expressions in them are analysed, the markup around them is not, and a \
                     component tag counts as a call to its fn. One that did not read in full \
                     is listed above.)",
                    markup
                ));
            }
            Ok(sites.len())
        }
        Cmd::Inventory(a) => inventory::run(
            ctx,
            a.kind,
            a.vis.or(a.pub_only.then_some(inventory::VisFilter::Pub)),
            &names_of(&a.name),
            a.tree,
            a.sort,
            a.include_docs,
        ),
        Cmd::Show(a) => show::run(
            ctx,
            &[a.name.as_slice(), a.name_flag.as_slice()].concat(),
            &show::ShowOpts {
                part: a.part,
                kind: a.kind.map(inventory::ItemKind::as_str),
                all: a.all,
                no_doc: a.hide_doc,
                number: a.number,
                max_lines: a.max_lines,
            },
        ),
        Cmd::Outline(a) => outline::run(
            ctx,
            &a.file,
            &outline::OutlineOpts {
                root,
                kind: a.kind.map(inventory::ItemKind::as_str),
                // `--pub-only` is `--vis pub`; clap has already rejected both.
                vis: a.vis.or(a.pub_only.then_some(inventory::VisFilter::Pub)),
                name: &names_of(&a.name),
                sort: a.sort,
                docs: a.include_docs,
                flat: a.flat,
                sig: a.sig,
            },
        ),
        Cmd::At(a) => outline::run_at(ctx, &a.target, root),
        Cmd::ModuleUses(a) => module_uses::run(
            ctx,
            &a.module,
            &module_uses::ModuleUsesOpts {
                by: a.by,
                min_confidence: a.min_confidence,
                include_docs: !a.no_docs,
            },
        ),
        Cmd::Callers(a) => callers::run_each(ctx, &a.name, |name| {
            if let Some(pattern) = a.among.as_deref() {
                callers::run_callers_among(ctx, name, pattern)
            } else {
                callers::run_callers(
                    ctx,
                    name,
                    a.transitive,
                    a.depth,
                    a.by,
                    a.min_confidence,
                    a.with_imports,
                )
            }
        }),
        Cmd::Callees(a) => {
            callers::run_each(ctx, &a.name, |name| callers::run_callees(ctx, name, a.all))
        }
        Cmd::CoCall(a) => callers::run_co_call(ctx, &a.a, &a.b),
        Cmd::FieldUses(a) => field_uses::run(
            ctx,
            &a.ty,
            &a.field,
            field_uses::FieldUsesOpts {
                strict: !a.candidates,
                kinds: &a.class,
                via_receiver: a.via_receiver.as_deref(),
                min_confidence: a.min_confidence,
            },
        ),
        Cmd::Fields(a) => fields::run(ctx, &a.ty, a.attrs),
        Cmd::Variants(a) => variants::run(ctx, a.name.as_deref(), a.bare),
        Cmd::Impls(a) => impls::run(ctx, a.of.as_deref(), a.trait_.as_deref()),
        Cmd::TypeRefs(a) => type_refs::run(ctx, &a.ty, a.min_confidence, &a.role),
        Cmd::TakesMut(a) => match a.ty.as_deref() {
            Some(ty) => takes_mut::run(ctx, ty),
            None => takes_mut::run_candidates(ctx),
        },
        Cmd::Metrics(a) => {
            let base = a
                .since
                .as_deref()
                .map(|r| metrics_at_ref(r, root, scope, cfg, exclude, a.sort))
                .transpose()?;
            metrics::run(ctx, a.sort, a.threshold, false, a.by, base.as_ref())
        }
        Cmd::DeadCode(a) => {
            // Build the call-set from the FULL tree so production items called
            // only from tests aren't false-flagged as dead.
            let all_files = full_tree_if_needed(root, scope, cfg, exclude)?;
            let call_source = all_files.as_deref().unwrap_or(files);
            let vis = a.vis.or(a.pub_only.then_some(inventory::VisFilter::Pub));
            dead_code::run(ctx, call_source, vis, a.include_trait_impls, a.transitive)
        }
        Cmd::CatchAllArms(a) => catch_all::run(ctx, a.name.as_deref()),
        Cmd::ParallelMatches(a) => parallel_matches::run(
            ctx,
            a.name.as_deref(),
            parallel_matches::ScanOpts {
                partial_only: a.hide_exhaustive,
                rank_by_gap: a.rank_by_gap,
                show_missing: a.show_missing,
                include_matches_macro: a.include_matches_macro,
                include_if_chains: a.include_if_chains,
            },
        ),
        Cmd::EnumCoverage(a) => parallel_matches::run_enum_coverage(
            ctx,
            a.name.as_deref(),
            parallel_matches::CoverageOpts {
                hide_trait_routed: a.hide_trait_routed,
                max_missing: a.max_missing,
                // Ranking enums implies the per-site variant lists are noise.
                compact: a.compact || a.rank_enums,
                rank_enums: a.rank_enums,
                // Naming an enum means "tell me about this one" — no floor.
                // Sweeping means "rank by signal", where 1-of-2 predicates are
                // noise. `--min-variants` overrides either way.
                min_variants: a
                    .min_variants
                    .unwrap_or(if a.name.is_some() { 0 } else { 3 }),
            },
        ),
        Cmd::Divergence(a) => {
            if a.handling {
                divergence::run_handling(ctx, a.min_care_gap)
            } else {
                divergence::run(ctx, a.name.as_deref(), a.min_score)
            }
        }
        Cmd::ContractDrift(a) => contract_drift::run(
            ctx,
            a.name.as_deref().unwrap_or(""),
            &contract_drift::ContractOpts {
                reveal: a.reveal,
                candidates: a.candidates,
                no_bodies: a.no_bodies,
                max_lines: a.max_lines,
                min_callers: a.min_callers,
                min_confidence: a.min_confidence,
                top,
            },
        ),
        Cmd::SelfCheck(a) => self_check::run(
            ctx,
            root,
            exclude,
            &self_check::SelfCheckOpts {
                probes: a.probes,
                leads: a.leads,
            },
        ),
        Cmd::Playbook => unreachable!("handled before the tree scan"),
        Cmd::CohortCallees(a) => callers::run_cohort_callees(ctx, &a.pattern),
        Cmd::ErrorSwallows(a) => error_swallows::run(
            ctx,
            error_swallows::SwallowOpts {
                include_unwrap_or: a.include_unwrap_or,
                // The flag says "hide"; the option says "include".
                include_infallible: !a.hide_infallible,
                include_logged: !a.hide_logged,
                min_score: a.min_score,
            },
        ),
        Cmd::Panics(a) => panics::run(
            ctx,
            panics::PanicOpts {
                // The flag says "hide"; the option says "include".
                include_idiomatic: !a.hide_idiomatic,
                min_score: a.min_score,
            },
        ),
        Cmd::ArithDrift(a) => arith_drift::run(ctx, a.min_score),
        Cmd::Shutdown(a) => shutdown::run(ctx, a.min_score),
        Cmd::PoolInTransaction(a) => pool_tx::run(ctx, a.min_score),
        Cmd::PassThrough(a) => pass_through::run(ctx, a.max_loc),
        Cmd::Explain(_) => unreachable!("handled before the tree scan"),
        Cmd::Casts(a) => casts::run(ctx, &a.class, a.by, a.hide_widen, a.include_unsafe_ptr),
        Cmd::Conversions(a) => conversions::run(ctx, &a.class, a.by),
        Cmd::ConversionPairs => conversion_pairs::run(ctx),
        Cmd::UuidNotV7 => uuid_not_v7::run(ctx),
        Cmd::CrateVersions => crate_versions::run(ctx),
        Cmd::Stringly(a) => stringly::run(ctx, a.include_substring, a.include_map_keys, a.by),
        Cmd::Tests(a) => {
            // Always scan the full tree — under --scope production the tests we
            // want to enumerate would be stripped.
            let all_files = full_tree_if_needed(root, scope, cfg, exclude)?;
            let source = all_files.as_deref().unwrap_or(files);
            tests_cmd::run(
                ctx,
                source,
                &tests_cmd::TestsOpts {
                    with_hint: a.with_hint,
                    by_subcommand: a.by_subcommand,
                    only: a.subcommand.as_deref(),
                    mentions: a.mentions.as_deref(),
                },
                &cli_grammar(),
            )
        }
        Cmd::Waivers(a) => {
            let today = match a.today.as_deref() {
                Some(s) => suppress::Date::parse(s)
                    .ok_or_else(|| anyhow::anyhow!("--today must be YYYY-MM-DD, got `{}`", s))?,
                None => suppress::Date::today(),
            };
            let all_files = full_tree_if_needed(root, scope, cfg, exclude)?;
            let call_source = all_files.as_deref().unwrap_or(files);
            let action = if a.remove {
                waivers_cmd::Action::Remove
            } else if a.upgrade {
                waivers_cmd::Action::Upgrade
            } else if a.apply.is_some() {
                waivers_cmd::Action::Apply
            } else {
                waivers_cmd::Action::List
            };
            waivers_cmd::run(
                ctx,
                call_source,
                waivers_cmd::WaiverOpts {
                    action,
                    check: a.check.as_deref(),
                    stale: a.stale,
                    orphaned: a.orphaned,
                    legacy_only: a.legacy,
                    undated: a.undated,
                    write: a.write,
                    include_below_audit: a.include_below_audit,
                    apply: a.apply.as_deref(),
                    fail_on_stale: a.fail_on_stale,
                    today,
                },
            )
        }
    }
}

/// Rank every fn over `root` as it existed at `git_ref` — `metrics --since`'s
/// baseline.
///
/// `battery_at_ref`'s snapshot, without the battery: this needs one walk and no
/// name index, no semantic pass and no corpus, because a metric is a property
/// of a fn body and of nothing else.
fn metrics_at_ref(
    git_ref: &str,
    root: &std::path::Path,
    scope: Scope,
    cfg: &[String],
    exclude: &[String],
    sort: metrics::SortKey,
) -> Result<metrics::Baseline> {
    let snap = baseline::snapshot(git_ref, root)?;
    let files = parse::parse_dir(&snap.scan_root, scope, cfg, exclude)?;
    Ok(metrics::baseline_of(&files, sort, git_ref))
}

/// `--name` patterns as given, less the empty ones a stray `|` leaves
/// (`'a||b'`, a trailing `|`): an empty glob would select nothing and then be
/// reported as a pattern that matched nothing, which the reader never wrote.
fn names_of(raw: &[String]) -> Vec<String> {
    raw.iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect()
}

/// Both of `audit`'s metrics baselines from one snapshot of the ref. Neither
/// keeps a fn that fell under its threshold as a row: in `audit` a row is a
/// finding, and a fn the edit brought under the bar is a fix.
fn audit_metrics_at_ref(
    git_ref: &str,
    root: &std::path::Path,
    scope: Scope,
    cfg: &[String],
    exclude: &[String],
) -> Result<audit::MetricsSince> {
    let snap = baseline::snapshot(git_ref, root)?;
    let files = parse::parse_dir(&snap.scan_root, scope, cfg, exclude)?;
    let at = |sort| metrics::Baseline {
        keep_fallen: false,
        ..metrics::baseline_of(&files, sort, git_ref)
    };
    Ok(audit::MetricsSince {
        cyclo: at(metrics::SortKey::Cyclo),
        params: at(metrics::SortKey::Params),
    })
}

/// Run the gating battery over `root` as it existed at `git_ref`, and return
/// the findings it produced.
///
/// A full second scan of a materialized snapshot rather than anything
/// persisted: git already holds every prior state of the tree, and the tool
/// already depends on it. The snapshot is deleted when `snap` drops.
fn battery_at_ref(
    git_ref: &str,
    root: &std::path::Path,
    scope: Scope,
    cfg: &[String],
    exclude: &[String],
    sel: &audit::Selection,
) -> Result<Vec<emit::Finding>> {
    let snap = baseline::snapshot(git_ref, root)?;
    let files = parse::parse_dir(&snap.scan_root, scope, cfg, exclude)?;
    let idx = index::NameIndex::build(&files);
    let sem = semantic::Semantic::build(&files);
    let mut sup = suppress::scan(&files);
    // Today's `unruster.kdl` waivers: the snapshot's `crate-versions` rows are
    // matched against the config at the real root, where the list is found.
    let config_dir = crate_versions::config_dir_for(root);
    sup.scan_config(&config_dir.join(crate_versions::CONFIG_FILE));
    // No cache for the snapshot: it lives in a temp directory that is deleted
    // when `snap` drops, so caching its facts would fill the store with entries
    // keyed to paths nobody will ask about again.
    let corp = corpus::Corpus::from_files(&files, None);
    let out = emit::Out::silent();
    out.start_recording();
    let sctx = AnalysisCtx {
        files: &files,
        idx: &idx,
        sem: &sem,
        corpus: &corp,
        // NOT `summary: true`: every check guards its row loop with
        // `if !summary`, so setting it would skip the very rows this run exists
        // to record. `Out::silent()` is what suppresses the printing.
        summary: false,
        spans: false,
        changed: None,
        out: &out,
        suppressions: &sup,
        suggest_waivers: false,
        suggest_waivers_named: false,
        tree: crate_versions::Tree {
            root: &snap.scan_root,
            config_dir: &config_dir,
            excludes: exclude,
            scope,
        },
    };
    audit::run_silent_battery(&sctx, &files, audit::BatteryConfig::gating(), sel);
    // Rewrite the temp-dir paths back to how the caller spells them, so a
    // `gone` row names a file the reader can actually open.
    //
    // Joined as paths, not glued as strings: `--root .` displays as `.`, and
    // `format!("{want}{rest}")` turned `<snap>/src/a.rs` into `.src/a.rs` — a
    // file nobody can open, beside the current run's `src/a.rs`.
    let prefix = snap.scan_root.to_string_lossy().into_owned();
    let want = parse::display_path(root);
    Ok(out
        .take_recording()
        .into_iter()
        .map(|mut f| {
            if let Some(rest) = f.file.strip_prefix(&prefix) {
                let rest = rest.trim_start_matches('/');
                f.file = if want.is_empty() || want == "." {
                    rest.to_string()
                } else {
                    format!("{}/{}", want.trim_end_matches('/'), rest)
                };
            }
            f
        })
        .collect())
}

/// Say how many blind spots the changed files gained since `git_ref`.
///
/// The tree-wide blind-spot line answers "how much of this codebase is dark".
/// It does not fire when *you* darken some of it: a session went 45 → 49 while
/// its own dedup edits introduced four macro bodies no check can read, silently.
/// The same agent had earlier declined a macro-based refactor precisely because
/// macros are known blind spots, so the disclosure already shapes design
/// decisions — it just did not fire when you created one.
///
/// Best-effort throughout. A ref that cannot be materialized, a snapshot that
/// will not parse, a file that is new in the working tree — none of those are
/// errors here, because this is a note attached to somebody else's question.
#[allow(clippy::too_many_arguments)]
fn report_new_blind_spots(
    out: &emit::Out,
    git_ref: &str,
    root: &std::path::Path,
    scope: Scope,
    cfg: &[String],
    exclude: &[String],
    files: &[parse::ParsedFile],
    changed: &context::Changed,
) {
    let in_diff = |display: &str| changed.contains_file(display);
    let now = macro_scan::count_in(files, in_diff);
    if now == 0 {
        return;
    }
    // The same files as they were at the ref. `snapshot` materializes the tree
    // into a temp directory, so the changed set's canonical paths do not match
    // — the comparison is by path *relative to the scan root* instead.
    let Ok(snap) = baseline::snapshot(git_ref, root) else {
        return;
    };
    let Ok(before_files) =
        orphans::without_recording(|| parse::parse_dir(&snap.scan_root, scope, cfg, exclude))
    else {
        return;
    };
    // Both sides reduced to a path *relative to their own scan root*, rather
    // than the snapshot's path rebuilt into the working tree's spelling. That
    // rebuild does not survive `--root .`: `display_path` strips the leading
    // `./` from the working tree's paths but leaves the root itself as `.`, so
    // the reconstruction produced `./src/emit.rs` against a set holding
    // `src/emit.rs` and matched nothing — every blind spot in a changed file
    // then read as new. Found by running this tool on its own source, which
    // reported two pre-existing `macro_rules!` bodies as "0 there before".
    let rel_to = |display: &str, base: &str| -> String {
        let rest = display.strip_prefix(base).unwrap_or(display);
        rest.trim_start_matches('/').to_string()
    };
    let prefix = parse::display_path(&snap.scan_root);
    let here = parse::display_path(root);
    let want: std::collections::HashSet<String> = files
        .iter()
        .map(|f| parse::display_path(&f.path))
        .filter(|d| in_diff(d))
        .map(|d| rel_to(&d, &here))
        .collect();
    let then = macro_scan::count_in(&before_files, |display| {
        want.contains(&rel_to(display, &prefix))
    });
    if now > then {
        out.note(&format!(
            "(note: {} of the tree's blind spots are new in the changed files since {} \
             ({} there before, {} now) — code inside them was not analyzed by any check; \
             `unruster blind-spots` lists them)",
            now - then,
            git_ref,
            then,
            now
        ));
    }
}

/// The project's fact cache, unless `--no-cache` or there is no home directory
/// to put one in. Never an error: an unusable cache degrades to recomputing,
/// which is what every version of this tool before it did.
fn open_cache(no_cache: bool, root: &std::path::Path) -> Option<cache::Cache> {
    if no_cache {
        return None;
    }
    cache::Cache::open(root)
}

/// `audit --list-checks`: the battery, one row per section.
///
/// Two questions in one listing, both of which used to be answered by reading
/// source. Which names `--only` and `--skip` take — the help text's own list
/// had drifted six names short of [`audit::CHECKS`]. And what each section is
/// actually running, which is the same string the cap note offers as "for the
/// rest": a reader who wants one section's full output should not have to
/// reconstruct the thresholds `audit` chose for it.
fn run_list_checks(out: &emit::Out) -> Result<()> {
    for check in audit::CHECKS {
        row!(
            out,
            "check" => *check,
            "command" => format!("unruster {}", audit::rerun_cmd(check)),
        );
    }
    out.summary(&format!(
        "({} check(s); `--only` / `--skip` take these names, and each command \
         reproduces that section on its own)",
        audit::CHECKS.len()
    ));
    out.finish("audit");
    Ok(())
}

fn run_cache(out: &emit::Out, root: &std::path::Path, a: &CacheArgs) -> Result<()> {
    let Some(c) = cache::Cache::open(root) else {
        out.note("note: no cache directory (set $UNRUSTER_CACHE_DIR or $HOME)");
        out.finish("cache");
        return Ok(());
    };
    if a.path {
        out.answer(&c.dir().display().to_string());
        out.finish("cache");
        return Ok(());
    }
    if a.clear {
        let (n, _) = c.size();
        c.clear()?;
        out.answer(&format!(
            "cleared {} entr(ies) from {}",
            n,
            c.dir().display()
        ));
        out.finish("cache");
        return Ok(());
    }
    let (n, bytes) = c.size();
    row!(
        out,
        "dir" => c.dir().display().to_string(),
        "entries" => n.to_string(),
        "kib" => (bytes / 1024).to_string(),
        "scheme" => facts::SCHEME.to_string(),
    );
    // A zero here means "nothing cached *for this --root*", which is not what
    // it looks like. Naming the other project caches is what turns it back into
    // an answer — see `Cache::siblings`.
    let elsewhere = if n == 0 {
        let others = c.siblings();
        if others.is_empty() {
            String::new()
        } else {
            format!(
                "; entries are per `--root`, and {} other project cache(s) hold {} file(s) \
                 — did you mean one of these? {}",
                others.len(),
                others.iter().map(|(_, n)| n).sum::<usize>(),
                others
                    .iter()
                    .take(5)
                    .map(|(slug, n)| format!("{} ({})", slug, n))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
    } else {
        String::new()
    };
    out.summary(&format!(
        "({} cached file(s), {} KiB; entries are keyed by content hash, so one is \
         never stale — only absent; `cache --clear` to drop them{})",
        n,
        bytes / 1024,
        elsewhere
    ));
    out.finish("cache");
    Ok(())
}

/// The display path `file` would have inside a scan rooted at `root`, or `None`
/// when it is outside the tree. Used to line an incoming absolute path up with
/// the relative ones the corpus stores.
fn relative_display(root: &std::path::Path, file: &str) -> Option<String> {
    let f = std::fs::canonicalize(file).ok()?;
    let r = std::fs::canonicalize(root).ok()?;
    let rel = f.strip_prefix(&r).ok()?;
    Some(parse::display_path(&root.join(rel)))
}

fn run_gate(
    out: &emit::Out,
    root: &std::path::Path,
    exclude: &[String],
    cache: Option<&cache::Cache>,
    a: &GateArgs,
    summary: bool,
) -> Result<()> {
    if a.hook {
        return run_gate_hook(root, exclude, cache, a);
    }
    let opts = gate::Opts {
        snippet: a.snippet.clone(),
        file: a.file.clone(),
        name: a.name.clone(),
        kind: a.kind.clone(),
        warnings: !a.collisions_only,
    };
    let Some(proposal) = gate::proposal_of(&opts)? else {
        // Not an error. An `Edit` replacement that is a fragment of a body
        // declares nothing, so there is nothing for this command to look up,
        // and saying so beats refusing over a parse it never needed.
        out.answer("note: nothing declared in the input — no items to check");
        out.finish("gate");
        return Ok(());
    };
    let mut corpus = corpus::Corpus::load(root, exclude, cache)?;
    if let Some(f) = &a.file {
        if let Some(rel) = relative_display(root, &f.to_string_lossy()) {
            corpus.excluding(&rel);
        }
    }
    gate::run(out, &corpus, &proposal, &opts, summary);
    out.finish("gate");
    Ok(())
}

/// The `PreToolUse` path. Every early return is a clean exit: this runs in
/// front of somebody else's edit, and a gate that fails closed on its own bugs
/// is a gate that gets switched off.
fn run_gate_hook(
    root: &std::path::Path,
    exclude: &[String],
    cache: Option<&cache::Cache>,
    _a: &GateArgs,
) -> Result<()> {
    let mode = hook::Mode::from_env();
    if mode == hook::Mode::Off {
        return Ok(());
    }
    let Some(ev) = hook::read_event() else {
        return Ok(());
    };
    // Matched here as well as in the hook's `matcher`, because the matcher is
    // user-editable configuration and this command must be correct under
    // whatever it is set to. A `Bash` event carrying a `file_path` would
    // otherwise be gated as if it were a declaration.
    if !matches!(ev.tool_name.as_str(), "Write" | "Edit" | "MultiEdit") {
        return Ok(());
    }
    // A manifest edit that adds a crate: the fleet's list is asked first.
    if ev.file_path.ends_with("Cargo.toml") {
        let lines = crate_advice::hook_lines(root, &ev.file_path, &ev.text);
        if lines.is_empty() {
            return Ok(());
        }
        let body = format!(
            "unruster gate: {} adds crate(s) the fleet's list does not name. A new crate \
             is a list change, not a repository's choice — take a listed alternative, or \
             register it in the list (FleetCptn) first. `unruster crate <name>` says the \
             same at any time:\n{}\n(Repeat the edit and it will go through; `audit` gates \
             the unlisted crate until the list names it.)",
            ev.file_path,
            lines.join("\n")
        );
        let blocking = match mode {
            hook::Mode::Block => true,
            hook::Mode::WarnOnce => !hook::seen_before(root, &lines.join("\n")),
            hook::Mode::Warn | hook::Mode::Off => false,
        };
        if blocking {
            eprintln!("{}", body);
            std::process::exit(2);
        }
        println!("{}", hook::advisory_json(&body));
        return Ok(());
    }
    if !ev.file_path.ends_with(".rs") || ev.text.trim().is_empty() {
        return Ok(());
    }
    let Some(proposal) = gate::proposal_of(&gate::Opts {
        snippet: Some(ev.text.clone()),
        file: None,
        name: None,
        kind: String::new(),
        warnings: true,
    })
    .ok()
    .flatten() else {
        return Ok(());
    };
    // unruster: ok(error-swallows/let-else-ok) 2026-12-06 — the pre-write hook must never
    // block an edit: no corpus means no answer, and the write goes ahead as it would
    // without the hook.
    let Ok(mut corpus) = corpus::Corpus::load(root, exclude, cache) else {
        return Ok(());
    };
    if let Some(rel) = relative_display(root, &ev.file_path) {
        corpus.excluding(&rel);
    }
    let lines = gate::brief(&corpus, &proposal);
    if lines.is_empty() {
        return Ok(());
    }
    // Only a *collision* — a name already taken, a body already in the tree —
    // is allowed to stop an edit. Everything softer is said and stepped past,
    // because a pre-hoc check has no waiver to offer and a gate that argues
    // with judgment calls is one an agent learns to route around.
    let colliding = lines
        .iter()
        .any(|l| l.contains("[name]") || l.contains("this exact body already exists"));
    let body = format!(
        "unruster gate: {} existing declaration(s) may already be what you are about to write \
         in {}:\n{}\n(`unruster show <name>` to read one. If this really is a new concept, \
         repeat the write and it will go through.)",
        lines.len(),
        ev.file_path,
        lines.join("\n")
    );
    let blocking = match mode {
        hook::Mode::Block => colliding,
        hook::Mode::WarnOnce => colliding && !hook::seen_before(root, &lines.join("\n")),
        hook::Mode::Warn | hook::Mode::Off => false,
    };
    if blocking {
        // Exit 2 is the tool protocol's "block, and hand stderr to the model" —
        // and the only channel that reaches the model at all on this event.
        eprintln!("{}", body);
        std::process::exit(2);
    }
    println!("{}", hook::advisory_json(&body));
    Ok(())
}

/// How far above the working directory to look for a crate.
///
/// Bounded because the failure mode of an unbounded walk is worse than the one
/// it fixes: a user in `~/` with a `Cargo.toml` three levels up would get a
/// surprise scan of a project they were not asking about. Four levels covers
/// the shapes that actually occur — `docs/`, `impl_logs/`, `target/x/y/` — and
/// the chosen root is always printed.
const CRATE_WALK_LEVELS: usize = 4;

/// The nearest ancestor of `start` holding a `Cargo.toml`, if one is within
/// [`CRATE_WALK_LEVELS`]. `start` itself is not considered: it has already been
/// scanned and found empty.
fn nearest_crate_root(start: &std::path::Path) -> Option<std::path::PathBuf> {
    let abs = std::fs::canonicalize(start).ok()?;
    let mut cur = abs.as_path();
    for _ in 0..CRATE_WALK_LEVELS {
        cur = cur.parent()?;
        if cur.join("Cargo.toml").is_file() {
            return Some(cur.to_path_buf());
        }
    }
    None
}

fn main() -> Result<()> {
    // Parsed through `ArgMatches` rather than `Cli::parse()` for one fact the
    // derive API throws away: whether `--root` was *named*. An explicit root
    // that finds nothing is a place the user chose and got wrong, and stays an
    // error; an implicit `.` that finds nothing is a working directory that
    // drifted, which is recoverable. See the walk below.
    let matches = <Cli as clap::CommandFactory>::command().get_matches();
    let cli = match <Cli as clap::FromArgMatches>::from_arg_matches(&matches) {
        Ok(c) => c,
        Err(e) => e.exit(),
    };
    let root_was_named = !matches!(
        matches.value_source("root"),
        Some(clap::parser::ValueSource::DefaultValue) | None
    );
    let format = if cli.json { Format::Json } else { cli.format };
    let mut out = emit::Out::new(format, cli.summary, cli.all_stdout, cli.context);
    out.show_fingerprints = cli.fingerprints;
    // `explain` and `playbook` read only the embedded text — skip the tree scan.
    if let Cmd::Explain(a) = &cli.cmd {
        let result = explain::run(&out, a.topic.as_deref());
        out.finish("explain");
        if let Err(e) = &result {
            if e.downcast_ref::<context::TargetNotFound>().is_some() {
                std::process::exit(2);
            }
        }
        result?;
        return Ok(());
    }
    if matches!(cli.cmd, Cmd::Playbook) {
        explain::run_playbook(&out);
        out.finish("playbook");
        return Ok(());
    }
    // `gate` and `cache` run *before* the tree scan, and that placement is the
    // feature rather than an optimisation. The gate's whole premise is that it
    // sits in front of an edit — once per `Write`, on the agent's keystroke
    // path — where `parse_dir` over a workspace is a cost nobody absorbs twice.
    // It reads the same facts from `~/.unruster_cache`, keyed by content hash,
    // and parses only the files whose exact bytes it has not seen.
    if let Cmd::Cache(a) = &cli.cmd {
        return run_cache(&out, &cli.root, a);
    }
    // Lock files, the list and cargo's registry: no Rust is read, so no scan.
    if let Cmd::Crate(a) = &cli.cmd {
        return crate_advice::run(&out, &cli.root, &cli.exclude, &a.name, a.need.as_deref());
    }
    if let Cmd::Gate(a) = &cli.cmd {
        let cache = open_cache(cli.no_cache, &cli.root);
        return run_gate(
            &out,
            &cli.root,
            &cli.exclude,
            cache.as_ref(),
            a,
            cli.summary,
        );
    }
    // Same placement, same reason: the battery's shape is a compile-time fact,
    // so answering "what does audit run, and how do I re-run one section of it"
    // must not cost a tree scan.
    if let Cmd::Audit(a) = &cli.cmd {
        if a.list_checks {
            return run_list_checks(&out);
        }
    }
    let scope_was_named = !matches!(
        matches.value_source("scope"),
        Some(clap::parser::ValueSource::DefaultValue) | None
    );
    let Cli {
        root,
        scope,
        cfg,
        exclude,
        summary,
        spans,
        changed_since,
        fail_on_findings,
        no_suppress,
        suggest_waivers,
        no_cache,
        top,
        cmd,
        ..
    } = cli;
    // A usage query nobody scoped is answered over the whole tree. See
    // `Cmd::defaults_to_scope_all`.
    let scope_defaulted_to_all = !scope_was_named && cmd.defaults_to_scope_all();
    let scope = if scope_defaulted_to_all {
        Scope::All
    } else {
        scope
    };
    // Exit-code contract: any setup error (bad glob, bad git ref, IO) is 2.
    let scan_of = |r: &std::path::Path| match parse::parse_dir(r, scope, &cfg, &exclude) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("error: {:#}", e);
            std::process::exit(2);
        }
    };
    let mut root = root;
    let mut files = scan_of(&root);
    // A cwd that drifted into a subdirectory with no `.rs` in it — `impl_logs/`,
    // `docs/`, a scratch dir a previous `cd` left behind — is not a question
    // about that directory. It is the same question about the crate it sits in,
    // and answering it costs one `Cargo.toml` lookup. Twice in one session this
    // killed a *batched* invocation: `show 'scene::LineSpec' 'tune::TUNABLE'`
    // lost both targets to a stale working directory.
    //
    // Only when `--root` was not named. A root the user chose and got wrong
    // stays an error — guessing a different one would answer a question nobody
    // asked.
    if files.is_empty() && !root_was_named {
        if let Some(crate_root) = nearest_crate_root(&root) {
            let rescanned = scan_of(&crate_root);
            if !rescanned.is_empty() {
                out.note(&format!(
                    "(note: no .rs files under `{}`; scanned {} instead — the nearest \
                     Cargo.toml above the working directory. Pass --root to choose another.)",
                    root.display(),
                    crate_root.display()
                ));
                root = crate_root;
                files = rescanned;
            }
        }
    }
    if files.is_empty() {
        // Exit 2, not 0. A scan that saw nothing is a setup error — a typo'd
        // `--root`, a wrong cwd, an over-broad `--exclude` — and reporting it
        // as a clean run is the worst possible answer: `until unruster audit;
        // do fix; done` terminates immediately and a CI gate passes
        // vacuously. This actually happened: an agent ran
        // `unruster -r <project>/src audit` from the wrong directory and got
        // "0 gating + 0 advisory across 12 checks; clean; exit 0" under a
        // warning it had no reason to read.
        eprintln!(
            "error: no .rs files found under {} (scope={:?}) — nothing was analysed, so \
             this is a setup error rather than a clean result. Check --root, the working \
             directory, --scope, and --exclude.{}",
            root.display(),
            scope,
            if root_was_named {
                ""
            } else {
                " (No Cargo.toml with .rs files under it above the working directory \
                  either, within 4 levels.)"
            }
        );
        std::process::exit(2);
    }
    // Before any check runs. The blind-spot count is a property of the tree,
    // not of the subcommand, and the only way to keep it that way is to take
    // it in one pass over everything that was parsed — see `macro_scan::survey`.
    macro_scan::survey(&files);
    let idx = index::NameIndex::build(&files);
    let sem = semantic::Semantic::build(&files);
    // Waivers are read from the same files that were scanned, so a `//
    // unruster: ok` in an excluded or out-of-scope file has no effect.
    let is_waivers_cmd = matches!(cmd, Cmd::Waivers(_));
    // Except for the ledger itself: a crate that became test support (a
    // `role = "test-support"` declaration, a dev-only edge) leaves behind the
    // waivers written while it was production. The gate no longer scans it,
    // so they earn nothing, and `waivers --orphaned` has to be able to say so
    // and clear them (FIELD_REPORTS 2026-12-09 #84).
    let test_crate_files = if is_waivers_cmd && scope == parse::Scope::Production {
        parse::excluded_test_crate_files()
    } else {
        Vec::new()
    };
    // And the files no `mod` line reaches: a `dead-code` `file` row's waiver
    // can only sit in the file it is about (FIELD_REPORTS 2026-12-18 #119).
    let orphan_files: Vec<std::path::PathBuf> =
        orphans::found().into_iter().map(|(_, p)| p).collect();
    let mut suppressions = if no_suppress {
        suppress::Suppressions::default()
    } else {
        suppress::scan_paths(
            files
                .iter()
                .map(|f| f.path.as_path())
                .chain(test_crate_files.iter().map(|p| p.as_path()))
                .chain(orphan_files.iter().map(|p| p.as_path())),
        )
    };
    // The waivers in `unruster.kdl`, which cover `crate-versions` rows: those
    // sit in `Cargo.lock` files, where no comment survives cargo. The file is
    // the repository's when the run starts in a crate folder below it.
    let config_dir = crate_versions::config_dir_for(&root);
    if !no_suppress {
        suppressions.scan_config(&config_dir.join(crate_versions::CONFIG_FILE));
    }
    let traits = traits_of(&cmd);
    let changed = match changed_since.as_deref() {
        Some(r) => match context::changed_set(r, &root) {
            Ok(set) => Some(set),
            Err(e) => {
                eprintln!("error: {:#}", e);
                std::process::exit(2);
            }
        },
        None => None,
    };
    // An empty changed set is an empty *scope*, not a clean tree, and the two
    // read identically without this line: on a committed tree with two real
    // gating findings, `audit --changed-since HEAD --findings-only` reports
    // "0 gating + 0 advisory … clean … exit 0". An agent that saw exactly that
    // wrote "It's odd that the second run reports zero" and spent two further
    // commands establishing that nothing had changed.
    //
    // Note, not exit 2. The [`nearest_crate_root`] doctrine says a vacuous pass
    // is the worst answer, and it applies — but `audit --changed-since` on a
    // no-op commit is a *legitimate* CI shape, and failing it would break
    // pipelines that are doing nothing wrong. The disclosure is the part that
    // costs nobody anything.
    if let Some(set) = &changed {
        if set.files.is_empty() {
            out.note(&format!(
                "(note: 0 files changed vs {}, so nothing was scanned — this is an empty \
                 scope, not a clean result.)",
                changed_since.as_deref().unwrap_or("the ref")
            ));
        } else if let Some(git_ref) = changed_since.as_deref() {
            report_new_blind_spots(&out, git_ref, &root, scope, &cfg, &exclude, &files, set);
        }
    }
    let cache = open_cache(no_cache, &root);
    // Derived here even for the single-check commands, so that an ordinary
    // `unruster audit` leaves the fact cache warm and the next `gate` — the one
    // running in front of an edit — pays for nothing but a read and a hash.
    let corp = if traits.needs_corpus {
        corpus::Corpus::from_files(&files, cache.as_ref())
    } else {
        corpus::Corpus::default()
    };
    let ctx = AnalysisCtx {
        files: &files,
        idx: &idx,
        sem: &sem,
        corpus: &corp,
        summary,
        spans,
        changed,
        out: &out,
        suppressions: &suppressions,
        // `audit` always generates the waiver lines: its gating digest prints
        // them under the rows a reader is deciding about, which is where a
        // hand-written `ok(metrics)` came from when nothing offered the exact
        // spelling. Inline under every section only when asked.
        suggest_waivers: suggest_waivers || matches!(cmd, Cmd::Audit(_)),
        suggest_waivers_named: suggest_waivers,
        tree: crate_versions::Tree::new(&root, &config_dir, &exclude, scope),
    };
    // Silence here is worse than absence: an agent that runs
    // `--suggest-waivers` on an unsupported check gets no line, no error, and
    // no way to tell whether the check has no findings or no waiver support.
    // On a real codebase that dead end sent someone off to invent a parallel
    // `// NOTE (unruster … false positive)` convention this tool cannot read.
    if suggest_waivers && !traits.waiver_aware {
        out.note(&format!(
            "note: `{}` does not support waivers, so --suggest-waivers has nothing to \
             offer here. Checks that do: {}",
            cmd_name(&cmd),
            WAIVER_AWARE_NAMES.join(", ")
        ));
    }
    let fail_on_findings = fail_on_findings || cmd.implies_fail_on_findings();
    let command_name = cmd_name(&cmd);
    out.set_check(command_name);
    // Single-command runs never open a section, so the budget set here covers
    // the whole run. `audit` re-sets it per section from its own defaults.
    // `Some(0)` is "no cap", not "cap at zero" — see the flag's own help.
    out.set_row_budget(top.filter(|n| *n > 0));
    // Read before `dispatch` consumes the command: the blind-spot line asks
    // whether the dark macro bodies name what this run was asked about.
    let target_names = query_targets(&cmd);
    let result = dispatch(cmd, &ctx, &files, &root, scope, &cfg, &exclude, top);
    if let Some(note) = out.cap_note() {
        out.row_note(&note);
    }
    report_scope_gap(&out, scope, traits);
    if scope_defaulted_to_all {
        report_scope_default(&out, traits);
    }
    // Waiver hygiene is advice about waivers, so it goes to the commands that
    // read waivers. It used to print on every invocation of everything: on a
    // `show` whose answer is 49 bytes the preamble was 558 — eleven times the
    // output, on every call, about a subsystem the command does not touch. An
    // agent making fifteen navigation calls paid for it fifteen times.
    //
    // After the command, with the other run-level notes: now that notes ride
    // stdout, one printed before the rows would sit above `audit`'s digest,
    // and the digest is line one.
    if traits.waiver_aware {
        report_waiver_hygiene(&out, &suppressions, is_waivers_cmd);
    }
    if traits.analyses_code {
        report_root_gap(&out, &root, &exclude);
        report_unanchored_file(&out, &root);
        report_blind_spots(&out, target_names.as_deref(), &idx);
    }
    // The exit code, said out loud, from the one place that knows the run is
    // about to use it.
    //
    // 2 is also the code for a broken run — a bad flag, an unreadable file —
    // and the two are indistinguishable to a caller reading `$?`. In a shell
    // line of several invocations the last one's status becomes the whole
    // command's, so a session that asked for one good name and one stale one
    // saw its only `unruster` call reported as failed, with the near-name list
    // sitting unread above it, and went back to `grep`. The suggestions are
    // the answer; the code is not a crash.
    //
    // Here rather than in `unknown_target`, because twenty-one sites build a
    // `TargetNotFound` and only some of them route through that one. Before
    // `finish`, because `finish` serializes the JSON document this line
    // belongs inside.
    if result
        .as_ref()
        .err()
        .is_some_and(|e| e.downcast_ref::<context::TargetNotFound>().is_some())
    {
        out.answer(
            "(this run exits 2 because the target did not resolve — the scan itself \
             succeeded. The lines above are the answer.)",
        );
    }
    out.finish(command_name);
    let findings = match result {
        Ok(n) => n,
        // Exit-code contract: 0 = clean, 1 = findings (with --fail-on-findings
        // or `audit`), 2 = any error. TargetNotFound already printed its
        // warning; other errors print here.
        Err(e) => {
            if e.downcast_ref::<context::TargetNotFound>().is_none() {
                eprintln!("error: {:#}", e);
            }
            std::process::exit(2);
        }
    };
    // `audit` is the agent-loop entry point: findings always fail it.
    if fail_on_findings && findings > 0 {
        std::process::exit(1);
    }
    Ok(())
}
