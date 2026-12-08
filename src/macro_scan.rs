use std::collections::HashSet;
use std::sync::Mutex;

use proc_macro2::{TokenStream, TokenTree};
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;

/// Macro bodies whose tokens could not be parsed as expressions — code inside
/// them was NOT analyzed. Surfaced by main as a blind-spot count so "0
/// findings" is never silently mistaken for "0 findings in code we couldn't
/// see". (Quoting macros like `quote!` are skipped on purpose and not counted.)
///
/// Keyed by **file** plus (line, column, token hash). The file used to be
/// absent, so two identical macros at the same line and column in different
/// files collided into one entry and the count silently ran low — an
/// undercount in the one number whose whole job is to bound what the run did
/// not see.
/// (file, line, column, macro name, body tokens). The name is carried so the
/// listing can say *which* macro is dark — a bare count is a fact nobody can
/// act on, and on a real 6k-item codebase "45 macro bodies" left the reader
/// writing "a `dbg_log!`/`format!`-heavy region could be hiding something none
/// of this saw" with no way to check. The body is carried so a query can ask
/// whether the dark region names *its* target — see [`blind_spots_naming`].
type BlindSpot = (String, usize, usize, String, String);
static UNPARSED_MACRO_BODIES: Mutex<Option<HashSet<BlindSpot>>> = Mutex::new(None);

/// `view!` and `json!` bodies the survey read with a markup reader
/// ([`crate::markup`]) rather than as plain expressions. Their Rust is analysed
/// but the reading is BEST-EFFORT, so `blind-spots` says how many there were
/// instead of letting them pass as ordinary, fully parsed code.
static MARKUP_BODIES: Mutex<Option<HashSet<BlindSpot>>> = Mutex::new(None);

/// Set once [`survey`] has walked the tree. After that the count is a closed
/// property of the scanned files and incidental visits must not extend it.
///
/// Before this existed, the counter accumulated as checks happened to reach
/// macros, so the number was a function of *which checks ran*: the same tree at
/// the same commit reported 21 under `audit`, 18 under `error-swallows` and 17
/// under `enum-coverage`, while the note claimed each was the count of macro
/// bodies in the code. Three answers to one question reads as instability in
/// exactly the number a reader has to trust.
static SURVEYED: Mutex<bool> = Mutex::new(false);

fn record_blind_spot(m: &syn::Macro) {
    // Outside the survey the visit set is arbitrary, so recording would make
    // the total depend on the subcommand. `survey` has already seen every
    // macro in the tree; there is nothing here it missed.
    if *SURVEYED.lock().unwrap() {
        return;
    }
    record_in(m, "");
}

fn record_in(m: &syn::Macro, file: &str) {
    let key = key_of(m, file);
    let mut guard = UNPARSED_MACRO_BODIES.lock().unwrap();
    guard.get_or_insert_with(HashSet::new).insert(key);
}

fn key_of(m: &syn::Macro, file: &str) -> BlindSpot {
    let start = m.path.span().start();
    let name = m
        .path
        .segments
        .last()
        .map(|s| format!("{}!", s.ident))
        .unwrap_or_else(|| "?!".to_string());
    (
        file.to_string(),
        start.line,
        start.column,
        name,
        m.tokens.to_string(),
    )
}

/// Walk every macro in the scanned tree and record the ones that resist
/// expression parsing, then seal the count.
///
/// Called once, from `main`, immediately after parsing — so every subcommand
/// reports the same number for the same tree, and that number is the whole
/// tree's rather than whatever subset the chosen checks happened to touch.
pub fn survey(files: &[crate::parse::ParsedFile]) {
    {
        let mut sealed = SURVEYED.lock().unwrap();
        if *sealed {
            return;
        }
        // Recording stays open for the duration of the walk below.
        *sealed = false;
    }
    for f in files {
        let display = crate::parse::display_path(&f.path);
        let mut v = SurveyVisitor {
            file: &display,
            dark: HashSet::new(),
            markup: HashSet::new(),
        };
        syn::visit::Visit::visit_file(&mut v, &f.ast);
        UNPARSED_MACRO_BODIES
            .lock()
            .unwrap()
            .get_or_insert_with(HashSet::new)
            .extend(v.dark);
        MARKUP_BODIES
            .lock()
            .unwrap()
            .get_or_insert_with(HashSet::new)
            .extend(v.markup);
    }
    *SURVEYED.lock().unwrap() = true;
}

/// Classifies every macro exactly as the checks do — same [`read_body`] entry
/// point — so the survey can never disagree with them about what is a blind
/// spot.
///
/// It also descends into the expressions a body yields. A macro nested inside
/// another macro's arguments is not an AST node of the file, so it used to be
/// surveyed by nothing: a dark `json!` inside a `vec![…]`, or a `view!` inside
/// a `view!` (how every Leptos list is written), was neither read nor counted.
struct SurveyVisitor<'a> {
    file: &'a str,
    dark: HashSet<BlindSpot>,
    markup: HashSet<BlindSpot>,
}

impl<'ast> syn::visit::Visit<'ast> for SurveyVisitor<'_> {
    fn visit_macro(&mut self, m: &'ast syn::Macro) {
        if !is_quoting_macro(m) && !is_matches_macro(m) {
            let r = read_body(m);
            if r.dark > 0 {
                self.dark.insert(key_of(m, self.file));
            }
            if is_markup_macro(m) {
                self.markup.insert(key_of(m, self.file));
            }
            for e in &r.exprs {
                self.visit_expr(e);
            }
        }
        syn::visit::visit_macro(self, m);
    }
}

/// Number of distinct macro bodies in the scanned tree that resisted
/// expression parsing.
/// Every blind spot, as `(file, line, macro)`, sorted for a stable listing.
pub fn blind_spot_sites() -> Vec<(String, usize, String)> {
    let guard = UNPARSED_MACRO_BODIES.lock().unwrap();
    let mut out: Vec<(String, usize, String)> = guard
        .as_ref()
        .map(|s| {
            s.iter()
                .map(|(f, l, _, n, _)| (f.clone(), *l, n.clone()))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// The blind spots that bear on a query about `names`, as `(file, line, macro)`.
///
/// A body bears on it when it spells one of the names as an identifier — a
/// call, a field, a type written inside `json!` is exactly what no check saw —
/// or when it sits inside one of `spans`, the items the query is *about*
/// (`callees f` reads `f`'s body, so a dark macro there is a dark part of the
/// answer whatever it names). Everything else is dark code the rows could not
/// have included anyway.
pub fn blind_spots_naming(
    names: &[&str],
    spans: &[(&str, usize, usize)],
) -> Vec<(String, usize, String)> {
    let guard = UNPARSED_MACRO_BODIES.lock().unwrap();
    let mut out: Vec<(String, usize, String)> = guard
        .as_ref()
        .map(|set| {
            set.iter()
                .filter(|(f, l, _, _, body)| {
                    spans
                        .iter()
                        .any(|(sf, lo, hi)| sf == f && (lo..=hi).contains(&l))
                        || body
                            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                            .any(|tok| names.contains(&tok))
                })
                .map(|(f, l, _, n, _)| (f.clone(), *l, n.clone()))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// Blind spots in `files`, counted without touching the sealed tree-wide set.
///
/// The tree-wide count answers "how much of this codebase is dark". This one
/// answers a different question — "how much of it did *this diff* darken" —
/// and it has to be askable of a snapshot at a git ref, which is not the tree
/// [`survey`] sealed. A session went 45 → 49 blind spots while its own dedup
/// edits introduced four macro bodies no check can read, unwarned; the same
/// agent had earlier *declined* a macro-based refactor precisely because macros
/// are known blind spots, so the disclosure already shapes design decisions. It
/// just did not fire when you created one.
pub fn count_in(files: &[crate::parse::ParsedFile], keep: impl Fn(&str) -> bool) -> usize {
    let mut n = 0;
    for f in files {
        let display = crate::parse::display_path(&f.path);
        if !keep(&display) {
            continue;
        }
        let mut v = SurveyVisitor {
            file: &display,
            dark: HashSet::new(),
            markup: HashSet::new(),
        };
        syn::visit::Visit::visit_file(&mut v, &f.ast);
        n += v.dark.len();
    }
    n
}

/// Structured parse of a macro body, when we can recognize the shape.
// `Body` is a transient per-macro return value, consumed immediately and never
// stored in bulk, so the variant size gap doesn't matter — boxing would only
// add indirection.
#[allow(clippy::large_enum_variant)]
pub enum Body {
    /// Best-effort parse of macro args as a list of expressions.
    Exprs(Vec<syn::Expr>),
    /// `matches!(scrutinee, pat)` — scrutinee is an expression, second arg is a pattern.
    Matches { scrutinee: syn::Expr, pat: syn::Pat },
}

/// Parse a macro body into structured form.
///
/// Strategy for the generic `Exprs` case:
/// 1. Try `Punctuated<Expr, ,>` directly (handles `println!("{}", x.f)`, `dbg!(x, y)`, ...).
/// 2. Else split on top-level `,` and `;`, parse each chunk as `Expr` (handles `vec![x.f; n]`).
/// 3. Else parse the whole stream as a single `Expr`.
/// 4. Pieces that fail are silently dropped.
///
/// Special-cases `matches!(e, p)` so the pattern arg isn't mis-treated as an expression.
///
/// Returns `Exprs(vec![])` for "quoting" macros (`quote!`, `parse_quote!`, ...) where
/// inner tokens are TokenStream construction, not real expressions.
pub fn macro_body(m: &syn::Macro) -> Body {
    if is_quoting_macro(m) {
        return Body::Exprs(Vec::new());
    }
    if is_matches_macro(m) {
        if let Some((e, p)) = parse_matches(m) {
            return Body::Matches {
                scrutinee: e,
                pat: p,
            };
        }
    }
    let r = read_body(m);
    if r.dark > 0 {
        record_blind_spot(m);
    }
    Body::Exprs(r.exprs)
}

/// What one macro body yields: the expressions read out of it, and how many
/// pieces of it stayed unread. A body with `dark > 0` is a blind spot even
/// when some expressions were recovered — a half-read `view!` must not pass
/// for a read one.
#[derive(Default)]
pub struct Reading {
    pub exprs: Vec<syn::Expr>,
    pub dark: usize,
}

/// Read a macro body: with a markup reader for `view!` (Leptos RSX) and
/// `json!`, otherwise as an expression list. The one classifier behind the
/// checks, the survey and [`count_in`].
fn read_body(m: &syn::Macro) -> Reading {
    let special = match macro_name(m).as_deref() {
        Some("view") => crate::markup::read_view(&m.tokens),
        Some("json") => crate::markup::read_json(&m.tokens),
        _ => None,
    };
    if let Some(r) = special {
        return r;
    }
    let exprs = parse_exprs(&m.tokens);
    let dark = usize::from(exprs.is_empty() && tokens_have_substance(&m.tokens));
    Reading { exprs, dark }
}

fn macro_name(m: &syn::Macro) -> Option<String> {
    m.path.segments.last().map(|s| s.ident.to_string())
}

/// Read a macro body exactly as the checks do, with its dark count, for a
/// caller that needs to know whether the reading was complete.
pub fn read(m: &syn::Macro) -> Reading {
    if is_quoting_macro(m) {
        return Reading::default();
    }
    let r = read_body(m);
    if r.dark > 0 {
        record_blind_spot(m);
    }
    r
}

pub fn is_markup_macro(m: &syn::Macro) -> bool {
    matches!(macro_name(m).as_deref(), Some("view" | "json"))
}

/// How many `view!`/`json!` bodies the survey read with a markup reader.
pub fn markup_body_count() -> usize {
    MARKUP_BODIES
        .lock()
        .unwrap()
        .as_ref()
        .map_or(0, HashSet::len)
}

/// True if the token stream contains any identifier or literal — pure
/// punctuation (e.g. the type macro `Token![,]`) can never be an expression
/// and must not count as a blind spot.
fn tokens_have_substance(ts: &TokenStream) -> bool {
    ts.clone().into_iter().any(|tt| match tt {
        TokenTree::Ident(_) | TokenTree::Literal(_) => true,
        TokenTree::Group(g) => tokens_have_substance(&g.stream()),
        TokenTree::Punct(_) => false,
    })
}

/// Backwards-compatible convenience: returns just expressions, ignoring any
/// pattern-shaped portion (e.g. of `matches!`).
pub fn macro_exprs(m: &syn::Macro) -> Vec<syn::Expr> {
    match macro_body(m) {
        Body::Exprs(es) => es,
        Body::Matches { scrutinee, .. } => vec![scrutinee],
    }
}

// unruster: ok(error-swallows/.ok) 2026-08-12 — a chunk that will not parse as
// an expression is skipped on purpose; the caller gets the pieces that did
// parse and every unparsed macro body is reported as a blind spot. (Key was
// `if-let-ok` until the body became a `filter_map`; the judgment did not
// change, the spelling of the site did, and the waiver had been inert since.)
/// Both halves of a `key => value` arm, each parsed as an expression.
///
/// Returns empty when the chunk holds no `=>` or when neither half parses, so a
/// caller can fall through to its other strategies unchanged.
fn split_fat_arrow(chunk: &TokenStream) -> Vec<syn::Expr> {
    let parts = split_at_top_level_fat_arrow(chunk);
    if parts.len() < 2 {
        return Vec::new();
    }
    parts
        .into_iter()
        .filter_map(|p| syn::parse2::<syn::Expr>(p).ok())
        .collect()
}

/// Split on a top-level `=>`, i.e. one not nested inside a delimiter. Written
/// separately from [`split_at_top_level`] because `=>` is two joint punctuation
/// tokens rather than one character.
fn split_at_top_level_fat_arrow(tokens: &TokenStream) -> Vec<TokenStream> {
    let mut parts: Vec<TokenStream> = Vec::new();
    let mut cur: Vec<TokenTree> = Vec::new();
    let mut it = tokens.clone().into_iter().peekable();
    while let Some(tt) = it.next() {
        if let TokenTree::Punct(p) = &tt {
            if p.as_char() == '=' && p.spacing() == proc_macro2::Spacing::Joint {
                if let Some(TokenTree::Punct(n)) = it.peek() {
                    if n.as_char() == '>' {
                        it.next();
                        parts.push(cur.drain(..).collect());
                        continue;
                    }
                }
            }
        }
        cur.push(tt);
    }
    parts.push(cur.into_iter().collect());
    parts
}

pub(crate) fn parse_exprs(tokens: &TokenStream) -> Vec<syn::Expr> {
    if let Ok(list) =
        Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated.parse2(tokens.clone())
    {
        return list.into_iter().collect();
    }
    let mut out = Vec::new();
    for chunk in split_at_top_level(tokens, &[',', ';']) {
        if let Ok(expr) = syn::parse2::<syn::Expr>(chunk.clone()) {
            out.push(expr);
            continue;
        }
        // A `key => value` arm. `row!(out, "at" => at(d, range))` parsed to
        // `out` alone and dropped the arm, so `show::at` was called on that
        // very line and reported zero callers — and `row!` is how every
        // command in this tool emits, so the hole was the width of the
        // codebase. Neither side is an expression on its own *with* the `=>`
        // between them; both are without it.
        out.extend(split_fat_arrow(&chunk));
    }
    if !out.is_empty() {
        return out;
    }
    if let Ok(expr) = syn::parse2::<syn::Expr>(tokens.clone()) {
        return vec![expr];
    }
    // Last resort: a body that is a *statement sequence* rather than an
    // expression list. `tokio::select! { … }`, `bitflags! { … }` and any macro
    // taking a block of code fail every attempt above — a `let` binding is not
    // an expression and splitting on `;` leaves half-statements — so they were
    // recorded as blind spots and analyzed by nothing. Parsing them as
    // statements recovers every expression they contain.
    exprs_of_stmts(tokens)
}

/// Parse `tokens` as a sequence of statements and return the expressions in
/// them. Empty when the stream is not statement-shaped either.
fn exprs_of_stmts(tokens: &TokenStream) -> Vec<syn::Expr> {
    let Ok(stmts) = syn::Block::parse_within.parse2(tokens.clone()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for st in stmts {
        match st {
            syn::Stmt::Expr(e, _) => out.push(e),
            // The initialiser is the part that can contain a call worth seeing;
            // `let x;` contributes nothing and is not a failure to parse.
            syn::Stmt::Local(l) => {
                if let Some(init) = l.init {
                    out.push(*init.expr);
                    if let Some((_, diverge)) = init.diverge {
                        out.push(*diverge);
                    }
                }
            }
            // A nested item or macro: its own body is visited by the AST walk
            // that owns this file, so nothing is lost by not descending here.
            syn::Stmt::Item(_) | syn::Stmt::Macro(_) => {}
        }
    }
    out
}

fn parse_matches(m: &syn::Macro) -> Option<(syn::Expr, syn::Pat)> {
    let chunks = split_at_top_level(&m.tokens, &[',']);
    if chunks.len() < 2 {
        return None;
    }
    let scrutinee = syn::parse2::<syn::Expr>(chunks[0].clone()).ok()?;
    // The pattern chunk may have a trailing `if <guard>`; strip it before parsing.
    let pat_tokens = strip_match_guard(&chunks[1]);
    let pat = syn::Pat::parse_multi_with_leading_vert
        .parse2(pat_tokens)
        .ok()?;
    Some((scrutinee, pat))
}

/// Does this `matches!(e, PAT if guard)` carry an `if` guard?
pub fn matches_has_guard(m: &syn::Macro) -> bool {
    let chunks = split_at_top_level(&m.tokens, &[',']);
    chunks.get(1).is_some_and(|c| {
        c.clone()
            .into_iter()
            .any(|tt| matches!(&tt, TokenTree::Ident(id) if id == "if"))
    })
}

fn strip_match_guard(ts: &TokenStream) -> TokenStream {
    let mut acc: Vec<TokenTree> = Vec::new();
    for tt in ts.clone() {
        if let TokenTree::Ident(id) = &tt {
            if id == "if" {
                break;
            }
        }
        acc.push(tt);
    }
    acc.into_iter().collect()
}

fn is_matches_macro(m: &syn::Macro) -> bool {
    m.path
        .segments
        .last()
        .map(|s| s.ident == "matches")
        .unwrap_or(false)
}

pub fn is_quoting_macro(m: &syn::Macro) -> bool {
    let Some(last) = m.path.segments.last() else {
        return false;
    };
    matches!(
        last.ident.to_string().as_str(),
        "quote" | "quote_spanned" | "parse_quote" | "parse_quote_spanned"
    )
}

pub(crate) fn split_at_top_level(ts: &TokenStream, seps: &[char]) -> Vec<TokenStream> {
    let mut acc: Vec<TokenTree> = Vec::new();
    let mut out: Vec<TokenStream> = Vec::new();
    for tt in ts.clone() {
        match &tt {
            TokenTree::Punct(p) if seps.contains(&p.as_char()) => {
                if !acc.is_empty() {
                    out.push(acc.drain(..).collect());
                }
            }
            _ => acc.push(tt),
        }
    }
    if !acc.is_empty() {
        out.push(acc.into_iter().collect());
    }
    out
}
