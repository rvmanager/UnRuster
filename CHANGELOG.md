# Changelog

One line per user-visible change, newest release first. A fix for a field
report names its entry in `FIELD_REPORTS.md`.

## 0.1.139 — 2026-12-23

- New check `pool-in-transaction`: a second pool connection awaited while a
  transaction, or a connection from `acquire()`, of the same pool is still
  held. A call given the pool, or made on it, is a `given` row and gates in
  `audit`; a call that reaches the pool through a helper is a `helper` row,
  a lead that does not gate. `explain pool-in-transaction` has the repair
  and the limits (field report 2026-12-22 #122).
- enum-coverage (and every enum-site scanner): a name imported under an
  alias is followed along its whole import path, through re-exports. When
  the path leads to no enum of the tree, the match is no longer scored
  against a local enum of the same name; nor is any match that names a
  variant the candidate lacks. A regression of 0.1.138 (field report
  2026-12-23 #123).

## 0.1.138 — 2026-12-18

- dead-code: `allow(dead_code)` / `expect(dead_code)` (or the `unused`
  group) on an enclosing module is honoured as rustc honours it — an inline
  `mod`, a `mod x;` line (covering the file and every module it declares),
  a file's `#![allow]`, a trait — as on an `impl` block already (field
  report 2026-12-18 #118).
- dead-code: a same-file `macro_rules!` whose arm turns a list of
  identifiers into `mod $m;` lines (`vendored!(block, brake)`) is expanded,
  so its modules are no longer `file` rows, and they inherit that `mod`
  line's `allow(dead_code)`. A `file` row now gets a `--suggest-waivers`
  line, at the top of the file, that retires it; the waiver scan reads
  those files (field report 2026-12-18 #119).
- crate-versions: from a linked git worktree, a relative `crates` path that
  does not exist is read from the main worktree's place too; when it is
  missing there as well, the `config` row says the root is a linked
  worktree (field report 2026-12-18 #120).
- enum-coverage (and every enum-site scanner): `use a::Effect as Step`
  makes `Step::…` in that file `Effect`'s variants — scored against
  `Effect`, never against another crate's `enum Step` (field report
  2026-12-18 #121).

## 0.1.137 — 2026-12-18

- crate-versions: a git crate's `also` is written like its line,
  `also tag="v0.9.1" reason="…"` (or `rev=`), as well as positionally; a
  broken `also` names the form it takes, and the playbook shows a git
  crate's `also` (field report 2026-12-18 #116).
- crate: `--need` takes a git crate's tag (`v0.10.0`, or `0.10.0` for a list
  of `v` tags) or rev, and prints its upgrade path: the list line (with the
  old tag as an `also` while the locks move), each lock on an older tag with
  `set tag = …, then cargo update -p …`, and the crates fetched from elsewhere
  that pin the old tag and move first (`pinned`); with the list already
  moved, the locks still behind (field report 2026-12-18 #117).

## 0.1.136 — 2026-12-18

- near-clones: two short methods of different types whose body is one call
  to a helper both share, each binding it to its own constants
  (`sign_jwt(Algorithm::ES256, …)` and `sign_jwt(Algorithm::RS256, …)`), rank
  down like #101's constructors: listed, not gating; free fns of two modules
  still gate (field report 2026-12-18 #115).

## 0.1.135 — 2026-12-18

- `--scope tests` reads the test code of production files: an inline
  `#[cfg(test)] mod tests { … }`, a `#[test]` or `#[cfg(test)]` item, and,
  whole, a file only a `#[cfg(test)] mod x;` line reaches (field report
  2026-12-18 #113).
- crate-versions: a run from a crate folder inside a git repository reads the
  nearest `unruster.kdl` up to the repository's top, as cargo finds its
  workspace; `toolchain@<dir>` waiver keys count from that file's directory,
  so one waiver holds from either place (field report 2026-12-18 #114).

## 0.1.134 — 2026-12-18

- near-clones: two bodies whose differing leaf is two static SQL statements
  on different tables (`UPDATE list …` against `UPDATE note …` in one
  `sqlx::query(…).bind(…).execute(db).await?` shape) are no pair and no edge
  of a family, whatever else differs beside the statement; statements on
  one table stay listed, ranked down as before (field report 2026-12-17
  #111).
- concepts (`signature`): an argument-less, receiver-less fn whose body only
  builds a value (`let`s, then a struct literal, `json!`/`vec!`, an array, a
  tuple or a literal, with no branch, loop, `?`, `return` or `.await`) is a
  named value, like a `const`, and joins no cluster (field report 2026-12-17
  #112). The facts cache scheme moves to 7, so cached corpora are rebuilt
  once.

## 0.1.133 — 2026-12-16

- Every command reads `.gitignore` whether or not the tree has a `.git`: a
  tree exported from git (a release build's `git archive`) no longer has its
  `target/` scanned whole (field report 2026-12-16 #110).

## 0.1.132 — 2026-12-16

- field-uses / fields: a binding of a struct, tuple-struct or enum-variant
  pattern (`Occ::Surface(s) => s.role`, `if let`, `while let`, `let … else`,
  guards, `Self::Variant`, through `Box`/`Rc`/`Arc` payloads) is typed from
  the declaration, so its field reads count; and a field read only on
  receivers of unknown type (a closure's parameter over a chain) is no longer
  called never read: the note counts those reads and points to
  `--candidates` (field report 2026-12-16 #109).

## 0.1.131 — 2026-12-16

- crate-versions: an off-list lock that only path packages of another
  repository hold (taken by `path = "../…"`, their version set in that
  workspace) names those holders and the workspace manifest that sets it,
  instead of telling the repository to set a tag its Cargo.toml already has;
  their dependencies no longer count as the repository's own; and a lock
  holding two versions updates with `-p <crate>@<locked>` (field report
  2026-12-16 #108).
- UnRuster pins the fleet's toolchain: rust-toolchain.toml, 1.97.1.

## 0.1.130 — 2026-12-16

- crate-versions: a lock on an `also`'s semver line moves to that `also`, and
  no `--precise` is printed across a semver line: a direct dependency raises
  its requirement, a third-party holder is named by `cargo tree -i` (field
  report 2026-12-16 #103).
- crate-versions: the list's `toolchain "…"` holds every lock file's
  directory to the fleet's Rust toolchain via `rust-toolchain[.toml]`; new
  gating `toolchain` row, waivable per directory (#104).
- crate-versions: the list's features are expanded through the crate's own
  `[features]` (cargo's unpacked sources), so `rt` under `full` is no row
  (#105).
- crate-versions: off-list locks tied by `=` requirements (wasm-bindgen and
  js-sys, serde and serde_core) get one grouped `cargo update` naming the
  whole family, found from cargo's index cache (#106).
- error-swallows: a keyed `.get(…)`/`.get_object(…)` method call is I/O only
  when awaited or on a receiver that leaves the process; an in-memory
  dictionary lookup no longer gates as `io` (#107).
- Parser: syn 3 (the fleet's version). A match arm's guard now lives in its
  pattern; every analysis reads arms through `ast::arm_pat`/`arm_guard`, so
  guarded arms are seen as before.

## 0.1.129 — 2026-12-15

- crate (new command): `unruster crate <name>` is asked before a crate is
  added. For a listed crate it gives the fleet's version, the `Cargo.toml`
  line and the newest release in cargo's local index cache. `--need <v>`
  prints the upgrade path: the list line, then every repository on the list
  that locks an older version, with its `cargo update --precise` (and the
  requirement to raise for a semver-incompatible step). For an unlisted
  crate it gives the listed crates that do the same job (shared crates.io
  categories, keywords, description words), where the fleet already builds
  it, and the line that registers it in the list.
- gate --hook: a `Cargo.toml` edit that adds a crate the list does not name
  is stopped once with that answer.
- crate-versions: an unlisted direct dependency now gates; its row points
  at `unruster crate <name>`.

## 0.1.128 — 2026-12-15

- crate-versions (new, gating in `audit`): every `Cargo.lock` under the
  root is held to the fleet's master list, named by `crates "<path>"` in
  the repository's new `unruster.kdl`. Gates a listed crate locked at
  another version (`off-list`), an unlisted crate locked twice (`twice`),
  and a missing or unreadable config, list or lock. A direct dependency the
  list does not name (`unlisted`) and a feature it does not name
  (`feature`) are advisory. Waivers go in `unruster.kdl`, where one covers
  the whole file; `explain crate-versions` has the list format and the
  repair. Rollout: once installed, every Rust repository with a
  `Cargo.lock` gates until it has an `unruster.kdl` and matches the list
  (FIELD_REPORTS 2026-12-15 #102).

## 0.1.127 — 2026-12-13

- concepts: `Self` in a signature is the impl's own type, so two types'
  `from_pem(&str) -> Result<Self, _>` constructors are no longer one
  concept; where the signature names `Self`, a method taking `self` does
  not join receiver-less constructors (FIELD_REPORTS 2026-12-12 #97).
- error-swallows: the effect of a sync decode call (`….trim().parse().ok()`)
  is the decode, whatever fetched its input further up the chain
  (FIELD_REPORTS 2026-12-12 #98).
- error-swallows: a fallback unwrap of a local whose `Err` the fn already
  read (`r.is_err()`, `r.as_ref().err()`, `if let Err(..) = &r`) is benign,
  family `inspected-before` (FIELD_REPORTS 2026-12-12 #99).
- error-swallows: a `.map_err(|_| …)` whose Result goes back to the caller
  (under `?`, `return`ed, or the fn's tail) replaces only the cause; what
  failed weighs no more than a decode, so it is listed but cannot gate
  (FIELD_REPORTS 2026-12-12 #100).
- near-clones: two short constructors of different types, each building its
  own `Self`, are ranked down like self-named pairs: listed, not gating
  (FIELD_REPORTS 2026-12-13 #101).

## 0.1.126 — 2026-12-11

- divergence: the step function of a recursive walker is not its lean
  twin. A lean side whose variants are exactly those the rich side recurses
  on (directly or through fns of its own file) and whose catch-all does
  nothing (`_ => None`, `_ => {}`) lacks only the walker's leaves, which no
  path steps through (FIELD_REPORTS 2026-12-11 #95).
- divergence: a relation between two values is not the lean side of a
  pair. A `match (a, b)` whose explicit arms each pair two different
  variants and whose catch-all reads both `a` and `b` answers for every
  other pair (FIELD_REPORTS 2026-12-11 #96).

## 0.1.125 — 2026-12-10

- validation-drift: a call written by its full path
  (`crate::query::describe::describe(…)`) credits the check of the one fn
  it names, so a method of the same last name elsewhere no longer turns
  its caller into an unchecked sibling (FIELD_REPORTS 2026-12-10 #94).
- validation-drift / asserts: a `match` arm that leaves with an error
  (`Unset => return Err(…)`, `bail!`) is a guard on the scrutinee, as an
  `if` branch is; an `Err(e)` or `None` arm, which hands a failure on, is
  not. With #94's credit, KeyMoot's `record_age_check_impl`, which checks
  its input this way, would otherwise have risen from 0.63 to a gating 0.72.

## 0.1.124 — 2026-12-10

- scope: a file reached only through a `#[cfg(test)] mod x;` line (and what
  it reaches in turn) is test code, as an inline `#[cfg(test)] mod tests`
  is, and leaves the production scan; `waivers` reads its waivers, so those
  written while it was scanned list as orphaned (FIELD_REPORTS 2026-12-10
  #92).
- waivers: the closing line of `--remove` counts the waivers left alone,
  not the notes about them (FIELD_REPORTS 2026-12-10 #93).

## 0.1.123 — 2026-12-10

- divergence: a helper that a dispatcher hands the matched value to, only
  from arms naming nothing but the helper's own variants, is its delegate
  rather than a sibling, and is not paired with it (`plan` routing
  `Insert|Update|Delete|Merge` to `write(statement)`) (FIELD_REPORTS
  2026-12-09 #90).
- doc-drift: a call that resolves, through the file's `use` lines, to a
  crate outside the tree (not `std`, `core` or `alloc`) may panic, and backs
  the `# Panics` section of the fn that makes it; it is not propagated
  further (FIELD_REPORTS 2026-12-10 #91).

## 0.1.122 — 2026-12-09

- doc-drift: `panics-doc-unbacked` follows a panic through any depth of
  calls, and resolves a call to its declaration where the code says which:
  `Type::f()`, `Self::f()`, and a method on `self`, a field of `self` or a
  typed parameter. A call it cannot tie to one still counts by name, only
  when every declaration of the name can panic (FIELD_REPORTS 2026-12-09
  #89).

## 0.1.121 — 2026-12-09

- callers: a qualified query through a hyphenated package (`tq_auth::derived`
  for `tq-auth`) resolves to its item, and the sites that spell the path out
  are kept alongside the bare calls the item resolves to, rather than the
  larger of the two sets replacing the other (FIELD_REPORTS 2026-12-09 #86).
- callers: the "every caller is outside" note names the module of the item
  the query resolved to, or of the only item of that name, never the first of
  several homonyms (FIELD_REPORTS 2026-12-09 #87).
- error-swallows: a new benign family, `documented-fallback`: a fallback
  (`.unwrap_or*`, or a `.ok()` the same chain ends in one) that is the tail
  expression of a fn whose doc states it ("else", "otherwise", "falls back",
  "fallback", "defaults to") is hidden in `audit` (FIELD_REPORTS 2026-12-09
  #88).

## 0.1.120 — 2026-12-09

- scope: a package with a binary target (`[[bin]]`, `src/main.rs`,
  `src/bin/`) is a root of the dependency graph whatever depends on it, so a
  test that dev-depends on a build tool's library no longer takes the tool
  out of the production scan; a binary crate that declares itself test
  support, or is named so, still is (FIELD_REPORTS 2026-12-09 #85).

## 0.1.119 — 2026-12-09

- waivers: a production-scope run also reads the waivers in crates the scan
  leaves out as test support (declared, dev-only, or named so). Nothing
  there is scanned, so they suppress nothing and list as orphaned:
  `waivers --orphaned --remove --write` clears the waivers a crate's new
  `role = "test-support"` made redundant (FIELD_REPORTS 2026-12-09 #84).

## 0.1.118 — 2026-12-09

- enum-coverage, divergence: a site whose variant paths name a module
  before the enum (`edit_request::Edit::A`) is scored only against a
  definition declared in that module; with none visible (another crate's
  code generated into `OUT_DIR`) it makes no row, where it was scored
  against whatever bare `Edit` the file imports (FIELD_REPORTS 2026-12-09
  #83).

## 0.1.117 — 2026-12-09

- scope: a crate can declare itself test support in its manifest,
  `[package.metadata.unruster] role = "test-support"`, and is then left out
  of a production scan and named in the digest like a dev-dependency
  harness; a normal edge from a production crate still outranks it
  (FIELD_REPORTS 2026-12-09 #80).
- error-swallows: `terminal-write` also covers writes through a local bound
  to `stdout()`/`stderr()` (`.lock()` included) (#81); `error-path-cleanup`
  also covers a removal in an `Err` arm of a `loop` that retries, and the
  new `unlinked-temp` family covers a removal in a fn that made the file
  with `mkstemp` (#82). All hidden in `audit`.

## 0.1.116 — 2026-12-09

- callers, error-swallows: a call written through a path whose first
  segment names nothing in the tree (`libc::unlink`) is not a call of the
  tree's own `unlink`: `callers` shows it as `heuristic`, and #67's
  cleanup-helper rule no longer breaks on it (FIELD_REPORTS 2026-12-09 #74).
- validation-drift: a `cond.then_some(v)` / `cond.then(|| v)` that is the
  fn's answer counts as a `return None` guard (FIELD_REPORTS 2026-12-09 #75).
- error-swallows: four more benign families, hidden in `audit`:
  `drop-cleanup` (a removal in `Drop::drop`), and `error-path-cleanup` now
  also covers a removal helper each of whose calls clears the way for a
  create or rename that propagates its failure (#76); `returns-sentinel`
  for an `Err(_) => 0` arm in an `extern "C"` fn (#77); `passed-as-absent`
  for an `.ok()` handed to a workspace fn taking an `Option` (#78);
  `terminal-write` for a write to `stdout()`/`stderr()` that locks, writes
  and flushes only (#79).

## 0.1.115 — 2026-12-09

- enum-coverage, divergence: a `use other_crate::Name` is resolved by the
  workspace's package names (`fleetpicket_state` is the package in
  `crates/state`), not by directory; within the resolved crate a
  hand-written enum outranks an `@generated` one; and a site no `use` or
  crate settles is read as exhaustive and makes no row, where 0.1.114 took
  the largest definition and lifted correct matches to the gate
  (FIELD_REPORTS 2026-12-09 #73).

## 0.1.114 — 2026-12-09

- enum-coverage, divergence: when two crates define an enum of the same
  name, a site is scored against the one its file imports (`use crate::…`
  or `use other_crate::…`), else the one its own crate defines; no longer
  against whichever smallest definition happens to hold its variants. An
  unresolvable choice takes the largest, so a guess never lifts a row to
  the gate (FIELD_REPORTS 2026-12-09 #71).
- concepts: a cluster whose every member is in an `@generated` file is
  counted in the summary, not listed: bindgen's bitfield accessors are no
  declarations anybody can merge (FIELD_REPORTS 2026-12-09 #72).

## 0.1.113 — 2026-12-09

- error-swallows: a directory listing whose failure is read as "no entries"
  is benign `unlisted-skip` in three more shapes: `if let Ok(d) =
  read_dir(…)` with no `else`, a `let … else` returning an empty answer
  (`Ok(())`, `Vec::new()`), and `read_dir(…).map(…).unwrap_or_default()`
  (FIELD_REPORTS 2026-12-09 #70).

## 0.1.112 — 2026-12-09

- concepts: a signature cluster formed on a name word 24+ fns carry across
  signatures (a `*_cmd` convention) is a family, `via taxonomy`, under the
  gate (FIELD_REPORTS 2026-12-08 #66).
- error-swallows: `let _ = remove_file(…)` on a path that returns the real
  error, or in a helper called only there, is benign `error-path-cleanup`
  (FIELD_REPORTS 2026-12-08 #67). `let Ok(f) = open(…) else { return
  Ok(false) }` in a `try_`/`cached` fn is benign `cache-miss` (#68). Both are
  hidden in `audit`.
- gate --hook: the retry that acknowledges a warning still goes through
  after an unrelated edit moves a listed declaration's line (FIELD_REPORTS
  2026-12-08 #69).

## 0.1.111 — 2026-12-09

- `clones --cascade`: clones modulo clones. Unifies the names of functions with one body, then regroups bottom-up to a fixed point, and reports three sections: `groups` (callers identical once the unified names count as one, with the `depth` it took), `near` (pairs that differ in a unified name plus at most `--max-diff` other leaves) and `seeds` (one body under several names, at any size, with how many rows above each `unlocks`). APPROXIMATE, advisory, never gates.
- `similar`: bodies that share most of their code without sharing a shape (a copy that gained or lost a statement, which `clones` and `near-clones` both miss). Exact Jaccard index over 5-token windows of the canonical tokens, pairs found by MinHash banding; deterministic and offline; `--threshold` (default 0.70), `--min-tokens`; families reduced to a spanning chain; waivable as `ok(similar/…)`, in the `replication` group. Advisory, never gates.
- The body canonicalizer no longer alpha-renames a field or method name after `.` that shares a spelling with a binding: `i.name == name` and `i.kind == kind` were one body to `clones` and `near-clones`. Cache scheme 6.

## 0.1.110 — 2026-12-08

- divergence: two readers each named for the variant they read
  (`constant_bool` reading `Boolean`, `constant_string` reading `String`) are
  not paired (FIELD_REPORTS 2026-12-08 #63).
- dead-code: a method call on a local whose type is certain (`let s =
  Session::new()`, `Type { … }`, `s: &Type`) keeps only that type's method
  alive, so a sibling type's same-named method with no caller is reported
  (FIELD_REPORTS 2026-12-08 #64).
- error-swallows: `let Ok(entries) = read_dir(dir) else { continue }` in a
  search is benign `unlisted-skip`, hidden in `audit` (FIELD_REPORTS
  2026-12-08 #65).

## 0.1.109 — 2026-12-08

- dead-code: items in a file marked `@generated` are counted in the summary,
  not listed (FIELD_REPORTS 2026-12-07 #56).
- concepts: differently named newtypes that share only a generic word (`id`,
  `key`, `index`…) and no doc sentence are listed below the gate as
  `via generic`, however many there are (FIELD_REPORTS 2026-12-07 #57).
- doc-drift: an `# Errors` section over a fn returning the crate's own alias
  of `Result` is backed (FIELD_REPORTS 2026-12-07 #58).
- divergence: a catch-all that rejects through a helper whose body is one
  `Err(…)` is deliberate, and a word most fns of a scope carry is no name
  kinship (FIELD_REPORTS 2026-12-08 #59).
- error-swallows: a trait method is as pure as its workspace impls, and
  `T::read(c)` resolves to them, so a decode of bytes in hand is not `io`
  (FIELD_REPORTS 2026-12-08 #60). An `Err(_)` arm that panics is not a
  swallow (#61).
- panics: `.expect(b'r')` on a workspace method named `expect` is not
  `Option::expect` (FIELD_REPORTS 2026-12-08 #61).

## 0.1.108 — 2026-12-08

- error-swallows: `.unwrap_or_else(|_| Err(…))` (or `Some(Err(…))`) converts
  the failure rather than swallowing it, so a timeout turned into the
  `io::Error` the caller logs no longer gates (FIELD_REPORTS 2026-12-08 #62).

## 0.1.107 — 2026-12-07

- clones, near-clones: a file whose leading comments say `@generated` (or Go's
  `Code generated … DO NOT EDIT.`) is never edited, so bodies alike only inside
  such files are no finding; a hand-written copy of a generated body still is
  (FIELD_REPORTS 2026-12-07 #55).
- divergence: a one-variant `matches!` that is the whole body of a `-> bool` fn
  named `is_<variant>` is a predicate, like the guarded form (#53); a match
  whose catch-all fails with an error naming the value it caught (`t =>
  return Err(format!("… {}", t.name()))`, `_ => unreachable!("{to:?}")`) turned
  the other variants away on purpose and is never the side missing them (#54).

## 0.1.106 — 2026-12-07

- scope: a crate only a test crate's dev-dependency reaches through normal
  edges stays production unless a dev edge names it or its name says test
  support, so a simulation's store and wire crates are audited again; audit's
  digest names the crates the production scope left out (FIELD_REPORTS
  2026-12-07 #50).
- panics: a `usize::try_from` of a field the program holds (a parameter's
  field, an entry's index minus one, a local bound to one) is
  `decode(in-process)` (#44).
- divergence: a guarded one-variant `matches!` is a predicate, not a dispatch,
  and is not paired with a sibling's variant set (#45).
- error-swallows: a call of a local closure is read by its body, so
  `.unwrap_or_default()` on a closure that is a `find` is an `Option` default
  (#46); a let-else in an `extern` fn whose else returns a null pointer or a
  status constant passes the failure on and is benign (#51).
- concepts: `strip`, `trim` and `split` are API vocabulary for `signature`
  (#47); a demoted family never gates (0.65 at most), and same-named structs
  one per module with no field in common are a family, `via roles` (#52).
- near-clones: a short body whose differences are names it uses once (the type
  a constructor builds, the field a one-line lookup searches) is ranked down,
  listed and not gated (#37, #48).
- rows name a fn nested in another through it (`DirStore::names_under::walk`),
  and `show` resolves that path (#38).
- doc-drift: a `# Panics` section over a body that calls a crate fn that
  panics, or documents that it does, is backed (#49).

## 0.1.105 — 2026-12-07

- error-swallows: a fallback closure that takes the error apart in its
  parameter (`|(r, _)| r`) is built from the error, like `|e| e.0`
  (FIELD_REPORTS 2026-12-07 #42).
- waivers: a finding another waiver already claims by its exact key no longer
  makes a dead waiver on the same lines "mis-keyed", so `--remove` takes it
  (#43).

## 0.1.104 — 2026-12-07

- waivers: a waiver whose reason cites a field report and that hides nothing
  at audit's gate has outlived the fix — `--orphaned` lists it, `--remove`
  takes it, and the summaries count it apart (FIELD_REPORTS 2026-12-07 #39).
- error-swallows: a sync call's arguments are not its effect, so a map lookup
  among them no longer makes the discarded call I/O (#40); a fallback closure
  passed by name is resolved in its own fn, latest binding first, so a
  parameter of the same name elsewhere no longer makes it gate (#41).

## 0.1.103 — 2026-12-07

- error-swallows: a call to a workspace fn proved pure (sync, nothing in its
  body or parameters leaves the process, transitively) is a decode whatever
  its name, so a `let Ok(r) = starts::read(m) else { … }` on a table lookup
  no longer gates as I/O (FIELD_REPORTS 2026-12-07 #36).

## 0.1.102 — 2026-12-06

- Every tiered score is rounded to the two decimals its row prints, so the
  gate, `--min-score` and `waivers` agree on a 0.75 (FIELD_REPORTS 2026-12-06
  #25); validation-drift's note names both of audit's thresholds (#21).
- error-swallows: `let Ok(x) = … else { … }` is reported (`let-else-ok`), an
  `else` that reports first is benign (#34); `PoisonError::into_inner` and a
  zero-argument `lock`/`read`/`write` are no swallow and no I/O (#29); a
  zero-argument `query()`/`get()` is I/O only when awaited (#30); a field read
  after `?` is absence (#31).
- validation-drift: a write's `rows_affected()` guard is a post-condition, and
  a sibling's check counts only when it tests an input the fn takes (#20); a
  fn whose SQL is all `SELECT`, or that only calls read-named fns, is a read
  (#26); a fn with no failure channel is not a sibling of fns that refuse, and
  the naming-convention demotion counts the whole word family (#35).
- near-clones: a pair differing only in whole SQL statements is ranked down
  (#22).
- concepts: delegation chains (#23) and pipeline steps (#28) are not
  concepts; words count once per name (#24); per-trait service structs are
  not one shape (#32); a newtype pair sharing only `Id`/`Key`/… across
  modules ranks below the gate (#33).
- uuid-not-v7: a v4 that feeds a secret one step on, a `jti`, or a short
  prefix slice is left alone (#27).

## 0.1.101 — 2026-12-06

- dead-code: a `.rs` file no crate root reaches through `mod` (read before cfg
  stripping, with `#[path]`, `cfg_if!` and `include!`) is reported once, kind
  `file`, and left out of every other check (FIELD_REPORTS 2026-12-06 #15).
- error-swallows: a fallback that exits (`-> !` fn, `process::exit`, `panic!`)
  is benign; an error named inside `format!` counts as consulted (#16).
- error-swallows: `.get()`/`.read()`/`.with()` on a Leptos signal, memo,
  resource or params/query map is not I/O (#17).
- concepts: field getters and `&self` byte encoders are not signature
  cognates (#14); Leptos `shell`/`App` entry points are not either (#18); a
  struct shape of primitives only needs its field names to agree too (#19).
- near-clones: differences that are each side's own crate name count like its
  own fn name (#18).

## 0.1.100 — 2026-12-06

- error-swallows: an `Err(_)` arm that returns an error is `match-err-return`,
  scored like `.map_err(|_|)` (FIELD_REPORTS 2026-12-06 #2).
- error-swallows: an `Option` default is recognised when the receiver is an
  `if`/`match` of `Option`s, the value after `?` or after an earlier fallback,
  a parameter or field declared `Option`, or a crate fn declared
  `-> Option`, and when the fallback is nullary (a local `|| …` closure, a
  parameterless crate fn, `Utc::now`) (#5, #6, #12).
- error-swallows: `let _ = expr?;` is benign, `propagated` (#13).
- concepts: a type name declared in more than one crate is qualified by its
  crate before shapes are compared, so two crates' `KeyId`s or `Result`
  aliases over their own `Error` are not one concept (#3, #4).
- near-clones: a pair that differs only in each fn's own name (a per-RPC
  wrapper surface) is ranked down, like trait boilerplate (#7).
- dead-code: a Leptos `#[server]` fn is alive when its generated struct is
  referenced; a fully read `view!`/`json!` body no longer feeds raw identifiers
  to the call set, so a same-named local no longer keeps a fn alive (#8).
- dead-code: inherent methods of a type nothing in the tree names are dead
  even when other types' same-named methods are called (#9).
- validation-drift: a `None` branch counts as a guard only as the fn's return
  value (#10); a fn delegating to a validating fn is credited, and private
  helpers and reads are no longer siblings of public writes (#11).
- markup: Leptos `use:directive` attributes read as a reference to the
  directive fn.

## 0.1.99 — 2026-12-06

- Leptos `view!` and `serde_json::json!` bodies are read instead of being blind
  spots: the Rust expressions in them (`{…}` blocks, bare attribute values such
  as `on:click=move |_| …`, `json!` values and keys) reach `callers`,
  `callees`, `field-uses`, `dead-code` and every audit check, and a component
  tag counts as a call to its fn. The reading is BEST-EFFORT and `blind-spots`
  says how many bodies it covered; a body that does not read in full stays a
  blind spot. Macros nested inside other macros' arguments are now surveyed
  too. KeelRoad went from 1462 blind spots to 10, KnowBr from 79 to 6.
  (FIELD_REPORTS 2026-12-06 #1)
