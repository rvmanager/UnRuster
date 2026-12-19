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
//! toolchain "1.97.1"                    // the fleet's Rust toolchain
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
//! * `toolchain` (gates) — a lock whose directory builds with another Rust
//!   toolchain than the list's `toolchain "…"`: no `rust-toolchain[.toml]`
//!   governs it, or one names another channel. rustc is part of every sccache
//!   key, so two toolchains share nothing.
//! * `feature` (advisory) — a manifest asking a listed crate for a feature
//!   outside what the list's features turn on (through the crate's own
//!   `[features]`, from cargo's unpacked sources). Lock files do not record
//!   features, so this one reads the `Cargo.toml` dependency declarations.
//!
//! **Waivers** live in `unruster.kdl` itself — `Cargo.lock` is rewritten by
//! cargo and keeps no comments. A `// unruster: ok(crate-versions/<key>) …`
//! line anywhere in it covers the whole repository for that key.

use std::collections::btree_map::Entry;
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
/// directory whose `unruster.kdl` names the list ([`config_dir_for`] the root:
/// the root's own, else the nearest up to the git top level; the real root's
/// for a snapshot of an older commit scanned in a temp dir), and the run's
/// `--exclude` and `--scope`.
#[derive(Clone, Copy)]
pub struct Tree<'a> {
    pub root: &'a Path,
    pub config_dir: &'a Path,
    pub excludes: &'a [String],
    pub scope: Scope,
}

impl<'a> Tree<'a> {
    pub fn new(root: &'a Path, config_dir: &'a Path, excludes: &'a [String], scope: Scope) -> Self {
        Tree {
            root,
            config_dir,
            excludes,
            scope,
        }
    }

    /// The config file's path, as rows and waivers spell it.
    pub fn config_path(&self) -> PathBuf {
        self.config_dir.join(CONFIG_FILE)
    }
}

/// The directory whose `unruster.kdl` governs a run from `root`: the nearest
/// one from `root` up to the top of the git repository `root` is in, as cargo
/// finds its workspace, so a crate folder's run (`FleetCptn/fltmgr`) reads
/// the repository's (FIELD_REPORTS 2026-12-18 #114). Spelled from `root`
/// (`..` from `.`). `root` itself when no directory up to the top has one,
/// or `root` is in no repository: the walk never leaves a repository, nor
/// climbs from a tree that has none.
pub fn config_dir_for(root: &Path) -> PathBuf {
    // unruster: ok(error-swallows/let-else-ok) 2026-12-18 — a root that does not resolve is read as it is spelled: its own unruster.kdl or none
    let Ok(real) = root.canonicalize() else {
        return root.to_path_buf();
    };
    // The repository's top: the nearest directory with a `.git`.
    let Some(top) = real.ancestors().position(|d| d.join(".git").exists()) else {
        return root.to_path_buf();
    };
    let mut spelled = root.to_path_buf();
    for dir in real.ancestors().take(top + 1) {
        if dir.join(CONFIG_FILE).is_file() {
            return fold_parents(&spelled);
        }
        spelled.push("..");
    }
    root.to_path_buf()
}

/// `a/b/..` → `a`, `./..` → `..`: the `..`s a walk up spelled, folded.
fn fold_parents(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir
                if matches!(
                    out.components().next_back(),
                    Some(std::path::Component::Normal(_))
                ) =>
            {
                out.pop();
            }
            c => out.push(c),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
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
    Toolchain,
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
            Problem::Toolchain => "toolchain",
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
            | Problem::Unlisted
            | Problem::Toolchain => true,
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
    /// `feature`, `toolchain@<lock's directory>` for `toolchain`, and the
    /// problem's own name for `config`/`list`/`lock`.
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

    /// The version a registry lock should move to: the list's, or the `also`
    /// on the locked version's semver line when there is one — a third-party
    /// crate holding `crypto-common 0.1` moves to the `also` 0.1.7, which
    /// cargo can do, not to 0.2.2, which it cannot (FIELD_REPORTS 2026-12-16
    /// #103). `None` for a git entry.
    pub(crate) fn target_for(&self, p: &Pkg) -> Option<String> {
        if self.tag.is_some() || self.rev.is_some() {
            return None;
        }
        let main = self.version.clone()?;
        if p.git.is_some() || crate::crate_advice::compatible(&p.version, &main) {
            return Some(main);
        }
        Some(
            self.also
                .iter()
                .find(|a| crate::crate_advice::compatible(&p.version, a))
                .cloned()
                .unwrap_or(main),
        )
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
fn parse_list(src: &str, file: &str) -> List {
    let mut wants: HashMap<String, Want> = HashMap::new();
    let mut toolchain: Option<String> = None;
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
            return List {
                file: file.to_string(),
                wants,
                toolchain,
                bad,
            };
        }
    };
    for node in doc.nodes() {
        let line = line_at_offset(src, node.span().offset());
        if node.name().value() == "toolchain" {
            let (args, props) = args_and_props(node);
            match (args.as_slice(), props.is_empty(), &toolchain) {
                ([Some(t)], true, None) => toolchain = Some(t.clone()),
                ([Some(_)], true, Some(_)) => flag(line, "`toolchain` is given twice".to_string()),
                _ => flag(
                    line,
                    "`toolchain` takes one string: the fleet's channel, like \"1.97.1\""
                        .to_string(),
                ),
            }
            continue;
        }
        if node.name().value() != "crate" {
            flag(
                line,
                format!(
                    "unknown node `{}` (the list holds `crate` nodes and one `toolchain`)",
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
                    // A git crate's `also` is spelled like its line:
                    // `also tag="v0.9.1"` (or `rev=`), or positionally
                    // (FIELD_REPORTS 2026-12-18 #116).
                    let git = want.tag.is_some() || want.rev.is_some();
                    let named: Vec<&String> = cprops
                        .iter()
                        .filter(|(k, _)| k == "tag" || k == "rev")
                        .filter_map(|(_, v)| v.as_ref())
                        .collect();
                    let unknown = cprops
                        .iter()
                        .find(|(k, _)| !matches!(k.as_str(), "reason" | "tag" | "rev"));
                    let form = if git {
                        format!(
                            "`also tag=\"<tag>\" reason=\"…\"` (or `rev=`, or the tag alone: \
                             `also \"<tag>\" reason=\"…\"`), as `{}`'s own line",
                            name
                        )
                    } else {
                        "`also \"<version>\" reason=\"…\"`".to_string()
                    };
                    let id = match (cargs.as_slice(), named.as_slice()) {
                        ([Some(id)], []) => Some(id.clone()),
                        ([], [id]) if git => Some((*id).clone()),
                        _ => None,
                    };
                    match (id, reason, unknown) {
                        (_, _, Some((k, _))) => flag(
                            cline,
                            format!(
                                "`also` under `{}`: unknown property `{}`; it takes {}",
                                name, k, form
                            ),
                        ),
                        (Some(id), Some(_), None) => want.also.push(id),
                        (Some(_), None, None) => flag(
                            cline,
                            format!(
                                "`also` under `{}` gives no reason= (say what forces the second \
                                 version)",
                                name
                            ),
                        ),
                        (None, _, None) => flag(
                            cline,
                            format!(
                                "`also` under `{}` takes one {}: {}",
                                name,
                                if git { "tag or rev" } else { "version" },
                                form
                            ),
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
    List {
        file: file.to_string(),
        wants,
        toolchain,
        bad,
    }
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

/// The list this repository is held to.
pub(crate) struct List {
    /// Its path, as rows print it.
    pub(crate) file: String,
    pub(crate) wants: HashMap<String, Want>,
    /// The fleet's Rust toolchain (`toolchain "1.97.1"`), when the list names
    /// one (FIELD_REPORTS 2026-12-16 #104).
    pub(crate) toolchain: Option<String>,
    /// The rows the list's own broken entries make.
    pub(crate) bad: Vec<Finding>,
}

/// Read `unruster.kdl` and the list it names. `Err` carries the row that says
/// why there is no list — the check never passes for want of one.
pub(crate) fn load_list(tree: &Tree) -> Result<List, Box<Finding>> {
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
                    "no {} names the fleet's crate list (FleetCptn fleet/standard/crates.kdl), \
                     here or in a directory above up to the git repository's top",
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
    let err = match std::fs::read_to_string(&list_path) {
        Ok(list_src) => return Ok(parse_list(&list_src, &list_file)),
        Err(e) => e,
    };
    // A path relative to `unruster.kdl` names a file beside the *repository*,
    // which a linked worktree (`git worktree add`, Claude Code's
    // `.claude/worktrees/<name>/`) is not beside: read it from the main
    // worktree's copy of this directory too (FIELD_REPORTS 2026-12-18 #120).
    let twin = (err.kind() == std::io::ErrorKind::NotFound && Path::new(&rel).is_relative())
        .then(|| main_worktree_twin(tree.config_dir))
        .flatten();
    if let Some(main_dir) = &twin {
        let main_path = crate::orphans::normalise_path(&main_dir.join(&rel));
        if let Ok(list_src) = std::fs::read_to_string(&main_path) {
            return Ok(parse_list(&list_src, &display_path(&main_path)));
        }
    }
    Err(config_row(
        line,
        match &twin {
            Some(main_dir) => format!(
                "the crate list {} does not read: {}; this is a linked git worktree, and the \
                 main worktree's {} does not read either",
                list_file,
                err,
                display_path(&crate::orphans::normalise_path(&main_dir.join(&rel))),
            ),
            None => format!("the crate list {} does not read: {}", list_file, err),
        },
        "check the path (relative to unruster.kdl) and that FleetCptn is checked out \
         beside this repository",
    ))
}

/// When `dir` is inside a linked git worktree, the same directory in the main
/// worktree — the parent of `git rev-parse --git-common-dir` — else `None`
/// (the main worktree itself, no repository, no git).
fn main_worktree_twin(dir: &Path) -> Option<PathBuf> {
    let real = dir.canonicalize().ok()?;
    let git = |args: &[&str]| -> Option<String> {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&real)
            .args(args)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let top = Path::new(&git(&["rev-parse", "--show-toplevel"])?)
        .canonicalize()
        .ok()?;
    // Relative to `real` when git prints it so (older git, from the top).
    let common = real.join(git(&["rev-parse", "--git-common-dir"])?);
    let main = common.canonicalize().ok()?.parent()?.to_path_buf();
    if main == top {
        return None;
    }
    Some(main.join(real.strip_prefix(&top).ok()?))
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
fn direct_deps(pkgs: &[Pkg], outside: &BTreeSet<String>) -> BTreeSet<String> {
    direct_ids(pkgs, outside)
        .into_iter()
        .map(|(n, _)| n)
        .collect()
}

/// The registry or git packages the repository's own packages depend on, as
/// `(name, version)`: a lock entry names the version only when two are locked
/// (`"syn 2.0.117"`), and then the other one is somebody else's. A path
/// package of another repository (`outside`) is not the repository's own.
fn direct_ids(pkgs: &[Pkg], outside: &BTreeSet<String>) -> BTreeSet<(String, String)> {
    let sourced: Vec<&Pkg> = pkgs.iter().filter(|p| p.source.is_some()).collect();
    let mut out = BTreeSet::new();
    // `"name"`, `"name version"` or `"name version (source)"`.
    for d in pkgs
        .iter()
        .filter(|p| p.source.is_none() && !outside.contains(&p.name))
        .flat_map(|p| p.deps.iter())
    {
        let mut words = d.split_whitespace();
        let Some(name) = words.next() else {
            continue;
        };
        let version = words.next();
        for p in sourced
            .iter()
            .filter(|p| p.name == name && version.is_none_or(|v| v == p.version))
        {
            out.insert((p.name.clone(), p.version.clone()));
        }
    }
    out
}

/// Does the lock entry `d` (`"name"`, `"name version"` or `"name version
/// (source)"`) name `p`?
fn dep_names(d: &str, p: &Pkg) -> bool {
    let mut words = d.splitn(3, ' ');
    words.next() == Some(p.name.as_str())
        && words.next().is_none_or(|v| v == p.version)
        && words.next().is_none_or(|s| {
            s.trim_start_matches('(').trim_end_matches(')') == p.source.as_deref().unwrap_or("")
        })
}

/// The path packages of one lock file that are another repository's: those
/// the repository's manifests take by a path outside its root (`declared`),
/// and the path packages only they bring in (`store-grant`, which
/// `../StoreBis`'s `store-client` takes). Their dependencies' versions are
/// set in that other workspace (FIELD_REPORTS 2026-12-16 #108).
fn outside_packages(ps: &[Pkg], declared: &BTreeMap<String, PathBuf>) -> BTreeSet<String> {
    let paths: Vec<&Pkg> = ps.iter().filter(|p| p.source.is_none()).collect();
    let mut out: BTreeSet<String> = paths
        .iter()
        .filter(|p| declared.contains_key(&p.name))
        .map(|p| p.name.clone())
        .collect();
    loop {
        let more: Vec<String> = paths
            .iter()
            .filter(|q| !out.contains(&q.name))
            .filter(|q| {
                let mut dependents = paths
                    .iter()
                    .filter(|d| d.deps.iter().any(|e| dep_names(e, q)))
                    .peekable();
                dependents.peek().is_some() && dependents.all(|d| out.contains(&d.name))
            })
            .map(|q| q.name.clone())
            .collect();
        if more.is_empty() {
            return out;
        }
        out.extend(more);
    }
}

/// The manifest of the workspace a package directory belongs to: the nearest
/// `Cargo.toml` from `dir` upward with a `[workspace]` table, else the
/// package's own; spelled from `dir` (`../StoreBis/Server/Cargo.toml`). The
/// walk is on the real path, so a `dir` spelled from `.` never climbs into
/// the repository's own workspace.
fn workspace_manifest(dir: &Path) -> PathBuf {
    // unruster: ok(error-swallows/.ok) 2026-12-16 — display only: a directory that does not resolve shows the package's own manifest
    let up = std::fs::canonicalize(dir).ok().and_then(|real| {
        real.ancestors().position(|a| {
            std::fs::read_to_string(a.join("Cargo.toml"))
                // unruster: ok(error-swallows/.ok) 2026-12-16 — most directories up the walk hold no Cargo.toml; one that does not read is no workspace
                .ok()
                .and_then(|src| parse_manifest(&src))
                .is_some_and(|doc| doc.get("workspace").is_some())
        })
    });
    let mut out = dir.to_path_buf();
    for _ in 0..up.unwrap_or(0) {
        out.push("..");
    }
    out.join("Cargo.toml")
}

/// `path` as the rows show it, `..` folded away: `../StoreBis/Server/Cargo.toml`
/// from a root spelled `.`.
fn shown_outside(path: &Path) -> String {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir
                if matches!(
                    out.components().next_back(),
                    Some(std::path::Component::Normal(_))
                ) =>
            {
                out.pop();
            }
            c => out.push(c),
        }
    }
    display_path(&out)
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
    let Some(doc) = parse_manifest(src) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (dep, spec) in dep_specs(&doc) {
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
    out
}

fn parse_manifest(src: &str) -> Option<toml_edit::Document<String>> {
    // unruster: ok(error-swallows/.ok) 2026-12-15 — a manifest that does not
    // parse is cargo's error to report; this only reads features and paths
    // from the ones that do.
    toml_edit::Document::parse(src.to_string()).ok()
}

/// Every dependency a manifest declares with a table, as `(key, spec)`:
/// `[dependencies]`, dev, build, per target, and `[workspace.dependencies]`.
fn dep_specs(doc: &toml_edit::Document<String>) -> Vec<(&str, &dyn toml_edit::TableLike)> {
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
            out.extend(
                deps.iter()
                    .filter_map(|(dep, spec)| Some((dep, spec.as_table_like()?))),
            );
        }
    }
    out
}

/// The path dependencies a manifest in `dir` declares, as `(package, its
/// directory)`.
fn path_deps(src: &str, dir: &Path) -> Vec<(String, PathBuf)> {
    let Some(doc) = parse_manifest(src) else {
        return Vec::new();
    };
    dep_specs(&doc)
        .into_iter()
        .filter_map(|(dep, spec)| {
            let path = spec.get("path")?.as_str()?;
            let name = spec.get("package").and_then(|p| p.as_str()).unwrap_or(dep);
            Some((name.to_string(), dir.join(path)))
        })
        .collect()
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
    let mut direct_versions: BTreeSet<(String, String)> = BTreeSet::new();
    let declared = declared_outside(tree.root, &manifests);
    let mut path_pkgs: Vec<Pkg> = Vec::new();
    let mut outside: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for path in &locks {
        let file = display_path(path);
        let parsed = std::fs::read_to_string(path)
            .map_err(|e| (1, format!("Cargo.lock does not read: {}", e)))
            .and_then(|src| parse_lock(&src, &file));
        match parsed {
            Ok(ps) => {
                let theirs = outside_packages(&ps, &declared);
                direct_versions.extend(direct_ids(&ps, &theirs));
                for d in direct_deps(&ps, &theirs) {
                    if let Some(p) = ps.iter().find(|p| p.name == d && p.source.is_some()) {
                        direct.entry(d).or_insert((p.file.clone(), p.line));
                    }
                }
                outside.insert(file.clone(), theirs);
                let (sourced, paths): (Vec<Pkg>, Vec<Pkg>) =
                    ps.into_iter().partition(|p| p.source.is_some());
                pkgs.extend(sourced);
                path_pkgs.extend(paths);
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
    let List {
        file: list_file,
        wants,
        toolchain,
        bad,
    } = match load_list(tree) {
        Ok(l) => l,
        Err(f) => {
            out.push(*f);
            return Ok((out, locks.len(), None));
        }
    };
    out.extend(bad);
    if let Some(tc) = &toolchain {
        out.extend(toolchain_rows(tree, &locks, tc));
    }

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
                    let target = want.target_for(p);
                    let wants_shown = match &target {
                        Some(t) if Some(t) != want.version.as_ref() => {
                            format!("{} (the `also` on this line)", t)
                        }
                        Some(t) => t.clone(),
                        None => want.shown(),
                    };
                    out.push(Finding {
                        problem: Problem::OffList,
                        krate: name.to_string(),
                        locked: p.shown(),
                        wants: wants_shown,
                        fix: off_list_fix(
                            name,
                            p,
                            want,
                            target.as_deref(),
                            &Holders {
                                direct: direct_versions
                                    .contains(&(name.to_string(), p.version.clone())),
                                twice: locked.iter().filter(|q| q.file == p.file).count() > 1,
                                outside: held_outside(p, &pkgs, &path_pkgs, &outside, &declared),
                            },
                        ),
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
    let mut tables: HashMap<String, Option<BTreeMap<String, Vec<String>>>> = HashMap::new();
    for path in &manifests {
        // unruster: ok(error-swallows/let-else-ok) 2026-12-15 — a manifest the
        // walk found and that no longer reads asks for no features.
        let Ok(src) = std::fs::read_to_string(path) else {
            continue;
        };
        let file = display_path(path);
        for (name, feature, line) in asked_features(&src) {
            let Some(want) = wants.get(&name) else {
                continue;
            };
            let Some(allowed) = want.features.as_ref() else {
                continue;
            };
            let table = tables.entry(name.clone()).or_insert_with(|| {
                let locked = by_name
                    .get(name.as_str())
                    .into_iter()
                    .flatten()
                    .map(|p| &p.version);
                want.version
                    .iter()
                    .chain(locked)
                    .find_map(|v| crate::crate_advice::feature_table(&name, v))
            });
            // The list's features turn on more than they name: `full` is
            // tokio's `rt`, `macros`, `net`… (FIELD_REPORTS 2026-12-16 #105).
            let built = match table {
                Some(t) => {
                    feature_closure(t, allowed.iter().cloned().chain(["default".to_string()]))
                }
                None => allowed.clone(),
            };
            if built.contains(&feature) {
                continue;
            }
            let unread = if table.is_none() {
                format!(
                    " ({}'s own [features] are not in cargo's local sources, so the list's \
                     features were compared by name; `cargo fetch` lets the check expand them)",
                    name
                )
            } else {
                String::new()
            };
            out.push(Finding {
                problem: Problem::Feature,
                krate: name.clone(),
                locked: format!("feature {}", feature),
                wants: format!(
                    "features {}",
                    allowed.iter().cloned().collect::<Vec<_>>().join(" ")
                ),
                fix: format!(
                    "drop the feature, or add it to `{}`'s features in {}{}",
                    name, list_file, unread
                ),
                file: file.clone(),
                line,
                key: format!("{}/{}", name, feature),
                waiver_file: String::new(),
            });
        }
    }
    group_families(&mut out, &pkgs);
    Ok((out, locks.len(), Some(list_file)))
}

/// Who holds an off-list lock, for its fix.
struct Holders {
    /// One of the repository's own packages depends on this version.
    direct: bool,
    /// The lock file holds another version of the crate, so `-p name` alone
    /// is ambiguous.
    twice: bool,
    /// Every package that depends on it is a path package of another
    /// repository: `(their names, the manifests their workspace sets
    /// versions in)`.
    outside: Option<(Vec<String>, Vec<String>)>,
}

/// The path dependencies the repository's manifests take from outside its
/// root, as `(package, its directory spelled from the manifest)`.
fn declared_outside(root: &Path, manifests: &[PathBuf]) -> BTreeMap<String, PathBuf> {
    // unruster: ok(error-swallows/let-else-ok) 2026-12-16 — a root that does not resolve has no outside: each fix keeps its in-repository text
    let Ok(real_root) = std::fs::canonicalize(root) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for m in manifests {
        // unruster: ok(error-swallows/let-else-ok) 2026-12-16 — the features pass reads the same manifests; one that does not read declares no path
        let Ok(src) = std::fs::read_to_string(m) else {
            continue;
        };
        let dir = m.parent().unwrap_or(Path::new(""));
        for (name, path) in path_deps(&src, dir) {
            let outside = std::fs::canonicalize(&path).is_ok_and(|p| !p.starts_with(&real_root));
            if outside {
                out.entry(name).or_insert(path);
            }
        }
    }
    out
}

/// When every package of `p`'s lock file that depends on `p` is a path
/// package of another repository: their names, and the workspace manifests
/// the repository's own path dependencies among them belong to.
fn held_outside(
    p: &Pkg,
    pkgs: &[Pkg],
    path_pkgs: &[Pkg],
    outside: &BTreeMap<String, BTreeSet<String>>,
    declared: &BTreeMap<String, PathBuf>,
) -> Option<(Vec<String>, Vec<String>)> {
    let theirs = outside.get(&p.file)?;
    let holders: BTreeSet<&str> = pkgs
        .iter()
        .chain(path_pkgs)
        .filter(|d| d.file == p.file && d.deps.iter().any(|e| dep_names(e, p)))
        .map(|d| d.name.as_str())
        .collect();
    if holders.is_empty() || !holders.iter().all(|h| theirs.contains(*h)) {
        return None;
    }
    // Up from the holders, through the other repository's path packages, to
    // the ones this repository takes by path: their workspaces set the version.
    let mut todo: Vec<&str> = holders.iter().copied().collect();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut manifests: BTreeSet<String> = BTreeSet::new();
    while let Some(n) = todo.pop() {
        if !seen.insert(n) {
            continue;
        }
        if let Some(dir) = declared.get(n) {
            manifests.insert(shown_outside(&workspace_manifest(dir)));
        }
        let Some(q) = path_pkgs.iter().find(|q| q.file == p.file && q.name == n) else {
            continue;
        };
        todo.extend(
            path_pkgs
                .iter()
                .filter(|d| d.file == p.file && theirs.contains(&d.name))
                .filter(|d| d.deps.iter().any(|e| dep_names(e, q)))
                .map(|d| d.name.as_str()),
        );
    }
    Some((
        holders.into_iter().map(str::to_string).collect(),
        manifests.into_iter().collect(),
    ))
}

/// The command that moves one lock to the list's version: `target`, the
/// list's version or the `also` on the locked version's line.
fn off_list_fix(name: &str, p: &Pkg, want: &Want, target: Option<&str>, by: &Holders) -> String {
    let dir = Path::new(&p.file)
        .parent()
        .map(|d| d.to_string_lossy().to_string())
        .filter(|d| !d.is_empty());
    let cd = dir.map(|d| format!("cd {} && ", d)).unwrap_or_default();
    let spec = if by.twice {
        format!("{}@{}", name, p.version)
    } else {
        name.to_string()
    };
    // The version is another repository's choice: say whose, and where.
    let elsewhere = |what: &str, how: String| {
        let (names, manifests) = by.outside.as_ref()?;
        let place = if manifests.is_empty() {
            "their own workspace".to_string()
        } else {
            manifests.join(", ")
        };
        Some(format!(
            "held by {}, path packages of another repository: {} is set in {}; {} there, \
             and this lock follows on its next cargo build",
            names.join(", "),
            what,
            place,
            how
        ))
    };
    match (&want.tag, &want.rev, target, &p.git) {
        (Some(t), _, _, _) => elsewhere("the tag", format!("set `tag = \"{}\"`", t))
            .unwrap_or_else(|| {
                format!(
                    "set `tag = \"{}\"` on `{}` in Cargo.toml, then {}cargo update -p {}",
                    t, name, cd, spec
                )
            }),
        (None, Some(r), _, _) => elsewhere("the rev", format!("set `rev = \"{}\"`", r))
            .unwrap_or_else(|| {
                format!(
                    "set `rev = \"{}\"` on `{}` in Cargo.toml, then {}cargo update -p {}",
                    r, name, cd, spec
                )
            }),
        (None, None, Some(v), Some(_)) => elsewhere(
            "the git source",
            format!("depend on `{} = \"{}\"` from the registry", name, v),
        )
        .unwrap_or_else(|| {
            format!(
                "depend on `{} = \"{}\"` from the registry, not git, then {}cargo update -p {}",
                name, v, cd, spec
            )
        }),
        (None, None, Some(v), None) if crate::crate_advice::compatible(&p.version, v) => {
            format!(
                "{}cargo update -p {}@{} --precise {}",
                cd, name, p.version, v
            )
        }
        // Another semver line: cargo cannot get there by `--precise`.
        (None, None, Some(v), None) if by.direct => format!(
            "raise `{} = \"{}\"` in Cargo.toml (another semver line: adapt the code), then \
             {}cargo update -p {}@{}",
            name,
            crate::crate_advice::requirement(v),
            cd,
            name,
            p.version
        ),
        (None, None, Some(v), None) => elsewhere(
            "the requirement",
            format!(
                "raise it to `{} = \"{}\"`",
                name,
                crate::crate_advice::requirement(v)
            ),
        )
        .unwrap_or_else(|| {
            format!(
                "a dependency holds {} {}'s semver line, which the list does not name: `{}cargo \
                 tree -i {}@{}` names it; it moves when that dependency does, or the list names \
                 this line with an `also`",
                name, p.version, cd, name, p.version
            )
        }),
        (None, None, None, _) => "-".to_string(),
    }
}

/// Every feature `start` turns on, through the crate's own `[features]`:
/// `full = ["rt", "macros", …]`, a `dep:x` or `x/feature` entry turning on
/// the optional dependency `x` (which is a feature name too, unless `x?/`).
fn feature_closure(
    table: &BTreeMap<String, Vec<String>>,
    start: impl IntoIterator<Item = String>,
) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut todo: Vec<String> = start.into_iter().collect();
    while let Some(f) = todo.pop() {
        if !seen.insert(f.clone()) {
            continue;
        }
        for e in table.get(&f).into_iter().flatten() {
            if let Some(dep) = e.strip_prefix("dep:") {
                seen.insert(dep.to_string());
            } else if let Some((dep, _)) = e.split_once('/') {
                if !dep.ends_with('?') {
                    todo.push(dep.to_string());
                }
            } else {
                todo.push(e.clone());
            }
        }
    }
    seen
}

/// Off-list locks cargo can only move together: `js-sys 0.3.104` requires
/// `wasm-bindgen = "=0.2.127"`, so neither moves alone, and each row's own
/// `--precise` fails (FIELD_REPORTS 2026-12-16 #106). From cargo's index cache
/// (no network), two ways a `=` ties packages of one lock file: the target
/// version pins a dependency (`serde 1.0.230` → `serde_core =1.0.230`), or a
/// locked dependent pins the old version (`js-sys 0.3.104` → `wasm-bindgen
/// =0.2.127`). The rows of a family that cannot move alone get one command
/// naming all of it, unlisted members included.
fn group_families(out: &mut [Finding], pkgs: &[Pkg]) {
    let mut by_file: BTreeMap<&str, Vec<&Pkg>> = BTreeMap::new();
    for p in pkgs.iter().filter(|p| p.git.is_none()) {
        by_file.entry(p.file.as_str()).or_default().push(p);
    }
    for (file, lock) in by_file {
        // spec `name@from` → target, for every package that has to move.
        let mut moving: BTreeMap<String, Option<String>> = BTreeMap::new();
        let mut todo: Vec<(String, String, Option<String>)> = Vec::new();
        for f in out
            .iter()
            .filter(|f| f.problem == Problem::OffList && f.file == file)
        {
            let Some((name, from)) = f.key.split_once('@') else {
                continue;
            };
            let to = f.wants.split(' ').next().map(str::to_string);
            if lock.iter().any(|p| p.name == name && p.version == from) {
                moving.insert(f.key.clone(), to.clone());
                todo.push((name.to_string(), from.to_string(), to));
            }
        }
        // Union-find over specs, by name.
        let mut parent: BTreeMap<String, String> = BTreeMap::new();
        fn root(parent: &mut BTreeMap<String, String>, x: &str) -> String {
            let mut r = x.to_string();
            while let Some(p) = parent.get(&r).filter(|p| **p != r) {
                r = p.clone();
            }
            parent.insert(x.to_string(), r.clone());
            r
        }
        let join = |parent: &mut BTreeMap<String, String>, a: &str, b: &str| {
            let (ra, rb) = (root(parent, a), root(parent, b));
            if ra != rb {
                parent.insert(ra, rb);
            }
        };
        while let Some((name, from, to)) = todo.pop() {
            let me = format!("{}@{}", name, from);
            // The target pins a dependency that the lock holds elsewhere.
            if let Some(to) = &to {
                for (dep, req) in crate::crate_advice::requirements(&name, to).unwrap_or_default() {
                    let Some(x) = req.trim().strip_prefix('=').map(str::trim) else {
                        continue;
                    };
                    for d in lock.iter().filter(|d| d.name == dep && d.version != x) {
                        let spec = format!("{}@{}", d.name, d.version);
                        join(&mut parent, &me, &spec);
                        if let Entry::Vacant(slot) = moving.entry(spec) {
                            slot.insert(Some(x.to_string()));
                            todo.push((d.name.clone(), d.version.clone(), Some(x.to_string())));
                        }
                    }
                }
            }
            // A locked dependent pins the version being left.
            let pinned = format!("={}", from);
            for q in lock.iter().filter(|q| {
                q.deps
                    .iter()
                    .any(|d| d == &name || *d == format!("{} {}", name, from))
            }) {
                let reqs =
                    crate::crate_advice::requirements(&q.name, &q.version).unwrap_or_default();
                if !reqs.iter().any(|(d, r)| d == &name && r.trim() == pinned) {
                    continue;
                }
                let spec = format!("{}@{}", q.name, q.version);
                join(&mut parent, &me, &spec);
                if let Entry::Vacant(slot) = moving.entry(spec) {
                    let to_q = to.as_ref().and_then(|t| {
                        let vs = crate::crate_advice::versions_pinning(&q.name, &name, t);
                        vs.iter()
                            .find(|v| crate::crate_advice::compatible(&q.version, v))
                            .or(vs.first())
                            .cloned()
                    });
                    slot.insert(to_q.clone());
                    todo.push((q.name.clone(), q.version.clone(), to_q));
                }
            }
        }
        let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for spec in moving.keys() {
            groups
                .entry(root(&mut parent, spec))
                .or_default()
                .push(spec.clone());
        }
        for members in groups.into_values().filter(|m| m.len() > 1) {
            let cd = Path::new(file)
                .parent()
                .map(|d| d.to_string_lossy().to_string())
                .filter(|d| !d.is_empty())
                .map(|d| format!("cd {} && ", d))
                .unwrap_or_default();
            let specs: Vec<String> = members.iter().map(|m| format!("-p {}", m)).collect();
            let targets: Vec<String> = members
                .iter()
                .map(|m| {
                    let name = m.split('@').next().unwrap_or(m);
                    match moving.get(m).cloned().flatten() {
                        Some(t) => format!("{} {}", name, t),
                        None => name.to_string(),
                    }
                })
                .collect();
            let fix = format!(
                "{}cargo update {} — one command: `=` requirements tie these together, so no \
                 one of them moves alone; each goes to its newest compatible release (expected: \
                 {}), then run crate-versions again",
                cd,
                specs.join(" "),
                targets.join(", ")
            );
            for f in out.iter_mut().filter(|f| {
                f.problem == Problem::OffList && f.file == file && members.contains(&f.key)
            }) {
                f.fix = fix.clone();
            }
        }
    }
}

/// The `rust-toolchain` file rustup reads for `dir`: the nearest one upward,
/// `rust-toolchain` before `rust-toolchain.toml` in one directory.
fn governing_toolchain(dir: &Path) -> Option<PathBuf> {
    let abs = dir.canonicalize().ok()?;
    abs.ancestors().find_map(|a| {
        ["rust-toolchain", "rust-toolchain.toml"]
            .iter()
            .map(|n| a.join(n))
            .find(|p| p.is_file())
    })
}

/// The channel a toolchain file names, and its line: `[toolchain] channel =
/// "…"`, or a legacy `rust-toolchain` holding the channel alone.
fn toolchain_channel(src: &str) -> Option<(String, usize)> {
    let line_of = |needle: &str| {
        src.lines()
            .position(|l| l.trim_start().starts_with(needle))
            .map_or(1, |i| i + 1)
    };
    if let Ok(doc) = toml_edit::Document::parse(src.to_string()) {
        if let Some(t) = doc.get("toolchain") {
            let channel = t.get("channel").and_then(|c| c.as_str())?;
            return Some((channel.to_string(), line_of("channel")));
        }
    }
    let first = src
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))?;
    (!first.contains('=') && !first.starts_with('[')).then(|| (first.to_string(), line_of(first)))
}

/// One row per lock file whose directory builds with another toolchain than
/// the fleet's: no `rust-toolchain[.toml]` governs it (it follows `stable`),
/// or one names another channel (FIELD_REPORTS 2026-12-16 #104). `components`
/// and `targets` are the repository's own and never compared.
fn toolchain_rows(tree: &Tree, locks: &[PathBuf], fleet: &str) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for lock in locks {
        let dir = lock.parent().unwrap_or(Path::new("."));
        // From the config's directory, so one waiver in the repository's
        // `unruster.kdl` holds whether the run starts there or in the crate
        // folder (`toolchain@fltmgr` both ways).
        let from_config = (|| {
            let real = dir.canonicalize().ok()?;
            let base = tree.config_dir.canonicalize().ok()?;
            Some(real.strip_prefix(base).ok()?.to_path_buf())
        })();
        let rel = from_config
            .or_else(|| dir.strip_prefix(tree.root).ok().map(Path::to_path_buf))
            .map(|r| r.to_string_lossy().to_string())
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| ".".to_string());
        let key = format!("toolchain@{}", rel);
        if !seen.insert(key.clone()) {
            continue;
        }
        let pin = format!("[toolchain] channel = \"{}\"", fleet);
        match governing_toolchain(dir) {
            None => out.push(Finding {
                problem: Problem::Toolchain,
                krate: "-".to_string(),
                locked: "no rust-toolchain.toml (follows stable)".to_string(),
                wants: format!("toolchain {}", fleet),
                fix: format!(
                    "add rust-toolchain.toml at the repository root (it covers every lock below \
                     it) or beside {}: {}",
                    display_path(lock),
                    pin
                ),
                file: display_path(lock),
                line: 1,
                key,
                waiver_file: String::new(),
            }),
            Some(path) => {
                // Inside the repository, as rows print paths; an ancestor's
                // file (rustup walks up past the root) by its whole path.
                // unruster: ok(error-swallows/.ok) 2026-12-16 — display only: a root that does not canonicalize prints the file's whole path, which still names it
                let shown = tree
                    .root
                    .canonicalize()
                    .ok()
                    .and_then(|root| path.strip_prefix(root).ok().map(display_path))
                    .unwrap_or_else(|| display_path(&path));
                // A file rustup finds but this cannot read, or whose channel
                // does not parse, is a row saying so — never a silent pass.
                let (channel, line) = match std::fs::read_to_string(&path) {
                    Ok(src) => toolchain_channel(&src)
                        .unwrap_or_else(|| ("(no channel read)".to_string(), 1)),
                    Err(e) => (format!("(the file does not read: {})", e), 1),
                };
                if channel == fleet {
                    continue;
                }
                out.push(Finding {
                    problem: Problem::Toolchain,
                    krate: "-".to_string(),
                    locked: format!("channel {}", channel),
                    wants: format!("toolchain {}", fleet),
                    fix: format!("set {} in {}", pin, shown),
                    file: shown,
                    line,
                    key,
                    waiver_file: String::new(),
                });
            }
        }
    }
    out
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
        let List { wants, bad, .. } = parse_list(src, "crates.kdl");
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
