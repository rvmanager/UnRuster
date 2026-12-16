//! `crate-versions` — the repository's locked crate versions against the
//! fleet's master list (FIELD_REPORTS 2026-12-15 #102).
//!
//! **Why it gates.** A crate compiled at one version and one feature set is
//! compiled once on the machine for every repository that locks the same: a
//! shared build cache (sccache) reuses it, and an upgrade happens once, on
//! purpose. Left to itself every repository drifts — measured across the fleet:
//! tokio locked at four versions, reqwest 0.12 and 0.13 side by side in one
//! lock file, one offering's release build reusing 13 of its 270 crates from
//! another's. Consolidation without a gate decays the day after it lands.
//!
//! **Where the versions come from.** The repository's `unruster.kdl` names the
//! list, relative to itself:
//!
//! ```kdl
//! crates "../FleetCptn/fleet/standard/crates.kdl"
//! ```
//!
//! and the list names one version per crate:
//!
//! ```kdl
//! crate "tokio" "1.48.0" {
//!     features "macros" "rt-multi-thread" "net" "time"
//! }
//! crate "fleetcrypt" tag="v0.9.1"       // a git crate: by tag, or rev="<sha prefix>"
//! crate "windows-sys" "0.61.2" {
//!     also "0.59.0" reason="mio 1.1 still needs it"   // a second version allowed
//! }
//! ```
//!
//! **What it reports**, every `Cargo.lock` under the root read as text, no
//! network and no `cargo metadata`:
//!
//! * `off-list` (gates) — a crate the list names, locked at another version.
//! * `twice` (gates) — a crate the list does not name, locked at two or more
//!   versions in the repository.
//! * `config` / `list` / `lock` (gate) — no `unruster.kdl`, no `crates` key,
//!   a list or lock file that does not read: never a silent pass.
//! * `unlisted` (gates) — a direct dependency the list does not name: a new
//!   crate is a change to the list, not a repository's choice, and `unruster
//!   crate <name>` (see [`crate::crate_advice`]) is asked before it is made.
//! * `feature` (advisory) — a manifest asking a listed crate for a feature
//!   the list does not name. Lock files do not record features, so this one
//!   reads the `Cargo.toml` dependency declarations.
//!
//! **Waivers** live in `unruster.kdl` itself — `Cargo.lock` is rewritten by
//! cargo and keeps no comments. A `// unruster: ok(crate-versions/<key>) …`
//! line anywhere in it covers the whole repository for that key.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::context::{AnalysisCtx, Counts};
use crate::emit::{row, site};
use crate::parse::{display_path, Scope};

/// The repository's unruster configuration, at the root.
pub const CONFIG_FILE: &str = "unruster.kdl";

/// Rows at or above this gate. The problems are categories, not measurements:
/// a gating one scores [`GATES`], an advisory one [`ADVISES`].
pub const GATING_SCORE: f64 = 0.50;
const GATES: f64 = 1.00;
const ADVISES: f64 = 0.30;

/// Where the check looks: the scanned root for lock files and manifests, the
/// directory whose `unruster.kdl` names the list (the same root, except for a
/// snapshot of an older commit scanned in a temp dir), and the run's
/// `--exclude` and `--scope`.
#[derive(Clone, Copy)]
pub struct Tree<'a> {
    pub root: &'a Path,
    pub config_dir: &'a Path,
    pub excludes: &'a [String],
    pub scope: Scope,
}

impl<'a> Tree<'a> {
    pub fn new(root: &'a Path, excludes: &'a [String], scope: Scope) -> Self {
        Tree {
            root,
            config_dir: root,
            excludes,
            scope,
        }
    }

    /// The config file's path, as rows and waivers spell it.
    pub fn config_path(&self) -> PathBuf {
        self.config_dir.join(CONFIG_FILE)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Problem {
    Config,
    List,
    Lock,
    OffList,
    Twice,
    Unlisted,
    Feature,
}

impl Problem {
    fn as_str(self) -> &'static str {
        match self {
            Problem::Config => "config",
            Problem::List => "list",
            Problem::Lock => "lock",
            Problem::OffList => "off-list",
            Problem::Twice => "twice",
            Problem::Unlisted => "unlisted",
            Problem::Feature => "feature",
        }
    }

    fn gates(self) -> bool {
        match self {
            // An unlisted direct dependency gates: adding a crate is a list
            // change, and `unruster crate <name>` is asked before it is made.
            Problem::Config
            | Problem::List
            | Problem::Lock
            | Problem::OffList
            | Problem::Twice
            | Problem::Unlisted => true,
            Problem::Feature => false,
        }
    }
}

pub(crate) struct Finding {
    problem: Problem,
    krate: String,
    locked: String,
    pub(crate) wants: String,
    fix: String,
    file: String,
    line: usize,
    /// The waiver key: `<crate>@<locked>` for `off-list`, `<crate>@<a>+<b>`
    /// for `twice`, `<crate>` for `unlisted`, `<crate>/<feature>` for
    /// `feature`, and the problem's own name for `config`/`list`/`lock`.
    key: String,
    /// Where its waiver goes: the repository's `unruster.kdl`, whatever file
    /// the row is in. Set by [`run_counted`] once the findings are in.
    waiver_file: String,
}

impl Finding {
    fn plain(problem: Problem, file: &str, line: usize, wants: String, fix: String) -> Self {
        Finding {
            problem,
            krate: "-".to_string(),
            locked: "-".to_string(),
            wants,
            fix,
            file: file.to_string(),
            line,
            key: problem.as_str().to_string(),
            waiver_file: String::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// The list
// ---------------------------------------------------------------------------

/// One crate the list names.
#[derive(Debug, Default)]
pub(crate) struct Want {
    pub(crate) version: Option<String>,
    pub(crate) tag: Option<String>,
    pub(crate) rev: Option<String>,
    /// Further identities allowed beside the first (versions, tags or revs).
    pub(crate) also: Vec<String>,
    /// The features the fleet builds it with; `None` when the list is silent.
    pub(crate) features: Option<BTreeSet<String>>,
}

impl Want {
    /// Does a locked package match this entry, or one of its `also`s?
    pub(crate) fn accepts(&self, p: &Pkg) -> bool {
        let id = p.identity();
        if self.also.iter().any(|a| a == &id || p.git_rev_is(a)) {
            return true;
        }
        match (&self.tag, &self.rev) {
            (Some(t), _) => p.git.as_ref().is_some_and(|g| g.tag.as_deref() == Some(t)),
            (None, Some(r)) => p.git_rev_is(r),
            (None, None) => p.git.is_none() && self.version.as_deref() == Some(&p.version),
        }
    }

    /// The identity the list wants, as a row prints it.
    pub(crate) fn shown(&self) -> String {
        match (&self.tag, &self.rev, &self.version) {
            (Some(t), _, _) => format!("git tag {}", t),
            (None, Some(r), _) => format!("git rev {}", r),
            (None, None, Some(v)) => v.clone(),
            (None, None, None) => "-".to_string(),
        }
    }
}

/// 1-indexed line of a byte offset into `src`.
fn line_at_offset(src: &str, offset: usize) -> usize {
    let end = offset.min(src.len());
    src.as_bytes()[..end]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

/// A node's positional arguments, then its `name=value` properties; `None`
/// for a value that is not a string.
type ArgsAndProps = (Vec<Option<String>>, Vec<(String, Option<String>)>);

/// A KDL node's positional string arguments and its string properties.
fn args_and_props(node: &kdl::KdlNode) -> ArgsAndProps {
    let mut args = Vec::new();
    let mut props = Vec::new();
    for e in node.entries() {
        let v = e.value().as_string().map(str::to_string);
        match e.name() {
            Some(n) => props.push((n.value().to_string(), v)),
            None => args.push(v),
        }
    }
    (args, props)
}

/// Parse the master list. Problems in it are rows at the list's own lines: a
/// broken entry fails every repository's gate until it is fixed, once, in the
/// one place it is kept.
fn parse_list(src: &str, file: &str) -> (HashMap<String, Want>, Vec<Finding>) {
    let mut wants: HashMap<String, Want> = HashMap::new();
    let mut bad = Vec::new();
    let mut flag = |line: usize, what: String| {
        bad.push(Finding::plain(
            Problem::List,
            file,
            line,
            what,
            "fix the list entry (explain: crate-versions)".to_string(),
        ));
    };
    let doc = match kdl::KdlDocument::parse(src) {
        Ok(d) => d,
        Err(e) => {
            let (line, msg) = kdl_error_at(src, &e);
            flag(line, format!("the list is not valid KDL: {}", msg));
            return (wants, bad);
        }
    };
    for node in doc.nodes() {
        let line = line_at_offset(src, node.span().offset());
        if node.name().value() != "crate" {
            flag(
                line,
                format!(
                    "unknown node `{}` (the list holds `crate` nodes)",
                    node.name().value()
                ),
            );
            continue;
        }
        let (args, props) = args_and_props(node);
        let Some(Some(name)) = args.first().cloned() else {
            flag(line, "a `crate` node names no crate".to_string());
            continue;
        };
        let mut want = Want {
            version: args.get(1).cloned().flatten(),
            ..Want::default()
        };
        if args.len() > 2 || args.iter().any(Option::is_none) {
            flag(
                line,
                format!(
                    "`crate \"{}\"`: arguments are a name and a version, as strings",
                    name
                ),
            );
        }
        for (k, v) in props {
            match (k.as_str(), v) {
                ("tag", Some(v)) => want.tag = Some(v),
                ("rev", Some(v)) => want.rev = Some(v),
                (k, _) => flag(
                    line,
                    format!(
                        "`crate \"{}\"`: unknown property `{}` (tag=, rev=)",
                        name, k
                    ),
                ),
            }
        }
        if want.version.is_none() && want.tag.is_none() && want.rev.is_none() {
            flag(
                line,
                format!("`crate \"{}\"` names no version, tag= or rev=", name),
            );
            continue;
        }
        for child in node.children().map(|c| c.nodes()).unwrap_or_default() {
            let cline = line_at_offset(src, child.span().offset());
            let (cargs, cprops) = args_and_props(child);
            match child.name().value() {
                "also" => {
                    let reason = cprops
                        .iter()
                        .find(|(k, _)| k == "reason")
                        .and_then(|(_, v)| v.clone())
                        .filter(|r| !r.trim().is_empty());
                    match (cargs.as_slice(), reason) {
                        ([Some(id)], Some(_)) => want.also.push(id.clone()),
                        ([Some(_)], None) => flag(
                            cline,
                            format!(
                                "`also` under `{}` gives no reason= (say what forces the second \
                                 version)",
                                name
                            ),
                        ),
                        _ => flag(
                            cline,
                            format!("`also` under `{}` takes one version, tag or rev", name),
                        ),
                    }
                }
                "features" => {
                    let fs: Option<BTreeSet<String>> = cargs.iter().cloned().collect();
                    match fs {
                        Some(fs) => want.features.get_or_insert_with(BTreeSet::new).extend(fs),
                        None => flag(cline, format!("`features` under `{}` takes strings", name)),
                    }
                }
                other => flag(
                    cline,
                    format!(
                        "unknown node `{}` under `crate \"{}\"` (also, features)",
                        other, name
                    ),
                ),
            }
        }
        if wants.contains_key(&name) {
            flag(line, format!("`crate \"{}\"` is listed twice", name));
            continue;
        }
        wants.insert(name, want);
    }
    (wants, bad)
}

/// Where a KDL parse failed, and what it said.
fn kdl_error_at(src: &str, e: &kdl::KdlError) -> (usize, String) {
    match e.diagnostics.first() {
        Some(d) => (
            line_at_offset(src, d.span.offset()),
            d.message
                .clone()
                .or_else(|| d.help.clone())
                .unwrap_or_else(|| "parse error".to_string()),
        ),
        None => (1, "parse error".to_string()),
    }
}

// ---------------------------------------------------------------------------
// The repository's configuration
// ---------------------------------------------------------------------------

/// The list this repository is held to: its path as rows print it, its
/// entries, and the rows its own broken entries make.
pub(crate) type LoadedList = (String, HashMap<String, Want>, Vec<Finding>);

/// Read `unruster.kdl` and the list it names. `Err` carries the row that says
/// why there is no list — the check never passes for want of one.
pub(crate) fn load_list(tree: &Tree) -> Result<LoadedList, Box<Finding>> {
    let path = tree.config_path();
    let file = display_path(&path);
    let config_row = |line: usize, what: String, fix: &str| {
        Box::new(Finding::plain(
            Problem::Config,
            &file,
            line,
            what,
            fix.to_string(),
        ))
    };
    let src = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(config_row(
                1,
                format!(
                    "no {} names the fleet's crate list (FleetCptn fleet/standard/crates.kdl)",
                    CONFIG_FILE
                ),
                "create unruster.kdl at the repository root: crates \"../FleetCptn/fleet/\
                 standard/crates.kdl\"",
            ))
        }
        Err(e) => {
            return Err(config_row(
                1,
                format!("{} does not read: {}", CONFIG_FILE, e),
                "make it readable",
            ))
        }
    };
    let doc = kdl::KdlDocument::parse(&src).map_err(|e| {
        let (line, msg) = kdl_error_at(&src, &e);
        config_row(
            line,
            format!("{} is not valid KDL: {}", CONFIG_FILE, msg),
            "fix the syntax",
        )
    })?;
    let mut list: Option<(usize, String)> = None;
    for node in doc.nodes() {
        let line = line_at_offset(&src, node.span().offset());
        let (args, props) = args_and_props(node);
        match node.name().value() {
            "crates" => {
                let path = match (args.as_slice(), props.is_empty()) {
                    ([Some(p)], true) => p.clone(),
                    _ => {
                        return Err(config_row(
                            line,
                            "`crates` takes one string: the list's path, relative to this file"
                                .to_string(),
                            "crates \"../FleetCptn/fleet/standard/crates.kdl\"",
                        ))
                    }
                };
                if list.is_some() {
                    return Err(config_row(
                        line,
                        "`crates` is given twice".to_string(),
                        "keep one",
                    ));
                }
                list = Some((line, path));
            }
            other => {
                return Err(config_row(
                    line,
                    format!("unknown setting `{}` (crates)", other),
                    "remove it, or check its spelling",
                ))
            }
        }
    }
    let Some((line, rel)) = list else {
        return Err(config_row(
            1,
            format!("{} names no `crates` list", CONFIG_FILE),
            "add: crates \"../FleetCptn/fleet/standard/crates.kdl\"",
        ));
    };
    let list_path = tree.config_dir.join(&rel);
    let list_file = display_path(&list_path);
    let list_src = std::fs::read_to_string(&list_path).map_err(|e| {
        config_row(
            line,
            format!("the crate list {} does not read: {}", list_file, e),
            "check the path (relative to unruster.kdl) and that FleetCptn is checked out \
             beside this repository",
        )
    })?;
    let (wants, bad) = parse_list(&list_src, &list_file);
    Ok((list_file, wants, bad))
}

// ---------------------------------------------------------------------------
// Lock files
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub(crate) struct Git {
    pub(crate) tag: Option<String>,
    pub(crate) rev: Option<String>,
    pub(crate) sha: String,
}

#[derive(Debug)]
pub(crate) struct Pkg {
    pub(crate) name: String,
    pub(crate) version: String,
    /// `None`: a path package — a workspace member or a local path
    /// dependency, which the repository builds itself.
    pub(crate) source: Option<String>,
    pub(crate) git: Option<Git>,
    pub(crate) deps: Vec<String>,
    pub(crate) file: String,
    pub(crate) line: usize,
}

impl Pkg {
    /// What makes two locks of the same crate the same build input: the
    /// version from a registry, the tag or rev (else the commit) from git.
    pub(crate) fn identity(&self) -> String {
        match &self.git {
            None => self.version.clone(),
            Some(g) => match (&g.tag, &g.rev) {
                (Some(t), _) => t.clone(),
                (None, Some(r)) => r.clone(),
                (None, None) => format!("git-{}", g.sha.get(..7).unwrap_or(&g.sha)),
            },
        }
    }

    pub(crate) fn shown(&self) -> String {
        match &self.git {
            None => self.version.clone(),
            Some(g) => match (&g.tag, &g.rev) {
                (Some(t), _) => format!("git tag {}", t),
                (None, Some(r)) => format!("git rev {}", r),
                (None, None) => format!("git {}", g.sha.get(..7).unwrap_or(&g.sha)),
            },
        }
    }

    /// Is this a git package at `rev` — the `rev=` it was asked for, or a
    /// commit whose hash starts with it?
    fn git_rev_is(&self, rev: &str) -> bool {
        self.git.as_ref().is_some_and(|g| {
            g.rev.as_deref() == Some(rev) || (rev.len() >= 7 && g.sha.starts_with(rev))
        })
    }
}

/// `git+https://host/repo?tag=v0.9.1#<sha>` → its tag, rev and commit.
fn parse_git(source: &str) -> Option<Git> {
    let rest = source.strip_prefix("git+")?;
    let (url, sha) = rest.split_once('#').unwrap_or((rest, ""));
    let query = url.split_once('?').map(|(_, q)| q).unwrap_or("");
    let param = |k: &str| {
        query
            .split('&')
            .find_map(|kv| kv.strip_prefix(k)?.strip_prefix('='))
            .map(str::to_string)
    };
    Some(Git {
        tag: param("tag"),
        rev: param("rev"),
        sha: sha.to_string(),
    })
}

/// Every `[[package]]` of one lock file. The line is the package's `name =`
/// line, found by walking the `[[package]]` headers in step with the parsed
/// array — cargo writes both in the same order.
pub(crate) fn parse_lock(src: &str, file: &str) -> Result<Vec<Pkg>, (usize, String)> {
    let doc = toml_edit::Document::parse(src.to_string())
        .map_err(|e| (1, format!("Cargo.lock is not valid TOML: {}", e.message())))?;
    let headers: Vec<usize> = src
        .lines()
        .enumerate()
        .filter(|(_, l)| l.trim() == "[[package]]")
        .map(|(i, _)| i + 2)
        .collect();
    let Some(pkgs) = doc.get("package").and_then(|p| p.as_array_of_tables()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for (i, t) in pkgs.iter().enumerate() {
        let line = headers.get(i).copied().unwrap_or(1);
        let s = |k: &str| t.get(k).and_then(|v| v.as_str()).map(str::to_string);
        let (Some(name), Some(version)) = (s("name"), s("version")) else {
            return Err((line, "a [[package]] without name or version".to_string()));
        };
        let source = s("source");
        let deps = t
            .get("dependencies")
            .and_then(|d| d.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        out.push(Pkg {
            name,
            version,
            git: source.as_deref().and_then(parse_git),
            source,
            deps,
            file: file.to_string(),
            line,
        });
    }
    Ok(out)
}

/// The names a lock file's path packages depend on directly, among the
/// packages it locks from a registry or git.
fn direct_deps(pkgs: &[Pkg]) -> BTreeSet<String> {
    let sourced: BTreeSet<&str> = pkgs
        .iter()
        .filter(|p| p.source.is_some())
        .map(|p| p.name.as_str())
        .collect();
    pkgs.iter()
        .filter(|p| p.source.is_none())
        .flat_map(|p| p.deps.iter())
        // `"name"`, `"name version"` or `"name version (source)"`.
        .filter_map(|d| d.split_whitespace().next())
        .filter(|n| sourced.contains(n))
        .map(str::to_string)
        .collect()
}

/// Directories whose lock files and manifests are not the repository's own
/// builds: build output and third-party code committed as is, always; test
/// fixtures, unless `--scope all`.
pub(crate) fn skipped_dir(rel: &Path, scope: Scope) -> bool {
    rel.components().any(|c| {
        let c = c.as_os_str().to_string_lossy();
        matches!(
            c.as_ref(),
            "target" | "vendor" | "vendored" | "third_party" | "third-party"
        ) || (scope != Scope::All && matches!(c.as_ref(), "tests" | "fixtures" | "testdata"))
    })
}

/// Every `Cargo.lock` and `Cargo.toml` under the root, in path order.
fn cargo_files(tree: &Tree) -> anyhow::Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let mut locks = Vec::new();
    let mut manifests = Vec::new();
    for entry in crate::parse::build_walker(tree.root, tree.excludes)? {
        // unruster: ok(error-swallows/let-else-ok) 2026-12-15 — the source scan
        // walked the same tree and already reported its walk errors.
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let path = entry.path();
        let rel = path.strip_prefix(tree.root).unwrap_or(path);
        let rel_dir = rel.parent().unwrap_or(Path::new(""));
        if skipped_dir(rel_dir, tree.scope) {
            continue;
        }
        match path.file_name().and_then(|n| n.to_str()) {
            Some("Cargo.lock") => locks.push(path.to_path_buf()),
            Some("Cargo.toml") => manifests.push(path.to_path_buf()),
            _ => {}
        }
    }
    locks.sort();
    manifests.sort();
    Ok((locks, manifests))
}

// ---------------------------------------------------------------------------
// Manifests: features
// ---------------------------------------------------------------------------

/// `(crate, feature, line)` for each feature a manifest asks of a dependency,
/// wherever it is declared: `[dependencies]`, dev, build, per target, and
/// `[workspace.dependencies]`.
fn asked_features(src: &str) -> Vec<(String, String, usize)> {
    // unruster: ok(error-swallows/.ok) 2026-12-15 — a manifest that does not
    // parse is cargo's error to report; this only reads features from the ones
    // that do.
    let Some(doc) = toml_edit::Document::parse(src.to_string()).ok() else {
        return Vec::new();
    };
    let mut tables: Vec<&dyn toml_edit::TableLike> = vec![doc.as_table()];
    if let Some(ws) = doc.get("workspace").and_then(|w| w.as_table_like()) {
        tables.push(ws);
    }
    if let Some(targets) = doc.get("target").and_then(|t| t.as_table_like()) {
        tables.extend(targets.iter().filter_map(|(_, t)| t.as_table_like()));
    }
    let mut out = Vec::new();
    for t in tables {
        for key in ["dependencies", "dev-dependencies", "build-dependencies"] {
            let Some(deps) = t.get(key).and_then(|d| d.as_table_like()) else {
                continue;
            };
            for (dep, spec) in deps.iter() {
                let Some(spec) = spec.as_table_like() else {
                    continue;
                };
                let name = spec
                    .get("package")
                    .and_then(|p| p.as_str())
                    .unwrap_or(dep)
                    .to_string();
                let Some(fs) = spec.get("features").and_then(|f| f.as_array()) else {
                    continue;
                };
                let line = dep_line(src, dep);
                for f in fs.iter().filter_map(|v| v.as_str()) {
                    out.push((name.clone(), f.to_string(), line));
                }
            }
        }
    }
    out
}

/// The line a dependency is declared on: `dep = …`, `dep.features = …` or a
/// `[…dependencies.dep]` header. The first, else line 1.
fn dep_line(src: &str, dep: &str) -> usize {
    src.lines()
        .position(|l| {
            let t = l.trim_start();
            let after = t
                .strip_prefix(dep)
                .or_else(|| t.strip_prefix(&format!("\"{}\"", dep)))
                .map(str::trim_start);
            after.is_some_and(|a| a.starts_with('=') || a.starts_with('.'))
                || (t.starts_with('[') && t.trim_end().ends_with(&format!("dependencies.{}]", dep)))
        })
        .map_or(1, |i| i + 1)
}

// ---------------------------------------------------------------------------
// The check
// ---------------------------------------------------------------------------

/// The findings, how many lock files were read, and the list's path when one
/// was loaded.
type Found = (Vec<Finding>, usize, Option<String>);

fn findings(tree: &Tree) -> anyhow::Result<Found> {
    let (locks, manifests) = cargo_files(tree)?;
    // No lock file, nothing locked: there is no question to answer, and a crate
    // with no lock (a library) does not choose its dependencies' versions.
    if locks.is_empty() {
        return Ok((Vec::new(), 0, None));
    }
    let mut out = Vec::new();
    let mut pkgs: Vec<Pkg> = Vec::new();
    let mut direct: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for path in &locks {
        let file = display_path(path);
        let parsed = std::fs::read_to_string(path)
            .map_err(|e| (1, format!("Cargo.lock does not read: {}", e)))
            .and_then(|src| parse_lock(&src, &file));
        match parsed {
            Ok(ps) => {
                for d in direct_deps(&ps) {
                    if let Some(p) = ps.iter().find(|p| p.name == d && p.source.is_some()) {
                        direct.entry(d).or_insert((p.file.clone(), p.line));
                    }
                }
                pkgs.extend(ps.into_iter().filter(|p| p.source.is_some()));
            }
            Err((line, what)) => out.push(Finding::plain(
                Problem::Lock,
                &file,
                line,
                what,
                "regenerate it: cargo generate-lockfile".to_string(),
            )),
        }
    }
    let (list_file, wants, bad) = match load_list(tree) {
        Ok(l) => l,
        Err(f) => {
            out.push(*f);
            return Ok((out, locks.len(), None));
        }
    };
    out.extend(bad);

    let mut by_name: BTreeMap<&str, Vec<&Pkg>> = BTreeMap::new();
    for p in &pkgs {
        by_name.entry(p.name.as_str()).or_default().push(p);
    }
    for (name, locked) in &by_name {
        match wants.get(*name) {
            Some(want) => {
                // One row per lock file and identity: each lock is moved on
                // its own, and one waiver key covers them all.
                let mut seen = BTreeSet::new();
                for p in locked.iter().filter(|p| !want.accepts(p)) {
                    if !seen.insert((p.file.as_str(), p.identity())) {
                        continue;
                    }
                    out.push(Finding {
                        problem: Problem::OffList,
                        krate: name.to_string(),
                        locked: p.shown(),
                        wants: want.shown(),
                        fix: off_list_fix(name, p, want),
                        file: p.file.clone(),
                        line: p.line,
                        key: format!("{}@{}", name, p.identity()),
                        waiver_file: String::new(),
                    });
                }
            }
            None => {
                let ids: BTreeSet<String> = locked.iter().map(|p| p.identity()).collect();
                if ids.len() < 2 {
                    continue;
                }
                let several_files = locked.iter().any(|p| p.file != locked[0].file);
                let shown: BTreeSet<String> = locked
                    .iter()
                    .map(|p| {
                        if several_files {
                            format!("{} ({})", p.shown(), p.file)
                        } else {
                            p.shown()
                        }
                    })
                    .collect();
                out.push(Finding {
                    problem: Problem::Twice,
                    krate: name.to_string(),
                    locked: shown.into_iter().collect::<Vec<_>>().join(", "),
                    wants: "one version (the list does not name it)".to_string(),
                    fix: format!(
                        "`cargo tree -i {}@<version>` names what holds each; align them, or \
                         list the crate with an `also` in {}",
                        name, list_file
                    ),
                    file: locked[0].file.clone(),
                    line: locked[0].line,
                    key: format!("{}@{}", name, ids.into_iter().collect::<Vec<_>>().join("+")),
                    waiver_file: String::new(),
                });
            }
        }
    }
    for (name, (file, line)) in &direct {
        if wants.contains_key(name.as_str()) {
            continue;
        }
        let shown: BTreeSet<String> = by_name
            .get(name.as_str())
            .map(|ps| ps.iter().map(|p| p.shown()).collect())
            .unwrap_or_default();
        out.push(Finding {
            problem: Problem::Unlisted,
            krate: name.clone(),
            locked: shown.into_iter().collect::<Vec<_>>().join(", "),
            wants: "a list entry: a new crate is a list change".to_string(),
            fix: format!(
                "`unruster crate {}` names a listed alternative, or the line that registers it \
                 in {}",
                name, list_file
            ),
            file: file.clone(),
            line: *line,
            key: name.clone(),
            waiver_file: String::new(),
        });
    }
    for path in &manifests {
        // unruster: ok(error-swallows/let-else-ok) 2026-12-15 — a manifest the
        // walk found and that no longer reads asks for no features.
        let Ok(src) = std::fs::read_to_string(path) else {
            continue;
        };
        let file = display_path(path);
        for (name, feature, line) in asked_features(&src) {
            let Some(allowed) = wants.get(&name).and_then(|w| w.features.as_ref()) else {
                continue;
            };
            if allowed.contains(&feature) {
                continue;
            }
            out.push(Finding {
                problem: Problem::Feature,
                krate: name.clone(),
                locked: format!("feature {}", feature),
                wants: format!(
                    "features {}",
                    allowed.iter().cloned().collect::<Vec<_>>().join(" ")
                ),
                fix: format!(
                    "drop the feature, or add it to `{}`'s features in {}",
                    name, list_file
                ),
                file: file.clone(),
                line,
                key: format!("{}/{}", name, feature),
                waiver_file: String::new(),
            });
        }
    }
    Ok((out, locks.len(), Some(list_file)))
}

/// The command that moves one lock to the list's version.
fn off_list_fix(name: &str, p: &Pkg, want: &Want) -> String {
    let dir = Path::new(&p.file)
        .parent()
        .map(|d| d.to_string_lossy().to_string())
        .filter(|d| !d.is_empty());
    let cd = dir.map(|d| format!("cd {} && ", d)).unwrap_or_default();
    match (&want.tag, &want.rev, &want.version, &p.git) {
        (Some(t), _, _, _) => format!(
            "set `tag = \"{}\"` on `{}` in Cargo.toml, then {}cargo update -p {}",
            t, name, cd, name
        ),
        (None, Some(r), _, _) => format!(
            "set `rev = \"{}\"` on `{}` in Cargo.toml, then {}cargo update -p {}",
            r, name, cd, name
        ),
        (None, None, Some(v), None) => format!(
            "{}cargo update -p {}@{} --precise {} (raise the Cargo.toml requirement if it \
             refuses)",
            cd, name, p.version, v
        ),
        (None, None, Some(v), Some(_)) => format!(
            "depend on `{} = \"{}\"` from the registry, not git, then {}cargo update -p {}",
            name, v, cd, name
        ),
        (None, None, None, _) => "-".to_string(),
    }
}

pub fn run(ctx: &AnalysisCtx) -> anyhow::Result<usize> {
    Ok(run_counted(ctx)?.total)
}

pub fn run_counted(ctx: &AnalysisCtx) -> anyhow::Result<Counts> {
    let tree = &ctx.tree;
    let (mut found, lock_files, list) = findings(tree)?;
    found.sort_by(|a, b| {
        b.problem
            .gates()
            .cmp(&a.problem.gates())
            .then(a.problem.cmp(&b.problem))
            .then(a.krate.cmp(&b.krate))
            .then(a.file.cmp(&b.file))
            .then(a.line.cmp(&b.line))
    });
    ctx.retain_changed(&mut found, |f| f.file.as_str());
    // Every waiver for this check is in `unruster.kdl`, and covers the whole
    // file: the site a finding offers for matching is that file, keyed.
    let config = display_path(&tree.config_path());
    for f in &mut found {
        f.waiver_file.clone_from(&config);
    }
    let waived = ctx.retain_unsuppressed_tiered(
        "crate-versions",
        &mut found,
        |f| crate::suppress::Site::keyed(f.waiver_file.as_str(), 1, f.key.as_str()),
        |f| f.problem.gates(),
    );
    let gating = found.iter().filter(|f| f.problem.gates()).count();
    if !ctx.summary {
        let today = crate::suppress::Date::today();
        for f in &found {
            row!(
                ctx.out,
                "score" => format!("{:.2}", if f.problem.gates() { GATES } else { ADVISES }),
                "problem" => f.problem.as_str(),
                "crate" => f.krate.clone(),
                "locked" => f.locked.clone(),
                "wants" => f.wants.clone(),
                "fix" => f.fix.clone(),
                "at" => site(&f.file, f.line),
            );
            ctx.suggest_in_file("crate-versions", Some(&f.key), today, &config);
        }
    }
    ctx.out.summary(&format!(
        "({} crate-version finding(s), {} gating, across {} Cargo.lock file(s){}{}; explain: \
         crate-versions)",
        found.len(),
        gating,
        lock_files,
        match &list {
            Some(l) => format!(" against {}", l),
            None => String::new(),
        },
        ctx.waived_note(waived)
    ));
    Ok(Counts {
        total: found.len(),
        gating,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_git_source_gives_its_tag_rev_and_commit() {
        let g =
            parse_git("git+https://git.example/fleetcrypt?tag=v0.9.1#0123456789abcdef").unwrap();
        assert_eq!(g.tag.as_deref(), Some("v0.9.1"));
        assert_eq!(g.rev, None);
        assert_eq!(g.sha, "0123456789abcdef");
        assert!(parse_git("registry+https://github.com/rust-lang/crates.io-index").is_none());
    }

    #[test]
    fn a_list_entry_needs_a_version_and_an_also_needs_a_reason() {
        let src = "crate \"tokio\" \"1.48.0\"\ncrate \"serde\"\ncrate \"windows-sys\" \"0.61.2\" {\n    also \"0.59.0\"\n}\n";
        let (wants, bad) = parse_list(src, "crates.kdl");
        assert!(wants.contains_key("tokio"));
        let lines: Vec<usize> = bad.iter().map(|f| f.line).collect();
        assert_eq!(
            lines,
            vec![2, 4],
            "{:?}",
            bad.iter().map(|f| &f.wants).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_dependency_line_is_found_in_each_spelling() {
        let src = "[package]\nname = \"a\"\n\n[dependencies]\nserde = \"1\"\ntokio = { version = \"1\" }\n\n[dependencies.rustls]\nversion = \"0.23\"\n";
        assert_eq!(dep_line(src, "tokio"), 6);
        assert_eq!(dep_line(src, "rustls"), 8);
        assert_eq!(dep_line(src, "serde"), 5);
    }
}
