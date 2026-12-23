use std::path::{Path, PathBuf};

use crate::ast::{has_test_attr, item_attrs};
use crate::cfg_eval::{parse_cfg_attr, CfgEnv};

pub struct ParsedFile {
    pub path: PathBuf,
    pub ast: syn::File,
    /// Implicit module path derived from the file location, e.g. `src/foo/bar.rs` -> `foo::bar`.
    /// Empty for `main.rs` / `lib.rs` / `mod.rs` (their parent dir is the module).
    pub module: String,
    /// Facts about this file that several checks want once each, derived on
    /// first use and kept exactly as long as the file. See [`Derived`].
    pub derived: Derived,
}

/// One enum declared in a file: its name, its variants in order, and whether
/// it carries the `/// unruster: sealed` marker.
pub struct EnumDef {
    pub name: String,
    pub variants: Vec<String>,
    pub sealed: bool,
    /// The inline `mod`s it is declared in, outermost first: `mod model {
    /// enum Edit }` is `["model"]`. The file's own module is not included.
    pub inline_mods: Vec<String>,
}

/// One name a file's `use` lines bring in, wherever in the file the `use`
/// stands (a fn body included).
pub struct UseLine {
    /// The path before the item: `["a", "b"]` for `use a::b::Key as S`.
    pub path: Vec<String>,
    /// The item as its own module calls it; empty for a glob.
    pub item: String,
    /// What this file calls it: `S` above. Empty for a glob.
    pub binds: String,
    /// The `use` has a visibility, so other modules can import through it.
    pub public: bool,
}

impl UseLine {
    pub fn is_glob(&self) -> bool {
        self.item.is_empty()
    }
}

fn use_lines(tree: &syn::UseTree, path: &mut Vec<String>, public: bool, out: &mut Vec<UseLine>) {
    let mut push = |path: &[String], item: String, binds: String| {
        out.push(UseLine {
            path: path.to_vec(),
            item,
            binds,
            public,
        })
    };
    // `use a::b::{self}` and `{self as c}` bring in `b` from `a`.
    let own = |path: &[String]| path.split_last().map(|(l, p)| (p.to_vec(), l.clone()));
    match tree {
        syn::UseTree::Path(p) => {
            path.push(p.ident.to_string());
            use_lines(&p.tree, path, public, out);
            path.pop();
        }
        syn::UseTree::Name(n) if n.ident == "self" => {
            if let Some((p, item)) = own(path) {
                push(&p, item.clone(), item);
            }
        }
        syn::UseTree::Name(n) => push(path, n.ident.to_string(), n.ident.to_string()),
        syn::UseTree::Rename(r) if r.ident == "self" => {
            if let Some((p, item)) = own(path) {
                push(&p, item, r.rename.to_string());
            }
        }
        syn::UseTree::Rename(r) => push(path, r.ident.to_string(), r.rename.to_string()),
        syn::UseTree::Glob(_) => push(path, String::new(), String::new()),
        syn::UseTree::Group(g) => {
            for t in &g.items {
                use_lines(t, path, public, out);
            }
        }
    }
}

/// Per-file facts computed lazily and cached on the [`ParsedFile`].
///
/// **Why.** The enum sweeps (`divergence`, `enum-coverage`, `catch-all-arms`)
/// asked four questions per enum, and each one walked the entire tree to
/// answer it: the enum's variants, its per-definition variant sets, its sealed
/// marker, and its dispatch sites. That is (enums × tree) work — quadratic in
/// the size of the codebase — and a scoped `audit` on a 2,750-fn workspace took
/// 48 s, most of it rediscovering the same enum declarations. Declarations are
/// now read once per file, and the site walk skips every file that never
/// spells the enum's name.
///
/// On the file rather than in a side table keyed by address, so a cache entry
/// cannot outlive the parse it describes — the `--since` snapshots parse and
/// drop whole trees mid-run.
#[derive(Default)]
pub struct Derived {
    idents: std::sync::OnceLock<std::collections::HashSet<String>>,
    enums: std::sync::OnceLock<Vec<EnumDef>>,
    uses: std::sync::OnceLock<Vec<UseLine>>,
    /// The file says in its leading comments that a program wrote it (see
    /// [`is_generated_source`]). Read from the source, which `syn` drops the
    /// comments of, so it is set where the file is read and false elsewhere.
    generated: bool,
    /// Every `mod` line that reaches this file allows `dead_code` (on the
    /// declaration, an enclosing inline module or the declaring file), which
    /// rustc applies to everything inside it. Set by [`parse_dir`] from the
    /// module tree; false elsewhere (FIELD_REPORTS 2026-12-18 #118).
    allow_dead: bool,
}

impl Derived {
    /// The facts known as soon as the source is read, before any parse.
    pub fn of_source(source: &str) -> Derived {
        Derived {
            generated: is_generated_source(source),
            ..Default::default()
        }
    }
}

/// Does `source` carry a generated-file marker in its leading comments?
///
/// The markers are the ones other tools already honour: `@generated` (rustfmt's
/// `format_generated_files`, Phabricator, GitHub linguist) and Go's
/// `Code generated … DO NOT EDIT.`. Only the comment block before the first
/// line of code is read, so a string or a comment further down that mentions
/// the marker does not make a hand-written file generated. A generated file is
/// never edited, so the replication checks have nothing to ask of its bodies
/// against each other (FIELD_REPORTS 2026-12-07 #55).
pub fn is_generated_source(source: &str) -> bool {
    for line in source.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let comment = t.starts_with("//") || t.starts_with("/*") || t.starts_with('*');
        if !comment {
            return false;
        }
        if t.contains("@generated") || (t.contains("Code generated") && t.contains("DO NOT EDIT")) {
            return true;
        }
    }
    false
}

impl ParsedFile {
    /// Did a program write this file? See [`is_generated_source`].
    pub fn is_generated(&self) -> bool {
        self.derived.generated
    }

    /// Is `dead_code` allowed in this whole file from outside it, by the `mod`
    /// line that declares it? See [`Derived::allow_dead`]. The
    /// file's own `#![allow(dead_code)]` is read from its AST, not here.
    pub fn allows_dead_code(&self) -> bool {
        self.derived.allow_dead
    }

    /// Does this file spell `name` as an identifier anywhere — macro bodies
    /// included, since the enum scanners parse those too?
    ///
    /// Read from the token stream rather than the syntax tree for exactly that
    /// reason: a `syn` visitor does not descend into a macro's tokens.
    pub fn mentions(&self, name: &str) -> bool {
        self.derived
            .idents
            .get_or_init(|| {
                fn walk(ts: proc_macro2::TokenStream, out: &mut std::collections::HashSet<String>) {
                    for tt in ts {
                        match tt {
                            proc_macro2::TokenTree::Ident(i) => {
                                out.insert(i.to_string());
                            }
                            proc_macro2::TokenTree::Group(g) => walk(g.stream(), out),
                            _ => {}
                        }
                    }
                }
                let mut out = std::collections::HashSet::new();
                walk(quote::ToTokens::to_token_stream(&self.ast), &mut out);
                out
            })
            .contains(name)
    }

    /// Every name this file's `use` lines bring in, fn bodies included.
    pub fn uses(&self) -> &[UseLine] {
        self.derived.uses.get_or_init(|| {
            struct V(Vec<UseLine>);
            impl<'ast> syn::visit::Visit<'ast> for V {
                fn visit_item_use(&mut self, u: &'ast syn::ItemUse) {
                    let public = !matches!(u.vis, syn::Visibility::Inherited);
                    use_lines(&u.tree, &mut Vec::new(), public, &mut self.0);
                }
            }
            let mut v = V(Vec::new());
            syn::visit::Visit::visit_file(&mut v, &self.ast);
            v.0
        })
    }

    /// Every enum declared in this file, nested inline modules included.
    pub fn enums(&self) -> &[EnumDef] {
        self.derived.enums.get_or_init(|| {
            struct V(Vec<EnumDef>, Vec<String>);
            impl<'ast> syn::visit::Visit<'ast> for V {
                fn visit_item_mod(&mut self, m: &'ast syn::ItemMod) {
                    self.1.push(m.ident.to_string());
                    syn::visit::visit_item_mod(self, m);
                    self.1.pop();
                }
                fn visit_item_enum(&mut self, e: &'ast syn::ItemEnum) {
                    self.0.push(EnumDef {
                        inline_mods: self.1.clone(),
                        name: e.ident.to_string(),
                        variants: e.variants.iter().map(|v| v.ident.to_string()).collect(),
                        // Shares one marker parser with `concept(…)` — see
                        // [`crate::ast::doc_marker`].
                        sealed: crate::ast::doc_marker(&e.attrs, "sealed").is_some(),
                    });
                    syn::visit::visit_item_enum(self, e);
                }
            }
            let mut v = V(Vec::new(), Vec::new());
            syn::visit::Visit::visit_file(&mut v, &self.ast);
            v.0
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Scope {
    #[value(alias = "prod")]
    Production,
    #[value(alias = "test")]
    Tests,
    All,
}

/// Directory walker honoring .gitignore plus the user's `--exclude` globs.
/// `.gitignore` is read with or without a `.git`: a tree exported from git (a
/// release build's `git archive`, a tarball) has none, and its `target/`
/// was scanned whole (FIELD_REPORTS 2026-12-16 #110).
pub fn build_walker(root: &Path, excludes: &[String]) -> anyhow::Result<ignore::Walk> {
    let mut walker = ignore::WalkBuilder::new(root);
    walker.standard_filters(true).require_git(false);
    if !excludes.is_empty() {
        let mut ov = ignore::overrides::OverrideBuilder::new(root);
        for glob in excludes {
            // In override semantics a `!`-prefixed glob is an exclusion.
            ov.add(&format!("!{}", glob))
                .map_err(|e| anyhow::anyhow!("bad --exclude glob `{}`: {}", glob, e))?;
        }
        walker.overrides(ov.build()?);
    }
    Ok(walker.build())
}

/// The files the last non-`All` scan walked past because of `--scope`, and the
/// root they were found under.
///
/// Recorded rather than returned so `parse_dir`'s signature stays what it is:
/// three call sites, only one of which is the run's real scan. Written only
/// when `scope != Scope::All`, so the `Scope::All` pass a few commands make for
/// their call graph cannot zero it.
///
/// The paths, not just a count, because a failed lookup needs to answer "is the
/// name in there?" — and that is a question worth parsing a handful of files to
/// answer, on a path the run was going to exit 2 from anyway.
/// One skipped file and *why* it was skipped: `Some(reason)` for a file left
/// out of a production scan, `None` for production code left out of a test scan.
type Skip = (PathBuf, Option<TestReason>);

static SCOPE_SKIPPED: std::sync::Mutex<Option<(PathBuf, Vec<Skip>)>> = std::sync::Mutex::new(None);

/// The test-support crates the last scan classified from the dependency graph,
/// for the note that has to name them.
static TEST_SUPPORT_CRATES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// The crates the last scan left out of production because the only way in was
/// a `[dev-dependencies]` edge. Sorted; empty when the graph had no opinion.
pub fn test_support_crates() -> Vec<String> {
    TEST_SUPPORT_CRATES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// How many files the run's scope excluded. See [`SCOPE_SKIPPED`].
pub fn scope_skipped() -> usize {
    SCOPE_SKIPPED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map_or(0, |(_, v)| v.len())
}

/// How many of those were skipped for being in a test-support *crate* rather
/// than for living in `tests/` or being named `tests.rs`.
///
/// Reported separately because it is the surprising one: nothing about
/// `crates/foo-test/src/lib.rs` looks like test code from the inside, so a
/// reader who finds it missing from a production scan deserves to be told which
/// rule removed it.
pub fn scope_skipped_test_crates() -> usize {
    SCOPE_SKIPPED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map_or(0, |(_, v)| {
            v.iter()
                .filter(|(_, r)| {
                    matches!(
                        r,
                        Some(TestReason::TestSupportCrate) | Some(TestReason::TestCrateName)
                    )
                })
                .count()
        })
}

/// The files the last production scan left out as test-support *crates*
/// (by the dependency graph, a declaration or the name) or as reached only
/// through a `#[cfg(test)] mod` line, not the ones under `tests/` or named
/// `tests.rs`: the ones that may carry waivers written while they were
/// scanned (#84, #92).
pub fn excluded_test_crate_files() -> Vec<PathBuf> {
    let guard = SCOPE_SKIPPED.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_ref().map_or_else(Vec::new, |(_, v)| {
        v.iter()
            .filter(|(_, r)| {
                matches!(
                    r,
                    Some(
                        TestReason::TestSupportCrate
                            | TestReason::TestCrateName
                            | TestReason::TestGated
                    )
                )
            })
            .map(|(p, _)| p.clone())
            .collect()
    })
}

/// Parse the files `--scope` excluded, so a caller can ask what is in them.
///
/// Deliberately not part of the run's own `files`: the whole point of the flag
/// is that they were not analysed. This exists for the one moment where their
/// contents change an *answer* rather than a finding — a name that did not
/// resolve, where "no such item" and "it is in the tests you did not scan" are
/// different sentences and only one of them is true.
pub fn parse_excluded() -> Vec<ParsedFile> {
    let guard = SCOPE_SKIPPED.lock().unwrap_or_else(|e| e.into_inner());
    let Some((root, paths)) = guard.as_ref() else {
        return Vec::new();
    };
    paths
        .iter()
        .filter_map(|(path, _)| {
            let source = std::fs::read_to_string(path).ok()?;
            let ast = syn::parse_file(&source).ok()?;
            Some(ParsedFile {
                path: path.clone(),
                ast,
                module: module_path_for(root, path),
                derived: Derived::of_source(&source),
            })
        })
        .collect()
}

/// Why a file counts as test code. Recorded per skipped file so the note can
/// name the rule — "it was a test file" is not an explanation a reader can
/// check by opening `crates/foo-test/src/lib.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// The `Test` prefix is the point — every variant answers "why is this test
// code?" — and dropping it would leave a bare `Dir` / `Named` that says nothing
// at a use site.
#[allow(clippy::enum_variant_names)]
pub enum TestReason {
    /// Under a `tests/` or `benches/` directory.
    TestDir,
    /// `tests.rs`, `foo_test.rs`, `foo_tests.rs`.
    TestNamed,
    /// Production code reaches this crate only across a `[dev-dependencies]`
    /// edge. Decided by [`crate::workspace`].
    TestSupportCrate,
    /// No manifest, or a graph that declined to answer — the crate's *name*
    /// says test support and nothing contradicted it.
    TestCrateName,
    /// Reached only through a `#[cfg(test)] mod x;` line: compiled only for
    /// tests (FIELD_REPORTS 2026-12-10 #92).
    TestGated,
}

/// Why this file is test code, or `None` if it is production.
///
/// The graph is asked first and its answer is final when it has one: an
/// explicit normal dependency from production code is hard evidence, and it
/// outranks a crate merely being *called* `foo-test`. The name rule covers what
/// the graph structurally cannot — a run rooted inside a single harness crate,
/// where there is no manifest anywhere in the tree that dev-depends on it.
///
/// The directory rule is asked about the path *below `root`*, not the whole
/// path. "Under a `tests/` directory" is a statement about the tree you asked
/// about; a `tests` component in the path that merely *leads to* the root is
/// not. Asking about the whole path made `--root a/tests/fixtures/sample`
/// classify every file in it as test code and report "no .rs files found" —
/// the tool refusing to answer a question whose subject the caller had named
/// explicitly.
fn test_reason(path: &Path, root: &Path, ws: &crate::workspace::Workspace) -> Option<TestReason> {
    if is_under_test_dir(path.strip_prefix(root).unwrap_or(path)) {
        return Some(TestReason::TestDir);
    }
    if looks_like_test_named(path) {
        return Some(TestReason::TestNamed);
    }
    match ws.verdict(path) {
        crate::workspace::Verdict::TestSupport => Some(TestReason::TestSupportCrate),
        crate::workspace::Verdict::Production => None,
        crate::workspace::Verdict::Unknown => crate_name_of(path)
            .filter(|n| name_says_test_support(n))
            .map(|_| TestReason::TestCrateName),
    }
}

/// Should a file be skipped entirely under this scope? Exhaustive (no `_`)
/// so a new Scope variant forces a decision here.
fn out_of_scope(is_test_file: bool, scope: Scope) -> bool {
    match scope {
        Scope::Production => is_test_file,
        Scope::Tests => !is_test_file,
        Scope::All => false,
    }
}

pub fn parse_dir(
    root: &Path,
    scope: Scope,
    user_cfgs: &[String],
    excludes: &[String],
) -> anyhow::Result<Vec<ParsedFile>> {
    let cfg_env = build_cfg_env(scope, user_cfgs);
    let mut files = Vec::new();
    // What each file reaches through `mod`, read before cfg stripping — see
    // `crate::orphans`.
    let mut mod_refs: std::collections::HashMap<PathBuf, crate::orphans::ModRefs> =
        std::collections::HashMap::new();
    let mut walk_errs = 0usize;
    let mut read_errs = 0usize;
    let mut parse_errs = 0usize;
    let mut scope_skips: Vec<Skip> = Vec::new();
    // Under `--scope tests`, a production file is read for its test code
    // alone (FIELD_REPORTS 2026-12-18 #113); its whole tree is kept here in
    // case only a `#[cfg(test)] mod x;` line reaches it, which makes all of it
    // test code.
    let mut whole: std::collections::HashMap<PathBuf, syn::File> = std::collections::HashMap::new();
    // One manifest pass per scan, before the file walk: the classification is a
    // property of the whole tree, so it cannot be decided a file at a time.
    // `Scope::All` keeps nothing out, so there is nothing to classify for.
    let ws = if scope == Scope::All {
        crate::workspace::Workspace::unknown()
    } else {
        crate::workspace::Workspace::discover(root, excludes)
    };
    for entry in build_walker(root, excludes)? {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                walk_errs += 1;
                eprintln!("warning: walk error: {}", e);
                continue;
            }
        };
        if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("rs") {
            continue;
        }
        // Computed once and reused: it is the skip decision *and* the
        // explanation, and the note that reports it must name the rule that
        // actually fired. `None` under `--scope tests` means the opposite
        // thing — production code, skipped for not being test code — which is
        // why the reason is an `Option` rather than a defaulted enum.
        let reason = test_reason(path, root, &ws);
        if out_of_scope(reason.is_some(), scope) {
            scope_skips.push((path.to_path_buf(), reason));
            // A production file's inline `#[cfg(test)] mod tests { … }` is
            // test code: `--scope tests` reads the file for it.
            if scope != Scope::Tests {
                continue;
            }
        }
        let test_parts_only = scope == Scope::Tests && reason.is_none();

        let source = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                read_errs += 1;
                eprintln!("warning: read failed for {}: {}", path.display(), e);
                continue;
            }
        };
        match syn::parse_file(&source) {
            Ok(mut ast) => {
                let key = crate::orphans::normalise_path(path);
                mod_refs.insert(key.clone(), crate::orphans::mod_refs(&ast, &key));
                if scope != Scope::All {
                    strip_dead_cfg_items(&mut ast.items, &cfg_env);
                }
                if test_parts_only {
                    whole.insert(path.to_path_buf(), ast.clone());
                    keep_test_items(&mut ast.items);
                }
                let module = module_path_for(root, path);
                files.push(ParsedFile {
                    path: path.to_path_buf(),
                    ast,
                    module,
                    derived: Derived::of_source(&source),
                });
            }
            Err(e) => {
                parse_errs += 1;
                eprintln!("warning: parse failed for {}: {}", path.display(), e);
            }
        }
    }
    // Files no target root reaches are never compiled: left out of every
    // check, and reported once by `dead-code` (FIELD_REPORTS 2026-12-06 #15).
    let paths: Vec<PathBuf> = files.iter().map(|f| f.path.clone()).collect();
    let orphans = crate::orphans::find(&paths, &mod_refs, display_path);
    if !orphans.is_empty() {
        files.retain(|f| !orphans.contains(&crate::orphans::normalise_path(&f.path)));
    }
    // A file only a `#[cfg(test)] mod x;` line reaches is test code, as an
    // inline `#[cfg(test)] mod tests { … }` is: the production scan leaves it
    // out (FIELD_REPORTS 2026-12-10 #92); `--scope tests` keeps it whole,
    // above.
    // Under `--scope tests`, the production files were read for their test
    // code alone: one only a `#[cfg(test)] mod x;` line reaches is test code
    // whole, and one with no test code leaves the scan.
    if scope == Scope::Tests && !whole.is_empty() {
        let gated = crate::orphans::test_gated(&paths, &mod_refs);
        files.retain_mut(|f| {
            let Some(full) = whole.remove(&f.path) else {
                return true;
            };
            if gated.contains(&crate::orphans::normalise_path(&f.path)) {
                f.ast = full;
                scope_skips.retain(|(p, _)| p != &f.path);
                return true;
            }
            !f.ast.items.is_empty()
        });
    }
    // `#[allow(dead_code)] mod later;` allows it inside the whole file, as an
    // inner `#![allow(dead_code)]` would (FIELD_REPORTS 2026-12-18 #118).
    let allowed = crate::orphans::allow_dead(&paths, &mod_refs);
    if !allowed.is_empty() {
        for f in &mut files {
            if allowed.contains(&crate::orphans::normalise_path(&f.path)) {
                f.derived.allow_dead = true;
            }
        }
    }
    if scope == Scope::Production {
        let gated = crate::orphans::test_gated(&paths, &mod_refs);
        if !gated.is_empty() {
            files.retain(|f| {
                let out = gated.contains(&crate::orphans::normalise_path(&f.path));
                if out {
                    scope_skips.push((f.path.clone(), Some(TestReason::TestGated)));
                }
                !out
            });
        }
    }
    // Only a production scan leaves these crates out; audit's digest names
    // them so a clean gate cannot be read as a clean tree (#50). Named from
    // the files the graph's verdict actually skipped, so a harness under
    // `tests/`, skipped for its directory, is not news.
    if scope == Scope::Production {
        let mut names: Vec<String> = scope_skips
            .iter()
            .filter(|(_, r)| *r == Some(TestReason::TestSupportCrate))
            .filter_map(|(p, _)| crate_name_of(p))
            .collect();
        names.sort_unstable();
        names.dedup();
        *TEST_SUPPORT_CRATES
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = names;
    }
    if scope != Scope::All {
        *SCOPE_SKIPPED.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((root.to_path_buf(), scope_skips));
    }
    let skipped = walk_errs + read_errs + parse_errs;
    if skipped > 0 {
        eprintln!(
            "(scanned {} file(s); {} skipped: {} walk, {} read, {} parse errors)",
            files.len(),
            skipped,
            walk_errs,
            read_errs,
            parse_errs
        );
    }
    Ok(files)
}

/// Every `.rs` file under `root`, honouring `.gitignore` and `--exclude`.
///
/// No `--scope` filter and no cfg stripping, deliberately. This backs the
/// question "does this already exist in the tree?", where a name defined only
/// in a test module still exists, and where an item behind a `#[cfg]` this run
/// happens not to enable is still a name the author would collide with. Every
/// *analysis* path keeps going through [`parse_dir`], which does apply both.
pub fn walk_rs_files(root: &Path, excludes: &[String]) -> anyhow::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in build_walker(root, excludes)? {
        let Ok(e) = entry else { continue };
        if !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        if e.path().extension().and_then(|s| s.to_str()) == Some("rs") {
            out.push(e.path().to_path_buf());
        }
    }
    out.sort();
    Ok(out)
}

/// The implicit module path a file sits at, relative to `root`. Exposed for
/// the paths that parse a single file outside [`parse_dir`].
pub fn module_of(root: &Path, file: &Path) -> String {
    module_path_for(root, file)
}

pub fn display_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    // Strip the `./` the walker inherits from `--root .`. Without this the same
    // file renders two ways depending only on how the root was spelled —
    // `unruster --root . inventory` gave `./src/a.rs:12` and
    // `unruster --root src inventory` gave `src/a.rs:12` for the same item —
    // so two runs could not be diffed and a path grep had to allow for both.
    // Fingerprints already normalise, so this changes no baseline.
    s.strip_prefix("./").unwrap_or(&s).to_string()
}

fn build_cfg_env(scope: Scope, user_cfgs: &[String]) -> CfgEnv {
    let mut env = CfgEnv::new();
    if scope == Scope::Tests {
        env.bools.insert("test".to_string());
    }
    for raw in user_cfgs {
        env.add(raw);
    }
    env
}

fn module_path_for(root: &Path, file: &Path) -> String {
    // `-r <file>`: relative to itself the file has no path at all, so every
    // item in it lost its module — `metrics -r core/src/model/solver/layout.rs`
    // named `ParameterLayout::build`, while `audit` from the same directory
    // named `core::model::solver::layout::ParameterLayout::build`, and the two
    // rows could not be matched up. Anchor it where a directory scan would.
    let anchored;
    let rel: &Path = if file == root {
        match single_file_base(file) {
            Some((abs, base)) => {
                anchored = abs;
                anchored.strip_prefix(&base).unwrap_or(&anchored)
            }
            None => Path::new(""),
        }
    } else {
        file.strip_prefix(root).unwrap_or(file)
    };
    let mut parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => s.to_str().map(str::to_string),
            _ => None,
        })
        .collect();
    // Drop the crate's `src/` marker wherever it sits, not only at the front.
    // Scanning one crate gives `src/foo.rs` → `foo`; scanning a *workspace*
    // gives `core/src/foo.rs`, and stripping only a leading `src` left every
    // qualified path in the tree carrying a segment Rust does not have —
    // `core::src::config::MirrorScope` for what the compiler calls
    // `core::config::MirrorScope`. Only the first is removed: `src` nested
    // below the crate root is a real module and its name is load-bearing.
    if let Some(i) = parts.iter().position(|p| p == "src") {
        parts.remove(i);
    }
    if let Some(last) = parts.last_mut() {
        if let Some(s) = last.strip_suffix(".rs") {
            *last = s.to_string();
        }
    }
    if matches!(
        parts.last().map(String::as_str),
        Some("main") | Some("lib") | Some("mod")
    ) {
        parts.pop();
    }
    parts.join("::")
}

fn is_under_test_dir(p: &Path) -> bool {
    p.components().any(|c| {
        matches!(
            c,
            std::path::Component::Normal(s) if s == "tests" || s == "benches"
        )
    })
}

/// `foo_tests.rs` / `foo_test.rs` / `tests.rs` — a whole file of test code that
/// happens to live outside a `tests/` directory.
///
/// This narrows `Production`, not just `Tests`. Previously it only widened
/// `Tests`, so `--scope production` reported swallows in
/// `model/animation/tests.rs` as production defects. Per-file cfg stripping
/// cannot catch these: a parent's `#[cfg(test)] mod foo_tests;` is stripped
/// from the parent's AST, but `parse_dir` still walks `foo_tests.rs` as its own
/// file and never sees the gate.
fn looks_like_test_named(p: &Path) -> bool {
    p.file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s == "tests" || s.ends_with("_test") || s.ends_with("_tests"))
        .unwrap_or(false)
}

/// Does this package *name* say it exists to support tests?
///
/// The fallback for the case the dependency graph structurally cannot answer:
/// a run rooted inside a harness crate, where no manifest in the tree
/// dev-depends on it, so the graph correctly calls it its own root. See
/// [`crate::workspace`] for the real classification.
///
/// BEST-EFFORT by construction — it is a naming convention, not a fact — so it
/// is deliberately narrow: a `-`-separated word of the name is `test`,
/// `tests`, `testing`, `testkit`, `testutil(s)` or `mock(s)` (`test-utils`,
/// `foo-test`, `foo-test-helpers`, not `attest`, and not `fixture`: every
/// crate of this repository's own `tests/fixtures/` is a `*-fixture` that is
/// production to the run rooted at it). A crate that supports tests under some other name is missed
/// *here* and caught by the graph whenever the scan root is wide enough to
/// contain the dependent. The graph asks it too, for a crate reached only
/// through scaffolding's normal edges (see [`crate::workspace`]).
pub(crate) fn name_says_test_support(name: &str) -> bool {
    // Compare on `-`; Cargo lets either spelling name the same package.
    name.replace('_', "-").split('-').any(|w| {
        matches!(
            w,
            "test" | "tests" | "testing" | "testkit" | "testutil" | "testutils" | "mock" | "mocks"
        )
    })
}

/// Where a file scanned on its own takes its module path from, with the file
/// made absolute to match: the working directory when the file is inside it —
/// so `-r <file>` names an item exactly as `-r .` from the same place does —
/// else the crate directory holding it, as `-r <crate>` would. `None` for a
/// file in no crate outside the working directory (a scratch copy of one taken
/// with `git show`), which has no module to recover.
fn single_file_base(file: &Path) -> Option<(PathBuf, PathBuf)> {
    let abs = std::fs::canonicalize(file).ok()?;
    if let Some(cwd) = std::env::current_dir()
        .ok()
        .and_then(|d| std::fs::canonicalize(d).ok())
    {
        if abs.starts_with(&cwd) {
            return Some((abs, cwd));
        }
    }
    let krate = abs.parent()?.ancestors().find(|d| {
        std::fs::read_to_string(d.join("Cargo.toml")).is_ok_and(|m| package_name(&m).is_some())
    })?;
    let krate = krate.to_path_buf();
    Some((abs, krate))
}

/// Is `root` a single file whose items get no module path — one outside both
/// the working directory and any crate? See [`single_file_base`].
pub fn is_unanchored_file(root: &Path) -> bool {
    root.is_file() && single_file_base(root).is_none()
}

/// `[package] name` of the nearest ancestor `Cargo.toml`, cached per directory.
pub(crate) fn crate_name_of(p: &Path) -> Option<String> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static CACHE: Mutex<Option<HashMap<PathBuf, Option<String>>>> = Mutex::new(None);

    let dir = p.parent()?;
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = guard.get_or_insert_with(HashMap::new);
    if let Some(hit) = cache.get(dir) {
        return hit.clone();
    }
    let mut found = None;
    for anc in dir.ancestors() {
        let manifest = anc.join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        // unruster: ok(error-swallows/let-else-ok) 2026-12-06 — walks up for the manifest
        // that names the crate; an unreadable one ends the walk with no name, which every
        // caller already treats as unknown.
        let Ok(src) = std::fs::read_to_string(&manifest) else {
            break;
        };
        // A workspace-only root manifest has no `[package]`; keep walking up in
        // case this is a nested directory of a member.
        if let Some(name) = package_name(&src) {
            found = Some(name);
            break;
        }
    }
    cache.insert(dir.to_path_buf(), found.clone());
    found
}

/// The `name` of the `[package]` table in a manifest's text, if it has one.
///
/// Shares [`crate::workspace`]'s parser rather than scanning lines: the two
/// answer the same question about the same file, and a second implementation
/// that disagreed about, say, `name = "app" # [dependencies]` would put the
/// name rule and the graph rule into conflict over one crate.
fn package_name(manifest: &str) -> Option<String> {
    crate::workspace::package_name_of(manifest)
}

/// Strip items whose cfg attributes evaluate to definitively False, OR which carry
/// a `#[test]` / `#[bench]` attribute (those imply test scope).
/// A production file's test code: items with a test attribute
/// (`#[cfg(test)]`, `#[test]`) whole, and the inline modules that hold some,
/// cut down to it.
fn keep_test_items(items: &mut Vec<syn::Item>) {
    items.retain_mut(|item| {
        if crate::ast::item_attrs(item).is_some_and(crate::ast::has_test_attr) {
            return true;
        }
        match item {
            syn::Item::Mod(syn::ItemMod {
                content: Some((_, inner)),
                ..
            }) => {
                keep_test_items(inner);
                !inner.is_empty()
            }
            _ => false,
        }
    });
}

fn strip_dead_cfg_items(items: &mut Vec<syn::Item>, env: &CfgEnv) {
    items.retain(|item| {
        let Some(attrs) = item_attrs(item) else {
            return true;
        };
        // Always strip #[test]/#[bench]/etc. when test is not set.
        if !env.bools.contains("test") && has_test_attr(attrs) {
            return false;
        }
        // Evaluate cfg attributes.
        let cfgs: Vec<_> = attrs.iter().filter_map(parse_cfg_attr).collect();
        !env.strip(&cfgs)
    });
    for item in items {
        if let syn::Item::Mod(m) = item {
            if let Some((_, sub)) = &mut m.content {
                strip_dead_cfg_items(sub, env);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pf(src: &str) -> ParsedFile {
        ParsedFile {
            path: PathBuf::from("src/t.rs"),
            ast: syn::parse_file(src).expect("parse"),
            module: "t".into(),
            derived: Default::default(),
        }
    }

    /// The enum site walk skips a file that does not spell the enum, so the
    /// check has to see what the scanners see — including a `match` written
    /// inside a macro body, which a `syn` visitor never descends into.
    #[test]
    fn mentions_reads_macro_bodies_and_nothing_else() {
        let f = pf("fn f(k: u8) { log!(match k { Kind::A => 1, _ => 2 }); }");
        assert!(f.mentions("Kind"));
        assert!(f.mentions("A"));
        assert!(!f.mentions("Other"));
        // Idents only: a string literal spelling the name is not a mention.
        assert!(!pf(r#"fn f() { let _ = "Kind"; }"#).mentions("Kind"));
    }

    #[test]
    fn enums_finds_nested_declarations_and_the_sealed_marker() {
        let f = pf("pub enum Top { A, B }\n\
             mod inner {\n    /// unruster: sealed\n    pub enum Deep { X }\n}\n\
             fn f() { enum Local { L } }\n");
        let names: Vec<(&str, usize, bool)> = f
            .enums()
            .iter()
            .map(|e| (e.name.as_str(), e.variants.len(), e.sealed))
            .collect();
        assert_eq!(
            names,
            [("Top", 2, false), ("Deep", 1, true), ("Local", 1, false)]
        );
    }
}
