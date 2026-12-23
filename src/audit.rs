//! `audit` — the one-shot ranked sweep: runs the full check battery as
//! severity-ordered sections and exits 1 on gating findings. Designed as the
//! entry point of an agent loop:
//!
//! ```text
//! until unruster audit; do <fix top finding>; done
//! ```
//!
//! Sections reuse each command's own scanner and row format, so drilling down
//! with the dedicated command shows identical rows. Severity is a static
//! ranking of the check, not of the individual row — the tool finds
//! candidates; the reader (or agent) judges each one.
//!
//! Ordering note: each section's rows are produced by a *closure*, not by an
//! eagerly-evaluated argument. That is load-bearing. When the count was passed
//! by value, Rust evaluated the check — printing all of its rows — before the
//! function that printed the header ran, so every `## [high] …` header landed
//! *after* the rows it was supposed to introduce, and readers had to slice the
//! output by line number to tell the sections apart.

use crate::builder_drift;
use crate::casts::CastClass;
use crate::clones;
use crate::config_drift;
use crate::context::{AnalysisCtx, Counts};
use crate::divergence;
use crate::emit::{row, site};
use crate::metrics::SortKey;
use crate::parse::ParsedFile;
use crate::{
    arith_drift, casts, concepts, conversion_pairs, crate_versions, dead_code, doc_drift,
    error_swallows, metrics, near_clones, panics, parallel_matches, pass_through, pool_tx,
    shutdown, stringly, uuid_not_v7, validation, vocabulary,
};

/// Cyclomatic-complexity threshold above which a fn counts as an audit
/// finding (matches the playbook's god-fn guidance).
const CYCLO_THRESHOLD: usize = 15;

/// Parameter count above which a fn counts as an audit finding.
///
/// Clippy's own `too_many_arguments` default, and it is here because the
/// standard `near-clones` fix trades duplication for parameter count.
/// Parameterising two near-clones into one `draw_two_point_symbol` pushed it
/// from 7 arguments to 8 and tripped that very lint — a consequence `audit`
/// could not see, since its `metrics` section gates on `cyclo` alone. Advisory:
/// this is the cost side of a trade the reader is making on purpose, not a
/// defect.
const PARAMS_THRESHOLD: usize = 7;

/// Row cap for the two checks that get inline source context. Bounds the
/// output: at most this many rows × (2·[`CONTEXT_LINES`] + 1) snippet lines.
const CONTEXTED_TOP: usize = 20;

/// Rows of the metrics ranking shown when `--top` is not given.
const DEFAULT_METRICS_TOP: usize = 20;

/// Rows shown for the two ranked, high-volume checks when `--top` is not given.
///
/// Matches `divergence`'s cap rather than the tighter 20 the low-volume
/// sections use: these two rank their own rows, so the cut is at a score
/// boundary and not an arbitrary one, and 40 still fits in a screenful of
/// scrollback. `--top` overrides it; the count in the summary line, the waiver
/// hits and the `--since` baseline are all taken before the cap applies.
const ERROR_SWALLOWS_TOP: usize = 40;

/// Source lines shown around each row of the low-volume checks. On the runs
/// this battery was tuned against, `stringly` returned 4 rows and
/// `conversion-pairs` returned 1 — and every one of them was opened in an
/// editor immediately afterwards. Showing the line inline removes that step.
const CONTEXT_LINES: usize = 2;

/// Divergence score below which pairs are dropped from the audit section.
/// Tuned so the section stays short enough to read in full — the point of
/// putting it first is that its rows are worth reading in full.
///
/// Re-tuned after the overlap term was corrected to a real set intersection:
/// on a 170-enum tree the distribution went 0.35 → 79 pairs, 0.40 → 41,
/// 0.45 → 16. The knee is at 0.45, and the dedicated command (default 0.25)
/// is where someone goes for the long tail.
pub const DIVERGENCE_MIN_SCORE: f64 = 0.45;

/// Whether a section's findings gate the exit code. Deterministic defect
/// classes gate; candidate classes that need per-site judgment (stringly, god
/// fns, …) are advisory unless `--strict` — otherwise an `until unruster audit`
/// loop could never converge on a healthy codebase whose domain legitimately
/// triggers candidates.
///
/// The third state exists because "does this check gate?" was the wrong
/// question for the two highest-volume ones. On a twelve-crate workspace the
/// five gating checks all returned zero while `error-swallows` returned 89 rows
/// containing a permanent loss of Stripe payment confirmations — so `audit`
/// printed `0 gating + 128 advisory … clean, exit 0` and the advertised
/// `until unruster audit; do <fix>; done` loop would have terminated on
/// iteration one, on a codebase with a live money bug in it.
///
/// Making the whole check gate was not the fix either: most of those 89 rows
/// were correct by design, and a gate nobody can clear is a gate nobody runs.
/// `Tiered` gates on the check's own ranking instead, so the gate is the rows
/// where something external happened and nobody checked whether it worked.
#[derive(Clone, Copy, PartialEq)]
enum Gate {
    /// Every row gates.
    Gating,
    /// No row gates (unless `--strict`).
    Advisory,
    /// The check ranks its own rows; the ones above its threshold gate.
    Tiered,
}

/// Every check in the battery, in the order it runs. The names `--only` and
/// `--skip` accept, and the names that appear as `"check"` in `--json`.
pub const CHECKS: &[&str] = &[
    "divergence",
    "divergence-handling",
    "enum-coverage",
    "dead-code",
    "conversion-pairs",
    "uuid-not-v7",
    "crate-versions",
    "error-swallows",
    "panics",
    "shutdown",
    "pool-in-transaction",
    "clones",
    "near-clones",
    "concepts",
    "vocabulary",
    "doc-drift",
    "validation-drift",
    "config-drift",
    "builder-drift",
    "arith-drift",
    "casts",
    "stringly",
    "metrics",
    // The same check, ranked the other way. Named separately so `--only` /
    // `--skip` can address the two sections independently — they answer
    // different questions and a reader who wants the complexity ranking rarely
    // wants the argument-count one in the same breath.
    "metrics-params",
    "pass-through",
];

/// The standalone command that reproduces one section of the battery, without
/// the leading `unruster`.
///
/// **A section's check name is not a command line.** It is a fingerprint
/// identity, and two of them (`divergence-handling`, `metrics-params`) name no
/// subcommand at all — `unruster metrics-params --top 0`, printed by the cap
/// note under the params ranking, answered `unrecognized subcommand`. Worse
/// than the outright miss were the near-misses: eleven sections run their check
/// with a threshold the standalone default does not share, so `unruster
/// metrics --top 0` offered as the tail of *fns with cyclo >= 15* ranks by LOC
/// with no threshold and disagrees from its third row down.
///
/// Every argument here is interpolated from the constant the section itself
/// passes, so a threshold that moves cannot leave the hint behind. What is
/// deliberately *not* carried across is the caller's own environment —
/// `--root`, `--scope`, `--changed-since`, `--exclude`, `--cfg`: those narrow
/// every section alike and belong to the invocation, not to this one section's
/// question. `self_check` asserts that each of these parses.
pub fn rerun_cmd(check: &str) -> String {
    match check {
        "divergence" => format!("divergence --min-score {}", DIVERGENCE_MIN_SCORE),
        "divergence-handling" => format!(
            "divergence --handling --min-care-gap {}",
            HANDLING_MIN_CARE_GAP
        ),
        // `coverage_opts()`, spelled out: the sweep, its variant floor, the
        // one-short window, and the trait-routed catch-alls it hides.
        "enum-coverage" => {
            let o = coverage_opts();
            format!(
                "enum-coverage --all --min-variants {} --max-missing {}{}",
                o.min_variants,
                o.max_missing.unwrap_or(0),
                if o.hide_trait_routed {
                    " --hide-trait-routed"
                } else {
                    ""
                }
            )
        }
        // `swallow_opts()` / `panic_opts()`: `audit` hides the idiomatic
        // families the dedicated commands show by default.
        "error-swallows" => {
            let o = swallow_opts();
            let mut c = String::from("error-swallows");
            if !o.include_infallible {
                c.push_str(" --hide-infallible");
            }
            if !o.include_logged {
                c.push_str(" --hide-logged");
            }
            if o.include_unwrap_or {
                c.push_str(" --include-unwrap-or");
            }
            c
        }
        "panics" => {
            let mut c = String::from("panics");
            if !panic_opts().include_idiomatic {
                c.push_str(" --hide-idiomatic");
            }
            c
        }
        "validation-drift" => format!(
            "validation-drift --min-score {}",
            VALIDATION_DRIFT_MIN_SCORE
        ),
        "config-drift" => format!("config-drift --min-score {}", CONFIG_DRIFT_MIN_SCORE),
        "builder-drift" => format!("builder-drift --min-score {}", BUILDER_DRIFT_MIN_SCORE),
        "arith-drift" => format!("arith-drift --min-score {}", ARITH_DRIFT_MIN_SCORE),
        "shutdown" => format!("shutdown --min-score {}", shutdown::AUDIT_MIN_SCORE),
        "casts" => format!(
            "casts --class {}",
            CAST_CLASSES
                .iter()
                // clap's own kebab-casing, so the filter list and the parser
                // that will read it back cannot spell a class differently.
                .filter_map(|c| {
                    <CastClass as clap::ValueEnum>::to_possible_value(c)
                        .map(|v| v.get_name().to_string())
                })
                .collect::<Vec<_>>()
                .join(",")
        ),
        "metrics" => format!("metrics --sort cyclo --threshold {}", CYCLO_THRESHOLD),
        "metrics-params" => format!("metrics --sort params --threshold {}", PARAMS_THRESHOLD),
        // The rest run their check on its own defaults, so the bare command is
        // exact. Listed by omission rather than by name: a new section that
        // forgets to appear here gets the honest bare form, and `self_check`
        // fails it only if the name is not a subcommand.
        other => other.to_string(),
    }
}

/// The score at which a `Tiered` check's rows start gating.
///
/// The one place the mapping from a section's check name to its own
/// `GATING_SCORE` is written down. Each check owns its constant; this says
/// which section is asking. An unlisted name is treated as gating nothing,
/// which is the safe direction for a *cap* — it can only show more rows.
fn tier_floor(check: &str) -> f64 {
    match check {
        "error-swallows" => crate::error_swallows::GATING_SCORE,
        "panics" => crate::panics::GATING_SCORE,
        "shutdown" => crate::shutdown::GATING_SCORE,
        "pool-in-transaction" => crate::pool_tx::GATING_SCORE,
        "clones" => crate::clones::GATING_SCORE,
        "near-clones" => crate::near_clones::GATING_SCORE,
        "concepts" => crate::concepts::GATING_SCORE,
        "doc-drift" => crate::doc_drift::GATING_SCORE,
        "validation-drift" => crate::validation::GATING_SCORE,
        "crate-versions" => crate::crate_versions::GATING_SCORE,
        // `vocabulary` gates on a status rather than a score, and its rows
        // carry no `score` cell for the floor to read.
        _ => f64::INFINITY,
    }
}

/// Which checks this run should execute.
///
/// The battery had no selector at all, so the one recommendation to come out of
/// a 200-defect evaluation — "read `audit` with `error-swallows` left out, and
/// the checks that actually named defects fit on a screen" — could not be
/// typed. `--top` already bounded rows per section; nothing bounded sections.
#[derive(Clone, Default)]
pub struct Selection {
    /// `None` = every check. `Some` = exactly these.
    only: Option<Vec<String>>,
    skip: Vec<String>,
}

impl Selection {
    /// Validate against [`CHECKS`] and build. An unknown name is an error
    /// rather than a silent no-op: `--skip error_swallows` that quietly skips
    /// nothing reads as a check that found nothing.
    pub fn new(only: &[String], skip: &[String]) -> anyhow::Result<Self> {
        let check = |names: &[String], flag: &str| -> anyhow::Result<()> {
            for n in names {
                if !CHECKS.contains(&n.as_str()) {
                    anyhow::bail!(
                        "unknown check `{}` for --{}. Known checks: {}",
                        n,
                        flag,
                        CHECKS.join(", ")
                    );
                }
            }
            Ok(())
        };
        check(only, "only")?;
        check(skip, "skip")?;
        let sel = Selection {
            only: (!only.is_empty()).then(|| only.to_vec()),
            skip: skip.to_vec(),
        };
        if CHECKS.iter().all(|c| !sel.wants(c)) {
            anyhow::bail!("--only / --skip selected no checks at all; nothing would run");
        }
        Ok(sel)
    }

    pub fn wants(&self, check: &str) -> bool {
        if self.skip.iter().any(|s| s == check) {
            return false;
        }
        match &self.only {
            Some(only) => only.iter().any(|o| o == check),
            None => true,
        }
    }

    fn is_full(&self) -> bool {
        self.only.is_none() && self.skip.is_empty()
    }

    /// The checks this selection turns off, for the summary line. A report
    /// missing five of fifteen sections has to say which five, or it reads as a
    /// battery that shrank.
    fn omitted(&self) -> Vec<&'static str> {
        CHECKS.iter().filter(|c| !self.wants(c)).copied().collect()
    }
}

/// The battery's per-check configuration, defined once.
///
/// `waivers` must run the identical set to count waiver hits — if the two drift,
/// orphan detection starts answering a different question than the gating loop
/// asks, which is exactly the defect these helpers exist to prevent.
// unruster: ok(config-drift/CoverageOpts) 2026-08-12 — these are the two
// presets by construction: the gating configuration and the `--strict`
// permissive one. Differing is what they are for, and `config-drift`'s own doc
// names "two presets" as the deliberate case it cannot tell from a defect.
pub fn coverage_opts() -> parallel_matches::CoverageOpts {
    parallel_matches::CoverageOpts {
        // A row the check itself labels "likely false positive" must not gate
        // the agent loop. `_ => scrutinee.method()` is structurally safe: a new
        // variant has to implement the method. The dedicated command still
        // shows them.
        hide_trait_routed: true,
        // A 1-of-2 `matches!` is an if/else, not partial dispatch.
        min_variants: 3,
        // Sites one variant short of exhaustive are the "forgot one" shape;
        // wider gaps are usually two different jobs. The full list stays
        // available from the dedicated command.
        max_missing: Some(1),
        ..Default::default()
    }
}

// unruster: ok(config-drift/SwallowOpts) 2026-08-11 — the two configurations
// are the point. `BatteryConfig` exists precisely so the gating pass and the
// permissive one sit side by side and can be diffed by eye; they differed
// silently as two hand-written call sequences before that.
pub fn swallow_opts() -> error_swallows::SwallowOpts {
    error_swallows::SwallowOpts {
        include_unwrap_or: false,
        // Infallible `write!` into a String and fallbacks that already log are
        // the two families that dominated this check's output while producing
        // no defects.
        include_infallible: false,
        include_logged: false,
        min_score: 0.0,
    }
}

// unruster: ok(config-drift/PanicOpts) 2026-08-11 — same as its `SwallowOpts`
// sibling above: `audit` reads for defects and hides the idiomatic families,
// the permissive pass reports everything so `waivers` can tell "earns nothing
// here" from "earns nothing anywhere".
pub fn panic_opts() -> panics::PanicOpts {
    panics::PanicOpts {
        // `Mutex::lock().unwrap()` and friends: the panic is the documented
        // response to a poisoned lock, and on the tree this was calibrated
        // against they were the single largest family.
        include_idiomatic: false,
        min_score: 0.0,
    }
}

pub const CAST_CLASSES: &[CastClass] = &[
    CastClass::NarrowInt,
    CastClass::SignedFlip,
    CastClass::FloatInt,
    CastClass::NarrowFloat,
    CastClass::Ptr,
    // `usize-cross` deliberately absent: on a 64-bit target it is dominated by
    // lossless `u32 as usize` widening, now classified as `usize-widen` and
    // reachable on demand.
];

/// How the battery is configured for one pass.
///
/// Two passes exist — `audit`'s own, and the wide-open one `waivers` uses to
/// tell "earns nothing here" from "earns nothing anywhere" — and last release
/// they were two hand-written call sequences that silently drifted apart, which
/// is how orphan detection ended up disagreeing with the audit line. Making the
/// difference a *value* rather than duplicated code means the two configs sit
/// side by side and can be diffed by eye.
#[derive(Clone, Copy)]
pub struct BatteryConfig {
    pub divergence_min_score: f64,
    pub handling_min_care_gap: u8,
    pub coverage: parallel_matches::CoverageOpts,
    pub swallows: error_swallows::SwallowOpts,
    pub panics: panics::PanicOpts,
    pub arith_min_score: f64,
    /// Empty = every class (the permissive pass).
    pub cast_classes: &'static [CastClass],
    pub include_unsafe_ptr: bool,
}

impl BatteryConfig {
    /// Exactly what `audit` gates on.
    pub fn gating() -> Self {
        BatteryConfig {
            divergence_min_score: DIVERGENCE_MIN_SCORE,
            handling_min_care_gap: HANDLING_MIN_CARE_GAP,
            coverage: coverage_opts(),
            swallows: swallow_opts(),
            panics: panic_opts(),
            arith_min_score: ARITH_DRIFT_MIN_SCORE,
            cast_classes: CAST_CLASSES,
            include_unsafe_ptr: false,
        }
    }

    /// Every threshold opened up: reports rows `audit` deliberately filters.
    pub fn permissive() -> Self {
        BatteryConfig {
            divergence_min_score: 0.0,
            handling_min_care_gap: 1,
            coverage: parallel_matches::CoverageOpts {
                compact: true,
                ..Default::default()
            },
            swallows: error_swallows::SwallowOpts {
                include_unwrap_or: true,
                include_infallible: true,
                include_logged: true,
                min_score: 0.0,
            },
            panics: panics::PanicOpts {
                include_idiomatic: true,
                min_score: 0.0,
            },
            arith_min_score: 0.0,
            cast_classes: &[],
            include_unsafe_ptr: true,
        }
    }
}

/// Run the whole battery discarding every result, for its side effect on
/// waiver hit counts. `ctx.out` must already be a silent sink.
///
/// Results are dropped on purpose: a check that fails to run contributes no
/// hits, which is the correct outcome, and there is no caller to report to.
// unruster: ok(error-swallows/let-_) 2026-08-06 — the battery runs purely for
// its effect on waiver hit counts; a check that fails contributes no hits,
// which is the correct outcome, and there is no caller to report to.
pub fn run_silent_battery(
    ctx: &AnalysisCtx,
    dead_call_source: &[ParsedFile],
    cfg: BatteryConfig,
    sel: &Selection,
) {
    // `--top` is enforced in the emitter, after fingerprint recording, so it
    // cannot affect hit counts or baselines however this battery is invoked.
    //
    // `sel` is honoured here as well as in `run`. It has to be: this is the
    // baseline half of `--since`, and a baseline that ran a check the current
    // run skipped reports every one of that check's findings as `gone`.
    let checks: [(&str, &dyn Fn() -> anyhow::Result<usize>); 25] = [
        ("divergence", &|| {
            divergence::run(ctx, None, cfg.divergence_min_score)
        }),
        ("divergence-handling", &|| {
            divergence::run_handling(ctx, cfg.handling_min_care_gap)
        }),
        ("enum-coverage", &|| {
            parallel_matches::run_enum_coverage(ctx, None, cfg.coverage)
        }),
        ("dead-code", &|| {
            dead_code::run(ctx, dead_call_source, None, false, false)
        }),
        ("conversion-pairs", &|| conversion_pairs::run(ctx)),
        ("uuid-not-v7", &|| uuid_not_v7::run(ctx)),
        ("crate-versions", &|| crate_versions::run(ctx)),
        ("clones", &|| clones::run(ctx, clones::DEFAULT_MIN_TOKENS)),
        ("near-clones", &|| {
            near_clones::run(
                ctx,
                ctx.corpus,
                &near_clones::Opts {
                    min_tokens: near_clones::DEFAULT_MIN_TOKENS,
                    max_diff: near_clones::DEFAULT_MAX_DIFF,
                    min_score: 0.0,
                },
            )
        }),
        ("concepts", &|| {
            concepts::run(
                ctx,
                ctx.corpus,
                &concepts::Opts {
                    kind: None,
                    min_score: concepts::DEFAULT_MIN_SCORE,
                },
            )
        }),
        ("vocabulary", &|| {
            vocabulary::run(
                ctx,
                ctx.corpus,
                &vocabulary::Opts {
                    all: false,
                    coverage: false,
                },
            )
        }),
        ("doc-drift", &|| {
            doc_drift::run(
                ctx,
                &doc_drift::Opts {
                    names: false,
                    min_score: 0.0,
                },
            )
        }),
        ("validation-drift", &|| {
            validation::run_drift(ctx, VALIDATION_DRIFT_MIN_SCORE)
        }),
        ("error-swallows", &|| error_swallows::run(ctx, cfg.swallows)),
        ("panics", &|| panics::run(ctx, cfg.panics)),
        ("shutdown", &|| {
            shutdown::run(ctx, shutdown::AUDIT_MIN_SCORE)
        }),
        ("pool-in-transaction", &|| pool_tx::run(ctx, 0.0)),
        ("casts", &|| {
            casts::run(ctx, cfg.cast_classes, None, false, cfg.include_unsafe_ptr)
        }),
        ("config-drift", &|| {
            config_drift::run(ctx, None, CONFIG_DRIFT_MIN_SCORE)
        }),
        ("builder-drift", &|| {
            builder_drift::run(ctx, None, BUILDER_DRIFT_MIN_SCORE)
        }),
        ("arith-drift", &|| {
            arith_drift::run(ctx, cfg.arith_min_score)
        }),
        // The advisory three too. They consult no waivers, so they add nothing
        // to hit counting — but a *baseline* comparison that omitted them would
        // report every stringly and metrics row as new on the first run.
        ("stringly", &|| stringly::run(ctx, false, false, None)),
        ("metrics", &|| {
            metrics::run(
                ctx,
                SortKey::Cyclo,
                Some(CYCLO_THRESHOLD),
                true,
                crate::context::GroupBy::Fn,
                None,
            )
        }),
        // Missing from this list while `audit` showed it, so every
        // `--since`/`--fail-on-new` run reported each params row as new.
        ("metrics-params", &|| {
            metrics::run(
                ctx,
                SortKey::Params,
                Some(PARAMS_THRESHOLD),
                true,
                crate::context::GroupBy::Fn,
                None,
            )
        }),
        ("pass-through", &|| pass_through::run(ctx, 1)),
    ];
    for (name, check) in checks {
        if !sel.wants(name) {
            continue;
        }
        let prev = ctx.out.set_check(name);
        let _ = check();
        ctx.out.set_check(&prev);
    }
}

/// Drift score below which rows are dropped from the audit section. The two
/// genuine finds on this codebase scored 0.18 and 0.23; ordinary two-preset
/// structs land under 0.10.
pub const CONFIG_DRIFT_MIN_SCORE: f64 = 0.12;

/// One missing call between two chains scores 0.85 in one function and 0.48
/// across two — both worth reading. Two spellings of the same helper
/// (`context` vs `with_context`) land near 0.28, which is the noise this cut
/// is placed to exclude.
pub const BUILDER_DRIFT_MIN_SCORE: f64 = 0.4;

/// Validation-drift score below which rows are dropped from the audit section.
/// One unchecked sibling among two checked ones scores 0.62; a one-to-one split
/// lands at 0.47, which is the noise this cut excludes.
pub const VALIDATION_DRIFT_MIN_SCORE: f64 = 0.55;

/// Minimum care distance for the `--handling` axis.
pub const HANDLING_MIN_CARE_GAP: u8 = 2;

/// Arithmetic-drift score below which rows are dropped from the audit section.
/// One raw operator among three saturating siblings scores 0.75; an even split
/// (one of two) scores 0.5 and is usually two different jobs in one scope.
pub const ARITH_DRIFT_MIN_SCORE: f64 = 0.6;

pub fn run(
    ctx: &AnalysisCtx,
    dead_call_source: &[ParsedFile],
    opts: &Opts,
) -> anyhow::Result<usize> {
    let Opts {
        top,
        strict,
        full,
        suggest_inline,
        sel,
        gate_deferred,
        gating_only,
        gate_pre_existing,
        metrics_since,
    } = *opts;
    // Under `--summary` the battery still runs *dense*.
    //
    // `Out` already records a gating row before it declines to render one, so
    // the digest and the closing line can name every gate whatever the output
    // shape — but each check guards its own row loop with `if !ctx.summary`,
    // so under `--summary` no row was ever offered and `gating_rows` came back
    // empty. The closing line then said "(0 in changed lines, 0 pre-existing in
    // changed files)" beside a gating count of two, and once the exit code was
    // derived from that split, `audit --changed-since HEAD --summary` and
    // `audit --changed-since HEAD` disagreed about whether the run passed.
    //
    // Flipping the flag for the battery alone costs nothing: `Out` is still
    // `summary_only`, so the rows it is now offered are recorded and dropped.
    // The reader's own `--summary`, kept because the rebind below hides it:
    // the battery runs dense, but the *rendering* is still summary-only.
    let summary_mode = ctx.summary;
    let dense;
    let ctx = if ctx.summary {
        dense = AnalysisCtx {
            files: ctx.files,
            idx: ctx.idx,
            sem: ctx.sem,
            corpus: ctx.corpus,
            summary: false,
            spans: ctx.spans,
            changed: ctx.changed.clone(),
            out: ctx.out,
            suppressions: ctx.suppressions,
            suggest_waivers: ctx.suggest_waivers,
            suggest_waivers_named: ctx.suggest_waivers_named,
            tree: ctx.tree,
        };
        &dense
    } else {
        ctx
    };
    // Clean sections are dropped unless `--full` asked for them: on a healthy
    // tree they were two thirds of the report.
    let findings_only = !full;
    // This battery's closing line is a verdict, not a count, so it goes where
    // a pipe can reach it. See `Out::summary_stdout`.
    let prev_summary_stream = ctx.out.set_summary_stdout(true);
    let mut gating = 0usize;
    let mut advisory = 0usize;
    let mut checks = 0usize;
    let mut skipped_clean = 0usize;
    // Everything from here to the summary is held, so the gating digest —
    // which is only complete once the last section has run — can be printed
    // *first*. A reader who pipes to `head` sees the rows that gate; one who
    // pipes to `tail` sees the summary that names them. Eight reruns of one
    // battery, each with a different `grep`/`awk` slice, were spent finding a
    // single gating row that sat at line 6 of a 353-line digest.
    let held = !ctx.out.is_silent() && !summary_mode && ctx.out.format != crate::emit::Format::Json;
    if held {
        ctx.out.start_buffering();
    }
    // Before any section, so it survives the `head` it is warning about. Every
    // session's first `audit` was piped and cut; one of them cost three
    // recovery commands (`| head -200`, then `cat` the tool-results file, then
    // `sed -n '199,500p'`). The same mechanism that fixed `show` — say how much
    // is coming, *before* it comes. Emitted into the held buffer, so it lands
    // right under the digest rather than above it: the digest is line one.
    if !summary_mode {
        ctx.out.note(&format!(
            "(note: {} check(s){}; gating rows lead under `## gating`, are marked `!` in \
             their sections, and are never capped. Advisory rows are capped at {} per \
             section{} — `--full` prints everything, `--top 0` lifts the caps.)",
            CHECKS.len(),
            if findings_only {
                ", clean ones dropped"
            } else {
                ""
            },
            ADVISORY_TOP,
            match top {
                Some(0) => " (uncapped by --top 0)".to_string(),
                Some(n) => format!(", --top {} here", n),
                None => String::new(),
            }
        ));
    }
    ctx.out.set_mark_gating(true);
    let prev_hints = ctx.out.set_hints_inline(suggest_inline);
    install_change_classifier(ctx);
    // Each check's own summary line belongs with its rows, on one stream.
    // Splitting them cost a full round-trip of "re-run with 2> redirected"
    // every time someone read this output for the first time.
    let prev_inline = ctx.out.set_summary_inline(true);

    // `count` is a closure so the header prints first. See the module note.
    //
    // It returns [`Counts`] rather than a bare total because two checks are
    // ranked and gate only on their top tier: every row still prints, but a
    // `.map_err(|_|)` on a base64 decode must not hold the loop open next to a
    // discarded `DELETE`. For every other check the two numbers are equal.
    // `cap` is this section's default row budget, used when the caller gave no
    // `--top`. Sections that can run long carry one so the battery stays
    // readable in full; the rest are uncapped. `--top` overrides every one of
    // them, and the emitter enforces it after fingerprint recording, so no cap
    // can affect a count, a waiver hit, or a `--since` baseline.
    // The row cap must never hide a gating row. `--findings-only` is sold as a
    // complete digest of what gates, and every session's first `audit` was
    // piped to `head` and cut — three recovery commands in one of them — so a
    // cap that can silently drop the rows the exit code is about is the same
    // defect one layer in. Rows arrive score-sorted, so this only fires when a
    // section's gating tier is longer than its default cap.
    let floor_of = |gate: Gate, check: &str| -> Option<f64> {
        if strict {
            return Some(f64::NEG_INFINITY);
        }
        match gate {
            // Every row gates: none of them may be dropped.
            Gate::Gating => Some(f64::NEG_INFINITY),
            // No row gates: the cap is the whole story.
            Gate::Advisory => None,
            Gate::Tiered => Some(tier_floor(check)),
        }
    };
    // Whether a section has already said why it names its own command.
    let explained_rerun = std::cell::Cell::new(false);
    let mut section = |title: &str,
                       check: &str,
                       gate: Gate,
                       cap: Option<usize>,
                       count: &mut dyn FnMut() -> anyhow::Result<Counts>|
     -> anyhow::Result<()> {
        // `--only` / `--skip`: the check does not run at all, so it costs
        // nothing and contributes nothing. The closing line names every check
        // left out, so a shortened report cannot be misread as a clean one.
        if !sel.wants(check) {
            return Ok(());
        }
        // The check name is part of every fingerprint: two checks reporting the
        // same line must not collapse into one identity. Set *before* the
        // section opens so an empty section still carries its check in `--json`
        // — otherwise a clean `metrics` and a clean `dead-code` are the same
        // anonymous object.
        let prev = ctx.out.set_check(check);
        // What a reader pastes to see the rest of this section — the check's
        // own arguments included. See [`rerun_cmd`].
        let prev_rerun = ctx.out.set_rerun(Some(rerun_cmd(check)));
        ctx.out.section(title);
        // The advisory budget: `--top` wins, then `--full` keeps each section's
        // own cap, and the default shrinks every cap to `ADVISORY_TOP`. Gating
        // rows are exempt through the floor, whatever the budget.
        let cap = if full {
            cap
        } else {
            Some(cap.map_or(ADVISORY_TOP, |c| c.min(ADVISORY_TOP)))
        };
        ctx.out
            .set_row_budget_keeping(top.or(cap), floor_of(gate, check));
        // A check announces its own `(0 …)` line before anyone can know the
        // section is empty, so `--findings-only` catches the line rather than
        // predicting it. The header is deferred by `section` for the same
        // reason. Nothing about the check's execution changes: the count, the
        // waiver hits and the `--since` baseline are all recorded either way,
        // so what this hides is a rendering and never a finding.
        let held = ctx.out.hold_summary(findings_only);
        let n = count()?;
        ctx.out.hold_summary(held);
        let own_summary = ctx.out.take_held_summary();
        // Taken while this check is still the current one: the note names the
        // command that gives the rest, and `set_check` below restores `audit`.
        let cap_note = ctx.out.cap_note();
        ctx.out.set_check(&prev);
        ctx.out.set_rerun(prev_rerun);
        // `--strict` promotes every advisory row, so it wants the total, not
        // the tier: the flag means "nothing at all", not "nothing important".
        let g = if strict {
            n.total
        } else {
            match gate {
                Gate::Gating => n.total,
                Gate::Advisory => 0,
                Gate::Tiered => n.gating,
            }
        };
        gating += g;
        advisory += n.total - g;
        checks += 1;
        // Clean and nobody asked to see it: drop the header too and move on.
        // `drop_pending_section` reports false when the check printed something
        // that already flushed it — a tree rendering, a matrix — and in that
        // case the section is half on screen and has to be finished properly.
        if findings_only && n.total == 0 && ctx.out.drop_pending_section() {
            ctx.out.set_row_budget(None);
            skipped_clean += 1;
            return Ok(());
        }
        if let Some(s) = own_summary {
            ctx.out.summary(&s);
        }
        // A tiered section's tag is the *check's* tier, and its rows span the
        // gate: `[high] near-clones` listed one pair at 0.74 under a 0.75 gate,
        // `[high] concepts` five rows of which one gated — and the only thing
        // telling the two apart was a `!` against an empty first column. The
        // header cannot say it (it prints before the check has ranked
        // anything), so the section says it once it knows. Silent when every
        // row gates, since then the tag and the rows agree.
        if gate == Gate::Tiered && !strict && n.total > n.gating {
            let floor = tier_floor(check);
            let gate_is = if floor.is_finite() {
                format!("this check's gate (score >= {:.2})", floor)
            } else {
                "this check's gate".to_string()
            };
            ctx.out.row_note(&if n.gating == 0 {
                format!(
                    "(note: none of these {} row(s) reach {} — the section's tag is the \
                     check's tier, not theirs; they are context and hold no exit code)",
                    n.total, gate_is
                )
            } else {
                format!(
                    "(note: {} of {} row(s) reach {}, marked `!`; the other {} are context \
                     and hold no exit code)",
                    n.gating,
                    n.total,
                    gate_is,
                    n.total - n.gating
                )
            });
        }
        match cap_note {
            // The cap note already carries the section's own command, with
            // `--top 0` on the end.
            Some(note) => ctx.out.row_note(&note),
            // Nothing was dropped, so there is no tail to offer — but this
            // section still ran arguments the bare command does not, and that
            // is the case where saying so matters *more*, not less.
            //
            // The trigger used to be volume: `cap_note` returns `None` when
            // nothing was capped, so a short section printed no command at all.
            // A short section is exactly the one a reader re-runs to look
            // wider, and 6 of Augrym's shown sections were short. Two of them
            // were re-run bare in the same session and silently answered a
            // different question — `arith-drift` at its own 0.50 against the
            // 0.60 this gates at, and `casts` with every class against the
            // data-loss ones. Both reads went into a report.
            //
            // Only when the two differ. The nine checks that run bare are
            // exact as their own name, and a note on every section is what
            // teaches a reader to skip notes.
            None => {
                let mut cmd = rerun_cmd(check);
                // The `was:N` column is `metrics --since`'s, so the command
                // that reproduces the section has to carry the ref too.
                if let (Some(m), true) = (metrics_since, cmd.starts_with("metrics")) {
                    cmd.push_str(&format!(" --since {}", m.cyclo.git_ref));
                }
                if cmd != check {
                    // The command, every time — it is what a re-run needs. The
                    // reason, once: the same sentence under every section of a
                    // 200-row report is the boilerplate readers learn to skip,
                    // and it was in every CodeBis and KnowBr gate log.
                    let why = if explained_rerun.replace(true) {
                        ""
                    } else {
                        " — the bare command runs on its own defaults, which are a \
                         different question"
                    };
                    ctx.out.row_note(&format!(
                        "(note: this section is `unruster {}`{})",
                        cmd, why
                    ));
                }
            }
        }
        ctx.out.set_row_budget(None);
        ctx.out.section_end();
        Ok(())
    };

    // Divergence leads the battery: measured across two audit passes on a
    // large codebase, sibling-disagreement rows converted to real defects at a
    // far higher rate than any volume check below.
    section(
        "[high] divergence — sibling paths that disagree; gating: every row (explain: partial-enumeration)",
        "divergence",
        Gate::Gating,
        Some(40),
        &mut || Ok(Counts::flat(divergence::run(ctx, None, DIVERGENCE_MIN_SCORE)?)),
    )?;
    section(
        "[high] divergence --handling — one callee, different care; gating: every row (explain: silent-fallbacks)",
        "divergence-handling",
        Gate::Gating,
        None,
        &mut || Ok(Counts::flat(divergence::run_handling(ctx, HANDLING_MIN_CARE_GAP)?)),
    )?;
    section(
        "[high] enum-coverage --all — partial enum dispatch; gating: every row (explain: partial-enumeration)",
        "enum-coverage",
        Gate::Gating,
        None,
        &mut || {
            Ok(Counts::flat(parallel_matches::run_enum_coverage(
                ctx,
                None,
                coverage_opts(),
            )?))
        },
    )?;
    section(
        "[high] dead-code — fns with no observed caller; gating: every row",
        "dead-code",
        Gate::Gating,
        None,
        &mut || {
            Ok(Counts::flat(dead_code::run(
                ctx,
                dead_call_source,
                None,
                false,
                false,
            )?))
        },
    )?;
    section(
        "[high] conversion-pairs — one concept in two shapes; gating: every row (explain: replication)",
        "conversion-pairs",
        Gate::Gating,
        None,
        &mut || {
            let prev = if ctx.out.context_lines().is_none() {
                ctx.out.set_context_lines(Some(CONTEXT_LINES))
            } else {
                ctx.out.context_lines()
            };
            let r = conversion_pairs::run(ctx);
            ctx.out.set_context_lines(prev);
            Ok(Counts::flat(r?))
        },
    )?;
    section(
        "[high] uuid-not-v7 — random/v1 UUIDs where a time-ordered v7 belongs; gating: every row \
         (explain: uuid-not-v7)",
        "uuid-not-v7",
        Gate::Gating,
        None,
        &mut || Ok(Counts::flat(uuid_not_v7::run(ctx)?)),
    )?;
    section(
        "[high] crate-versions — locked crates off the fleet's list, locked twice, or not on it; \
         gating on off-list/twice/unlisted/config/list/lock (explain: crate-versions)",
        "crate-versions",
        // Tiered: a crate locked off the list, twice, or not on it at all
        // gates — a new crate is a list change, made in FleetCptn after
        // `unruster crate <name>`; a feature the list does not name is context.
        Gate::Tiered,
        None,
        &mut || crate_versions::run_counted(ctx),
    )?;
    section(
        &format!(
            "[high] error-swallows — silently dropped Results; gating at score >= {:.2} \
             (explain: silent-fallbacks)",
            error_swallows::GATING_SCORE
        ),
        "error-swallows",
        // Tiered, not advisory. Every row prints, ranked; the ones that gate are
        // the ones where an external effect happened and the only report of
        // whether it worked was discarded. That tier is where the dropped
        // `DELETE FROM stripe_events` lived while this whole check sat in the
        // advisory pile and `audit` exited 0.
        Gate::Tiered,
        // Capped like every other section that can run long. It was the one
        // that was not: on a twelve-crate workspace it emitted 665 of the
        // battery's ~800 rows — 82% of the output — and the reader who gave up
        // on it gave up on the battery. Rows are score-sorted, so the cap keeps
        // the tier that gates and drops the tail, and `cap_note` says so.
        Some(ERROR_SWALLOWS_TOP),
        &mut || error_swallows::run_counted(ctx, swallow_opts()),
    )?;
    section(
        &format!(
            "[high] panics — `.unwrap()` / `.expect()` / `panic!` on fallible work; \
             gating at score >= {:.2} (explain: silent-fallbacks)",
            panics::GATING_SCORE
        ),
        "panics",
        // Tiered like its sibling: the rows that gate are the ones that panic
        // on data the process did not produce — a parse of an argument, a
        // response, a file — where a crash is the whole defect.
        Gate::Tiered,
        Some(ERROR_SWALLOWS_TOP),
        &mut || panics::run_counted(ctx, panic_opts()),
    )?;
    section(
        &format!(
            "[high] shutdown — a process that will not stop when asked; gating at score \
             >= {:.2} (explain: shutdown)",
            shutdown::GATING_SCORE
        ),
        "shutdown",
        // Tiered: the rows that gate are the stops that hang with nothing to
        // bound them (a stream holding a deadline-less graceful shutdown open)
        // and the server whose graceful path systemd never triggers. The loop
        // rules are leads — reading tokens cannot tell a loop that ends with
        // its channel from one that runs forever.
        Gate::Tiered,
        Some(20),
        &mut || shutdown::run_counted(ctx, shutdown::AUDIT_MIN_SCORE),
    )?;
    section(
        &format!(
            "[high] pool-in-transaction — a second pool connection awaited while a \
             transaction is open; gating at score >= {:.2} (explain: pool-in-transaction)",
            pool_tx::GATING_SCORE
        ),
        "pool-in-transaction",
        // Tiered: a call handed the pool itself is read off the source. A
        // helper that reaches the pool on its own is found by name, a lead.
        Gate::Tiered,
        Some(20),
        &mut || pool_tx::run_counted(ctx, 0.0),
    )?;
    section(
        &format!(
            "[high] clones — the same body written out more than once; gating at score \
             >= {:.2} (explain: replication)",
            clones::GATING_SCORE
        ),
        "clones",
        Gate::Tiered,
        Some(20),
        &mut || clones::run_counted(ctx, clones::DEFAULT_MIN_TOKENS, 0.0),
    )?;
    section(
        &format!(
            "[high] near-clones — one body, edited on one side only; gating at score \
             >= {:.2} (explain: replication)",
            near_clones::GATING_SCORE
        ),
        "near-clones",
        // Tiered beside `clones`, and ranked above it in severity for the same
        // reason the check exists: two identical copies are a maintenance
        // smell, whereas two copies that differ in one leaf are a fix that
        // landed once. The row names the leaf, so the top of this section is
        // the shortest path from "run the battery" to "open one file".
        Gate::Tiered,
        Some(20),
        &mut || {
            near_clones::run_counted(
                ctx,
                ctx.corpus,
                &near_clones::Opts {
                    min_tokens: near_clones::DEFAULT_MIN_TOKENS,
                    max_diff: near_clones::DEFAULT_MAX_DIFF,
                    min_score: 0.0,
                },
            )
        },
    )?;
    section(
        &format!(
            "[high] concepts — one concept declared more than once; gating at score \
             >= {:.2} (explain: concept-drift)",
            concepts::GATING_SCORE
        ),
        "concepts",
        // Tiered: a cognate pair inside one module is a lead, three cognate
        // declarations spread across modules is a concept somebody duplicated.
        // The score already draws that line, so the gate follows it.
        Gate::Tiered,
        Some(20),
        &mut || {
            concepts::run_counted(
                ctx,
                ctx.corpus,
                &concepts::Opts {
                    kind: None,
                    min_score: concepts::DEFAULT_MIN_SCORE,
                },
            )
        },
    )?;
    section(
        "[high] vocabulary — a declared concept claimed twice, or drifted away from; \
         gating on duplicate/malformed/undeclared (explain: vocabulary)",
        "vocabulary",
        // Tiered: `unclaimed` is advisory and off by default here, so a
        // codebase that has not adopted `concept(…)` reports nothing rather
        // than failing its own gate on the first run.
        Gate::Tiered,
        Some(20),
        &mut || {
            vocabulary::run_counted(
                ctx,
                ctx.corpus,
                &vocabulary::Opts {
                    all: false,
                    coverage: false,
                },
            )
        },
    )?;
    section(
        &format!(
            "[medium] doc-drift — the docs and the code disagreeing; gating at score \
             >= {:.2} (explain: doc-drift)",
            doc_drift::GATING_SCORE
        ),
        "doc-drift",
        // Tiered: an unbacked `# Panics`/`# Errors` heading is a contradiction
        // and gates; a missing heading or a suspicious name in prose is a lead.
        Gate::Tiered,
        Some(20),
        &mut || {
            doc_drift::run_counted(
                ctx,
                // `stale-name` is off here as well as by default: it could not
                // survive a run over this codebase (205 rows, essentially all
                // wrong), and a class that cannot do that has no business
                // holding an agent loop open.
                &doc_drift::Opts {
                    names: false,
                    min_score: 0.0,
                },
            )
        },
    )?;
    section(
        &format!(
            "[medium] validation-drift — a sibling that checks nothing among siblings that \
             do; gating at score >= {:.2} (explain: validation-drift)",
            validation::GATING_SCORE
        ),
        "validation-drift",
        Gate::Tiered,
        Some(15),
        &mut || validation::run_drift_counted(ctx, VALIDATION_DRIFT_MIN_SCORE),
    )?;
    section(
        "[medium] config-drift — same struct, two configurations (explain: config-drift)",
        "config-drift",
        // Advisory, not gating: a struct built two ways is often deliberate (two
        // presets, a builder). The rows are worth reading — this check exists
        // because a drifted `CoverageOpts` made orphan detection contradict the
        // audit line — but a codebase can hold correct ones indefinitely, and a
        // gating check that can never reach zero is one nobody runs.
        Gate::Advisory,
        Some(10),
        &mut || {
            Ok(Counts::flat(config_drift::run(
                ctx,
                None,
                CONFIG_DRIFT_MIN_SCORE,
            )?))
        },
    )?;
    section(
        "[medium] builder-drift — sibling chains, one missing a step (explain: builder-drift)",
        "builder-drift",
        // Advisory alongside its config-drift sibling: two chains on one
        // builder often differ on purpose. The rows are worth reading — this
        // check exists because a `Command::new("git")` chain that forgot
        // `.current_dir()` resolved the wrong repository.
        Gate::Advisory,
        Some(10),
        &mut || {
            Ok(Counts::flat(builder_drift::run(
                ctx,
                None,
                BUILDER_DRIFT_MIN_SCORE,
            )?))
        },
    )?;
    section(
        "[medium] arith-drift — one raw operator among saturating siblings (explain: divergence)",
        "arith-drift",
        // Advisory with its drift siblings: a scope that mixes `+` and
        // `saturating_add` is often right, because the raw op is on a value the
        // author knows cannot overflow. The rows are worth reading — this check
        // exists because three of four adjacent RFC 9111 age terms saturated and
        // the fourth did not.
        Gate::Advisory,
        Some(20),
        &mut || Ok(Counts::flat(arith_drift::run(ctx, ARITH_DRIFT_MIN_SCORE)?)),
    )?;
    section(
        "[medium] casts — data-loss classes only (explain: casts)",
        "casts",
        Gate::Advisory,
        None,
        &mut || {
            Ok(Counts::flat(casts::run(
                ctx,
                CAST_CLASSES,
                None,
                false,
                false,
            )?))
        },
    )?;
    // Low-volume checks: show the offending line inline. Skipped when the
    // caller set `--context` themselves — their choice wins.
    let auto_context = ctx.out.context_lines().is_none();
    section(
        "[medium] stringly — logic branching on string literals (explain: stringly)",
        "stringly",
        Gate::Advisory,
        Some(CONTEXTED_TOP),
        &mut || {
            let prev = if auto_context {
                ctx.out.set_context_lines(Some(CONTEXT_LINES))
            } else {
                ctx.out.context_lines()
            };
            let r = stringly::run(ctx, false, false, None);
            ctx.out.set_context_lines(prev);
            Ok(Counts::flat(r?))
        },
    )?;
    section(
        &format!(
            "[medium] metrics — fns with cyclo >= {}; advisory, waivable as `ok(metrics)` (explain: god-function)",
            CYCLO_THRESHOLD
        ),
        "metrics",
        Gate::Advisory,
        Some(DEFAULT_METRICS_TOP),
        &mut || {
            Ok(Counts::flat(metrics::run(
                ctx,
                SortKey::Cyclo,
                Some(CYCLO_THRESHOLD),
                true,
                crate::context::GroupBy::Fn,
                metrics_since.map(|m| &m.cyclo),
            )?))
        },
    )?;
    section(
        &format!(
            "[low] metrics — fns with params >= {}; advisory, waivable as `ok(metrics)` (explain: god-function)",
            PARAMS_THRESHOLD
        ),
        "metrics-params",
        Gate::Advisory,
        Some(DEFAULT_METRICS_TOP),
        &mut || {
            Ok(Counts::flat(metrics::run(
                ctx,
                SortKey::Params,
                Some(PARAMS_THRESHOLD),
                true,
                crate::context::GroupBy::Fn,
                // Not the battery's `--since`, which compares whole findings
                // sets: this is `--changed-since`'s ref, for one ranking's
                // numbers.
                metrics_since.map(|m| &m.params),
            )?))
        },
    )?;
    section(
        "[low] pass-through — single-call wrapper fns (explain: replication)",
        "pass-through",
        Gate::Advisory,
        None,
        &mut || Ok(Counts::flat(pass_through::run(ctx, 1)?)),
    )?;

    // The battery-wide line goes back to the normal stream: it is the one an
    // `until unruster audit` loop greps for, and callers already redirect for it.
    ctx.out.set_summary_inline(prev_inline);
    ctx.out.set_hints_inline(prev_hints);
    ctx.out.set_mark_gating(false);
    let gating_rows = ctx.out.gating_rows();
    if held {
        print_gating_digest(ctx, &gating_rows, gate_deferred, gate_pre_existing);
        let body = ctx.out.take_buffered();
        // `--gating-only` keeps the digest and drops the sections. The battery
        // still ran whole — the counts, the waiver ledger and the `--since`
        // baseline all need it — so this is a rendering choice, never a
        // narrower analysis.
        if !gating_only {
            for l in body {
                ctx.out.print_now(&l);
            }
        }
    }
    // Both numbers, not just the waiver count: two item-scoped waivers hiding
    // seven findings reported as "2 site(s) waived" understates the reach by
    // 3.5x, which is the exact failure this line exists to prevent.
    //
    // The ledger this run could actually exercise, not the whole file of them.
    // Under `--changed-since` every check calls `retain_changed` *before*
    // `retain_unsuppressed`, so a waiver in an unchanged file never sees a
    // finding and its hit count is zero by construction — not by decay. Tallied
    // whole-ledger, a scoped run on this very tree reported "25 waiver(s) …, 24
    // of them suppressing nothing" where the unscoped answer is 4: a number
    // that reads as a demand to delete two dozen live waivers. `hits` was
    // already scoped (it is counted during the run); this puts the count that
    // divides it on the same footing.
    //
    // And under `--only`/`--skip`, only the waivers whose check ran: a waiver
    // for a check this pass never asked has not "suppressed nothing", and one
    // scoped run reported six live waivers that way with a pointer to go and
    // review them.
    let in_scope: Vec<&crate::suppress::Waiver> = ctx
        .suppressions
        .all()
        .iter()
        .filter(|w| ctx.in_scope(&w.file))
        .collect();
    let ledger: Vec<&crate::suppress::Waiver> = in_scope
        .iter()
        .copied()
        .filter(|w| {
            CHECKS
                .iter()
                .any(|c| sel.wants(c) && crate::suppress::waiver_covers(w.check.as_deref(), c))
        })
        .collect();
    let not_run = in_scope.len() - ledger.len();
    let waivers = ledger.len();
    let hidden: usize = ledger.iter().map(|w| w.hits()).sum();

    // A zero-hit waiver is either dead or merely below the gate, and the
    // battery that just ran cannot tell which: it ran only the gating pass, so
    // `below_audit` is still zero for every waiver whatever the truth is. That
    // is what made the old line call all of them "suppressing nothing" and send
    // readers to `waivers` to be told otherwise.
    //
    // The permissive pass is what separates them, and it is a second battery —
    // so it runs only when the answer would change what this line says, which
    // is when something looks dead. A ledger where every waiver earns a gating
    // hit pays nothing. The run that does pay is the one that was about to tell
    // its reader to go run `waivers` (two passes) by hand, so one pass here is
    // strictly cheaper than the errand it replaces.
    if ledger.iter().any(|w| w.hits() == 0) {
        let quiet = crate::emit::Out::silent();
        let probe = AnalysisCtx {
            files: ctx.files,
            idx: ctx.idx,
            sem: ctx.sem,
            corpus: ctx.corpus,
            summary: true,
            spans: false,
            // Unscoped on purpose, matching `waivers`: whether a waiver
            // suppresses anything is a property of the tree, not of the diff.
            // The `ledger` above is what carries `--changed-since` scope.
            changed: None,
            out: &quiet,
            suppressions: ctx.suppressions,
            suggest_waivers: false,
            suggest_waivers_named: false,
            tree: ctx.tree,
        };
        let prev = ctx
            .suppressions
            .set_hit_mode(crate::suppress::HitMode::BelowAudit);
        run_silent_battery(&probe, dead_call_source, BatteryConfig::permissive(), sel);
        ctx.suppressions.set_hit_mode(prev);
    }

    // Which checks hold the gate, with one site each: the sentence a `tail -2`
    // reader needs, and the one the old line withheld ("exit 1 while gating
    // findings remain" said only that the digest above was worth rereading).
    let holders_from = |rows: &[crate::emit::GatingRow]| {
        let mut by_check: Vec<(String, usize, String)> = Vec::new();
        for g in rows {
            match by_check.iter_mut().find(|(c, _, _)| *c == g.check) {
                Some((_, n, _)) => *n += 1,
                None => by_check.push((
                    g.check.clone(),
                    1,
                    g.file
                        .as_ref()
                        .map_or(String::new(), |f| format!(" ({}:{})", f, g.line)),
                )),
            }
        }
        by_check
            .iter()
            .map(|(c, n, at)| format!("{} ×{}{}", c, n, at))
            .collect::<Vec<_>>()
            .join(", ")
    };

    // Under `--changed-since`, split the gate between the edit and what the
    // edit merely touched, and — unless `--gate-pre-existing` says otherwise —
    // let only the edit decide the exit code.
    //
    // The rows stay: both halves print, both are marked `!`, both are counted
    // here. What changes is which half holds an agent loop open. `did I make
    // it worse` is the question this flag is asked, and a finding that was
    // already there is not an answer to it.
    let pre_existing = if ctx.changed.is_some() {
        gating_rows.iter().filter(|g| g.change != "changed").count()
    } else {
        0
    };
    let change_split = if ctx.changed.is_some() && gating > 0 {
        let changed = gating_rows.iter().filter(|g| g.change == "changed").count();
        format!(
            " ({} in changed lines, {} pre-existing in changed files{})",
            changed,
            gating_rows.len().saturating_sub(changed),
            if pre_existing > 0 && !gate_pre_existing {
                " — pre-existing rows do not hold the exit code; `--gate-pre-existing` makes them"
            } else {
                ""
            }
        )
    } else {
        String::new()
    };
    // The number the exit code is built from. Never larger than `gating`, and
    // equal to it whenever `--changed-since` is absent or the flag is set.
    let gate_count = if gate_pre_existing {
        gating
    } else {
        gating.saturating_sub(pre_existing)
    };
    // Name only the rows that actually hold it. Listing a pre-existing row
    // beside `exit 1` when it is not the reason would send the reader to fix
    // the wrong thing.
    let holders = if gate_pre_existing || ctx.changed.is_none() {
        holders_from(&gating_rows)
    } else {
        let live: Vec<crate::emit::GatingRow> = gating_rows
            .iter()
            .filter(|g| g.change == "changed")
            .cloned()
            .collect();
        holders_from(&live)
    };
    ctx.out.summary(&format!(
        "(audit: {} gating{} + {} advisory finding(s) across {} check(s){}{}; {}{}{}{}{})",
        gating,
        change_split,
        advisory,
        checks,
        // A selected run reports what it did not look at. Without this the
        // battery's own line is the same shape whether five checks were
        // silenced or found nothing, and "0 gating findings" would be read as
        // "clean" either way.
        if sel.is_full() {
            String::new()
        } else {
            format!(
                " of {}; --only/--skip left out: {}",
                CHECKS.len(),
                sel.omitted().join(", ")
            )
        },
        // A report with eight of thirteen headers missing has to say which
        // eight are missing and why, or the next reader counts the headers and
        // believes the battery shrank.
        //
        // Named by the flag that *restores* them. This line used to credit the
        // hiding to `--findings-only`, which is the default's own name and is
        // `hide`den from `--help` — so the single most-printed sentence in the
        // tool pointed at a flag no reader could look up. It appeared 49 times
        // in one project's sessions and was followed up zero times.
        if skipped_clean > 0 {
            format!(
                "; {} clean section(s) not shown (`--full` shows them), all counted above",
                skipped_clean
            )
        } else {
            String::new()
        },
        // Printing "exit 1 while gating findings remain" next to "0 gating" read
        // as a contradiction on the one line that is supposed to say you are done.
        //
        // Naming the *process's* status matters because this line is what the
        // documented `until unruster audit; do …; done` loop turns on, and the
        // habit that surrounds it is a pipe: one session ran
        // `unruster audit … | tail -40; echo "EXIT=$?"` and read back `EXIT=0`,
        // which was `tail`'s. It happened to be clean that time.
        if gate_count > 0 {
            format!(
                "exit 1: {} (the process's status — after a pipe `$?` is the pipe's)",
                if holders.is_empty() {
                    "gating findings remain".to_string()
                } else {
                    holders
                }
            )
        } else if gating > 0 {
            // Gating rows exist and none of them is the edit's. Saying "clean"
            // would be a lie by omission; saying "exit 1" would be wrong.
            format!(
                "exit 0: all {} gating row(s) pre-date this diff (`--gate-pre-existing` gates \
                 on them, `audit` without `--changed-since` shows the whole tree)",
                gating
            )
        } else {
            "clean: no gating findings, exit 0".to_string()
        },
        if strict { "; --strict: all gate" } else { "" },
        if waivers > 0 {
            // Every check that honours waivers has now run, so a waiver with
            // zero hits is orphaned against all of them — a mistyped key or a
            // scope that missed. Saying only "N waivers hiding M findings"
            // left a real codebase with 33 waivers hiding 30 findings and
            // nobody noticing that at least three of them did nothing.
            //
            // But `hits() == 0` alone is not that claim, and reporting it as
            // one cried wolf. `hits` counts only what reached audit's *gating*
            // tier; a waiver over a row that exists at a lower score suppresses
            // something real and still reads zero here. A clean run ended
            // "0 gating + 0 advisory … 9 of them suppressing nothing", which
            // sent a reader to the ledger to be told by `waivers` that all nine
            // were fine and `--remove` would not touch them. The alarm was also
            // permanent: nothing the reader could do would clear it, because
            // nothing was wrong. `below_audit` is the column that separates the
            // two, and it is on the same struct — this line just never asked.
            let dead = ledger.iter().filter(|w| w.is_dead()).count();
            let mis_keyed = ledger.iter().filter(|w| w.is_mis_keyed()).count();
            let below_only = ledger.iter().filter(|w| w.is_held_below_audit()).count();
            // Below the gate, but citing a field report: the fix landed and
            // the waiver is due out (FIELD_REPORTS 2026-12-07 #39).
            let outlived = ledger.iter().filter(|w| w.is_outlived()).count();
            // A waiver with no date or no reason suppresses exactly as well as
            // a good one and cannot be reviewed: nobody can tell whether the
            // judgment still holds, or what it was.
            //
            // Counted *here*, on the digest, rather than left to the hygiene
            // note below it — because the digest is the line that gets grepped.
            // One session's waivers were written by a script whose `^(\s*)`
            // matched the preceding newline, putting a blank line between each
            // `ok(...)` key and its date; `is_continuation` stops at a blank, so
            // seven waivers parsed with no date and no reason, while
            // `is_codeless` still walked past the blank to the item and
            // suppressed it. The tree went from 13 gating findings to 0, and
            // this line read byte-for-byte the same as it did for the seven
            // correct ones it was replaced with. The reader found it by eye in
            // `git diff`; the command consuming the digest was
            // `audit | grep -E "^\(audit:"`, which drops every note.
            let undated = ledger.iter().filter(|w| w.date.is_none()).count();
            let unexplained = ledger.iter().filter(|w| w.reason.trim().is_empty()).count();
            let mut tail = String::new();
            if dead > 0 {
                tail.push_str(&format!(", {} of them suppressing nothing", dead));
            }
            if mis_keyed > 0 {
                tail.push_str(&format!(", {} mis-keyed", mis_keyed));
            }
            if undated > 0 {
                tail.push_str(&format!(", {} undated", undated));
            }
            if unexplained > 0 {
                tail.push_str(&format!(", {} with no reason", unexplained));
            }
            // Stated, because a reader comparing `waivers` output against this
            // line has to be able to account for every waiver — but phrased as
            // a fact rather than a finding, and without the call to action.
            // These are working waivers that happen not to be holding the gate
            // open, which is the normal resting state of a tuned ledger.
            if below_only > 0 {
                tail.push_str(&format!(
                    ", {} suppressing only below audit's thresholds",
                    below_only
                ));
            }
            if outlived > 0 {
                tail.push_str(&format!(
                    ", {outlived} outliving a field report (`waivers --orphaned` lists them)"
                ));
            }
            format!(
                "; {} waiver(s){} hiding {} finding(s){}{}",
                waivers,
                // Say which ledger, so a count far below the file's own is read
                // as a scope and not as waivers having gone missing.
                if ctx.changed.is_some() {
                    " in the changed files"
                } else {
                    ""
                },
                hidden,
                tail,
                // Only when there is a decision to make. Appending it to every
                // run is what taught readers to walk to the ledger and find
                // nothing there. An undated or unexplained waiver is such a
                // decision: `waivers` is where the empty reason column and the
                // `N undated` count are, and it is the only command that can
                // rewrite them (`--upgrade`, `--remove`).
                if dead > 0 || mis_keyed > 0 || undated > 0 || unexplained > 0 {
                    " — `unruster waivers` to review"
                } else {
                    ""
                }
            )
        } else if !ctx.suppressions.is_empty() && not_run == 0 {
            // Scoped past every waiver there is. Silence here reads as "this
            // tree has no waivers", which is the opposite of true.
            format!(
                "; none of the {} waiver(s) in this tree are in the changed files",
                ctx.suppressions.len()
            )
        } else {
            String::new()
        },
        if not_run > 0 {
            format!("; {} waiver(s) for checks not run this pass", not_run)
        } else {
            String::new()
        },
        // The crates the production scope left out as test support, by name,
        // on the line the gate is read from: a gate that passed without
        // looking at three crates said only "clean" (FIELD_REPORTS 2026-12-07
        // #50). A crate listed here that is production is a bug report.
        {
            let left_out = crate::parse::test_support_crates();
            if left_out.is_empty() {
                String::new()
            } else {
                format!(
                    "; not scanned, as test-support crate(s): {} (`--scope all` scans them)",
                    left_out.join(", ")
                )
            }
        }
    ));
    ctx.out.set_summary_stdout(prev_summary_stream);

    // "1 of them suppressing nothing" was a count with nowhere to go: the
    // sessions that saw it moved on, because finding the one comment meant a
    // second command. A handful is cheap to name on the spot; a long list is
    // `waivers --orphaned`'s job, and the digest already points there.
    let dead_sites: Vec<String> = ledger
        .iter()
        .filter(|w| w.is_dead())
        .map(|w| format!("{}:{}", w.file, w.comment_line))
        .collect();
    if (1..=DEAD_WAIVERS_NAMED).contains(&dead_sites.len()) {
        ctx.out.note(&format!(
            "note: waiver(s) suppressing nothing — the finding is gone and the comment now \
             lies: {} (`unruster waivers --orphaned --remove --write` strips them)",
            dead_sites.join(", ")
        ));
    }

    // A gating row the edit only *touched* — one changed string inside a
    // finding that was already there — counts as "in changed lines", because
    // lines are all `--changed-since` compares. Twice in one project a message
    // rewrite held the gate on an old `validation-drift` row, and the agent
    // waived a finding it had not created. `--fail-on-new` compares findings
    // against the same ref instead, so name it at the moment it would help.
    if gate_count > 0 && !gate_deferred {
        if let Some(c) = ctx.changed.as_ref() {
            ctx.out.note(&format!(
                "note: `--changed-since` gates any finding a changed line falls inside, old or \
                 new — if these rows pre-date the edit, `--changed-since {r} --fail-on-new` \
                 compares findings against {r} and exits 1 only on new ones",
                r = c.git_ref
            ));
        }
    }
    Ok(gate_count)
}

/// How many dead waivers the audit digest names inline before leaving the
/// list to `waivers --orphaned`.
const DEAD_WAIVERS_NAMED: usize = 3;

/// The rows that hold the exit code open, printed before everything else.
///
/// Each row leads with its check name — the sections below have their own
/// column shapes, so the check is what makes a row readable out of context —
/// and carries any `--suggest-waivers` lines the check attached. Under
/// `--changed-since` a last column says `changed` or `pre-existing`.
///
/// **The header carries the verdict, the changed/pre-existing split, and the
/// `$?` caveat, because it is the one line a truncating reader is certain to
/// get.** All three were already in the report and all three were already being
/// missed. One session opened with
/// `unruster audit 2>&1 | head -3; echo "EXIT=$?"` and read `EXIT=0` off a run
/// whose own line 1 said three rows held the exit code open — `$?` was `head`'s.
/// The same session then wrote `| grep -cE '\tchanged$'` eight times to count
/// the changed-line rows the closing line already counts in words, and paid for
/// a second full battery in one call to list what the first had counted. A
/// number that costs a minute to compute and sits behind a pipe the reader has
/// already installed is a number nobody reads.
fn print_gating_digest(
    ctx: &AnalysisCtx,
    rows: &[crate::emit::GatingRow],
    deferred: bool,
    gate_pre_existing: bool,
) {
    // Pre-existing rows print and are counted, but under `--changed-since`
    // they no longer decide the exit code — so the verdict on line 1 counts
    // only the half that does. See `Opts::gate_pre_existing`.
    let holding = if gate_pre_existing || ctx.changed.is_none() {
        rows.len()
    } else {
        rows.iter().filter(|g| g.change == "changed").count()
    };
    // The verdict in the header. Under `--fail-on-new` the exit code belongs to
    // the comparison that runs after this battery, so the digest says who
    // decides rather than guessing — a wrong verdict on line 1 is worse than
    // none.
    let verdict = |gating: bool| -> String {
        match (deferred, gating) {
            (true, _) => "; the exit code is `--fail-on-new`'s, from the comparison below".into(),
            (false, true) => {
                "; exit 1 — but after a pipe `$?` is the pipe's status, not this run's".into()
            }
            (false, false) => "; exit 0".into(),
        }
    };
    if rows.is_empty() {
        ctx.out.print_now(&format!(
            "## gating — no rows hold the exit code open{}",
            verdict(false)
        ));
        ctx.out.print_now("");
        return;
    }
    if holding == 0 {
        ctx.out.print_now(&format!(
            "## gating — {} row(s) below, none of them in changed lines, so none holds the \
             exit code open{} (`--gate-pre-existing` gates on them)",
            rows.len(),
            verdict(false)
        ));
    }
    // The split the closing line reports in words, on line 1 as well: this is
    // the "did *I* break it" number, and it is why the run was scoped at all.
    let changed = rows.iter().filter(|g| g.change == "changed").count();
    let pre = rows.iter().filter(|g| g.change == "pre-existing").count();
    if holding > 0 {
        ctx.out.print_now(&format!(
            "## gating — {} of {} row(s) hold the exit code open{}{}; each is marked `!` in its \
         section below",
            holding,
            rows.len(),
            if ctx.changed.is_some() {
                format!(
                    ", {} in changed lines and {} pre-existing in a changed file (last column \
                 says which)",
                    changed, pre
                )
            } else {
                String::new()
            },
            verdict(true)
        ));
    }
    // The waiver lines triple a digest's height. On the handful of rows a
    // tuned tree gates on that is the point; on a tree gating on ninety, the
    // digest has to stay a digest.
    let with_hints = rows.len() <= DIGEST_HINTS_UP_TO;
    for g in rows {
        let mut line = format!("{}\t{}", g.check, g.tsv);
        if !g.change.is_empty() {
            line.push('\t');
            line.push_str(g.change);
        }
        ctx.out.print_now(&line);
        if with_hints {
            for h in &g.hints {
                ctx.out.print_now(h);
            }
        }
    }
    if !with_hints && rows.iter().any(|g| !g.hints.is_empty()) {
        ctx.out.print_now(
            "(note: waiver lines omitted above this many rows — `--suggest-waivers` prints \
             them under every row)",
        );
    }
    ctx.out.print_now("");
}

/// Gating rows up to which the digest carries each row's waiver line.
const DIGEST_HINTS_UP_TO: usize = 25;

/// Under `--changed-since`, teach the emitter to say which side of the diff a
/// row is on. An `item` row's line is where the item starts, so its verdict
/// covers the item's whole extent; a `site` or `pair` row is judged at its line.
fn install_change_classifier(ctx: &AnalysisCtx) {
    let Some(changed) = ctx.changed.clone() else {
        ctx.out.set_change_of(None);
        return;
    };
    // `(file, doc_start, end)` of every indexed item, for the extent lookup.
    let extents: Vec<(String, usize, usize)> = ctx
        .idx
        .iter()
        .map(|d| (d.file.clone(), d.doc_start, d.end))
        .collect();
    ctx.out
        .set_change_of(Some(Box::new(move |check, file, line| {
            let (start, end) = if crate::emit::kind_of_check(check) == "item" {
                extents
                    .iter()
                    .filter(|(f, s, e)| f == file && *s <= line && line <= *e)
                    .min_by_key(|(_, s, e)| e - s)
                    .map_or((line, line), |(_, s, e)| (*s, *e))
            } else {
                (line, line)
            };
            changed
                .classify(file, start, end)
                .map_or("", crate::context::ChangeKind::as_str)
        })));
}

/// How `audit` runs, gathered so the signature stops growing a flag at a time.
/// The two rankings the audit's `metrics` sections compare against.
pub struct MetricsSince {
    pub cyclo: crate::metrics::Baseline,
    pub params: crate::metrics::Baseline,
}

#[derive(Clone, Copy)]
pub struct Opts<'a> {
    /// `--top N`: rows per section. `None` takes the defaults.
    pub top: Option<usize>,
    /// `--strict`: advisory rows gate too.
    pub strict: bool,
    /// `--full`: clean sections shown, each section's own cap kept.
    pub full: bool,
    /// `--suggest-waivers` was named, so hints print beside their rows as well
    /// as under the gating digest.
    pub suggest_inline: bool,
    pub sel: &'a Selection,
    /// `--fail-on-new`: the exit code is the *comparison's*, decided after this
    /// battery returns, so the gating digest must not claim one.
    pub gate_deferred: bool,
    /// `--gating-only`: print the `## gating` digest and the closing line, and
    /// nothing else.
    ///
    /// Exists because readers built it themselves. Across one project's
    /// sessions 8 of 71 audit runs were `audit … | grep -E "^!"` — the gate
    /// column this tool prints for exactly this purpose, re-extracted by hand
    /// because no flag asked for it — and 7 more ran the whole battery *twice*
    /// in one command, once for the rows and once for the summary a pipe had
    /// eaten.
    pub gating_only: bool,
    /// Under `--changed-since <ref>`: the fn metrics as they were at the ref,
    /// so the two `metrics` sections print `was:N` beside each row.
    ///
    /// Without it a scoped audit said `cyclo:38` and nothing else, and the
    /// question it is run to answer is "did my edit do that". One session got
    /// the answer by `git show HEAD:<file> > scratch.rs` and a second
    /// `metrics -r scratch.rs` — the per-file workaround `metrics --since` was
    /// built to replace, which the audit never used.
    pub metrics_since: Option<&'a MetricsSince>,
    /// `--gate-pre-existing`: under `--changed-since`, let a finding the edit
    /// merely *touched* hold the exit code open, as it used to.
    ///
    /// Off by default. `--changed-since HEAD` is asked as "did I make it
    /// worse", and answering it with a finding that was already there inverts
    /// the question: one session's loop was held open by a dead `pub fn` in a
    /// file it had opened for an unrelated reason, and the reader's own note
    /// was "pre-existing dead code, gating only because I touched the file".
    /// The rows are still printed, still marked, and still counted in the
    /// digest — they just do not decide the exit code.
    pub gate_pre_existing: bool,
}

/// Advisory rows a section lists by default. The rest is one `--top 0` away
/// and the cap note says so; what the default optimises for is a report that
/// fits one screen with its gating rows on it.
pub const ADVISORY_TOP: usize = 5;

/// Render a cross-run comparison as its own section.
///
/// Kept out of the row stream: existing rows keep their column shape, and a
/// reader (or an `awk` pipeline) that does not care about the baseline sees
/// exactly what it saw before.
pub fn print_diff(ctx: &AnalysisCtx, against: &str, d: &crate::baseline::Diff) {
    ctx.out
        .section(&format!("[baseline] vs {} — {}", against, d.summary()));
    for f in &d.gone {
        row!(
            ctx.out,
            "status" => "gone",
            "check" => f.check.clone(),
            "was" => site(&f.file, f.line),
            "what" => f.label.clone(),
        );
    }
    for (was, now) in &d.moved {
        row!(
            ctx.out,
            "status" => "moved",
            "check" => now.check.clone(),
            "was" => site(&was.file, was.line),
            "what" => now.label.clone(),
            "now" => site(&now.file, now.line),
        );
    }
    for f in &d.new {
        row!(
            ctx.out,
            "status" => "new",
            "check" => f.check.clone(),
            "was" => site(&f.file, f.line),
            "what" => f.label.clone(),
        );
    }
    ctx.out
        .summary(&format!("(baseline: {} vs {})", d.summary(), against));
    ctx.out.section_end();
}
