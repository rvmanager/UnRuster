//! Files no crate's module tree reaches — dead as a whole, and left out of
//! every check.
//!
//! # Why this exists
//!
//! rustc compiles what a target root reaches through `mod` declarations and
//! nothing else. A `.rs` file no `mod` names is never built, yet a directory
//! walk finds it like any other: KnowBr carried 103 `old_*.rs` files (63,400
//! lines) under a `packs/` directory whose `mod.rs` declared none of them, and
//! `clones`/`near-clones` ranked them as live duplication while `dead-code`
//! said nothing, because their items called one another (FIELD_REPORTS
//! 2026-12-06 #15). The repair those rows suggested, a shared helper, was
//! wrong: the files had to be deleted.
//!
//! # What counts as reached
//!
//! From each target root under a crate's `src/` — `lib.rs`, `main.rs`,
//! `bin/*.rs`, `bin/*/main.rs`, and any `[lib]`/`[[bin]]` `path` the manifest
//! names — every `mod name;` (read before cfg stripping, so a module behind a
//! `#[cfg(windows)]` this run does not take is still reached), every
//! `#[path = "…"]`, every `mod name;` spelled inside a macro body (`cfg_if!`),
//! and every file a string literal ending in `.rs` names inside a macro
//! (`include!`).
//!
//! # When a file is judged at all
//!
//! Only a file under some crate's `src/`, and only when every root that exists
//! there was scanned. Under `--scope tests` the library root is out of scope,
//! and judging the files it reaches would call them all orphans; so would an
//! `--exclude` that hides a root. A file the rule cannot judge is kept, which
//! is the direction that loses a finding rather than inventing one.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use syn::visit::Visit;

/// What one file's source says about which files it reaches. Collected before
/// cfg stripping.
#[derive(Default, Debug, Clone)]
pub struct ModRefs {
    /// One entry per `mod name;`: the candidate paths, in preference order.
    pub mods: Vec<Vec<PathBuf>>,
    /// Per entry of `mods`: is the declaration compiled only for tests
    /// (`#[cfg(test)] mod compat;`, or inside an inline test module)?
    pub test_gated: Vec<bool>,
    /// Per entry of `mods`: does the declaration allow `dead_code` (on the
    /// line itself, an enclosing inline module, or the file's own
    /// `#![allow(dead_code)]`)? rustc applies it to the whole module.
    pub allow_dead: Vec<bool>,
    /// File-name suffixes named by `.rs` string literals inside macros.
    pub included: Vec<String>,
}

/// Every orphan any scan in this run found: display path → path on disk.
static FOUND: Mutex<BTreeMap<String, PathBuf>> = Mutex::new(BTreeMap::new());

/// The orphan files this run found, sorted: each display path, and the path
/// that reads from disk. The waiver scan reads them too, since a `file` row's
/// waiver can only sit in the file itself — nothing else names it
/// (FIELD_REPORTS 2026-12-18 #119).
pub fn found() -> Vec<(String, PathBuf)> {
    FOUND
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(shown, path)| (shown.clone(), path.clone()))
        .collect()
}

/// Off while a scan of something other than the working tree runs — the
/// `--changed-since` snapshot — so its orphans are not reported as this tree's.
static RECORDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Run `f` without recording what it finds.
pub fn without_recording<T>(f: impl FnOnce() -> T) -> T {
    RECORDING.store(false, std::sync::atomic::Ordering::SeqCst);
    let out = f();
    RECORDING.store(true, std::sync::atomic::Ordering::SeqCst);
    out
}

fn record(display: String, path: PathBuf) {
    if RECORDING.load(std::sync::atomic::Ordering::SeqCst) {
        FOUND
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(display, path);
    }
}

/// A file's module path as its crate would spell it: after `src/`, without
/// `.rs`, a `mod.rs` naming its directory.
pub fn module_of(display: &str) -> String {
    let after = display
        .rsplit_once("/src/")
        .map(|(_, r)| r)
        .or_else(|| display.strip_prefix("src/"))
        .unwrap_or(display);
    let trimmed = after
        .strip_suffix("/mod.rs")
        .or_else(|| after.strip_suffix(".rs"))
        .unwrap_or(after);
    trimmed.replace('/', "::")
}

/// Lexically normalise a path: drop `.`, fold `..`. The key every file is
/// compared under.
pub fn normalise_path(p: &Path) -> PathBuf {
    normalise(p)
}

fn normalise(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Is `file` one of the target roots a standard layout makes: `src/lib.rs`,
/// `src/main.rs`, `src/bin/x.rs` or `src/bin/x/main.rs`? A root's `mod x;`
/// resolves beside it, like a `mod.rs`.
pub fn is_root_path(file: &Path) -> bool {
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let parent = file.parent();
    let pname = parent
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let gparent = parent.and_then(Path::parent);
    let gname = gparent
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let ggname = gparent
        .and_then(Path::parent)
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("");
    (pname == "src" && (name == "lib.rs" || name == "main.rs"))
        || (pname == "bin" && gname == "src" && name.ends_with(".rs"))
        || (name == "main.rs" && gname == "bin" && ggname == "src")
}

/// What `file` reaches, read from its AST.
pub fn mod_refs(ast: &syn::File, file: &Path) -> ModRefs {
    let is_root = is_root_path(file);
    struct V<'a> {
        dir: PathBuf,
        /// The directory `mod x;` resolves in, given inline nesting.
        base: Vec<PathBuf>,
        file_dir: &'a Path,
        /// Inline test modules enclosing the visit.
        gated: usize,
        /// Enclosing scopes (the file, inline modules) that allow `dead_code`.
        allowing: usize,
        /// This file's `macro_rules!` that expand to `mod $m;` per
        /// identifier, and whether that `mod` line allows `dead_code`.
        mod_macros: HashMap<String, bool>,
        out: ModRefs,
    }
    impl V<'_> {
        fn here(&self) -> PathBuf {
            self.base
                .last()
                .cloned()
                .unwrap_or_else(|| self.dir.clone())
        }
        fn declare(&mut self, name: &str, path_attr: Option<String>, gated: bool, allow: bool) {
            self.out.test_gated.push(gated || self.gated > 0);
            self.out.allow_dead.push(allow || self.allowing > 0);
            if let Some(p) = path_attr {
                // Relative to the declaring file's directory (outside inline
                // modules), or to the inline module's directory inside one.
                let at = if self.base.is_empty() {
                    self.file_dir.to_path_buf()
                } else {
                    self.here()
                };
                self.out.mods.push(vec![normalise(&at.join(p))]);
                return;
            }
            let here = self.here();
            self.out.mods.push(vec![
                normalise(&here.join(format!("{name}.rs"))),
                normalise(&here.join(name).join("mod.rs")),
            ]);
        }
        fn scan_tokens(&mut self, ts: &TokenStream) {
            let toks: Vec<TokenTree> = ts.clone().into_iter().collect();
            for (i, t) in toks.iter().enumerate() {
                match t {
                    TokenTree::Ident(id) if id == "mod" => {
                        if let (Some(TokenTree::Ident(name)), Some(TokenTree::Punct(p))) =
                            (toks.get(i + 1), toks.get(i + 2))
                        {
                            if p.as_char() == ';' {
                                let allow = attrs_before_allow_dead(&toks, i);
                                self.declare(&name.to_string(), None, false, allow);
                            }
                        }
                    }
                    TokenTree::Literal(l) => {
                        let s = l.to_string();
                        if let Some(inner) = s.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
                            if inner.ends_with(".rs") {
                                self.out
                                    .included
                                    .push(inner.trim_start_matches('/').to_string());
                            }
                        }
                    }
                    TokenTree::Group(g) => self.scan_tokens(&g.stream()),
                    _ => {}
                }
            }
        }
    }
    impl<'ast> Visit<'ast> for V<'_> {
        fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
            let path_attr = m.attrs.iter().find_map(|a| match &a.meta {
                syn::Meta::NameValue(nv) if nv.path.is_ident("path") => match &nv.value {
                    syn::Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Str(s),
                        ..
                    }) => Some(s.value()),
                    _ => None,
                },
                _ => None,
            });
            let name = m.ident.to_string();
            let gated = crate::ast::has_test_attr(&m.attrs);
            // syn keeps an inline module's `#![allow(…)]` in `attrs` too.
            let allow = crate::ast::has_allow_dead_code(&m.attrs);
            match &m.content {
                None => self.declare(&name, path_attr, gated, allow),
                Some((_, items)) => {
                    let next = match path_attr {
                        Some(p) => normalise(&self.here().join(p)),
                        None => self.here().join(&name),
                    };
                    self.base.push(next);
                    self.gated += usize::from(gated);
                    self.allowing += usize::from(allow);
                    for it in items {
                        self.visit_item(it);
                    }
                    self.allowing -= usize::from(allow);
                    self.gated -= usize::from(gated);
                    self.base.pop();
                }
            }
        }
        fn visit_macro(&mut self, m: &'ast syn::Macro) {
            // A call of a `macro_rules!` of this file that declares a module
            // per identifier it is given (FIELD_REPORTS 2026-12-18 #119).
            if let Some(allow) = m
                .path
                .get_ident()
                .and_then(|id| self.mod_macros.get(&id.to_string()).copied())
            {
                if let Some(names) = ident_list(&m.tokens) {
                    for n in names {
                        self.declare(&n, None, false, allow);
                    }
                    return;
                }
            }
            self.scan_tokens(&m.tokens);
        }
    }
    let file_dir = file.parent().unwrap_or(Path::new("")).to_path_buf();
    let dir = if is_root || file.file_name().is_some_and(|n| n == "mod.rs") {
        file_dir.clone()
    } else {
        file_dir.join(file.file_stem().unwrap_or_default())
    };
    let mut v = V {
        dir,
        base: Vec::new(),
        file_dir: &file_dir,
        gated: 0,
        allowing: usize::from(crate::ast::has_allow_dead_code(&ast.attrs)),
        mod_macros: mod_macros(ast),
        out: ModRefs::default(),
    };
    v.visit_file(ast);
    v.out
}

/// The `macro_rules!` of a file whose expansion is one `mod $m;` per
/// identifier of the call: a matcher of nothing but one `ident` fragment,
/// alone or repeated with commas (`$($m:ident),*`), and a body that spells
/// `mod $m;`. Mapped to whether that `mod` line allows `dead_code`.
///
/// rustc expands a call of such a macro (`vendored!(block, brake)`) into one
/// module per name; read without it, every one of those files looked like a
/// file no `mod` reaches (FIELD_REPORTS 2026-12-18 #119). A macro of any
/// other shape stays unexpanded, the blind spot it has always been.
fn mod_macros(ast: &syn::File) -> HashMap<String, bool> {
    struct M(HashMap<String, bool>);
    impl<'ast> Visit<'ast> for M {
        fn visit_item_macro(&mut self, im: &'ast syn::ItemMacro) {
            if let (Some(name), true) = (&im.ident, im.mac.path.is_ident("macro_rules")) {
                if let Some(allow) = expands_to_mods(&im.mac.tokens) {
                    self.0.insert(name.to_string(), allow);
                }
            }
            syn::visit::visit_item_macro(self, im);
        }
    }
    let mut m = M(HashMap::new());
    m.visit_file(ast);
    m.0
}

/// The arms of a `macro_rules!` body (`(matcher) => {body};` …): `Some(allow)`
/// when one arm declares a module per identifier, see [`mod_macros`].
fn expands_to_mods(rules: &TokenStream) -> Option<bool> {
    let toks: Vec<TokenTree> = rules.clone().into_iter().collect();
    let mut i = 0;
    while i < toks.len() {
        let (
            Some(TokenTree::Group(matcher)),
            Some(TokenTree::Punct(eq)),
            Some(TokenTree::Punct(gt)),
            Some(TokenTree::Group(body)),
        ) = (
            toks.get(i),
            toks.get(i + 1),
            toks.get(i + 2),
            toks.get(i + 3),
        )
        else {
            return None;
        };
        if eq.as_char() != '=' || gt.as_char() != '>' {
            return None;
        }
        let mut vars = Vec::new();
        if ident_only_matcher(&matcher.stream(), &mut vars) {
            if let [(var, frag)] = &vars[..] {
                if frag == "ident" {
                    if let Some(allow) = mod_of_var(&body.stream(), var) {
                        return Some(allow);
                    }
                }
            }
        }
        i += 4;
        if matches!(toks.get(i), Some(TokenTree::Punct(p)) if p.as_char() == ';') {
            i += 1;
        }
    }
    None
}

/// Is a matcher made of metavariables, `$(…)` repetitions and commas alone?
/// Collects each `$name:fragment` (deduplicated) into `vars`.
fn ident_only_matcher(ts: &TokenStream, vars: &mut Vec<(String, String)>) -> bool {
    let toks: Vec<TokenTree> = ts.clone().into_iter().collect();
    let mut i = 0;
    while i < toks.len() {
        match (&toks[i], toks.get(i + 1)) {
            (TokenTree::Punct(d), Some(TokenTree::Group(g))) if d.as_char() == '$' => {
                if !ident_only_matcher(&g.stream(), vars) {
                    return false;
                }
                i += 2;
                // An optional separator, then the repetition operator.
                while let Some(TokenTree::Punct(p)) = toks.get(i) {
                    let c = p.as_char();
                    i += 1;
                    if matches!(c, '*' | '+' | '?') {
                        break;
                    }
                    if c != ',' {
                        return false;
                    }
                }
            }
            (TokenTree::Punct(d), Some(TokenTree::Ident(name))) if d.as_char() == '$' => {
                let (Some(TokenTree::Punct(colon)), Some(TokenTree::Ident(frag))) =
                    (toks.get(i + 2), toks.get(i + 3))
                else {
                    return false;
                };
                if colon.as_char() != ':' {
                    return false;
                }
                let var = (name.to_string(), frag.to_string());
                if !vars.contains(&var) {
                    vars.push(var);
                }
                i += 4;
            }
            (TokenTree::Punct(p), _) if p.as_char() == ',' => i += 1,
            _ => return false,
        }
    }
    true
}

/// Does a macro body spell `mod $var;` (at any depth)? `Some(allow)`, with
/// whether the attributes on that line allow `dead_code`.
fn mod_of_var(ts: &TokenStream, var: &str) -> Option<bool> {
    let toks: Vec<TokenTree> = ts.clone().into_iter().collect();
    for (i, t) in toks.iter().enumerate() {
        match t {
            TokenTree::Ident(id) if id == "mod" => {
                if let (
                    Some(TokenTree::Punct(d)),
                    Some(TokenTree::Ident(name)),
                    Some(TokenTree::Punct(semi)),
                ) = (toks.get(i + 1), toks.get(i + 2), toks.get(i + 3))
                {
                    if d.as_char() == '$' && name == var && semi.as_char() == ';' {
                        return Some(attrs_before_allow_dead(&toks, i));
                    }
                }
            }
            TokenTree::Group(g) => {
                if let Some(allow) = mod_of_var(&g.stream(), var) {
                    return Some(allow);
                }
            }
            _ => {}
        }
    }
    None
}

/// The identifiers of a call written as a comma-separated list of them
/// (`block, brake, util`), or `None` for any other shape.
fn ident_list(ts: &TokenStream) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut want_ident = true;
    for t in ts.clone() {
        match t {
            TokenTree::Ident(id) if want_ident => {
                out.push(id.to_string());
                want_ident = false;
            }
            TokenTree::Punct(p) if !want_ident && p.as_char() == ',' => want_ident = true,
            _ => return None,
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Do the attributes right before the `mod` token at `at` (past a `pub` or
/// `pub(…)`) allow `dead_code`? For a `mod` line spelled as tokens.
fn attrs_before_allow_dead(toks: &[TokenTree], at: usize) -> bool {
    let mut i = at;
    if i > 0
        && matches!(&toks[i - 1], TokenTree::Group(g) if g.delimiter() == Delimiter::Parenthesis)
        && i > 1
        && matches!(&toks[i - 2], TokenTree::Ident(id) if id == "pub")
    {
        i -= 2;
    } else if i > 0 && matches!(&toks[i - 1], TokenTree::Ident(id) if id == "pub") {
        i -= 1;
    }
    while i >= 2 {
        let (TokenTree::Punct(hash), TokenTree::Group(g)) = (&toks[i - 2], &toks[i - 1]) else {
            break;
        };
        if hash.as_char() != '#' || g.delimiter() != Delimiter::Bracket {
            break;
        }
        if crate::ast::attr_tokens_allow_dead_code(&g.stream()) {
            return true;
        }
        i -= 2;
    }
    false
}

/// The files compiled only for tests because every `mod` line that reaches
/// them is gated (`#[cfg(test)] mod compat;` in `main.rs`), and the files
/// those reach in turn. A file some ungated declaration of an ungated file
/// also reaches stays (FIELD_REPORTS 2026-12-10 #92).
pub fn test_gated(paths: &[PathBuf], refs: &HashMap<PathBuf, ModRefs>) -> HashSet<PathBuf> {
    reached_only_through(paths, refs, |r| &r.test_gated)
}

/// The files `dead_code` is allowed in from outside: every `mod` line that
/// reaches them allows it (`#[allow(dead_code)] mod later;`, or one inside a
/// module or file that does), and the files those reach in turn. rustc
/// applies a lint attribute on a module to everything in it (FIELD_REPORTS
/// 2026-12-18 #118).
pub fn allow_dead(paths: &[PathBuf], refs: &HashMap<PathBuf, ModRefs>) -> HashSet<PathBuf> {
    reached_only_through(paths, refs, |r| &r.allow_dead)
}

/// The files every declaration reaching which is flagged by `flags` or sits
/// in a file already in the set — the fixed point of that rule.
fn reached_only_through(
    paths: &[PathBuf],
    refs: &HashMap<PathBuf, ModRefs>,
    flags: impl Fn(&ModRefs) -> &Vec<bool>,
) -> HashSet<PathBuf> {
    let present: HashSet<PathBuf> = paths.iter().map(|p| normalise_path(p)).collect();
    let resolve = |cands: &[PathBuf]| cands.iter().find(|c| present.contains(*c)).cloned();
    let mut marked: HashSet<PathBuf> = HashSet::new();
    loop {
        let mut reached_open: HashSet<PathBuf> = HashSet::new();
        let mut reached_marked: HashSet<PathBuf> = HashSet::new();
        for (file, r) in refs {
            let parent_marked = marked.contains(file);
            for (i, cands) in r.mods.iter().enumerate() {
                let Some(child) = resolve(cands) else {
                    continue;
                };
                if parent_marked || flags(r).get(i).copied().unwrap_or(false) {
                    reached_marked.insert(child);
                } else {
                    reached_open.insert(child);
                }
            }
        }
        let next: HashSet<PathBuf> = reached_marked
            .into_iter()
            .filter(|p| !reached_open.contains(p))
            .collect();
        if next == marked {
            return marked;
        }
        marked = next;
    }
}

/// The crate directory a file belongs to — the nearest ancestor holding a
/// `Cargo.toml` with a `[package]` — when the file sits under its `src/`.
fn src_crate_of(file: &Path, cache: &mut HashMap<PathBuf, Option<PathBuf>>) -> Option<PathBuf> {
    let mut dir = file.parent();
    while let Some(d) = dir {
        if d.file_name().is_some_and(|n| n == "src") {
            let krate = d.parent()?.to_path_buf();
            let is_pkg = cache
                .entry(krate.clone())
                .or_insert_with(|| package_dir(&krate))
                .is_some();
            return is_pkg.then_some(krate);
        }
        dir = d.parent();
    }
    None
}

/// `krate` when its `Cargo.toml` reads and declares a `[package]`. A manifest
/// that cannot be read leaves the crate unjudged, the safe direction.
fn package_dir(krate: &Path) -> Option<PathBuf> {
    let manifest = std::fs::read_to_string(krate.join("Cargo.toml")).ok()?;
    manifest.contains("[package]").then(|| krate.to_path_buf())
}

/// Every target root under `krate/src/` that exists on disk, or `None` when
/// the roots cannot be known — a `src/bin` that will not list, a manifest that
/// will not read or parse. A root missed would make everything under it look
/// unreachable, so not knowing means not judging.
pub fn src_roots(krate: &Path) -> Option<BTreeSet<PathBuf>> {
    let src = krate.join("src");
    let mut roots = BTreeSet::new();
    for f in ["lib.rs", "main.rs"] {
        let p = src.join(f);
        if p.is_file() {
            roots.insert(normalise(&p));
        }
    }
    let bin = src.join("bin");
    if bin.is_dir() {
        for e in std::fs::read_dir(&bin).ok()? {
            let e = e.ok()?;
            let p = e.path();
            if p.extension().is_some_and(|x| x == "rs") && p.is_file() {
                roots.insert(normalise(&p));
            } else if p.join("main.rs").is_file() {
                roots.insert(normalise(&p.join("main.rs")));
            }
        }
    }
    // `[lib] path = …` / `[[bin]] path = …` that land under `src/`.
    {
        let manifest = std::fs::read_to_string(krate.join("Cargo.toml")).ok()?;
        {
            let doc = manifest.parse::<toml_edit::DocumentMut>().ok()?;
            let mut paths: Vec<String> = Vec::new();
            if let Some(p) = doc
                .get("lib")
                .and_then(|l| l.get("path"))
                .and_then(|p| p.as_str())
            {
                paths.push(p.to_string());
            }
            if let Some(bins) = doc.get("bin").and_then(|b| b.as_array_of_tables()) {
                for b in bins.iter() {
                    if let Some(p) = b.get("path").and_then(|p| p.as_str()) {
                        paths.push(p.to_string());
                    }
                }
            }
            for p in paths {
                let full = normalise(&krate.join(p));
                if full.starts_with(normalise(&src)) && full.is_file() {
                    roots.insert(full);
                }
            }
        }
    }
    Some(roots)
}

/// The orphans among `files` (by normalised path), given what each file
/// reaches. Records them for [`found`] under their display paths.
pub fn find(
    files: &[PathBuf],
    refs: &HashMap<PathBuf, ModRefs>,
    display: impl Fn(&Path) -> String,
) -> BTreeSet<PathBuf> {
    let scanned: BTreeSet<PathBuf> = files.iter().map(|f| normalise(f)).collect();
    let mut cache = HashMap::new();
    let mut by_crate: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    for f in &scanned {
        if let Some(k) = src_crate_of(f, &mut cache) {
            by_crate.entry(k).or_default().push(f.clone());
        }
    }
    let mut orphans = BTreeSet::new();
    for (krate, members) in by_crate {
        let Some(roots) = src_roots(&krate) else {
            continue;
        };
        if roots.is_empty() || !roots.iter().all(|r| scanned.contains(r)) {
            continue;
        }
        let mut reached: BTreeSet<PathBuf> = BTreeSet::new();
        let mut queue: Vec<PathBuf> = roots.iter().cloned().collect();
        let mut included: Vec<String> = Vec::new();
        while let Some(f) = queue.pop() {
            if !reached.insert(f.clone()) {
                continue;
            }
            let Some(r) = refs.get(&f) else { continue };
            for candidates in &r.mods {
                if let Some(hit) = candidates.iter().find(|c| scanned.contains(*c)) {
                    queue.push(hit.clone());
                }
            }
            included.extend(r.included.iter().cloned());
        }
        for m in members {
            if reached.contains(&m)
                || included
                    .iter()
                    .any(|s| m.to_string_lossy().ends_with(s.as_str()))
            {
                continue;
            }
            record(display(&m), m.clone());
            orphans.insert(m);
        }
    }
    orphans
}
