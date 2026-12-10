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

use proc_macro2::{TokenStream, TokenTree};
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
    /// File-name suffixes named by `.rs` string literals inside macros.
    pub included: Vec<String>,
}

/// Every orphan any scan in this run found, as display paths.
static FOUND: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// The orphan files this run found, sorted.
pub fn found() -> Vec<String> {
    FOUND
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .cloned()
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

fn record(display: String) {
    if RECORDING.load(std::sync::atomic::Ordering::SeqCst) {
        FOUND
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(display);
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
        out: ModRefs,
    }
    impl V<'_> {
        fn here(&self) -> PathBuf {
            self.base
                .last()
                .cloned()
                .unwrap_or_else(|| self.dir.clone())
        }
        fn declare(&mut self, name: &str, path_attr: Option<String>, gated: bool) {
            self.out.test_gated.push(gated || self.gated > 0);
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
                                self.declare(&name.to_string(), None, false);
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
            match &m.content {
                None => self.declare(&name, path_attr, gated),
                Some((_, items)) => {
                    let next = match path_attr {
                        Some(p) => normalise(&self.here().join(p)),
                        None => self.here().join(&name),
                    };
                    self.base.push(next);
                    self.gated += usize::from(gated);
                    for it in items {
                        self.visit_item(it);
                    }
                    self.gated -= usize::from(gated);
                    self.base.pop();
                }
            }
        }
        fn visit_macro(&mut self, m: &'ast syn::Macro) {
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
        out: ModRefs::default(),
    };
    v.visit_file(ast);
    v.out
}

/// The files compiled only for tests because every `mod` line that reaches
/// them is gated (`#[cfg(test)] mod compat;` in `main.rs`), and the files
/// those reach in turn. A file some ungated declaration of an ungated file
/// also reaches stays (FIELD_REPORTS 2026-12-10 #92).
pub fn test_gated(paths: &[PathBuf], refs: &HashMap<PathBuf, ModRefs>) -> HashSet<PathBuf> {
    let present: HashSet<PathBuf> = paths.iter().map(|p| normalise_path(p)).collect();
    let resolve = |cands: &[PathBuf]| cands.iter().find(|c| present.contains(*c)).cloned();
    let mut gated: HashSet<PathBuf> = HashSet::new();
    loop {
        let mut reached_open: HashSet<PathBuf> = HashSet::new();
        let mut reached_gated: HashSet<PathBuf> = HashSet::new();
        for (file, r) in refs {
            let parent_gated = gated.contains(file);
            for (i, cands) in r.mods.iter().enumerate() {
                let Some(child) = resolve(cands) else {
                    continue;
                };
                if parent_gated || r.test_gated.get(i).copied().unwrap_or(false) {
                    reached_gated.insert(child);
                } else {
                    reached_open.insert(child);
                }
            }
        }
        let next: HashSet<PathBuf> = reached_gated
            .into_iter()
            .filter(|p| !reached_open.contains(p))
            .collect();
        if next == gated {
            return gated;
        }
        gated = next;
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
            record(display(&m));
            orphans.insert(m);
        }
    }
    orphans
}
