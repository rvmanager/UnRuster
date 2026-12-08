//! `show <name>` — print one item's exact source, resolved through the AST.
//!
//! The idiom this replaces, verbatim from an agent transcript:
//!
//! ```text
//! grep -n "fn draft" src/trace.rs && sed -n "$(grep -n 'fn draft' src/trace.rs | cut -d: -f1),+70p" src/trace.rs
//! ```
//!
//! Three things are wrong with it and all three are silent. The `+70` is a
//! guess, so the output either truncates the body or drags in the next two
//! items — and nothing in the result says which. The name is a guess too: when
//! the fn is really `draft_regions` the grep matches nothing, the command
//! substitution yields an empty line number, `sed` prints nothing, and the
//! reader learns only that *something* was wrong. And a fn defined inside an
//! `impl` block is indented, so a `^fn` anchor misses it entirely.
//!
//! An AST knows where an item ends. `show` prints from the first doc-comment
//! line through the closing brace, and when the name does not resolve it says
//! what the near names are instead of printing nothing.

use syn::visit::Visit;

use crate::ast::{last_segment, module_of_path};
use crate::context::{AnalysisCtx, TargetNotFound};
use crate::emit::{row, site, span_site, Format, Val};
use crate::index::Defn;

/// What part of the item to print.
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Part {
    /// Docs, signature, and body — the whole item.
    Full,
    /// Docs and the signature, no body. For "what does this take and return"
    /// without paying for a 200-line body. Only a fn has a body to drop, so on
    /// a struct/enum/const this is the whole declaration — see [`sig_shape`].
    ///
    /// The docs stay because they are usually the answer; where they are the
    /// bulk instead, `--hide-doc` drops them and `--part sig --hide-doc` is the
    /// signature line by itself.
    Sig,
    /// The doc comment alone.
    Doc,
    /// No source at all: just the `file:start-end` row, so the caller's own
    /// reader can seek straight to it.
    Span,
}

pub struct ShowOpts<'a> {
    pub part: Part,
    /// Only items of this kind (`fn`, `impl-fn`, `struct`, …). The usual way
    /// to resolve `Foo` matching both a struct and its impl block.
    pub kind: Option<&'a str>,
    /// Print every match instead of listing them and stopping.
    pub all: bool,
    /// Drop the leading doc comment from a `full`/`sig` print.
    pub no_doc: bool,
    /// Prefix each source line with its number.
    pub number: bool,
    /// Stop after this many source lines per item, saying so. `Some(0)` lifts
    /// the bound entirely; `None` takes [`DEFAULT_MAX_LINES`].
    ///
    /// There was nothing between `--part sig` (the signature) and the whole
    /// body, so a reader wanting a bounded look at a 109-line fn reached for
    /// `show … | head -40` — which cuts mid-body and says nothing about it. A
    /// truncation the tool performs can announce itself and name the lines it
    /// dropped, which a pipe cannot.
    pub max_lines: Option<usize>,
}

/// Lines of source printed per item before the cut announces itself.
///
/// This command's pitch is that it knows where an item ends, so a default
/// bound looks like a contradiction. It is the opposite. Unbounded output is
/// exactly what makes a caller wrap the command in `| head -N` to protect
/// itself, and *that* cut is silent and lands mid-expression: across one real
/// session, seventeen of twenty invocations were piped and five were cut —
/// `show cmd::isolate` (a 177-line item, whose header row said so) truncated at
/// `head -160` in the middle of an error message, and twice the next command
/// was a raw `sed -n 'A,Bp'` into the same file to fetch the rest.
///
/// A bound the tool owns can say it happened, name the line it stopped at, and
/// name the flag that lifts it. 240 is past the long tail: the overwhelming
/// majority of items print whole, so in practice the cut fires on the
/// god-functions where a reader wants the warning anyway.
pub const DEFAULT_MAX_LINES: usize = 240;

/// What `--part sig` can honestly print for one kind of item.
///
/// Only a fn has a signature the body hangs off, and cutting at `sig_end` is
/// the whole point of the flag. Nothing else in Rust is shaped that way, and
/// treating every non-fn as "a fn whose signature is its first line" is what
/// this used to do: `show measure::Composed --part sig` answered with
///
/// ```text
/// struct  pub  measure::Composed  src/measure.rs:3271-3282
/// pub struct Composed {
/// ```
///
/// — an unclosed brace, no fields, and a header claiming a range twelve lines
/// short of the item. It was wrong in the direction that costs most: the reader
/// gets a plausible answer, not an error. In one real session three consecutive
/// `--part sig` calls landed on structs and all three were followed by a
/// `sed -n 'A,Bp'` fallback in the very next command.
///
/// A struct's fields, an enum's variants and a const's value *are* the
/// declaration, so `sig` prints them whole. A container (`impl`, `trait`,
/// `mod`) is the one kind where the whole item is the wrong answer *and* the
/// header line answers nothing — that case keeps the header and says which
/// command lists members instead.
enum SigShape {
    /// Cut at the return type.
    Fn,
    /// The declaration is the signature: print all of it.
    Whole,
    /// Header line only, plus a pointer to the command that lists members.
    Container,
}

fn sig_shape(kind: &str) -> SigShape {
    match kind {
        "fn" | "impl-fn" | "trait-fn" => SigShape::Fn,
        "impl" | "trait" | "mod" => SigShape::Container,
        _ => SigShape::Whole,
    }
}

/// The line range to print for one match, given the requested part.
///
/// `Part::Span` prints nothing but still answers with the `full` range: "which
/// lines is this item" is exactly the question it asks. `Part::Doc` is the only
/// part that can have no range — an item with no doc comment.
fn range_of(d: &Defn, o: &ShowOpts) -> Option<(usize, usize)> {
    let start = if o.no_doc { d.line } else { d.doc_start };
    match o.part {
        Part::Full | Part::Span => Some((start, d.end.max(start))),
        Part::Sig => Some(match sig_shape(d.kind) {
            SigShape::Fn => (start, d.sig_end.max(d.line)),
            SigShape::Whole => (start, d.end.max(start)),
            SigShape::Container => (start, d.line.max(start)),
        }),
        Part::Doc => (d.doc_start < d.line).then_some((d.doc_start, d.line - 1)),
    }
}

/// Whether `part` puts source on stdout. `Span` is the one that does not.
fn prints_source(part: Part) -> bool {
    part != Part::Span
}

/// The item's whole extent — what a *catalogue* row must report.
///
/// [`range_of`] answers "what will I print", which is right for a row with
/// source under it and wrong for a row without. An ambiguity listing prints no
/// source, so under `--part sig` every listed span used to collapse to the
/// declaration line: a 351-line `impl PathData` was catalogued as `51-51`, and
/// the reader needed a second command (`outline`) to learn it was `51-401`.
/// A silently wrong line range is the exact failure this command exists to end,
/// and arriving from an AST tool makes it more credible, not less.
fn extent_of(d: &Defn) -> Option<(usize, usize)> {
    Some((d.doc_start, d.end.max(d.doc_start)))
}

/// The `at` cell: always `file:start-end`, and always the range this call
/// actually printed rather than the item's full extent. `show` exists to answer
/// "which lines", so a header that named a range wider than the output would be
/// answering a question nobody asked — and `--spans` does not gate it, because
/// gating it would leave the command unable to do its one job by default.
///
/// Note this differs from the `at` of the *listing* commands, which always
/// start at the declaration line. Here the start moves with `--part` and
/// `--no-doc`, because here it is a promise about the bytes below it.
fn at(d: &Defn, range: Option<(usize, usize)>) -> Val {
    match range {
        Some((start, end)) => span_site(&d.file, start, end),
        None => site(&d.file, d.line),
    }
}

/// Print `start..=end` of `file`. Reads the file rather than reconstructing
/// from the AST on purpose: a `syn` round-trip would return the tokens, not the
/// source — no comments, no formatting, no `#[rustfmt::skip]` block as written.
fn print_source(ctx: &AnalysisCtx, file: &str, start: usize, end: usize, opts: &ShowOpts) {
    print_range(ctx, file, start, end, opts.max_lines, opts.number, None);
    if ctx.out.format == Format::Json {
        return;
    }
    if let Some(budget) = cut_budget(opts.max_lines) {
        let cut_at = start + budget;
        if cut_at <= end {
            sketch_tail(ctx, file, cut_at, end);
        }
    }
}

/// [`print_source`] with the two extras a non-`show` caller needs: an explicit
/// `max_lines` (rather than one read off a [`ShowOpts`] it has no reason to
/// build) and an optional line to mark with `>`.
///
/// Shared rather than copied because the `--max-lines` cut is the part with a
/// contract: it names the lines it dropped and the flag that lifts them. A
/// second implementation would be a second chance to truncate in silence.
pub(crate) fn print_range(
    ctx: &AnalysisCtx,
    file: &str,
    start: usize,
    end: usize,
    max_lines: Option<usize>,
    number: bool,
    mark: Option<usize>,
) {
    print_range_marked(ctx, file, start, end, max_lines, number, mark.as_slice());
}

/// As [`print_range`], marking *every* listed line with `>`.
///
/// One body can hold several sites of the same target, and printing it once per
/// site is the same body twice with no way to tell the copies apart:
/// `contract-drift render::render_full` printed `cmd::tune`'s 25 shown lines
/// twice under `--top 18`, spending two of eighteen caller slots on one caller.
pub(crate) fn print_range_marked(
    ctx: &AnalysisCtx,
    file: &str,
    start: usize,
    end: usize,
    max_lines: Option<usize>,
    number: bool,
    marks: &[usize],
) {
    let Ok(src) = std::fs::read_to_string(file) else {
        ctx.out.note(&format!("note: could not read {}", file));
        return;
    };
    let lines: Vec<&str> = src.lines().collect();
    let lo = start.saturating_sub(1);
    let hi = end.min(lines.len());
    if lo >= hi {
        return;
    }
    // `--max-lines` cuts here rather than in a pipe, so the cut can say where
    // it happened and what is left. A silent truncation of a body is the same
    // class of wrong answer as a guessed line range — and a caller who fears an
    // unbounded dump writes that silent truncation themselves, which is why the
    // bound has a default rather than waiting to be asked for.
    let budget = match max_lines {
        // `--max-lines 0` is the explicit "all of it".
        Some(0) => None,
        Some(n) => Some(n),
        None => Some(DEFAULT_MAX_LINES),
    };
    let cut = budget.map_or(hi, |n| (lo + n).min(hi));
    let dropped = hi - cut;
    if ctx.out.format == Format::Json {
        let body: Vec<String> = lines[lo..cut].iter().map(|l| (*l).to_string()).collect();
        let mut cells: Vec<(&'static str, Val)> = vec![("source", Val::List(body))];
        if dropped > 0 {
            cells.push(("truncated", Val::from(dropped)));
        }
        ctx.out.row(cells);
        return;
    }
    for (i, l) in lines[lo..cut].iter().enumerate() {
        let n = lo + i + 1;
        let gutter = if marks.is_empty() {
            ""
        } else if marks.contains(&n) {
            "> "
        } else {
            "  "
        };
        if number {
            ctx.out.line(&format!("{}{:>5}| {}", gutter, n, l));
        } else {
            ctx.out.line(&format!("{}{}", gutter, l));
        }
    }
    // Via `ctx.out.line`, so it lands on stdout with the rows: this is the one
    // line that must survive whatever the caller wrapped the command in.
    if dropped > 0 {
        // The number that finishes the job, not a constant. This read
        // `--max-lines 480` whether three lines were left or three hundred,
        // because it was `max(shown × 2, 480)` and the floor always won — so
        // the advice was wrong in both directions at once: far more than a
        // reader needs for a short tail, and still short of the whole for a
        // long one. Naming `hi - lo` means the suggested value always shows
        // exactly the rest.
        ctx.out.line(&format!(
            "… {} more line(s) to {} — `--max-lines {}` for the rest, `--max-lines 0` for all of it",
            dropped,
            hi,
            hi - lo
        ));
    }
}

/// One header row naming the item, so a reader (or a JSON consumer) knows what
/// the source that follows actually is.
fn header(ctx: &AnalysisCtx, d: &Defn, range: Option<(usize, usize)>) {
    row!(
        ctx.out,
        "kind" => d.kind,
        "vis" => d.vis,
        "name" => d.qpath.clone(),
        "at" => at(d, range),
    );
}

/// `Enum::Variant` — the one target shaped like an item that the index does not
/// hold, resolved on demand.
///
/// Variants are deliberately absent from [`NameIndex`](crate::index::NameIndex):
/// putting them in would mean `lookup("Circle")` answering with a variant, and
/// every command that resolves a name would inherit the ambiguity. But a variant
/// is exactly what a reader asks to see in a clap-derive CLI, where the variant
/// *is* the unit — one `Command::Outline` carries a dozen documented `#[arg]`
/// fields. The escape observed was
///
/// ```text
/// sed -n "$(grep -n 'Outline {' src/cli.rs | head -1 | cut -d: -f1),+70p" src/cli.rs
/// ```
///
/// which is this command's own module-header idiom, `+70` guess and all, for
/// the one target it could not resolve.
///
/// Synthesised rather than indexed, so the cost lands only on a query that has
/// already failed the normal lookup: `kind` is `"variant"`, which
/// [`sig_shape`] treats as `Whole`, so `--part sig` prints the declaration and
/// `--part full` prints it with its docs.
fn variant_defns(ctx: &AnalysisCtx, query: &str) -> Vec<Defn> {
    let want_variant = last_segment(query);
    let enum_path = module_of_path(query);
    if enum_path.is_empty() {
        return Vec::new();
    }
    let want_enum = last_segment(enum_path);

    struct V<'a> {
        want_enum: &'a str,
        want_variant: &'a str,
        file: &'a str,
        scope: crate::ast::ScopeTracker,
        out: Vec<Defn>,
    }
    impl<'ast> Visit<'ast> for V<'_> {
        fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
            self.scope.enter_mod(m.ident.to_string());
            syn::visit::visit_item_mod(self, m);
            self.scope.leave_mod();
        }
        fn visit_item_enum(&mut self, e: &'ast syn::ItemEnum) {
            if e.ident != self.want_enum {
                return;
            }
            let enum_qpath = self.scope.qualify(&e.ident.to_string());
            for v in &e.variants {
                if v.ident != self.want_variant {
                    continue;
                }
                let decl = crate::ast::line_of(&v.ident);
                let ext = crate::ast::extent_of(v, &v.attrs, decl);
                self.out.push(Defn {
                    kind: "variant",
                    name: v.ident.to_string(),
                    qpath: format!("{}::{}", enum_qpath, v.ident),
                    file: self.file.to_string(),
                    line: ext.decl,
                    doc_start: ext.doc_start,
                    end: ext.end,
                    // A variant has no body to cut away from a signature, so
                    // `--part sig` and `--part full` are the same range.
                    sig_end: ext.end,
                    doc: crate::ast::doc_summary(&v.attrs),
                    depth: 0,
                    // Variants inherit the enum's visibility; they have none of
                    // their own to report.
                    vis: crate::ast::vis_str(&e.vis),
                    module: self.scope.module.clone(),
                    owner: Some(e.ident.to_string()),
                    trait_name: None,
                    in_trait_impl: false,
                    allow_dead: false,
                    is_exported: false,
                    is_test: false,
                });
            }
        }
    }

    let mut out = Vec::new();
    for f in ctx.files {
        let mut v = V {
            want_enum,
            want_variant,
            file: &crate::parse::display_path(&f.path),
            scope: crate::ast::ScopeTracker::new(f.module.as_str()),
            out: Vec::new(),
        };
        v.visit_file(&f.ast);
        out.extend(v.out);
    }
    out
}

/// A fn nested in another fn's body, named through it the way rows name it:
/// `secrets::DirStore::names_under::walk` (FIELD_REPORTS 2026-12-07 #38).
/// The index holds items, not the fns inside their bodies, so the prefix is
/// resolved as an item (or, for deeper nesting, as a nested fn itself) and its
/// body searched for the last segment.
fn nested_fn_defns(ctx: &AnalysisCtx, query: &str) -> Vec<Defn> {
    let want = last_segment(query);
    let outer_path = module_of_path(query);
    if outer_path.is_empty() {
        return Vec::new();
    }
    let mut outers: Vec<Defn> = ctx
        .idx
        .lookup(outer_path)
        .into_iter()
        .filter(|d| matches!(d.kind, "fn" | "impl-fn" | "trait-fn"))
        .cloned()
        .collect();
    if outers.is_empty() {
        outers = nested_fn_defns(ctx, outer_path);
    }

    /// The fns directly inside one fn's body, closures and nested fns'
    /// own bodies not entered.
    struct V<'a> {
        want: &'a str,
        within: (usize, usize),
        found: Vec<&'a syn::ItemFn>,
    }
    impl<'a> Visit<'a> for V<'a> {
        fn visit_item_fn(&mut self, f: &'a syn::ItemFn) {
            let line = crate::ast::line_of(&f.sig.ident);
            if f.sig.ident == self.want && self.within.0 < line && line <= self.within.1 {
                self.found.push(f);
            }
            syn::visit::visit_item_fn(self, f);
        }
    }

    let mut out = Vec::new();
    for outer in &outers {
        let Some(file) = ctx
            .files
            .iter()
            .find(|f| crate::parse::display_path(&f.path) == outer.file)
        else {
            continue;
        };
        let mut v = V {
            want,
            within: (outer.line, outer.end),
            found: Vec::new(),
        };
        v.visit_file(&file.ast);
        for f in v.found {
            let decl = crate::ast::line_of(&f.sig.ident);
            let ext = crate::ast::extent_of(f, &f.attrs, decl);
            out.push(Defn {
                kind: "fn",
                name: f.sig.ident.to_string(),
                qpath: format!("{}::{}", outer.qpath, f.sig.ident),
                file: outer.file.clone(),
                line: ext.decl,
                doc_start: ext.doc_start,
                end: ext.end,
                sig_end: crate::ast::sig_end(&f.sig, ext.decl),
                doc: crate::ast::doc_summary(&f.attrs),
                depth: outer.depth + 1,
                vis: crate::ast::vis_str(&f.vis),
                module: outer.module.clone(),
                owner: None,
                trait_name: None,
                in_trait_impl: false,
                allow_dead: false,
                is_exported: false,
                is_test: false,
            });
        }
    }
    out
}

/// Resolve `query` to the items it names, in source order.
///
/// Split from the printing because they fail differently: everything here ends
/// in either a set of items or a `TargetNotFound` with an explanation of *why*
/// nothing matched, and there are four distinct reasons. Interleaving that with
/// the rendering was what put this command over the tool's own complexity gate.
///
/// Returns owned `Defn`s because one of the four outcomes — an `Enum::Variant`
/// — is built here rather than borrowed from the index. A handful of clones per
/// query against a whole-tree parse is not a cost worth an arena.
fn resolve(ctx: &AnalysisCtx, query: &str, opts: &ShowOpts) -> anyhow::Result<Vec<Defn>> {
    let found = ctx.idx.lookup(query);
    let mut hits: Vec<Defn> = found
        .iter()
        .filter(|d| opts.kind.is_none_or(|k| d.kind == k))
        .map(|d| (*d).clone())
        .collect();

    // `--kind impl` on a type name means "that type's impl blocks", and an
    // `impl` header's `qpath` is the rendered `impl Trait for Type` line rather
    // than a module path — so the index can never reach one through a
    // *qualified* query, and the kind filter emptied a perfectly good hit.
    //
    // The trap this closes: every other note in this command tells the reader
    // to re-run with the qualified name, and `note_impl_blocks` tells them
    // `show <Type> --kind impl` prints the blocks. Following both at once —
    // `show crates::features::dag::Dag --kind impl` — printed nothing at all,
    // and the session that hit it fell back to `grep -n "fn order" | sed -n`,
    // which is the one outcome this tool exists to prevent.
    if hits.is_empty() && opts.kind == Some("impl") {
        let blocks = impl_blocks_of(ctx, &found);
        if !blocks.is_empty() {
            hits = blocks;
        }
    }

    // The name resolved and `--kind` then emptied it. Saying "no item named X"
    // here would be a lie that sends the reader hunting for a typo they did not
    // make, so name the kinds that actually exist.
    if hits.is_empty() && !found.is_empty() {
        let mut kinds: Vec<&str> = found.iter().map(|d| d.kind).collect();
        kinds.sort_unstable();
        kinds.dedup();
        let want = opts.kind.unwrap_or("?");
        ctx.out.note(&format!(
            "note: `{}` exists but not as {} `{}` — it is: {}",
            query,
            crate::context::article(want),
            want,
            kinds.join(", ")
        ));
        return Err(TargetNotFound::err("item", query));
    }
    // Not an item — but `Enum::Variant` is shaped like one and is not indexed.
    // Asked before `not_found` so a reader who spelled a real target correctly
    // gets it, and after the index so no variant can shadow an item.
    if hits.is_empty() && opts.kind.is_none_or(|k| k == "variant") {
        hits = variant_defns(ctx, query);
    }
    if hits.is_empty() && opts.kind.is_none_or(|k| k == "fn") {
        hits = nested_fn_defns(ctx, query);
    }
    if hits.is_empty() {
        return not_found(ctx, query).map(|()| Vec::new());
    }

    // An `impl` header and its methods both answer to the type name. Listing
    // the block alongside every method it contains is not an ambiguity a reader
    // needs to resolve, so a query that names a type prefers the type.
    if hits.len() > 1 && !query.contains("::") {
        let named: Vec<Defn> = hits
            .iter()
            .filter(|d| d.name == last_segment(query))
            .cloned()
            .collect();
        if !named.is_empty() {
            hits = named;
        }
    }
    // A type and its own `impl` blocks answer to one name, and that is not an
    // ambiguity either: the reader asked for `Aabb` and there is one `Aabb`.
    // Twelve `show <Type>` calls in four days of one project's sessions got a
    // two-row list instead of the struct, and each cost a second call or a
    // `sed -n` on the range the list had just printed. The impls are still
    // named — under the type, where the reader is about to want them.
    if hits.len() > 1 && opts.kind.is_none() && !opts.all {
        let types: Vec<&Defn> = hits.iter().filter(|d| is_type(d.kind)).collect();
        if let [t] = types[..] {
            let own = t.name.clone();
            if hits.iter().all(|d| {
                is_type(d.kind) || (d.kind == "impl" && d.owner.as_deref() == Some(own.as_str()))
            }) {
                hits.retain(|d| is_type(d.kind));
            }
        }
    }
    hits.sort_by(|a, b| a.file.cmp(&b.file).then_with(|| a.line.cmp(&b.line)));
    hits.dedup_by(|a, b| a.file == b.file && a.line == b.line && a.kind == b.kind);
    Ok(hits)
}

/// The kinds an `impl` block can belong to.
fn is_type(kind: &str) -> bool {
    matches!(kind, "struct" | "enum" | "trait" | "type")
}

/// The `impl` blocks belonging to the type declarations in `found`.
///
/// Needed because an impl header is indexed under its rendered
/// `impl Trait for Type` line, not under a module path: `lookup` finds it from
/// a bare `Type` and never from `module::Type`. The owner name is the only
/// link, so where that name is ambiguous tree-wide the search is confined to
/// the declaration's own file and module — crediting `parse::Scope`'s impls to
/// `suppress::Scope` would be a wrong answer of exactly the kind a qualified
/// query was written to avoid.
fn impl_blocks_of(ctx: &AnalysisCtx, found: &[&Defn]) -> Vec<Defn> {
    let mut out: Vec<Defn> = Vec::new();
    for decl in found.iter().filter(|d| is_type(d.kind)) {
        let ambiguous = ctx
            .idx
            .iter()
            .filter(|d| is_type(d.kind) && d.name == decl.name)
            .count()
            > 1;
        out.extend(
            ctx.idx
                .iter()
                .filter(|i| i.kind == "impl" && i.owner.as_deref() == Some(decl.name.as_str()))
                .filter(|i| !ambiguous || i.file == decl.file || i.module == decl.module)
                .cloned(),
        );
    }
    out
}

/// After printing a type, name its `impl` blocks: where they are, how many fns
/// each holds, and the two commands that print them. Under `--all` they were
/// printed already.
fn note_impl_blocks(ctx: &AnalysisCtx, d: &Defn, opts: &ShowOpts) {
    if !is_type(d.kind) || opts.all {
        return;
    }
    let impls: Vec<&Defn> = ctx
        .idx
        .iter()
        .filter(|i| i.kind == "impl" && i.owner.as_deref() == Some(d.name.as_str()))
        .collect();
    if impls.is_empty() {
        return;
    }
    // Spell the rerun with the path that resolves. Where the bare name is
    // ambiguous the note's own command answered with every same-named type's
    // blocks, and a reader who narrowed it themselves — the thing every other
    // note here tells them to do — used to get nothing back.
    let rerun = if ctx
        .idx
        .lookup(&d.name)
        .iter()
        .filter(|o| is_type(o.kind))
        .count()
        > 1
    {
        d.qpath.as_str()
    } else {
        d.name.as_str()
    };
    let described: Vec<String> = impls
        .iter()
        .map(|i| {
            let fns = ctx
                .idx
                .iter()
                .filter(|m| {
                    m.kind == "impl-fn" && m.file == i.file && i.line <= m.line && m.line <= i.end
                })
                .count();
            format!(
                "{} {}:{}-{} ({} fn(s))",
                i.qpath, i.file, i.line, i.end, fns
            )
        })
        .collect();
    ctx.out.note(&format!(
        "note: {} impl block(s) for `{}` — {}. `show {} --kind impl` prints them; `outline {}` \
         lists their members.",
        impls.len(),
        d.name,
        described.join(", "),
        rerun,
        d.file
    ));
}

/// Say when a qualified query resolved past same-named items elsewhere.
///
/// The trap this closes: `clones` reports a duplicated fn by its *qualified*
/// path, so the obvious next command is `show <that path>` — which returns the
/// one copy and says nothing about the other seven. That reads as a complete
/// answer, and the way out was to abandon the tool and `grep -rn "fn name"`.
/// One line naming the count turns the narrow answer into a signposted one.
///
/// Called after the rows rather than during resolution. It was in `resolve`,
/// which is where the fact is discovered — and under the `2>&1` a reader
/// actually writes that put it a line *above* the header it qualifies, reading
/// as though the tool had answered before it was asked. A note about a result
/// goes under the result.
fn note_siblings(ctx: &AnalysisCtx, query: &str, hits: &[Defn]) {
    let bare = last_segment(query);
    // Only for a query that narrowed: a bare-name query already listed them.
    if query == bare {
        return;
    }
    // A variant's bare name is not an index key, so `lookup` would answer with
    // whatever unrelated item happens to share it — `show Command::Show` would
    // report "1 other item also named `Show`" and mean the `Show` args struct.
    if hits.iter().any(|d| d.kind == "variant") {
        return;
    }
    let others = ctx.idx.lookup(bare).len().saturating_sub(hits.len());
    if others == 0 {
        return;
    }
    ctx.out.note(&format!(
        "note: {} other item(s) in the tree are also named `{}` — `show {} --all` prints \
         every copy, `clones` compares them",
        others, bare, bare
    ));
}

/// Lines of source above which the print announces its own size first.
///
/// Chosen against the pipes people actually write — `head -20` through
/// `head -200`. Under 40 lines a `| head -N` rarely cuts anything, and a note
/// on every small item would be noise on the most-used command in the tool.
const ANNOUNCE_SIZE_ABOVE: usize = 40;

/// Print one resolved item: its header row, then whatever `--part` asked for.
fn show_one(ctx: &AnalysisCtx, d: &Defn, opts: &ShowOpts) {
    let range = range_of(d, opts);
    header(ctx, d, range);
    note_size_and_route(ctx, d, range, opts);
    match range {
        Some((start, end)) if prints_source(opts.part) => {
            print_source(ctx, &d.file, start, end, opts)
        }
        // A `--part doc` on an item with no doc. The header row already said the
        // item exists, so the only thing left to report is the absence — silence
        // here would read as "the command failed".
        None => ctx
            .out
            .note(&format!("note: `{}` has no doc comment", d.qpath)),
        _ => {}
    }
    note_container_sig(ctx, d, opts);
    note_field_route(ctx, d);
    note_impl_blocks(ctx, d, opts);
}

/// Say how much source is coming, *before* it comes — and for an enum, name the
/// command that answers the same question in one line per variant.
///
/// Every other note in this file is printed under the thing it qualifies, which
/// is right for a remark about a result. This one is not a remark about the
/// result; it is a warning that the result is about to be longer than the
/// reader's pipe. [`DEFAULT_MAX_LINES`] already documents that seventeen of
/// twenty invocations in one session were piped and five were cut — and a note
/// placed after the body is cut by the very pipe it is warning about. Under the
/// `2>&1 | head -N` an agent actually writes, this lands on line two and
/// survives.
///
/// The header row carries `file:start-end` and so has always *implied* the
/// count. It was implied at `show scene::Kind` — a 161-line enum read under
/// `head -120`, which cut mid-variant, after which the reader analysed a
/// truncated variant list without ever learning it was truncated. Arithmetic a
/// reader has to do is a fact the tool did not report.
fn note_size_and_route(
    ctx: &AnalysisCtx,
    d: &Defn,
    range: Option<(usize, usize)>,
    opts: &ShowOpts,
) {
    if !prints_source(opts.part) {
        return;
    }
    let Some((start, end)) = range else { return };
    let lines = end.saturating_sub(start) + 1;
    if lines <= ANNOUNCE_SIZE_ABOVE {
        return;
    }
    // For an enum the compact route is not "read less of this", it is a
    // different command with a complete answer: one row per variant, plus the
    // ctor and match sites, immune to any `head`.
    if d.kind == "enum" {
        ctx.out.note(&format!(
            "note: {} line(s) of source follow — `variants {}` lists them one per line, \
             with their construction and match sites.",
            lines, d.qpath
        ));
        return;
    }
    // Only when this print is actually going to stop short. The old note fired
    // on every item over forty lines — under `--max-lines 0` included, where
    // nothing was bounded — and read as "the tool is cutting me": one project's
    // sessions answered it with `--max-lines 0 | head -80` twenty-six times,
    // lifting the cap and then cutting by hand. A reader who wanted less of a
    // long fn is offered less; one who wanted all of it is not warned about a
    // cut that will not happen.
    let Some(budget) = cut_budget(opts.max_lines) else {
        return;
    };
    if lines <= budget {
        return;
    }
    ctx.out.note(&format!(
        "note: {} line(s) — printing the first {}, then a sketch of the rest. `--max-lines 0` \
         prints all of it, `--max-lines 60` less, `--part sig` the signature alone.",
        lines, budget
    ));
}

/// The per-item line budget `max_lines` means: `None` for "all of it".
fn cut_budget(max_lines: Option<usize>) -> Option<usize> {
    match max_lines {
        Some(0) => None,
        Some(n) => Some(n),
        None => Some(DEFAULT_MAX_LINES),
    }
}

/// Lines of the dropped tail the sketch will list before saying how many more.
const SKETCH_LINES: usize = 30;

/// After a cut, the shape of what was dropped: the comments and control-flow
/// lines at the body's top level, numbered. It is what a reader builds by
/// hand when the cut lands — one session wrote a 500-line fn to a temp file
/// with `--max-lines 0` and grepped it for `^    // \|^    if \|^    for ` to
/// get exactly this.
fn sketch_tail(ctx: &AnalysisCtx, file: &str, cut_from: usize, end: usize) {
    // unruster: ok(error-swallows/let-else-ok) 2026-12-06 — a sketch under a range `show`
    // has already printed; an unreadable file adds no sketch and changes nothing printed.
    let Ok(src) = std::fs::read_to_string(file) else {
        return;
    };
    let lines: Vec<&str> = src.lines().collect();
    if cut_from == 0 || cut_from > end || end > lines.len() {
        return;
    }
    let tail = &lines[cut_from - 1..end];
    // The body's own indent: the shallowest non-blank line in the tail that is
    // not the closing brace. Anything deeper is inside a nested block.
    let indent_of = |l: &str| l.len() - l.trim_start().len();
    let body_indent = tail
        .iter()
        .filter(|l| !l.trim().is_empty() && l.trim() != "}")
        .map(|l| indent_of(l))
        .min()
        .unwrap_or(0);
    let is_landmark = |t: &str| {
        t.starts_with("//")
            || t.starts_with("if ")
            || t.starts_with("} else")
            || t.starts_with("else")
            || t.starts_with("for ")
            || t.starts_with("while ")
            || t.starts_with("loop")
            || t.starts_with("match ")
            || t.starts_with("return")
            || t.starts_with("let ") && (t.contains("= match") || t.contains("= if"))
    };
    let picked: Vec<(usize, &str)> = tail
        .iter()
        .enumerate()
        .filter(|(_, l)| indent_of(l) == body_indent && is_landmark(l.trim()))
        .map(|(i, l)| (cut_from + i, l.trim_end()))
        .collect();
    if picked.is_empty() {
        return;
    }
    ctx.out.line(&format!(
        "(sketch of lines {}-{}: comments and control flow at the body's top level)",
        cut_from, end
    ));
    for (n, l) in picked.iter().take(SKETCH_LINES) {
        ctx.out.line(&format!("  {:>5}| {}", n, l));
    }
    if picked.len() > SKETCH_LINES {
        ctx.out.line(&format!(
            "  … {} more landmark(s)",
            picked.len() - SKETCH_LINES
        ));
    }
}

/// After printing a struct, name the two commands that answer the question a
/// reader almost always asks next: is this field used, and where.
///
/// The observed miss, verbatim from one session:
///
/// ```text
/// unruster show measure::Opened … ; echo "=== field uses ==="; \
///   grep -rn "\.cost\b|cost:" src/ --include="*.rs" | head
/// ```
///
/// The step was *labelled* "field uses" while a grep was written for it, and
/// the grep's top hit was a doc comment rather than a field use. `fields` and
/// `field-uses` were both there. Only for a struct, and only for a print that
/// actually showed the fields, so it lands exactly where the next question is.
fn note_field_route(ctx: &AnalysisCtx, d: &Defn) {
    if d.kind != "struct" {
        return;
    }
    // Once per run: the sentence names its subject, so the plain text-dedup
    // never fires and a `show` over several structs printed one copy each.
    ctx.out.note_once(
        "field-route",
        &format!(
            "note: `fields {}` lists these with read/write/init counts, and \
             `field-uses {} <field>` gives the sites — both take this qualified name.",
            d.qpath, d.qpath
        ),
    );
}

/// `--part sig` on an `impl`/`trait`/`mod` prints its header line and stops.
///
/// That range is honest — a container has no signature past its own first line
/// — but a lone `impl Mask {` answers no question anyone asked it, and silence
/// about that reads as "there was nothing more". The observed escape was
/// `unruster impls | grep -A30 "impl Mask"`, which returns the thirty rows that
/// happen to sort after `Mask` rather than any of its members. Both commands
/// that would have worked are named here, at the moment the reader needs them.
fn note_container_sig(ctx: &AnalysisCtx, d: &Defn, opts: &ShowOpts) {
    if opts.part != Part::Sig || !matches!(sig_shape(d.kind), SigShape::Container) {
        return;
    }
    ctx.out.note(&format!(
        "note: `{}` is an item container, so its signature is the header line above and \
         nothing more. `outline {}` lists its members with their spans{}; `--part full` \
         prints the block.",
        d.qpath,
        d.file,
        match (d.kind, d.owner.as_deref()) {
            ("impl", Some(t)) => format!(", `impls --of {}` its other blocks", t),
            _ => String::new(),
        }
    ));
}

/// Render one query's resolved matches. Returns how many rows it emitted.
fn emit_hits(ctx: &AnalysisCtx, query: &str, hits: &[Defn], opts: &ShowOpts) -> usize {
    // More than one match and no `--all`: list them rather than print them.
    // Concatenating four function bodies under one header is the failure mode
    // this command was built to remove — the reader cannot tell where one ends.
    // Each listed row carries the qualified path that would have selected it.
    if hits.len() > 1 && !opts.all {
        ctx.out.note(&format!(
            "note: `{}` names {} items — showing the list. Re-run with the qualified \
             name from the `name` column (or `--kind <kind>`, or `--all`) to print one.",
            query,
            hits.len()
        ));
        for d in hits {
            // The item's extent, not `range_of` — see `extent_of`. Nothing is
            // printed below these rows, so the span is a fact about the item
            // rather than a promise about the output.
            header(ctx, d, extent_of(d));
        }
        note_siblings(ctx, query, hits);
        return hits.len();
    }
    for (i, d) in hits.iter().enumerate() {
        // Blank line between concatenated items so `--all` output is readable.
        if i > 0 && ctx.out.format != Format::Json {
            ctx.out.line("");
        }
        show_one(ctx, d, opts);
    }
    note_siblings(ctx, query, hits);
    hits.len()
}

/// Resolve and print every `query`.
///
/// Taking more than one name is what makes this usable for the bulk case. An
/// agent needing the start line of 115 named items sized the job as "115 calls,
/// slow but manageable" and went looking for another way — each call re-walks
/// and re-parses the whole tree, so the parse, not the lookup, is the cost.
/// One invocation pays it once.
pub fn run(ctx: &AnalysisCtx, queries: &[String], opts: &ShowOpts) -> anyhow::Result<usize> {
    let single = queries.len() == 1;
    let mut shown = 0usize;
    let mut missed = 0usize;
    let mut first = true;
    for q in queries {
        let hits = match resolve(ctx, q, opts) {
            Ok(h) => h,
            // A batch keeps going. One unknown name must not cost the other 114
            // lookups the single call existed to save — `resolve` has already
            // said what was wrong with this one.
            Err(e) if single => return Err(e),
            Err(_) => {
                missed += 1;
                continue;
            }
        };
        if !first && ctx.out.format != Format::Json {
            ctx.out.line("");
        }
        first = false;
        shown += emit_hits(ctx, q, &hits, opts);
    }
    // Every name missed: the run answered nothing, which is the exit-2 case
    // whether it was asked for one name or a hundred.
    if missed == queries.len() {
        return Err(TargetNotFound::err("item", &queries.join(", ")));
    }
    // One name, one item, nothing missed: the header row said it all.
    if single && shown == 1 && missed == 0 {
        return Ok(shown);
    }
    ctx.out.summary(&format!(
        "({} item(s) from {} name(s){})",
        shown,
        queries.len(),
        if missed > 0 {
            format!("; {} unresolved", missed)
        } else {
            String::new()
        }
    ));
    Ok(shown)
}

/// Nothing matched: say why before giving up.
///
/// Defers to [`AnalysisCtx::unknown_target`] rather than phrasing its own
/// version. `show` had a near-name list first and the shared one came later,
/// which left two implementations of the same sentence — and only one of them
/// learned to check for a closure, or to put the answer where `2>/dev/null`
/// cannot erase it. Exits 2, the same code every other unknown target uses.
fn not_found(ctx: &AnalysisCtx, query: &str) -> anyhow::Result<()> {
    Err(ctx.unknown_target("item named", query))
}
