//! `unruster crate <name> [--need <version>]` — the question to ask *before* a
//! dependency goes into a `Cargo.toml`, and the `gate --hook` check that asks
//! it for you when one does.
//!
//! `crate-versions` holds every lock file to the fleet's list after the fact.
//! This is the same list, asked at the moment a crate is chosen:
//!
//! * **Listed** — the fleet's version, the `Cargo.toml` line that takes it, and
//!   the newest version published (from cargo's own index cache, no network).
//!   With `--need <v>` above the list's version: the upgrade path — the list
//!   line to change, and every repository on the list that locks an older
//!   version, with the command that moves it.
//! * **Not listed** — before it adds to the crate count, the listed crates that
//!   do the same job (shared crates.io categories and keywords, and words of
//!   their descriptions, read from the local registry sources), and where the
//!   fleet already builds it transitively. Failing those, the exact line that
//!   registers it in the list.
//!
//! Everything is read from disk: the list, the fleet's lock files, and
//! `$CARGO_HOME/registry`. A crate cargo has never fetched on this machine has
//! no metadata here, and the command says so rather than guessing.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::crate_versions::{load_list, parse_lock, skipped_dir, Pkg, Tree, Want, CONFIG_FILE};
use crate::emit::row;
use crate::parse::{display_path, Scope};

// ---------------------------------------------------------------------------
// Versions
// ---------------------------------------------------------------------------

/// `major.minor.patch` and whether it is a pre-release; `None` for anything
/// that is not a version.
pub(crate) fn semver(v: &str) -> Option<(u64, u64, u64, bool)> {
    let v = v.trim().split('+').next()?;
    let (core, pre) = match v.split_once('-') {
        Some((c, _)) => (c, true),
        None => (v, false),
    };
    let mut it = core.split('.');
    let n = |p: Option<&str>| p.and_then(|x| x.parse::<u64>().ok());
    let (a, b, c) = (n(it.next())?, n(it.next())?, n(it.next())?);
    it.next().is_none().then_some((a, b, c, pre))
}

/// Ordering key: a release sorts above its own pre-releases.
pub(crate) fn order(v: &str) -> Option<(u64, u64, u64, bool)> {
    semver(v).map(|(a, b, c, pre)| (a, b, c, !pre))
}

/// Can `cargo update --precise` reach `to` from `from` without the
/// `Cargo.toml` requirement changing? Cargo's caret rule: the leftmost
/// non-zero component stays.
pub(crate) fn compatible(from: &str, to: &str) -> bool {
    match (semver(from), semver(to)) {
        (Some((a1, b1, c1, _)), Some((a2, b2, c2, _))) => match (a1, b1) {
            (0, 0) => a2 == 0 && b2 == 0 && c1 == c2,
            (0, _) => a2 == 0 && b1 == b2,
            _ => a1 == a2,
        },
        _ => false,
    }
}

/// The caret requirement a `Cargo.toml` writes for `v`: `1.48`, `0.23`,
/// `0.0.4`.
pub(crate) fn requirement(v: &str) -> String {
    match semver(v) {
        Some((0, 0, c, _)) => format!("0.0.{}", c),
        Some((a, b, _, _)) => format!("{}.{}", a, b),
        None => v.to_string(),
    }
}

// ---------------------------------------------------------------------------
// cargo's registry, on disk
// ---------------------------------------------------------------------------

fn cargo_home() -> Option<PathBuf> {
    std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cargo")))
}

/// The directories under `registry/<kind>/` (one per registry index).
fn registry_dirs(kind: &str) -> Vec<PathBuf> {
    let Some(home) = cargo_home() else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(home.join("registry").join(kind))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs
}

/// The index's path for a crate: `1/a`, `2/ab`, `3/a/abc`, `to/ki/tokio`.
fn index_path(name: &str) -> String {
    let n = name.to_lowercase();
    match n.len() {
        1 => format!("1/{}", n),
        2 => format!("2/{}", n),
        3 => format!("3/{}/{}", &n[..1], n),
        _ => format!("{}/{}/{}", &n[..2], &n[2..4], n),
    }
}

/// Every line cargo's index cache holds for `name` (one per published
/// version), with the day each cache file was written. Empty when cargo has
/// never resolved the crate on this machine.
fn index_lines(name: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for dir in registry_dirs("index") {
        let path = dir.join(".cache").join(index_path(name));
        // unruster: ok(error-swallows/let-else-ok) 2026-12-15 — most index
        // directories hold no entry for a given crate; absent is the answer.
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        // unruster: ok(error-swallows) 2026-12-15 — the day only labels how old
        // the cache is; a file whose mtime does not read still has its versions.
        let day = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| crate::suppress::Date::from_days((d.as_secs() / 86_400) as i64).to_string())
            .unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        // The cache is `<version>\0<json line>\0…` after a short header.
        for entry in text.split('\0').filter(|e| e.starts_with('{')) {
            out.push((entry.to_string(), day.clone()));
        }
    }
    out
}

/// The newest release of `name` cargo's index cache knows, not yanked and not
/// a pre-release, with the day the cache was written. `None` when cargo has
/// never resolved the crate on this machine.
fn newest_published(name: &str) -> Option<(String, String)> {
    let mut best: Option<(String, String)> = None;
    for (entry, day) in index_lines(name) {
        if entry.contains("\"yanked\":true") {
            continue;
        }
        let Some(v) = crate::hook::json_string(&entry, "vers") else {
            continue;
        };
        if semver(&v).is_none_or(|s| s.3) {
            continue;
        }
        if best.as_ref().is_none_or(|(b, _)| order(&v) > order(b)) {
            best = Some((v, day));
        }
    }
    best
}

/// The index cache's line for `name` at exactly `version`.
fn index_entry(name: &str, version: &str) -> Option<String> {
    index_lines(name)
        .into_iter()
        .map(|(e, _)| e)
        .find(|e| crate::hook::json_string(e, "vers").as_deref() == Some(version))
}

/// The objects of the top-level `"deps":[…]` array of one index line, as
/// slices: a small string-aware scan, like [`crate::hook::json_string`].
fn dep_objects(entry: &str) -> Vec<&str> {
    let Some(start) = entry.find("\"deps\":[") else {
        return Vec::new();
    };
    let bytes = entry.as_bytes();
    let mut out = Vec::new();
    let (mut depth, mut in_str, mut open) = (0usize, false, None);
    let mut i = start + "\"deps\":[".len();
    while i < bytes.len() {
        let c = bytes[i];
        if in_str {
            match c {
                b'\\' => i += 1,
                b'"' => in_str = false,
                _ => {}
            }
        } else {
            match c {
                b'"' => in_str = true,
                b'{' | b'[' => {
                    if depth == 0 && c == b'{' {
                        open = Some(i);
                    }
                    depth += 1;
                }
                b'}' | b']' => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                    if depth == 0 {
                        if let Some(o) = open.take() {
                            out.push(&entry[o..=i]);
                        }
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    out
}

/// `name@version`'s dependency requirements from cargo's index cache: the
/// crate each one names (through a rename) and its requirement. `None` when the
/// cache does not hold that version.
pub(crate) fn requirements(name: &str, version: &str) -> Option<Vec<(String, String)>> {
    let entry = index_entry(name, version)?;
    Some(
        dep_objects(&entry)
            .into_iter()
            .filter_map(|d| {
                let krate = crate::hook::json_string(d, "package")
                    .or_else(|| crate::hook::json_string(d, "name"))?;
                Some((krate, crate::hook::json_string(d, "req")?))
            })
            .collect(),
    )
}

/// The versions of `name` cargo's index cache knows whose requirement on
/// `dep` is exactly `=dep_version`, newest first.
pub(crate) fn versions_pinning(name: &str, dep: &str, dep_version: &str) -> Vec<String> {
    let want = format!("={}", dep_version);
    let mut out: Vec<String> = index_lines(name)
        .into_iter()
        .filter(|(e, _)| !e.contains("\"yanked\":true"))
        .filter(|(e, _)| {
            dep_objects(e).into_iter().any(|d| {
                let krate = crate::hook::json_string(d, "package")
                    .or_else(|| crate::hook::json_string(d, "name"));
                krate.as_deref() == Some(dep)
                    && crate::hook::json_string(d, "req").is_some_and(|r| r.trim() == want)
            })
        })
        .filter_map(|(e, _)| crate::hook::json_string(&e, "vers"))
        .collect();
    out.sort_by_key(|v| std::cmp::Reverse(order(v)));
    out.dedup();
    out
}

/// `name@version`'s own `[features]` table, read from cargo's unpacked
/// registry sources. `None` when cargo has not unpacked that version here.
pub(crate) fn feature_table(name: &str, version: &str) -> Option<BTreeMap<String, Vec<String>>> {
    let src = registry_dirs("src")
        .into_iter()
        .map(|d| d.join(format!("{}-{}", name, version)).join("Cargo.toml"))
        .find_map(|p| std::fs::read_to_string(p).ok())?;
    let doc = toml_edit::Document::parse(src).ok()?;
    let mut out = BTreeMap::new();
    if let Some(table) = doc.get("features").and_then(|f| f.as_table_like()) {
        for (k, v) in table.iter() {
            let entries = v
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            out.insert(k.to_string(), entries);
        }
    }
    Some(out)
}

/// What a crate says about itself in its `Cargo.toml`.
#[derive(Default, Debug)]
struct About {
    description: String,
    keywords: BTreeSet<String>,
    categories: BTreeSet<String>,
}

/// Every crate whose sources cargo has unpacked, newest version of each.
fn unpacked() -> HashMap<String, PathBuf> {
    let mut best: HashMap<String, (String, PathBuf)> = HashMap::new();
    for dir in registry_dirs("src") {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let file = e.file_name().to_string_lossy().to_string();
            // `name-1.2.3`: the version is what follows the first `-` that
            // starts one (crate names hold `-` too: `tokio-util-0.7.16`).
            let Some((name, version)) = file
                .match_indices('-')
                .map(|(i, _)| (&file[..i], &file[i + 1..]))
                .find(|(_, v)| semver(v).is_some())
            else {
                continue;
            };
            let newer = best
                .get(name)
                .is_none_or(|(v, _)| order(version) > order(v));
            if newer {
                best.insert(name.to_string(), (version.to_string(), e.path()));
            }
        }
    }
    best.into_iter().map(|(n, (_, p))| (n, p)).collect()
}

fn about(dir: &Path) -> Option<About> {
    let src = std::fs::read_to_string(dir.join("Cargo.toml")).ok()?;
    let doc = toml_edit::Document::parse(src).ok()?;
    let pkg = doc.get("package")?;
    let list = |k: &str| -> BTreeSet<String> {
        pkg.get(k)
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str())
                    .map(str::to_lowercase)
                    .collect()
            })
            .unwrap_or_default()
    };
    Some(About {
        description: pkg
            .get("description")
            .and_then(|d| d.as_str())
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        keywords: list("keywords"),
        categories: list("categories"),
    })
}

/// The words of a description that say what a crate does.
fn content_words(text: &str) -> BTreeSet<String> {
    const STOP: &[&str] = &[
        "rust",
        "crate",
        "library",
        "with",
        "that",
        "this",
        "from",
        "into",
        "your",
        "fast",
        "simple",
        "based",
        "using",
        "implementation",
        "support",
        "provides",
        "written",
        "pure",
        "small",
        "easy",
        "other",
        "their",
        "than",
        "more",
        "which",
        "also",
        "tools",
        "utilities",
    ];
    text.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() >= 4 && !STOP.contains(w))
        .map(str::to_string)
        .collect()
}

// ---------------------------------------------------------------------------
// The fleet
// ---------------------------------------------------------------------------

/// A repository held to the same list: its name and the packages its lock
/// files take from a registry or git.
struct Repo {
    name: String,
    pkgs: Vec<Pkg>,
}

/// The repositories beside the one that keeps the list (`~/projects/*` for
/// FleetCptn's), split into those whose `unruster.kdl` names this same list
/// and the names of the others that have a `Cargo.lock` but no such config.
fn fleet(list: &Path) -> (Vec<Repo>, Vec<String>) {
    // unruster: ok(error-swallows/let-else-ok) 2026-12-15 — `load_list` has just
    // read this path; failing to resolve it leaves the answer without the other
    // repositories, never wrong about this one.
    let Ok(list) = list.canonicalize() else {
        return (Vec::new(), Vec::new());
    };
    let Some(keeper) = list.ancestors().find(|a| a.join(".git").exists()) else {
        return (Vec::new(), Vec::new());
    };
    let Some(base) = keeper.parent() else {
        return (Vec::new(), Vec::new());
    };
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(base)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && !p
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        })
        .collect();
    dirs.sort();
    let mut held = Vec::new();
    let mut loose = Vec::new();
    for dir in dirs {
        let locks = lock_files(&dir);
        if locks.is_empty() {
            continue;
        }
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if !names_list(&dir, &list) {
            loose.push(name);
            continue;
        }
        let mut pkgs = Vec::new();
        for l in locks {
            // unruster: ok(error-swallows/let-else-ok) 2026-12-15 — that
            // repository's own gate reports a lock it cannot read; here it
            // only has no versions to offer.
            let Ok(src) = std::fs::read_to_string(&l) else {
                continue;
            };
            if let Ok(ps) = parse_lock(&src, &display_path(&l)) {
                pkgs.extend(ps.into_iter().filter(|p| p.source.is_some()));
            }
        }
        held.push(Repo { name, pkgs });
    }
    (held, loose)
}

/// The `crates` path a directory's `unruster.kdl` gives, as written.
fn list_rel(dir: &Path) -> Option<String> {
    let src = std::fs::read_to_string(dir.join(CONFIG_FILE)).ok()?;
    let doc = kdl::KdlDocument::parse(&src).ok()?;
    let node = doc.nodes().iter().find(|n| n.name().value() == "crates")?;
    node.entries()
        .first()?
        .value()
        .as_string()
        .map(str::to_string)
}

/// Does `dir/unruster.kdl` name `list` as its `crates`?
fn names_list(dir: &Path, list: &Path) -> bool {
    list_rel(dir).is_some_and(|rel| dir.join(rel).canonicalize().is_ok_and(|p| p == list))
}

/// A repository's own lock files, a few levels deep, as `crate-versions`
/// would read them.
fn lock_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let walk = ignore::WalkBuilder::new(dir)
        .standard_filters(true)
        .require_git(false)
        .max_depth(Some(4))
        .build();
    for e in walk.flatten() {
        if e.file_name() != "Cargo.lock" {
            continue;
        }
        let rel = e.path().strip_prefix(dir).unwrap_or(e.path());
        if skipped_dir(rel.parent().unwrap_or(Path::new("")), Scope::Production) {
            continue;
        }
        out.push(e.path().to_path_buf());
    }
    out.sort();
    out
}

// ---------------------------------------------------------------------------
// The answer
// ---------------------------------------------------------------------------

/// One line of the answer: `kind`, the crate, a version, what to do, where.
struct Line {
    kind: &'static str,
    krate: String,
    version: String,
    detail: String,
    at: String,
}

impl Line {
    fn new(kind: &'static str, krate: &str, version: &str, detail: String, at: String) -> Self {
        Line {
            kind,
            krate: krate.to_string(),
            version: version.to_string(),
            detail,
            at,
        }
    }
}

/// What `advise` gathered, for the half of the answer that applies.
struct Facts<'a> {
    name: &'a str,
    newest: Option<(String, String)>,
    repos: Vec<Repo>,
    loose: Vec<String>,
    list_file: String,
}

/// Everything there is to say about adding `name`, at `need` or the fleet's
/// version. `Err` is the reason there is no list to answer from.
fn advise(tree: &Tree, name: &str, need: Option<&str>) -> Result<Vec<Line>, String> {
    let crate::crate_versions::List {
        file: list_file,
        wants,
        ..
    } = load_list(tree).map_err(|f| f.wants.clone())?;
    let list_path = tree
        .config_dir
        .join(list_rel(tree.config_dir).unwrap_or_default());
    let (repos, loose) = fleet(&list_path);
    let facts = Facts {
        name,
        newest: newest_published(name),
        repos,
        loose,
        list_file,
    };
    let mut out = Vec::new();
    match wants.get(name) {
        Some(want) => listed(&mut out, &facts, want, need),
        None => unlisted(&mut out, &facts, &wants),
    }
    Ok(out)
}

/// A commit hash or a prefix of one: 7 to 40 hex digits.
fn is_rev(v: &str) -> bool {
    (7..=40).contains(&v.len()) && v.chars().all(|c| c.is_ascii_hexdigit())
}

/// A tag's version, `v0.10.0` → `0.10.0`, for ordering; `None` when the tag
/// is no version.
fn tag_order(tag: &str) -> Option<(u64, u64, u64, bool)> {
    order(tag.trim_start_matches('v'))
}

/// `--need` for a git entry: the list line to change, each lock on another
/// tag or rev with the command that moves it, and the crates fetched from
/// elsewhere that hold the old one, which move first (FIELD_REPORTS
/// 2026-12-18 #117).
fn git_upgrade(out: &mut Vec<Line>, f: &Facts, want: &Want, need: &str) {
    let name = f.name;
    let (key, current) = match (&want.tag, &want.rev) {
        (Some(t), _) => ("tag", t.clone()),
        (None, Some(r)) => ("rev", r.clone()),
        (None, None) => return,
    };
    // The list's own spelling: `--need 0.10.0` for a list of `v0.9.1` tags.
    let need = if key == "tag" && current.starts_with('v') && !need.starts_with('v') {
        format!("v{}", need)
    } else {
        need.to_string()
    };
    if key == "rev" && !is_rev(&need) {
        out.push(Line::new(
            "need",
            name,
            &need,
            format!(
                "the list takes `{}` by rev: --need takes a commit hash (or a prefix of one)",
                name
            ),
            f.list_file.clone(),
        ));
        return;
    }
    let behind = |held: &str| -> bool {
        if key == "rev" {
            return !(need.starts_with(held) || held.starts_with(&need));
        }
        match (tag_order(held), tag_order(&need)) {
            (Some(h), Some(n)) => h < n,
            _ => held != need,
        }
    };
    // The list may have moved already: then the locks still behind are the
    // rest of the path.
    if behind(&current) {
        out.push(Line::new(
            "list",
            name,
            &format!("git {} {}", key, need),
            format!(
                "change the list first, then move each repository below: crate \"{}\" {}=\"{}\" \
                 {{ also {}=\"{}\" reason=\"moving to {}\" }} while they move",
                name, key, need, key, current, need
            ),
            f.list_file.clone(),
        ));
    } else {
        out.push(Line::new(
            "satisfied",
            name,
            &format!("git {} {}", key, current),
            format!(
                "the list's {} {} already meets {}; the locks below still hold an older one",
                key, current, need
            ),
            "-".to_string(),
        ));
    }
    let mut pinned: BTreeSet<(String, String, String)> = BTreeSet::new();
    for repo in &f.repos {
        let mut seen = BTreeSet::new();
        for p in repo.pkgs.iter().filter(|p| p.name == name) {
            let Some(g) = &p.git else {
                continue;
            };
            let held = match key {
                "tag" => g.tag.clone(),
                _ => g.rev.clone().or_else(|| Some(g.sha.clone())),
            };
            let Some(held) = held else {
                continue;
            };
            if !behind(&held) || !seen.insert((p.file.clone(), held.clone())) {
                continue;
            }
            let dir = Path::new(&p.file)
                .parent()
                .map(|d| d.display().to_string())
                .unwrap_or_default();
            let twice = repo
                .pkgs
                .iter()
                .filter(|q| q.name == name && q.file == p.file)
                .count()
                > 1;
            let spec = if twice {
                format!("{}@{}", name, p.version)
            } else {
                name.to_string()
            };
            // Who in this lock depends on the old one from elsewhere: those
            // set it in their own manifests and move first.
            let holders: Vec<&Pkg> = repo
                .pkgs
                .iter()
                .filter(|d| {
                    d.file == p.file
                        && d.deps.iter().any(|e| {
                            let mut w = e.split_whitespace();
                            w.next() == Some(name) && w.next().is_none_or(|v| v == p.version)
                        })
                })
                .collect();
            for h in &holders {
                pinned.insert((h.name.clone(), h.shown(), repo.name.clone()));
            }
            let first = if holders.is_empty() {
                String::new()
            } else {
                format!(
                    " (after {} move: they hold {} {} themselves)",
                    holders
                        .iter()
                        .map(|h| h.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    key,
                    held
                )
            };
            out.push(Line::new(
                "upgrade",
                name,
                &format!("{} -> {}", held, need),
                format!(
                    "{}: set `{} = \"{}\"` on `{}` in its Cargo.toml, then cd {} && cargo update \
                     -p {}{}",
                    repo.name, key, need, name, dir, spec, first
                ),
                format!("{}:{}", p.file, p.line),
            ));
        }
    }
    // One row per crate that pins the old one, naming where it is used.
    let mut by_crate: std::collections::BTreeMap<(String, String), Vec<String>> =
        std::collections::BTreeMap::new();
    for (krate, shown, repo) in pinned {
        by_crate.entry((krate, shown)).or_default().push(repo);
    }
    for ((krate, shown), repos) in by_crate {
        out.push(Line::new(
            "pinned",
            &krate,
            &shown,
            format!(
                "depends on `{}` at the old {} and moves first, in its own repository; then \
                 its users take its new release: {}",
                name,
                key,
                repos.join(", ")
            ),
            "-".to_string(),
        ));
    }
}

fn listed(out: &mut Vec<Line>, f: &Facts, want: &Want, need: Option<&str>) {
    let name = f.name;
    let fleet_v = want.version.clone().unwrap_or_default();
    let take = match (&want.tag, &want.rev) {
        (Some(t), _) => format!("{} = {{ git = \"…\", tag = \"{}\" }}", name, t),
        (None, Some(r)) => format!("{} = {{ git = \"…\", rev = \"{}\" }}", name, r),
        (None, None) => format!("{} = \"{}\"", name, requirement(&fleet_v)),
    };
    let features = want
        .features
        .as_ref()
        .map(|fs| {
            format!(
                " with features {}",
                fs.iter().cloned().collect::<Vec<_>>().join(" ")
            )
        })
        .unwrap_or_default();
    out.push(Line::new(
        "listed",
        name,
        &want.shown(),
        format!("the fleet's version: add `{}`{}", take, features),
        f.list_file.clone(),
    ));
    if want.tag.is_some() || want.rev.is_some() {
        if let Some(need) = need {
            git_upgrade(out, f, want, need);
            unheld(out, f);
        }
        return;
    }
    // A registry version, written as a tag (`--need v1.49.0`).
    let need = need.map(|n| n.trim_start_matches('v'));
    if let Some(n) = need.filter(|n| semver(n).is_none()) {
        out.push(Line::new(
            "need",
            name,
            n,
            format!(
                "`{}` comes from a registry: --need takes a version, like {}",
                name,
                if fleet_v.is_empty() {
                    "1.49.0"
                } else {
                    &fleet_v
                }
            ),
            f.list_file.clone(),
        ));
        return;
    }
    if let (Some((v, day)), None) = (&f.newest, need) {
        if order(v) > order(&fleet_v) {
            out.push(Line::new(
                "newer",
                name,
                v,
                format!(
                    "published (cargo's index cache, {}); `unruster crate {} --need {}` prints \
                     the upgrade path if the fleet needs it",
                    day, name, v
                ),
                "-".to_string(),
            ));
        }
    }
    let Some(need) = need else {
        return;
    };
    if order(need) <= order(&fleet_v) {
        out.push(Line::new(
            "satisfied",
            name,
            &fleet_v,
            format!("the list's {} already meets {}: no upgrade", fleet_v, need),
            "-".to_string(),
        ));
        return;
    }
    if let Some((v, _)) = &f.newest {
        if order(need) > order(v) {
            out.push(Line::new(
                "unpublished",
                name,
                need,
                format!(
                    "newer than the newest release cargo's index cache knows ({}); `cargo \
                     update` refreshes it",
                    v
                ),
                "-".to_string(),
            ));
        }
    }
    out.push(Line::new(
        "list",
        name,
        need,
        format!(
            "change the list first, then move each repository below: crate \"{}\" \"{}\"",
            name, need
        ),
        f.list_file.clone(),
    ));
    for repo in &f.repos {
        let mut seen = BTreeSet::new();
        for p in repo
            .pkgs
            .iter()
            .filter(|p| p.name == name && p.git.is_none())
        {
            if order(&p.version) >= order(need) || !seen.insert(p.version.clone()) {
                continue;
            }
            let dir = Path::new(&p.file)
                .parent()
                .map(|d| d.display().to_string())
                .unwrap_or_default();
            let raise = if compatible(&p.version, need) {
                String::new()
            } else {
                format!(
                    "raise `{} = \"{}\"` in its Cargo.toml (a semver-incompatible step), then ",
                    name,
                    requirement(need)
                )
            };
            out.push(Line::new(
                "upgrade",
                name,
                &format!("{} -> {}", p.version, need),
                format!(
                    "{}: {}cd {} && cargo update -p {}@{} --precise {}",
                    repo.name, raise, dir, name, p.version, need
                ),
                format!("{}:{}", p.file, p.line),
            ));
        }
    }
    unheld(out, f);
}

/// The repositories beside the list that the upgrade path cannot see.
fn unheld(out: &mut Vec<Line>, f: &Facts) {
    if !f.loose.is_empty() {
        out.push(Line::new(
            "unheld",
            f.name,
            "-",
            format!(
                "{} repositor(ies) beside the list have a Cargo.lock but no unruster.kdl naming \
                 it, and are not in this path: {}",
                f.loose.len(),
                f.loose.join(", ")
            ),
            "-".to_string(),
        ));
    }
}

fn unlisted(out: &mut Vec<Line>, f: &Facts, wants: &HashMap<String, Want>) {
    let name = f.name;
    out.push(Line::new(
        "unlisted",
        name,
        "-",
        "not on the fleet's list: before it is added, a listed crate that does the job, or \
         its registration"
            .to_string(),
        f.list_file.clone(),
    ));
    // Built already, as some listed crate's dependency: taking that version
    // adds a direct edge and no new build.
    let mut built: BTreeMap<String, (BTreeSet<String>, String)> = BTreeMap::new();
    for repo in &f.repos {
        for p in repo.pkgs.iter().filter(|p| p.name == name) {
            let e = built
                .entry(p.identity())
                .or_insert_with(|| (BTreeSet::new(), format!("{}:{}", p.file, p.line)));
            e.0.insert(repo.name.clone());
        }
    }
    for (v, (names, at)) in &built {
        out.push(Line::new(
            "built",
            name,
            v,
            format!(
                "already locked in the fleet as a dependency ({}): register this version, it \
                 costs no new build",
                names.iter().cloned().collect::<Vec<_>>().join(", ")
            ),
            at.clone(),
        ));
    }
    let alternatives = alternatives_to(out, name, wants);
    for (_, other, v, why) in alternatives.iter().take(5) {
        out.push(Line::new(
            "alternative",
            other,
            v,
            why.clone(),
            f.list_file.clone(),
        ));
    }
    let v = built
        .keys()
        .max_by_key(|v| order(v))
        .cloned()
        .or_else(|| f.newest.as_ref().map(|(v, _)| v.clone()))
        .unwrap_or_else(|| "<version>".to_string());
    let lead = if alternatives.is_empty() {
        "no listed crate does its job"
    } else {
        "if none of the alternatives above fits"
    };
    out.push(Line::new(
        "register",
        name,
        &v,
        format!(
            "{}: register it in the list (FleetCptn), then add it here: crate \"{}\" \"{}\"",
            lead, name, v
        ),
        f.list_file.clone(),
    ));
}

/// A listed crate that may already do `name`'s job: score, name, its listed
/// version, and why.
type Alternative = (f64, String, String, String);

/// The listed crates that share `name`'s categories, keywords and words, best
/// first. Says so on `out` when `name`'s own metadata is not on this machine.
fn alternatives_to(
    out: &mut Vec<Line>,
    name: &str,
    wants: &HashMap<String, Want>,
) -> Vec<Alternative> {
    let sources = unpacked();
    let Some(me) = sources.get(name).and_then(|d| about(d)) else {
        out.push(Line::new(
            "unknown",
            name,
            "-",
            "cargo has not unpacked this crate here, so its categories and keywords are not \
             known; `cargo fetch` after adding it, and ask again to compare it with the list"
                .to_string(),
            "-".to_string(),
        ));
        return Vec::new();
    };
    let my_words = content_words(&me.description);
    let mut found = Vec::new();
    for (other, want) in wants {
        if other == name {
            continue;
        }
        let Some(them) = sources.get(other.as_str()).and_then(|d| about(d)) else {
            continue;
        };
        let cats: Vec<String> = me
            .categories
            .intersection(&them.categories)
            .cloned()
            .collect();
        let keys: Vec<String> = me.keywords.intersection(&them.keywords).cloned().collect();
        let their_words = content_words(&them.description);
        let shared = my_words.intersection(&their_words).count();
        let union = my_words.union(&their_words).count().max(1);
        // One category is a family (`encoding`), not a job: it takes a second
        // signal, or two keywords, to call two crates the same thing.
        let signals = usize::from(!cats.is_empty())
            + usize::from(!keys.is_empty())
            + usize::from(shared >= 2);
        if signals < 2 && keys.len() < 2 {
            continue;
        }
        let mut why = Vec::new();
        if !cats.is_empty() {
            why.push(format!("categories {}", cats.join(", ")));
        }
        if !keys.is_empty() {
            why.push(format!("keywords {}", keys.join(", ")));
        }
        if shared >= 2 {
            why.push(format!("{} description word(s)", shared));
        }
        let score =
            2.0 * cats.len() as f64 + keys.len() as f64 + 4.0 * shared as f64 / union as f64;
        found.push((
            score,
            other.clone(),
            want.shown(),
            format!(
                "on the list, and shares {}: \"{}\"",
                why.join("; "),
                them.description
            ),
        ));
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    found
}

/// `unruster crate <name> [--need <v>]`.
pub fn run(
    out: &crate::emit::Out,
    root: &Path,
    exclude: &[String],
    name: &str,
    need: Option<&str>,
) -> anyhow::Result<()> {
    let config_dir = crate::crate_versions::config_dir_for(root);
    let tree = Tree::new(root, &config_dir, exclude, Scope::Production);
    if let Some(v) = need {
        // A git crate's tag (`v0.10.0`) or rev (`0123abc`) too
        // (FIELD_REPORTS 2026-12-18 #117); `advise` checks it fits the entry.
        if semver(v.trim_start_matches('v')).is_none() && !is_rev(v) {
            anyhow::bail!(
                "--need takes a version, like 1.49.0, or a git crate's tag or rev, like v0.10.0 \
                 (got `{}`)",
                v
            );
        }
    }
    let lines = match advise(&tree, name, need) {
        Ok(l) => l,
        Err(why) => {
            out.answer(&format!(
                "unruster crate: no list to answer from — {} ({} at {})",
                why,
                CONFIG_FILE,
                display_path(&tree.config_path())
            ));
            out.finish("crate");
            std::process::exit(2);
        }
    };
    for l in &lines {
        row!(
            out,
            "kind" => l.kind,
            "crate" => l.krate.clone(),
            "version" => l.version.clone(),
            "detail" => l.detail.clone(),
            "at" => l.at.clone(),
        );
    }
    out.finish("crate");
    Ok(())
}

// ---------------------------------------------------------------------------
// The hook: a `Cargo.toml` edit that adds a crate
// ---------------------------------------------------------------------------

/// Keys a manifest fragment holds that are not dependencies.
const MANIFEST_KEYS: &[&str] = &[
    "name",
    "version",
    "edition",
    "authors",
    "description",
    "license",
    "license-file",
    "rust-version",
    "publish",
    "readme",
    "repository",
    "homepage",
    "documentation",
    "keywords",
    "categories",
    "build",
    "resolver",
    "members",
    "exclude",
    "include",
    "default-members",
    "default",
    "features",
    "path",
    "workspace",
    "links",
    "autobins",
    "autoexamples",
    "autotests",
    "autobenches",
    "default-run",
    "metadata",
    "lto",
    "opt-level",
    "debug",
    "codegen-units",
    "panic",
    "incremental",
    "strip",
    "harness",
    "test",
    "bench",
    "doc",
    "required-features",
    "crate-type",
    "proc-macro",
    "git",
    "tag",
    "rev",
    "branch",
    "optional",
    "package",
    "registry",
    "default-features",
    "overflow-checks",
    "debug-assertions",
    "rpath",
    "split-debuginfo",
    "inherits",
];

/// The registry or git dependencies a `Cargo.toml` text declares: `name =
/// "1"`, `name = { version … }`, `[…dependencies.name]`. Path and workspace
/// dependencies are the repository's own.
fn declared_deps(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for l in text.lines() {
        let t = l.trim();
        if let Some(h) = t.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            if let Some((table, dep)) = h.rsplit_once('.') {
                if table.ends_with("dependencies") {
                    out.insert(dep.trim_matches('"').to_string());
                }
            }
            continue;
        }
        let Some((k, v)) = t.split_once('=') else {
            continue;
        };
        let k = k.trim().trim_matches('"');
        let v = v.trim();
        if k.is_empty() || k.contains('.') || MANIFEST_KEYS.contains(&k) {
            continue;
        }
        let is_dep = (v.starts_with('"') && looks_like_requirement(v.trim_matches('"')))
            || (v.starts_with('{')
                && (v.contains("version") || v.contains("git"))
                && !v.contains("path")
                && !v.contains("workspace"));
        if is_dep
            && k.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            out.insert(k.to_string());
        }
    }
    out
}

/// Does this look like a version requirement (`1`, `0.12`, `^1.4`, `=2.0.1`)?
fn looks_like_requirement(s: &str) -> bool {
    let s = s.trim_start_matches(['^', '=', '~', '>', '<', ' ']);
    s.starts_with(|c: char| c.is_ascii_digit())
}

/// For `gate --hook`: the crates a `Cargo.toml` edit adds that the fleet's
/// list does not name, each with the advice `unruster crate` gives. Empty when
/// there is nothing to say — no list, nothing added, everything listed.
pub fn hook_lines(root: &Path, file_path: &str, text: &str) -> Vec<String> {
    let config_dir = crate::crate_versions::config_dir_for(root);
    let tree = Tree::new(root, &config_dir, &[], Scope::Production);
    // unruster: ok(error-swallows/let-else-ok) 2026-12-15 — the pre-write hook
    // never blocks an edit on its own failure: no list, no answer, and `audit`
    // reports the missing list as a `config` row.
    let Ok(crate::crate_versions::List { wants, .. }) = load_list(&tree) else {
        return Vec::new();
    };
    // Already in the file: not being added by this edit.
    // unruster: ok(error-swallows/.unwrap_or_default) 2026-12-15 — a `Write`
    // that creates the manifest has no file before it: nothing was declared.
    let before = std::fs::read_to_string(file_path)
        .map(|s| declared_deps(&s))
        .unwrap_or_default();
    let mut out = Vec::new();
    for name in declared_deps(text) {
        if before.contains(&name) || wants.contains_key(&name) {
            continue;
        }
        out.push(format!("  {} — not on the fleet's list", name));
        let Ok(lines) = advise(&tree, &name, None) else {
            continue;
        };
        for l in lines.iter().filter(|l| l.kind != "unlisted") {
            out.push(format!(
                "    {} {} {}: {}",
                l.kind, l.krate, l.version, l.detail
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret_compatibility_follows_the_leftmost_non_zero_component() {
        assert!(compatible("1.47.1", "1.49.0"));
        assert!(!compatible("0.12.28", "0.13.1"));
        assert!(compatible("0.23.10", "0.23.35"));
        assert!(!compatible("0.0.3", "0.0.4"));
        assert_eq!(requirement("0.23.35"), "0.23");
        assert_eq!(requirement("1.48.0"), "1.48");
    }

    #[test]
    fn an_index_line_gives_each_dependency_object_whole() {
        let line = "{\"name\":\"serde\",\"vers\":\"1.0.230\",\"deps\":[{\"name\":\"serde_core\",\"req\":\"=1.0.230\",\"features\":[\"result\"]},{\"name\":\"x\",\"req\":\"^1\",\"package\":\"real-x\"}],\"features\":{}}";
        let deps = dep_objects(line);
        assert_eq!(deps.len(), 2, "{deps:?}");
        assert!(deps[0].ends_with("[\"result\"]}"), "{}", deps[0]);
        assert_eq!(
            crate::hook::json_string(deps[1], "package").as_deref(),
            Some("real-x")
        );
    }

    #[test]
    fn the_index_path_follows_cargos_layout() {
        assert_eq!(index_path("a"), "1/a");
        assert_eq!(index_path("syn"), "3/s/syn");
        assert_eq!(index_path("Tokio"), "to/ki/tokio");
    }

    #[test]
    fn a_manifest_fragment_declares_its_registry_dependencies() {
        let text = "[package]\nname = \"x\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1\"\n\
                    tokio = { version = \"1\", features = [\"full\"] }\nlocal = { path = \"../l\" }\n\
                    shared = { workspace = true }\n\n[dependencies.rustls]\nversion = \"0.23\"\n";
        let d: Vec<String> = declared_deps(text).into_iter().collect();
        assert_eq!(d, vec!["rustls", "serde", "tokio"]);
    }
}
