//! End-to-end CLI tests against `tests/fixtures/sample/`. Each test invokes
//! the built `unruster` binary, runs one subcommand, and asserts on key
//! substrings in the output. The fixture is hand-crafted to trigger every
//! detection path at least once.

use assert_cmd::Command;
use predicates::str::contains;

const FIXTURE: &str = "tests/fixtures/sample";

fn ur() -> Command {
    Command::cargo_bin("unruster").unwrap()
}

// ── row / column assertion helpers (catch shape regressions) ──────────────

/// Non-blank data lines of `out`.
///
/// Note lines are dropped: notes are emitted on *stdout* on purpose (a caller
/// who writes `2>/dev/null` must still learn the answer was cut, or that the
/// name was ambiguous, or that half the rows are locals), but they are
/// commentary about the rows and not one of them. A note starts with `(` or
/// `note:`, and no TSV row can collide with either — a row's first cell is a
/// kind, a visibility or a name.
fn rows_of(out: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(out)
        .lines()
        .filter(|l| !l.trim().is_empty() && !is_note(l))
        .map(str::to_string)
        .collect()
}

/// The stdout lines that are commentary rather than rows.
fn is_note(l: &str) -> bool {
    l.starts_with('(') || l.starts_with("note:")
}

/// Every row must split into exactly `expected` tab-separated columns.
fn assert_tsv_cols(out: &[u8], expected: usize) {
    for line in rows_of(out) {
        let cols = line.split('\t').count();
        assert_eq!(
            cols, expected,
            "expected {} tab-cols, got {}: {:?}",
            expected, cols, line
        );
    }
}

/// `--summary` suppresses stdout entirely; assert nothing on stdout.
fn assert_summary_silent_stdout(args: &[&str]) {
    let out = ur().args(args).output().unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.trim().is_empty(),
        "expected --summary to suppress stdout, got:\n{}",
        s
    );
    assert!(out.status.success(), "expected success");
}

/// Stdout of a run that may legitimately exit 2 (unknown target). The
/// explanation for a failed lookup goes to stdout on purpose, so a test that
/// reads it must tolerate the exit code that accompanies it.
fn ur_output_allow_2(args: &[&str]) -> String {
    let out = ur().args(args).output().unwrap();
    let code = out.status.code();
    assert!(
        code == Some(0) || code == Some(2),
        "command errored (exit {:?}): {:?}",
        code,
        args
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Run and return raw stdout, tolerating the exit-1 "findings remain" code.
/// `audit` reports findings by failing, so asserting success on it would only
/// pass against a fixture with nothing to find.
fn ur_stdout_allow_findings(args: &[&str]) -> Vec<u8> {
    let out = ur().args(args).output().unwrap();
    let code = out.status.code();
    assert!(
        code == Some(0) || code == Some(1),
        "command errored (exit {:?}): {:?}",
        code,
        args
    );
    out.stdout
}

/// Stdout and stderr together. Notes ride stdout with the rows they qualify
/// and the summary line stays on stderr, so a test that asserts on both — or
/// that one of them is *absent* — reads the pair.
fn all_output(out: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// [`all_output`] of a run, whatever its exit code.
fn ur_all(args: &[&str]) -> String {
    all_output(&ur().args(args).output().unwrap())
}

/// Run and assert success; return raw stdout bytes.
fn ur_stdout(args: &[&str]) -> Vec<u8> {
    let out = ur().args(args).output().unwrap();
    assert!(out.status.success(), "command failed: {:?}", args);
    out.stdout
}

// ─── help / version ────────────────────────────────────────────────────────

#[test]
fn shows_help() {
    ur().arg("--help")
        .assert()
        .success()
        .stdout(contains("Query a Rust codebase"));
}

#[test]
fn shows_version() {
    ur().arg("--version").assert().success();
}

// ─── inventory ─────────────────────────────────────────────────────────────

#[test]
fn inventory_default_lists_known_items() {
    ur().args(["--root", FIXTURE, "inventory"])
        .assert()
        .success()
        .stdout(contains("Document"))
        .stdout(contains("Token"))
        .stdout(contains("Render"));
}

#[test]
fn inventory_kind_struct() {
    ur().args(["--root", FIXTURE, "inventory", "--kind", "struct"])
        .assert()
        .success()
        .stdout(contains("Document"))
        .stdout(contains("Boxx"));
}

#[test]
fn inventory_kind_enum() {
    ur().args(["--root", FIXTURE, "inventory", "--kind", "enum"])
        .assert()
        .success()
        .stdout(contains("Token"));
}

#[test]
fn inventory_vis_pub() {
    ur().args([
        "--root",
        FIXTURE,
        "inventory",
        "--vis",
        "pub",
        "--kind",
        "impl-fn",
    ])
    .assert()
    .success()
    .stdout(contains("Document::new"));
}

#[test]
fn inventory_name_filters_on_the_bare_name_not_the_whole_row() {
    // The gap that produced `unruster inventory | grep -iE "profile|span"` in a
    // real session: `--kind`/`--vis` narrow by category and nothing narrowed by
    // name. A grep also matches the path and the doc column, and it takes the
    // row count and the `--top` cut down with the stderr it redirects.
    let out = ur_stdout(&["--root", FIXTURE, "inventory", "--name", "Document"]);
    let rows = rows_of(&out);
    assert!(!rows.is_empty(), "expected the fixture's `Document` items");
    for r in &rows {
        let name = r.split('\t').nth(3).unwrap();
        assert_eq!(
            name.rsplit("::").next().unwrap(),
            "Document",
            "matched something that is not the bare name: {}",
            r
        );
    }
    // A path segment must not match — that is the grep behaviour being replaced.
    assert!(
        rows_of(&ur_stdout(&[
            "--root",
            FIXTURE,
            "inventory",
            "--name",
            "main"
        ]))
        .iter()
        .all(|r| !r.contains("\tDocument\t")),
        "`--name main` matched by file path"
    );
}

#[test]
fn inventory_name_takes_a_glob_and_says_when_it_matches_nothing() {
    let globbed = rows_of(&ur_stdout(&[
        "--root",
        FIXTURE,
        "inventory",
        "--name",
        "Doc*",
    ]));
    assert!(
        globbed.iter().any(|r| r.contains("Document")),
        "`Doc*` should reach `Document`:\n{:?}",
        globbed
    );
    // A glob matching nothing is a typo more often than a fact about the tree,
    // and an empty listing under `(0 items)` says neither.
    let out = ur()
        .args(["--root", FIXTURE, "inventory", "--name", "Documnet"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(rows_of(&out.stdout).is_empty());
    let err = all_output(&out);
    assert!(
        err.contains("--name Documnet"),
        "the filter is unnamed:\n{}",
        err
    );
    assert!(err.contains("nothing matches `Documnet`"), "{}", err);
}

#[test]
fn inventory_name_is_smartcase() {
    // The case the flag was reached for: `inventory | grep -i mask`. Neither
    // `*mask*` (misses `Mask`) nor `*Mask*` (misses `load_mask_for`) covers it,
    // and `*` is the only metacharacter, so there is no character class to fall
    // back on. All-lowercase means case-insensitive; any uppercase means exact.
    let names = |pat: &str| -> Vec<String> {
        rows_of(&ur_stdout(&["--root", FIXTURE, "inventory", "--name", pat]))
            .iter()
            .map(|r| r.split('\t').nth(3).unwrap().to_string())
            .collect()
    };
    let loose = names("document");
    assert!(
        loose.iter().any(|n| n.ends_with("Document")),
        "an all-lowercase pattern should have reached `Document`:\n{:?}",
        loose
    );
    // An uppercase anywhere pins it back to exact.
    assert!(
        names("Document").iter().all(|n| n.ends_with("Document")),
        "a cased pattern must stay exact"
    );
    assert!(names("DOCUMENT").is_empty(), "`DOCUMENT` must not match");
}

#[test]
fn inventory_tree() {
    ur().args(["--root", FIXTURE, "inventory", "--tree"])
        .assert()
        .success()
        .stdout(contains("crate"));
}

#[test]
fn inventory_spans_upgrades_the_at_column_to_start_end() {
    let out = ur()
        .args(["--root", FIXTURE, "--spans", "inventory", "--kind", "fn"])
        .output()
        .unwrap();
    // Same five columns as without the flag — `--spans` widens the cell, it
    // does not add one. A new column would break every caller's `awk`.
    assert_tsv_cols(&out.stdout, 5);
    for line in rows_of(&out.stdout) {
        let at = line.split('\t').next_back().unwrap();
        let (_, range) = at.rsplit_once(':').unwrap();
        let (start, end) = range
            .split_once('-')
            .unwrap_or_else(|| panic!("expected file:start-end, got {:?}", at));
        let (start, end) = (
            start.parse::<usize>().unwrap(),
            end.parse::<usize>().unwrap(),
        );
        assert!(end >= start, "end before start in {:?}", at);
    }
}

#[test]
fn without_spans_the_at_column_is_unchanged() {
    let out = ur()
        .args(["--root", FIXTURE, "inventory", "--kind", "fn"])
        .output()
        .unwrap();
    for line in rows_of(&out.stdout) {
        let at = line.split('\t').next_back().unwrap();
        assert!(!at.contains('-'), "expected a bare file:line, got {:?}", at);
    }
}

#[test]
fn spans_does_not_move_a_finding_fingerprint() {
    // A fingerprint exists so an edit above a finding doesn't make it look new.
    // If `--spans` changed it, adding the flag would report the whole codebase
    // as new against a stored baseline — a formatting flag must not be able to
    // do that.
    let fps = |extra: &[&str]| -> Vec<String> {
        let mut args = vec!["--root", FIXTURE, "--fingerprints"];
        args.extend_from_slice(extra);
        args.push("dead-code");
        let out = ur().args(&args).output().unwrap();
        let mut v: Vec<String> = rows_of(&out.stdout)
            .iter()
            .map(|l| l.split('\t').next_back().unwrap().to_string())
            .collect();
        v.sort();
        v
    };
    let plain = fps(&[]);
    assert!(!plain.is_empty(), "fixture should have dead-code rows");
    assert_eq!(plain, fps(&["--spans"]));
}

#[test]
fn context_still_fires_when_the_at_cell_carries_a_span() {
    // `--context` finds its file/line by scanning the row's cells for a site.
    // The `--spans` upgrade swaps that cell for a different variant, and the
    // snippet would silently stop appearing if it only knew the old one.
    ur().args([
        "--root",
        FIXTURE,
        "--spans",
        "--context",
        "1",
        "inventory",
        "--kind",
        "fn",
    ])
    .assert()
    .success()
    .stdout(contains(">"));
}

// ─── CLI consistency ───────────────────────────────────────────────────────

#[test]
fn waiver_hygiene_notes_stay_off_commands_waivers_cannot_affect() {
    // These printed on every invocation of everything. On a `show` whose answer
    // is 49 bytes the preamble was 558 — eleven times the output, about a
    // subsystem the command does not consult.
    for args in [
        vec!["--root", WV, "show", "Arena", "--part", "span"],
        vec!["--root", WV, "outline", "lib.rs"],
        vec!["--root", WV, "inventory"],
    ] {
        let e = String::from_utf8_lossy(&ur().args(&args).output().unwrap().stderr).to_string();
        assert!(
            !e.contains("waiver(s)"),
            "{:?} printed waiver advice:\n{}",
            args,
            e
        );
    }
}

#[test]
fn waiver_hygiene_notes_survive_where_a_waiver_changes_the_answer() {
    let e = ur_all(&["--root", WV, "dead-code"]);
    assert!(
        e.contains("waiver(s)"),
        "expected waiver advice on a waiver-aware check:\n{}",
        e
    );
}

#[test]
fn builder_drifts_positional_is_not_called_root() {
    // It is a constructor path. Displaying it as ROOT put it one line above
    // `-r, --root <ROOT>  Root directory to scan`, so the usage line read as
    // though the positional were a directory.
    let h = String::from_utf8_lossy(&ur_stdout(&["builder-drift", "--help"])).to_string();
    assert!(h.contains("builder-drift [OPTIONS] [CTOR]"), "{}", h);
}

#[test]
fn enum_taking_commands_say_enum_in_their_usage_line() {
    // `<NAME>` meant "enum" in five commands and "fn or item" in three, so the
    // usage line alone could not tell you which.
    for c in [
        "variants",
        "catch-all-arms",
        "parallel-matches",
        "enum-coverage",
        "divergence",
    ] {
        let h = String::from_utf8_lossy(&ur_stdout(&[c, "--help"])).to_string();
        let usage = h.lines().find(|l| l.starts_with("Usage:")).unwrap();
        assert!(usage.contains("ENUM"), "{} usage says {:?}", c, usage);
    }
    // …and the item-taking ones still say NAME.
    for c in ["callers", "callees", "show"] {
        let h = String::from_utf8_lossy(&ur_stdout(&[c, "--help"])).to_string();
        let usage = h.lines().find(|l| l.starts_with("Usage:")).unwrap();
        assert!(usage.contains("NAME"), "{} usage says {:?}", c, usage);
    }
}

#[test]
fn a_right_name_of_the_wrong_kind_gets_one_answer_everywhere() {
    // `Document` is a struct. Handed to an enum-only command it used to produce
    // three different messages and two different exit codes across five
    // commands — and `variants` said "not found in the scanned tree", which is
    // false: it is right there, as a struct.
    for c in [
        "variants",
        "catch-all-arms",
        "parallel-matches",
        "enum-coverage",
        "divergence",
    ] {
        let out = ur()
            .args(["--root", FIXTURE, c, "Document"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{} exit", c);
        // The explanation is on stdout: it is the answer to the query, and a
        // reader who redirected stderr away must still get it.
        let e = String::from_utf8_lossy(&out.stdout);
        assert!(
            e.contains("is in the scanned tree but not as an enum") && e.contains("struct"),
            "{} said:\n{}",
            c,
            e
        );
    }
}

#[test]
fn a_zero_result_that_is_a_real_answer_stays_exit_0() {
    // The counterpart: for commands where any name could plausibly match, zero
    // hits is a finding, not a query error. Tightening these to 2 would be wrong.
    for c in ["callers", "callees", "type-refs", "takes-mut"] {
        let code = ur()
            .args(["--root", FIXTURE, c, "Document"])
            .output()
            .unwrap()
            .status
            .code();
        assert_eq!(code, Some(0), "{} should treat zero hits as an answer", c);
    }
}

#[test]
fn an_unknown_target_suggests_near_names_on_every_kind_requiring_command() {
    ur().args(["--root", FIXTURE, "variants", "Tokne"])
        .assert()
        .failure()
        .code(2)
        .stdout(contains("Did you mean"))
        .stdout(contains("Token"));
}

#[test]
fn the_unknown_target_note_survives_json() {
    // It went out through `eprintln!`, so `--json` consumers never saw it.
    // Exit is 2 (unknown target), so this reads stdout directly.
    let out = ur()
        .args(["--root", FIXTURE, "--json", "variants", "Tokne"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("Did you mean"),
        "note missing from the JSON document:\n{}",
        s
    );
}

#[test]
fn public_only_is_spelled_the_same_way_everywhere() {
    // `inventory --vis pub` vs `dead-code --pub-only` vs `outline --pub-only`:
    // one filter, two words. `--vis` now works on all three.
    for args in [
        vec!["--root", FIXTURE, "inventory", "--vis", "pub"],
        vec!["--root", FIXTURE, "outline", "src/main.rs", "--vis", "pub"],
        vec!["--root", FIXTURE, "dead-code", "--vis", "pub"],
    ] {
        let out = ur_stdout_allow_findings(&args);
        for line in rows_of(&out) {
            assert_eq!(line.split('\t').nth(1), Some("pub"), "{:?}: {}", args, line);
        }
    }
}

#[test]
fn pub_only_still_works_as_the_shorthand() {
    let long = ur_stdout(&["--root", FIXTURE, "outline", "src/main.rs", "--vis", "pub"]);
    let short = ur_stdout(&["--root", FIXTURE, "outline", "src/main.rs", "--pub-only"]);
    assert_eq!(long, short);
}

#[test]
fn vis_and_pub_only_together_are_rejected_rather_than_silently_ranked() {
    ur().args([
        "--root",
        FIXTURE,
        "outline",
        "src/main.rs",
        "--vis",
        "priv",
        "--pub-only",
    ])
    .assert()
    .failure();
}

#[test]
fn every_name_taking_command_suggests_near_names() {
    // One session ran `callers region_spec` (dead end, no suggestions) and then
    // `show region_spec` (the near-name list it needed) — two calls for one
    // question, because only `show` had been taught to answer it.
    for c in ["callers", "callees", "type-refs", "takes-mut", "show"] {
        let out = ur()
            .args(["--root", FIXTURE, c, "Documnet"])
            .output()
            .unwrap();
        let e = String::from_utf8_lossy(&out.stdout);
        assert!(
            e.contains("Did you mean"),
            "{} gave no suggestions:\n{}",
            c,
            e
        );
        assert!(
            e.contains("Document"),
            "{} did not find the near name:\n{}",
            c,
            e
        );
    }
    // …and the two-name and field forms.
    let e = String::from_utf8_lossy(
        &ur()
            .args(["--root", FIXTURE, "field-uses", "Documnet", "name"])
            .output()
            .unwrap()
            .stdout,
    )
    .to_string();
    assert!(e.contains("Did you mean"), "{}", e);
}

#[test]
fn a_warn_only_command_still_scans_after_suggesting() {
    // These warn and keep going on purpose — a name the index has never seen
    // can still be reached through a macro. The suggestion must not turn that
    // into an early exit.
    let out = ur()
        .args(["--root", FIXTURE, "callers", "Documnet"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "unknown name is still exit 2");
    let e = String::from_utf8_lossy(&out.stderr);
    assert!(e.contains("0 call site(s)"), "the scan did not run:\n{}", e);
}

#[test]
fn a_cohort_glob_is_not_run_through_the_name_suggester() {
    // `--among 'wrap_in_*'` is a pattern, not an identifier; ranking near
    // names against it would be nonsense.
    let e = String::from_utf8_lossy(
        &ur()
            .args([
                "--root",
                FIXTURE,
                "callers",
                "mark_pending",
                "--among",
                "no_such_*",
            ])
            .output()
            .unwrap()
            .stderr,
    )
    .to_string();
    assert!(e.contains("cohort pattern"), "{}", e);
    assert!(
        !e.contains("Did you mean"),
        "suggested names for a glob:\n{}",
        e
    );
}

#[test]
fn a_failed_lookup_answers_through_a_stderr_redirect() {
    // The failure this closes: one session ran
    //   show <name> 2>/dev/null | head -30 || <fallback>
    // four times and got total silence each time — the suggestion erased by the
    // redirect, the `||` never firing because a pipeline exits with `head`'s
    // status. Every time, the reader concluded the tool had nothing.
    for args in [
        vec!["--root", FIXTURE, "show", "Documnet"],
        vec!["--root", FIXTURE, "variants", "Tokne"],
        vec!["--root", FIXTURE, "callers", "Documnet"],
        vec!["--root", FIXTURE, "fields", "Documnet"],
    ] {
        let out = ur().args(&args).output().unwrap();
        let s = String::from_utf8_lossy(&out.stdout);
        assert!(
            s.contains("Did you mean") || s.contains("is in the scanned tree"),
            "{:?} said nothing on stdout:\n{}",
            args,
            s
        );
    }
}

#[test]
fn the_answer_is_still_in_the_json_notes() {
    let out = ur()
        .args(["--root", FIXTURE, "--json", "show", "Documnet"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("\"notes\""), "{}", s);
    assert!(s.contains("Did you mean"), "{}", s);
}

#[test]
fn a_name_that_is_only_a_closure_is_named_as_one() {
    // A session hunted a fn that turned out to be `let push = |…|` a few lines
    // away. The index holds items, not locals — but "no such name" sends the
    // reader looking for a definition that is right there.
    let root = std::env::temp_dir().join("unruster_closure_hint");
    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("lib.rs"),
        "pub fn build() -> u8 {\n    let tally = |a: u8| a + 1;\n    let plain = 3u8;\n    tally(plain)\n}\n",
    )
    .unwrap();
    let r = root.to_str().unwrap();

    let out = ur_output_allow_2(&["--root", r, "show", "tally"]);
    assert!(out.contains("a closure"), "{}", out);
    assert!(out.contains("lib.rs:2"), "{}", out);

    let out = ur_output_allow_2(&["--root", r, "show", "plain"]);
    assert!(out.contains("a local binding"), "{}", out);

    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn a_qualified_callers_query_resolves_to_the_item_or_says_why_not() {
    // `Type::method` used to match only the sites that spell the path out, so
    // `self.inner.ping()` missed and the command reported `(0 call site(s))` —
    // indistinguishable from a method nobody calls. Two sessions took the zero
    // at face value and went to `grep`.
    //
    // It now resolves to the item when the bare name belongs to one fn, which
    // is the better answer than any note could be. The note still has a job:
    // when the name is shared, resolution is impossible and the zero is real.
    let root = std::env::temp_dir().join("unruster_qualified_callers");
    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("lib.rs"),
        "pub struct Inner;\n\
         impl Inner { pub fn ping(&self) -> u8 { 1 } }\n\
         pub struct Outer { pub inner: Inner }\n\
         impl Outer { pub fn go(&self) -> u8 { self.inner.ping() } }\n",
    )
    .unwrap();
    let r = root.to_str().unwrap();

    let qualified = ur_output_allow_2(&["--root", r, "callers", "Inner::ping"]);
    assert!(
        qualified.contains("Outer::go"),
        "the receiver reached through a field must resolve now:\n{}",
        qualified
    );

    // Two `ping`s: nothing can attribute a bare `.ping()` to either, so the
    // pointer to the broader form is still the only useful answer.
    std::fs::write(
        src.join("lib.rs"),
        "pub struct Inner;\n\
         impl Inner { pub fn ping(&self) -> u8 { 1 } }\n\
         pub struct Other;\n\
         impl Other { pub fn ping(&self) -> u8 { 2 } }\n\
         pub struct Outer { pub inner: Inner }\n\
         impl Outer { pub fn go(&self) -> u8 { self.inner.ping() } }\n",
    )
    .unwrap();
    let ambiguous = ur_output_allow_2(&["--root", r, "callers", "Inner::ping"]);
    assert!(
        ambiguous.contains("Try `callers ping`"),
        "a genuinely unresolvable name still needs the broader form:\n{}",
        ambiguous
    );

    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn a_bare_callers_query_does_not_suggest_itself() {
    let out = ur_output_allow_2(&["--root", FIXTURE, "callers", "no_such_fn_xyz"]);
    assert!(!out.contains("Try `callers"), "{}", out);
}

#[test]
fn outline_points_at_the_batch_form_where_a_reader_has_a_list() {
    let e = String::from_utf8_lossy(
        &ur()
            .args(["--root", FIXTURE, "outline", "src/main.rs"])
            .output()
            .unwrap()
            .stderr,
    )
    .to_string();
    assert!(e.contains("show <a> <b> <c>"), "{}", e);
}

#[test]
fn explain_resolves_a_command_name_not_just_a_defect_heading() {
    // Topics are titled by defect (`COPY-PASTED FUNCTIONS`); a reader arrives
    // holding the command they just ran. `explain clones` used to match nothing.
    for c in ["clones", "stringly", "tests", "waivers", "divergence"] {
        ur().args(["explain", c])
            .assert()
            .success()
            .stdout(contains("◇"));
    }
}

#[test]
fn explain_lists_rather_than_dumping_when_a_command_spans_many_recipes() {
    // `callers` appears in seven; 4 KB of prose is the opposite of what
    // `explain` is for.
    let out = ur_stdout(&["explain", "callers"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        !s.contains("◇"),
        "expected a heading list, got bodies:\n{}",
        s
    );
    assert!(s.lines().count() > 2, "{}", s);
}

#[test]
fn explain_does_not_confuse_a_command_with_its_longer_namesake() {
    // `unruster conversions` must not answer for `conversion-pairs`.
    let a = ur_stdout(&["explain", "conversion-pairs"]);
    let b = ur_stdout(&["explain", "conversions"]);
    assert_ne!(a, b);
}

#[test]
fn explain_still_fails_loudly_on_a_topic_that_does_not_exist() {
    ur().args(["explain", "zzznosuchtopic"])
        .assert()
        .failure()
        .code(2);
}

// ─── show ──────────────────────────────────────────────────────────────────

#[test]
fn show_prints_the_whole_item_and_stops_at_its_closing_brace() {
    let out = ur()
        .args(["--root", FIXTURE, "show", "Document::new"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("pub fn new(name: String) -> Self {"), "{}", s);
    assert!(s.contains("transform: [0.0; 4]"), "{}", s);
    // `touch` is the next item in the impl block. A `+N` line budget would
    // either cut the body short or run into it; the AST range does neither.
    assert!(!s.contains("pub fn touch"), "ran past the item:\n{}", s);
}

#[test]
fn show_reports_the_exact_range_it_printed() {
    let out = ur()
        .args(["--root", FIXTURE, "show", "Document::new"])
        .output()
        .unwrap();
    let rows = rows_of(&out.stdout);
    let at = rows[0].split('\t').next_back().unwrap();
    let (_, range) = at.rsplit_once(':').unwrap();
    let (start, end) = range.split_once('-').unwrap();
    let (start, end) = (
        start.parse::<usize>().unwrap(),
        end.parse::<usize>().unwrap(),
    );
    // Header row plus exactly the source lines the range names.
    assert_eq!(
        rows.len() - 1,
        end - start + 1,
        "row count vs range:\n{:?}",
        rows
    );
}

#[test]
fn show_sig_stops_before_the_body() {
    let out = ur()
        .args([
            "--root",
            FIXTURE,
            "show",
            "Document::new",
            "--part",
            "sig",
            "--no-doc",
        ])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("pub fn new(name: String) -> Self"), "{}", s);
    assert!(!s.contains("transform: [0.0; 4]"), "body leaked in:\n{}", s);
}

#[test]
fn show_span_prints_the_range_and_no_source() {
    let out = ur()
        .args(["--root", FIXTURE, "show", "Document::new", "--part", "span"])
        .output()
        .unwrap();
    assert_eq!(rows_of(&out.stdout).len(), 1);
    assert_tsv_cols(&out.stdout, 4);
}

#[test]
fn show_finds_an_indented_method_that_a_caret_anchor_would_miss() {
    // `^pub fn` never matches a method inside an `impl` block. This is the
    // whole reason the grep idiom needs a per-file guess at indent width.
    ur().args(["--root", FIXTURE, "show", "render_row"])
        .assert()
        .success();
    ur().args(["--root", FIXTURE, "show", "Document::touch"])
        .assert()
        .success()
        .stdout(contains("self.transform[0] += 1.0;"));
}

#[test]
fn show_lists_rather_than_concatenating_when_a_name_is_ambiguous() {
    // `render` is a trait fn and its impl. Printing both bodies under one
    // header is the unreadable output this command exists to replace.
    let out = ur()
        .args(["--root", FIXTURE, "show", "render"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_tsv_cols(&out.stdout, 4);
    assert!(rows_of(&out.stdout).len() > 1);
    assert!(String::from_utf8_lossy(&out.stdout).contains("names"));
}

#[test]
fn an_ambiguity_listing_reports_each_items_real_extent() {
    // The crossed case that was missing: `--part sig` on an *ambiguous* name.
    // The listing prints no source, so its span is a fact about the item — but
    // it was taking the `--part` range, collapsing every non-fn row to its
    // declaration line. On one real tree a 351-line `impl PathData` was
    // catalogued as `51-51`, and the reader needed a second command to find out.
    let full = ur_stdout(&[
        "--root", FIXTURE, "show", "Document", "--kind", "impl", "--part", "span",
    ]);
    let sig = ur_stdout(&[
        "--root", FIXTURE, "show", "Document", "--kind", "impl", "--part", "sig",
    ]);
    let spans = |o: &[u8]| -> Vec<String> {
        rows_of(o)
            .iter()
            .map(|l| l.split('\t').next_back().unwrap().to_string())
            .collect()
    };
    assert!(rows_of(&full).len() > 1, "expected an ambiguous name");
    assert_eq!(
        spans(&full),
        spans(&sig),
        "--part changed the catalogue's spans"
    );
}

#[test]
fn a_listed_impl_block_is_not_reported_as_one_line() {
    // The concrete shape of the bug: an impl block's `sig_end` is its
    // declaration line, so under `--part sig` it collapsed to `N-N`.
    // `--kind impl`: `Document` alone now resolves to the struct, and its three
    // impl blocks are what still make a listing.
    let out = ur_stdout(&[
        "--root", FIXTURE, "show", "Document", "--kind", "impl", "--part", "sig",
    ]);
    let impl_row = rows_of(&out)
        .into_iter()
        .find(|l| l.starts_with("impl\t"))
        .expect("fixture should have an `impl Document`");
    let at = impl_row.split('\t').next_back().unwrap();
    let (_, range) = at.rsplit_once(':').unwrap();
    let (s, e) = range.split_once('-').unwrap();
    let (s, e) = (s.parse::<usize>().unwrap(), e.parse::<usize>().unwrap());
    assert!(
        e > s,
        "impl block catalogued as {} line(s): {}",
        e - s + 1,
        at
    );
}

#[test]
fn sig_of_a_struct_is_its_fields_and_not_an_unclosed_brace() {
    // `--part sig` treated every non-fn as "a fn whose signature is its first
    // line", so a struct answered with `pub struct Document {` and stopped —
    // an unclosed brace, no fields, and a header row claiming a range that
    // ended four lines short of the item. Wrong in the direction that costs
    // most: it reads as an answer. Three consecutive `--part sig` calls on
    // structs in one real session were each followed by a `sed -n 'A,Bp'`.
    let out = ur_stdout(&[
        "--root", FIXTURE, "show", "Document", "--kind", "struct", "--part", "sig",
    ]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("pub struct Document {"), "{}", s);
    assert!(
        s.contains("pub transform: [f32; 4]"),
        "fields missing:\n{}",
        s
    );
    assert!(
        s.contains("children: Vec<Document>"),
        "fields missing:\n{}",
        s
    );
    assert!(
        s.lines().any(|l| l.trim_end() == "}"),
        "left the brace open:\n{}",
        s
    );
}

#[test]
fn sig_of_a_data_item_reports_the_same_span_as_the_item() {
    // The header row is a promise about the bytes below it. When `sig` stopped
    // at the declaration line the promise was still made — `681-682` for an
    // item running to 710 — and an AST tool saying that is worse than a grep
    // saying nothing.
    for kind in ["struct", "enum"] {
        let name = if kind == "struct" {
            "Document"
        } else {
            "Token"
        };
        let at = |part: &str| -> String {
            let out = ur_stdout(&[
                "--root", FIXTURE, "show", name, "--kind", kind, "--part", part,
            ]);
            rows_of(&out)[0]
                .split('\t')
                .next_back()
                .unwrap()
                .to_string()
        };
        assert_eq!(at("sig"), at("span"), "`{}` sig span != item span", name);
    }
}

#[test]
fn sig_of_an_enum_is_its_variants() {
    let out = ur_stdout(&[
        "--root", FIXTURE, "show", "Token", "--kind", "enum", "--part", "sig",
    ]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("pub enum Token {"), "{}", s);
    assert!(
        s.lines().filter(|l| l.starts_with("    ")).count() >= 2,
        "no variants under the header:\n{}",
        s
    );
}

#[test]
fn sig_of_a_container_says_which_command_lists_its_members() {
    // An `impl` is the one kind where the whole item is the wrong answer and
    // the header line answers nothing either. The range stays honest and the
    // note carries the way out, because the observed escape was
    // `impls | grep -A30 "impl Foo"` — thirty rows that sort after `Foo`.
    let out = ur()
        .args([
            "--root", FIXTURE, "show", "Document", "--kind", "impl", "--part", "sig", "--all",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("impl Document {"),
        "{:?}",
        out
    );
    let err = String::from_utf8_lossy(&out.stdout);
    assert!(
        err.contains("outline "),
        "no route to the members:\n{}",
        err
    );
    assert!(err.contains("impls --of Document"), "{}", err);
}

#[test]
fn sig_of_a_fn_still_stops_at_the_return_type() {
    // The fix must not turn `sig` into `full` for the one kind it was right
    // about — that would delete the flag's whole reason to exist.
    let out = ur_stdout(&["--root", FIXTURE, "show", "Document::new", "--part", "sig"]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("pub fn new(name: String) -> Self"), "{}", s);
    assert!(!s.contains("transform: [0.0; 4]"), "body leaked in:\n{}", s);
}

#[test]
fn show_bounds_its_own_output_and_names_the_flag_that_lifts_it() {
    // The command's own pitch is that it knows where an item ends — but
    // unbounded output is what makes a caller write `| head -N` to protect
    // itself, and *that* cut lands mid-expression in silence. Across one
    // measured session 17 of 20 invocations were piped and 5 were cut, twice
    // sending the reader back to `sed -n 'A,Bp'` for the rest of a body this
    // command had already located exactly. A bound the tool owns can say so.
    let dir = scratch("show-budget");
    let body: String = (0..400)
        .map(|i| format!("    let _x{} = {};\n", i, i))
        .collect();
    std::fs::write(
        dir.join("src/lib.rs"),
        format!("pub fn big() {{\n{}}}\n", body),
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let out = ur_stdout(&["--root", root, "show", "big"]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("more line(s) to"), "no cut announced:\n{}", s);
    assert!(s.contains("--max-lines 0"), "the lift is unnamed:\n{}", s);
    // And it is on stdout, so it survives the redirect that surrounds it.
    assert!(
        !String::from_utf8_lossy(
            &ur()
                .args(["--root", root, "show", "big"])
                .output()
                .unwrap()
                .stderr
        )
        .contains("more line(s)"),
        "the cut belongs with the rows"
    );

    // `--max-lines 0` is the explicit "all of it".
    let full = ur_stdout(&["--root", root, "show", "big", "--max-lines", "0"]);
    let f = String::from_utf8_lossy(&full);
    assert!(
        f.contains("let _x399"),
        "the lift did not lift:\n{}",
        &f[f.len() - 200..]
    );
    assert!(!f.contains("more line(s) to"), "cut anyway");
}

#[test]
fn show_of_an_ordinary_item_is_not_cut() {
    // The bound is a backstop for god-functions, not a default that truncates
    // normal reading. Every item in this tree's own `show` module is well
    // inside it.
    let out = ur_stdout(&["--root", FIXTURE, "show", "Document::new"]);
    assert!(
        !String::from_utf8_lossy(&out).contains("more line(s) to"),
        "a short item was cut"
    );
}

#[test]
fn a_name_that_exists_only_in_the_excluded_scope_says_so_instead_of_guessing() {
    // The old order asked "is it out of scope?" only when *nothing* was close,
    // so the better the fuzzy match the more confidently wrong the answer got.
    // `show rows_of` on this tree offered `Row`, `Out::row`, `Out::row_note`
    // and `group_of` — four production near-misses — while `rows_of` sat in
    // `tests/cli.rs`, unmentioned, because the run had not scanned it. A reader
    // concludes their name is wrong when their scope is.
    let dir = scratch("excluded-scope-name");
    std::fs::create_dir_all(dir.join("tests")).unwrap();
    // A near-miss in production, so the suggester has something to offer.
    std::fs::write(dir.join("src/lib.rs"), "pub fn row_of() {}\n").unwrap();
    std::fs::write(
        dir.join("tests/it.rs"),
        "fn rows_of() {}\n#[test]\nfn t() { rows_of() }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let out = ur_output_allow_2(&["--root", root, "show", "rows_of"]);
    assert!(
        out.contains("`--scope` excluded") && out.contains("tests/it.rs"),
        "did not name where it actually is:\n{}",
        out
    );
    assert!(
        !out.contains("Did you mean"),
        "guessed instead of answering:\n{}",
        out
    );
    // A real typo still gets the near names — the new branch must not eat them.
    let typo = ur_output_allow_2(&["--root", root, "show", "roww_ofx"]);
    assert!(
        typo.contains("Did you mean"),
        "lost the suggester:\n{}",
        typo
    );
    // And under the wider scope it just resolves.
    ur().args(["--root", root, "--scope", "all", "show", "rows_of"])
        .assert()
        .success();
}

#[test]
fn show_of_a_struct_names_the_commands_that_answer_the_next_question() {
    // Observed: a session ran `show measure::Opened`, echoed "=== field uses
    // ===", and then wrote `grep -rn "\.cost\b|cost:"` — whose top hit was a
    // doc comment. It labelled the step with the command's own name and did
    // not use it.
    let out = ur()
        .args(["--root", FIXTURE, "show", "Document", "--kind", "struct"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stdout);
    assert!(err.contains("fields "), "no route to the fields:\n{}", err);
    assert!(err.contains("field-uses "), "{}", err);
    // A fn has no fields to ask about.
    let fun = ur()
        .args(["--root", FIXTURE, "show", "Document::new"])
        .output()
        .unwrap();
    assert!(
        !all_output(&fun).contains("field-uses"),
        "nagged about fields on a fn"
    );
}

#[test]
fn show_kind_disambiguates() {
    ur().args(["--root", FIXTURE, "show", "render", "--kind", "trait-fn"])
        .assert()
        .success()
        .stdout(contains("trait-fn"));
}

#[test]
fn show_says_which_kinds_exist_when_kind_filters_everything_out() {
    ur().args(["--root", FIXTURE, "show", "Document", "--kind", "enum"])
        .assert()
        .failure()
        .code(2)
        .stdout(contains("exists but not as an `enum`"))
        .stdout(contains("struct"));
}

#[test]
fn show_suggests_near_names_instead_of_printing_nothing() {
    // The expensive failure: a half-remembered name returns an empty result,
    // which is indistinguishable from "no such concept here".
    ur().args(["--root", FIXTURE, "show", "Document::nwe"])
        .assert()
        .failure()
        .code(2)
        .stdout(contains("Did you mean"))
        .stdout(contains("new"));
}

#[test]
fn a_type_qualified_miss_suggests_that_type_s_own_members() {
    // The near-name list ranks on the last segment and tie-breaks on shared
    // *module* prefix, which a method never shares with its own type — so the
    // type half of `Type::method` was thrown away. A session asking for
    // `FrameSelectionCtx::compute` (a stale doc comment's name; the real one
    // was `refresh`) got six suggestions from six unrelated types, read the
    // list as "not here", and grepped the file.
    //
    // `compute` is close to nothing on `Document`, which is the point: being a
    // member of the named type is the evidence, not the spelling.
    let out = ur()
        .args(["--root", FIXTURE, "show", "Document::compute"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{}", s);
    assert!(s.contains("`Document` is a struct"), "{}", s);
    for member in [
        "Document::render",
        "Document::new",
        "Document::classify_token",
    ] {
        assert!(s.contains(member), "expected {} in:\n{}", member, s);
    }
}

#[test]
fn a_type_qualified_miss_does_not_credit_a_same_named_type_elsewhere() {
    // Two `Scope` enums live in this crate. Matching members on the bare owner
    // name credited `parse::Scope` with `suppress::Scope::as_str` — the same
    // class of wrong answer the suggestion list exists to prevent. The spelled
    // qualifier picks its own type, and the bare one says it had to choose.
    let out = ur()
        .args(["show", "suppress::Scope::nope"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{}", s);
    assert!(s.contains("src/suppress.rs"), "{}", s);
    assert!(
        !s.contains("src/parse.rs"),
        "picked the wrong Scope:\n{}",
        s
    );

    let out = ur().args(["show", "Scope::nope"]).output().unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("types in this tree are named `Scope`"), "{}", s);
}

#[test]
fn an_enum_qualifier_says_where_its_variants_are() {
    // A variant is not an item and is not indexed, so an enum qualifier's
    // suggestions are its methods — and `Token` has none. Without this line
    // the answer is "no member of any kind", which is true and useless to a
    // reader who wanted a variant.
    ur().args(["--root", FIXTURE, "show", "Token::Nope"])
        .assert()
        .failure()
        .code(2)
        .stdout(contains("`Token` is an enum"))
        .stdout(contains("variants Token"));
}

#[test]
fn an_unresolved_name_says_what_its_exit_2_means() {
    // 2 is also the code for a broken run, and in a shell line of several
    // invocations the last one's status becomes the whole command's. One
    // session's only `unruster` call was reported as failed with the near-name
    // list sitting unread above it, and the reader moved on to `grep`.
    ur().args(["--root", FIXTURE, "show", "zzzqqqwwwyyy"])
        .assert()
        .failure()
        .code(2)
        .stdout(contains("exits 2 because the target did not resolve"))
        .stdout(contains("the scan itself succeeded"));

    // Every path that ends in a `TargetNotFound` gets it, not only the ones
    // routed through `unknown_target` — `callers` and `outline` build theirs
    // directly, and `callers` is where the cost was paid.
    ur().args(["--root", FIXTURE, "callers", "zzzqqqwwwyyy"])
        .assert()
        .failure()
        .code(2)
        .stdout(contains("exits 2 because the target did not resolve"));
    ur().args(["--root", FIXTURE, "outline", "zzzqqqwwwyyy.rs"])
        .assert()
        .failure()
        .code(2)
        .stdout(contains("exits 2 because the target did not resolve"));
}

#[test]
fn show_unknown_name_with_nothing_close_says_so_plainly() {
    ur().args(["--root", FIXTURE, "show", "zzzqqqwwwyyy"])
        .assert()
        .failure()
        .code(2)
        .stdout(contains("nothing close to it"));
}

#[test]
fn show_json_carries_the_source_as_a_list_and_an_end_line() {
    let out = ur()
        .args(["--root", FIXTURE, "--json", "show", "Document::new"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("\"end_line\""), "{}", s);
    assert!(s.contains("\"source\""), "{}", s);
    // `line` still holds the start, so a consumer written against `Site`
    // keeps working.
    assert!(s.contains("\"line\""), "{}", s);
}

/// A throwaway workspace: two crates, each defining an enum of the given name
/// with different variants, each matched exhaustively over its own.
fn collide_workspace(dir: &str, enum_name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(dir);
    std::fs::remove_dir_all(&root).ok();
    for (krate, variants) in [
        ("core_c", vec!["Buy", "Sell"]),
        ("ex_c", vec!["Long", "Short", "Flat"]),
    ] {
        let src = root.join(krate).join("src");
        std::fs::create_dir_all(&src).unwrap();
        let arms: String = variants
            .iter()
            .map(|v| {
                format!(
                    "        {}::{} => \"{}\",\n",
                    enum_name,
                    v,
                    v.to_lowercase()
                )
            })
            .collect();
        std::fs::write(
            src.join("lib.rs"),
            format!(
                "pub enum {e} {{ {vs} }}\n\npub fn label_{k}(s: &{e}) -> &'static str {{\n    match s {{\n{arms}    }}\n}}\n",
                e = enum_name,
                vs = variants.join(", "),
                k = krate,
                arms = arms
            ),
        )
        .unwrap();
    }
    root
}

#[test]
fn same_named_enums_in_two_crates_are_not_merged_into_one() {
    // Two crates each define `enum Kindx`. Both matches are exhaustive over
    // their own type — the compiler would reject them otherwise. Scoring
    // against the *union* reported both as partial dispatch and listed the
    // other enum's variants as "missing", in a gating check. On one real
    // workspace this fired for seven enum names and the reader's only recourse
    // was to write the seven names down somewhere.
    let root = collide_workspace("unruster_collide_pm", "Kindx");
    let out = ur_stdout(&[
        "--root",
        root.to_str().unwrap(),
        "parallel-matches",
        "Kindx",
        "--show-missing",
    ]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("Buy,Sell"), "expected both groups:\n{}", s);
    assert!(
        s.contains("Flat,Long,Short"),
        "expected both groups:\n{}",
        s
    );
    for bogus in [
        "missing: Long",
        "missing: Buy",
        "missing: Flat",
        "missing: Sell",
    ] {
        assert!(!s.contains(bogus), "fabricated {:?} in:\n{}", bogus, s);
    }
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn an_exhaustive_match_is_never_reported_as_partial_dispatch() {
    // The gating shape: `--hide-exhaustive` is what `audit` runs, so a match
    // the compiler already guarantees must produce no row at all.
    let root = collide_workspace("unruster_collide_hide", "Kindy");
    let out = ur_stdout(&[
        "--root",
        root.to_str().unwrap(),
        "parallel-matches",
        "Kindy",
        "--hide-exhaustive",
    ]);
    assert!(
        rows_of(&out).is_empty(),
        "exhaustive matches reported as partial:\n{}",
        String::from_utf8_lossy(&out)
    );
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn same_named_enums_do_not_produce_divergence_pairs() {
    // Two `Kind`s whose variant sets overlap but differ. Under the union both
    // exhaustive matches look partial (2 of 3), they share `A` so they clear
    // the "not a disagreement" guard, and they are same-named fns in one file
    // so kinship fires — yielding a pair that accuses `beta::handle` of
    // forgetting `B`, a variant `beta::Kind` does not have.
    let root = std::env::temp_dir().join("unruster_collide_div");
    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("lib.rs"),
        r#"
pub mod alpha {
    pub enum Kind { A, B }
    pub fn handle(k: &Kind) -> u8 {
        match k { Kind::A => 1, Kind::B => 2 }
    }
}
pub mod beta {
    pub enum Kind { A, C }
    pub fn handle(k: &Kind) -> u8 {
        match k { Kind::A => 1, Kind::C => 3 }
    }
}
"#,
    )
    .unwrap();
    let out = ur_stdout_allow_findings(&[
        "--root",
        root.to_str().unwrap(),
        "divergence",
        "Kind",
        "--min-score",
        "0",
    ]);
    assert!(
        rows_of(&out).is_empty(),
        "false divergence pair across two same-named enums:\n{}",
        String::from_utf8_lossy(&out)
    );
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn a_workspace_crates_module_path_has_no_src_segment() {
    // `core/src/lib.rs` is `core::label`, not `core::src::label` — Rust has no
    // such segment, and every qualified path in a workspace carried it.
    let root = collide_workspace("unruster_srcseg", "Kindw");
    let out = ur_stdout(&[
        "--root",
        root.to_str().unwrap(),
        "inventory",
        "--kind",
        "fn",
    ]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("core_c::label_core_c"), "{}", s);
    assert!(!s.contains("::src::"), "src segment still present:\n{}", s);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn a_single_crate_scan_still_drops_its_leading_src() {
    let out = ur_stdout(&["--root", FIXTURE, "inventory", "--kind", "fn"]);
    let s = String::from_utf8_lossy(&out);
    assert!(!s.contains("::src::"), "{}", s);
}

#[test]
fn a_note_survives_the_stderr_redirect_a_reader_writes() {
    // In one seven-hour session 61 of 76 invocations carried `2>/dev/null`.
    // Each note below changes what the reader should do next, and each was
    // erased: the ambiguous `show` answered with a header list and no body
    // (the reader fell back to `sed`), `callers` on a common name showed its
    // heuristic rows without the line saying they were locals, and an audit
    // over zero changed files read as clean. A note is written because the
    // rows alone mislead; it has to reach the reader through the redirect.
    let dir = scratch("note-channel");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub fn grow(x: u8) -> u8 { x + 1 }
pub struct Hull;
impl Hull {
    pub fn grow(&self, x: u8) -> u8 { x }
}
pub fn walk() -> u8 {
    let grow = |x: u8| x;
    grow(1)
}
"#,
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    for (args, expect) in [
        (vec!["show", "grow"], "names 2 items"),
        (vec!["callers", "grow"], "*local* binding"),
        (vec!["dead-code"], "tests --mentions"),
    ] {
        let mut full = vec!["--root", root];
        full.extend(args.iter());
        let out = ur().args(&full).output().unwrap();
        let so = String::from_utf8_lossy(&out.stdout);
        let se = String::from_utf8_lossy(&out.stderr);
        assert!(
            so.contains(expect),
            "{:?}: note not on stdout:\n{so}\n--- stderr:\n{se}",
            args
        );
        assert!(
            !se.contains(expect),
            "{:?}: note duplicated on stderr:\n{se}",
            args
        );
    }
    // `--summary` has no rows on stdout for a note to sit beside; it rejoins
    // the summary on stderr and stdout stays silent.
    let out = ur()
        .args(["--root", root, "callers", "grow", "--summary"])
        .output()
        .unwrap();
    assert!(
        out.stdout.is_empty(),
        "stdout under --summary:\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("*local* binding"),
        "note lost under --summary:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn show_of_a_qualified_name_says_how_many_siblings_it_passed_over() {
    // `clones` reports a duplicated fn by its qualified path, so the obvious
    // next command is `show <that path>` — which returns one copy and used to
    // say nothing about the rest. That reads as a complete answer.
    ur().args(["--root", FIXTURE, "show", "Document::render"])
        .assert()
        .success()
        .stdout(contains("also named `render`"))
        .stdout(contains("--all"));
}

#[test]
fn show_of_a_bare_name_does_not_nag_about_siblings() {
    // A bare-name query already listed them; repeating the count is noise.
    let out = ur()
        .args(["--root", FIXTURE, "show", "render"])
        .output()
        .unwrap();
    let e = String::from_utf8_lossy(&out.stderr);
    assert!(!e.contains("also named"), "{}", e);
}

#[test]
fn navigation_commands_do_not_print_the_macro_blind_spot_note() {
    // An unparseable `json!` changes neither where a fn starts nor where it
    // ends, so the warning answers a question `show`/`outline` never asked.
    for args in [
        vec!["--root", FIXTURE, "show", "Document::new", "--part", "span"],
        vec!["--root", FIXTURE, "outline", "src/main.rs"],
    ] {
        let out = ur().args(&args).output().unwrap();
        let e = String::from_utf8_lossy(&out.stderr);
        assert!(!e.contains("blind spots"), "{:?} printed it:\n{}", args, e);
    }
}

#[test]
fn an_analysis_command_still_reports_blind_spots() {
    let out = ur()
        .args(["--root", FIXTURE, "inventory"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("blind spots"),
        "the note must survive where it is load-bearing"
    );
}

#[test]
fn show_resolves_several_names_in_one_pass() {
    let out = ur_stdout(&[
        "--root",
        FIXTURE,
        "show",
        "--part",
        "span",
        "Document::new",
        "Document::touch",
        "render_row",
    ]);
    let rows = rows_of(&out);
    assert_eq!(rows.len(), 3, "{:?}", rows);
    assert_tsv_cols(&out, 4);
}

#[test]
fn a_batch_survives_one_unresolvable_name() {
    // One bad name must not cost the other 114 lookups the batch existed to
    // save. Exit stays 0 because the run did answer.
    let out = ur()
        .args([
            "--root",
            FIXTURE,
            "show",
            "--part",
            "span",
            "Document::new",
            "zzzznosuchname",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    // One TSV row for the name that resolved, plus the explanation for the one
    // that did not — which is on stdout on purpose, so `2>/dev/null` cannot
    // erase it. Non-row lines are prefixed like `--context` snippets are.
    let s = String::from_utf8_lossy(&out.stdout);
    let data: Vec<&str> = s.lines().filter(|l| l.contains('\t')).collect();
    assert_eq!(data.len(), 1, "{}", s);
    assert!(s.contains("no item named `zzzznosuchname`"), "{}", s);
    assert!(String::from_utf8_lossy(&out.stderr).contains("1 unresolved"));
}

#[test]
fn a_batch_where_nothing_resolves_is_still_exit_2() {
    ur().args(["--root", FIXTURE, "show", "zzzznosuchname", "qqqnosuchname"])
        .assert()
        .failure()
        .code(2);
}

#[test]
fn max_lines_bounds_a_long_body_and_says_it_did() {
    // `show … | head -40` cuts mid-body in silence. A cut the tool makes can
    // name what it dropped.
    let out = ur_stdout(&[
        "--root",
        FIXTURE,
        "show",
        "Document::new",
        "--max-lines",
        "2",
    ]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains("more line(s) to"),
        "no truncation notice:\n{}",
        s
    );
    assert!(
        !s.contains("children: vec![]"),
        "did not actually bound:\n{}",
        s
    );
}

#[test]
fn max_lines_is_a_no_op_when_the_body_is_shorter() {
    let bounded = ur_stdout(&[
        "--root",
        FIXTURE,
        "show",
        "Document::touch",
        "--max-lines",
        "500",
    ]);
    let plain = ur_stdout(&["--root", FIXTURE, "show", "Document::touch"]);
    assert_eq!(bounded, plain);
    assert!(!String::from_utf8_lossy(&bounded).contains("more line(s)"));
}

#[test]
fn max_lines_reports_the_drop_count_in_json() {
    let out = ur_stdout(&[
        "--root",
        FIXTURE,
        "--json",
        "show",
        "Document::new",
        "--max-lines",
        "2",
    ]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("\"truncated\""), "{}", s);
}

#[test]
fn show_summary_mode() {
    assert_summary_silent_stdout(&["--root", FIXTURE, "--summary", "show", "Document::new"]);
}

// ─── outline ───────────────────────────────────────────────────────────────

#[test]
fn outline_lists_a_files_items_with_end_lines() {
    let out = ur()
        .args(["--root", FIXTURE, "outline", "src/main.rs"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_tsv_cols(&out.stdout, 5);
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("Document"), "{}", s);
    assert!(s.contains("Token"), "{}", s);
    // Private items too — the `^pub fn` anchor cannot see these.
    assert!(s.contains("inner"), "{}", s);
    // The end line, on every row and without `--spans`. What this test is
    // named for went unasserted while the `at` cell was a bare `file:line`,
    // and both the command's own help ("every item with `file:start-end`")
    // and its summary line ("`at` is file:decl-end") described the span all
    // along. A reader with only start lines reconstructs each range from the
    // next item's start and overshoots by whatever sits between them.
    for row in rows_of(&out.stdout) {
        let at = row.split('\t').nth(4).expect("an `at` cell");
        let (_, span) = at.rsplit_once(':').expect("file:span");
        let (start, end) = span.split_once('-').unwrap_or_else(|| {
            panic!("`{at}` carries no end line — outline spans are unconditional")
        });
        let (start, end): (usize, usize) = (start.parse().unwrap(), end.parse().unwrap());
        assert!(end >= start, "{at}: end before start");
    }
    // `--spans` is the same request, so it changes nothing here.
    let spanned = ur_stdout(&["--root", FIXTURE, "outline", "src/main.rs", "--spans"]);
    assert_eq!(
        rows_of(&out.stdout),
        rows_of(&spanned),
        "`--spans` must be a no-op on outline"
    );
}

#[test]
fn outline_resolves_a_trailing_path_fragment() {
    ur().args(["--root", FIXTURE, "outline", "main.rs"])
        .assert()
        .success()
        .stdout(contains("Document"));
}

#[test]
fn outline_matches_whole_path_components_only() {
    // `ain.rs` is a substring of `main.rs` but not a component of it, and a
    // command that silently resolved it would be answering about a file the
    // caller did not name.
    ur().args(["--root", FIXTURE, "outline", "ain.rs"])
        .assert()
        .failure()
        .code(2);
}

#[test]
fn outline_indents_impl_members_under_their_block() {
    let out = ur()
        .args(["--root", FIXTURE, "outline", "src/main.rs"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.lines().any(|l| l.contains("\t  new")),
        "expected an indented impl member:\n{}",
        s
    );
}

#[test]
fn outline_flat_drops_the_indent() {
    let out = ur()
        .args(["--root", FIXTURE, "outline", "src/main.rs", "--flat"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(!s.contains("\t  "), "expected no indent:\n{}", s);
}

#[test]
fn outline_docs_column_carries_the_doc_first_line() {
    ur().args(["--root", FIXTURE, "outline", "src/main.rs", "--docs"])
        .assert()
        .success()
        .stdout(contains("Top-level variant constant"));
}

#[test]
fn outline_pub_only_narrows_to_the_files_surface() {
    let out = ur()
        .args(["--root", FIXTURE, "outline", "src/main.rs", "--pub-only"])
        .output()
        .unwrap();
    for line in rows_of(&out.stdout) {
        assert_eq!(line.split('\t').nth(1), Some("pub"), "{}", line);
    }
}

#[test]
fn outline_of_an_unscanned_file_says_why_rather_than_listing_nothing() {
    ur().args(["--root", FIXTURE, "outline", "tests/dummy.rs"])
        .assert()
        .failure()
        .code(2)
        .stdout(contains("--scope all"));
}

#[test]
fn outline_of_a_nonexistent_file_says_that_instead() {
    ur().args(["--root", FIXTURE, "outline", "src/no_such_file.rs"])
        .assert()
        .failure()
        .code(2)
        .stdout(contains("no such path exists"));
}

#[test]
fn outline_takes_several_files_in_one_call() {
    // The call a session wrote and clap rejected with `unexpected argument`.
    let out = ur()
        .args([
            "--root",
            FIXTURE,
            "outline",
            "src/main.rs",
            "src/homonyms.rs",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rows = rows_of(&out.stdout);
    assert!(rows.iter().any(|r| r.contains("src/main.rs:")), "{rows:?}");
    assert!(
        rows.iter().any(|r| r.contains("src/homonyms.rs:")),
        "{rows:?}"
    );
}

#[test]
fn outline_of_a_directory_takes_every_file_under_it() {
    let out = ur_stdout(&["--root", FIXTURE, "outline", "src"]);
    let rows = rows_of(&out);
    let mut files: Vec<&str> = rows
        .iter()
        .filter_map(|r| r.rsplit('\t').next()?.split(':').next())
        .collect();
    files.sort_unstable();
    files.dedup();
    assert!(files.len() > 2, "expected several files, got {files:?}");
    assert!(files.iter().all(|f| f.contains("sample/src/")), "{files:?}");
}

#[test]
fn outline_lists_an_item_once_when_two_paths_name_its_file() {
    let once = rows_of(&ur_stdout(&["--root", FIXTURE, "outline", "src/main.rs"]));
    let twice = rows_of(&ur_stdout(&[
        "--root",
        FIXTURE,
        "outline",
        "main.rs",
        "src/main.rs",
    ]));
    assert_eq!(once, twice);
}

#[test]
fn outline_skips_a_path_that_misses_and_still_outlines_the_rest() {
    let out = ur()
        .args([
            "--root",
            FIXTURE,
            "outline",
            "src/main.rs",
            "src/no_such_file.rs",
        ])
        .output()
        .unwrap();
    // One typo must not cost the other files: exit 0, the miss explained.
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("no file matching `src/no_such_file.rs`"),
        "{stdout}"
    );
    assert!(rows_of(&out.stdout)
        .iter()
        .any(|r| r.contains("src/main.rs:")));
    assert!(String::from_utf8_lossy(&out.stderr).contains("1 path(s) unresolved"));
}

#[test]
fn outline_exits_2_when_every_path_misses() {
    ur().args(["--root", FIXTURE, "outline", "nope.rs", "zz.rs"])
        .assert()
        .failure()
        .code(2)
        .stdout(contains("`nope.rs`"))
        .stdout(contains("`zz.rs`"));
}

/// `--name` takes several patterns — `a|b`, or the flag repeated — and names
/// the ones that matched nothing. One session wanted eight names out of an
/// outline, could give the flag one, and piped to `grep -iE` instead.
#[test]
fn name_filter_takes_several_patterns() {
    let names = |args: &[&str]| -> Vec<String> {
        rows_of(&ur_stdout(args))
            .iter()
            .map(|r| r.split('\t').nth(3).unwrap_or("").trim().to_string())
            .collect()
    };
    let alt = names(&[
        "--root",
        FIXTURE,
        "outline",
        "src/main.rs",
        "--name",
        "Document|transitions",
    ]);
    assert!(alt.iter().any(|n| n == "Document"), "{alt:?}");
    assert!(alt.iter().any(|n| n == "transitions"), "{alt:?}");
    let rep = names(&[
        "--root",
        FIXTURE,
        "outline",
        "src/main.rs",
        "--name",
        "Document",
        "--name",
        "transitions",
    ]);
    assert_eq!(alt, rep, "`a|b` and a repeated flag are one filter");
    // `inventory` shares the flag and the matcher.
    let inv = ur_stdout(&[
        "--root",
        FIXTURE,
        "inventory",
        "--name",
        "Document|transitions",
    ]);
    let inv = String::from_utf8_lossy(&inv);
    assert!(
        inv.contains("\tDocument\t") && inv.contains("\ttransitions\t"),
        "{inv}"
    );
}

#[test]
fn name_filter_names_the_pattern_that_matched_nothing() {
    // One typo among several is invisible in a non-empty listing.
    let out = ur()
        .args([
            "--root",
            FIXTURE,
            "outline",
            "src/main.rs",
            "--name",
            "Document|nopezz",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("1 of 2 `--name` pattern(s) matched nothing: `nopezz`"),
        "{s}"
    );
    // A stray `|` is not a pattern the reader wrote.
    let out = ur()
        .args([
            "--root",
            FIXTURE,
            "outline",
            "src/main.rs",
            "--name",
            "Document|",
        ])
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&out.stdout).contains("matched nothing"));
}

#[test]
fn outline_summary_mode() {
    assert_summary_silent_stdout(&["--root", FIXTURE, "--summary", "outline", "src/main.rs"]);
}

// ─── callers / callees ─────────────────────────────────────────────────────

#[test]
fn callers_bare_name_matches_methods_and_macros() {
    ur().args(["--root", FIXTURE, "callers", "println"])
        .assert()
        .success()
        .stdout(contains("println!"));
}

#[test]
fn callers_qualified() {
    ur().args(["--root", FIXTURE, "callers", "Document::new"])
        .assert()
        .success()
        .stdout(contains("Document::new"));
}

#[test]
fn callers_macro_only_with_bang() {
    ur().args(["--root", FIXTURE, "callers", "println!"])
        .assert()
        .success()
        .stdout(contains("println!"));
}

#[test]
fn callers_on_a_const_says_the_zero_is_not_an_answer_about_use() {
    // The worst zero the tool can print, because it is the one a reader acts
    // on. `query_known` returns true for any indexed name, so a const took the
    // quiet path: `(0 call site(s) …)`, exit 0, no note — which in a
    // visibility-narrowing pass reads as "nothing uses this".
    //
    // One session ran `callers` over eight names during a `pub` ->
    // `pub(crate)` sweep. Six were consts and types, all six answered zero,
    // all six were in use, and the reader finished the job with `grep` and a
    // recompile-per-item loop.
    let out = ur()
        .args(["--root", FIXTURE, "callers", "SAMPLE_TOKEN"])
        .output()
        .unwrap();
    let s = all_output(&out);
    assert!(out.status.success(), "a real zero is still exit 0:\n{}", s);
    assert!(s.contains("is a const, not a fn"), "{}", s);
    assert!(s.contains("says nothing about whether it is used"), "{}", s);
    assert!(s.contains("text search"), "{}", s);
}

#[test]
fn callers_on_a_type_routes_to_type_refs() {
    let out = ur()
        .args(["--root", FIXTURE, "callers", "Document"])
        .output()
        .unwrap();
    let s = all_output(&out);
    assert!(s.contains("is a struct, not a fn"), "{}", s);
    assert!(s.contains("type-refs Document"), "{}", s);
}

#[test]
fn callers_on_a_fn_with_no_call_sites_keeps_its_bare_zero() {
    // The note must not talk over the case it was built to leave alone: a fn
    // nobody calls really does have zero callers, and a paragraph explaining
    // that zero would bury the answer.
    let out = ur()
        .args(["--root", FIXTURE, "callers", "item_allow_dead"])
        .output()
        .unwrap();
    let s = all_output(&out);
    assert!(s.contains("0 call site(s)"), "{}", s);
    assert!(!s.contains("not a fn"), "{}", s);
}

#[test]
fn callers_transitive() {
    ur().args([
        "--root",
        FIXTURE,
        "callers",
        "--transitive",
        "--depth",
        "3",
        "Document::new",
    ])
    .assert()
    .success();
}

#[test]
fn callers_by_file_groups() {
    ur().args([
        "--root",
        FIXTURE,
        "callers",
        "--by",
        "file",
        "Document::new",
    ])
    .assert()
    .success();
}

#[test]
fn callees_lists_calls_inside_fn() {
    ur().args(["--root", FIXTURE, "callees", "main"])
        .assert()
        .success();
}

// ─── callers --among / cohort-callees (sibling-cohort divergence) ──────────

#[test]
fn callers_among_marks_present_and_absent() {
    // `wrap_in_group` / `wrap_in_composite` call `mark_pending`;
    // `wrap_in_transform` (the defect) does not.
    let out = ur_stdout(&[
        "--root",
        FIXTURE,
        "callers",
        "mark_pending",
        "--among",
        "wrap_in_*",
    ]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains("✓\twrap_in_group"),
        "expected ✓ for wrap_in_group:\n{}",
        s
    );
    assert!(
        s.contains("✓\twrap_in_composite"),
        "expected ✓ for wrap_in_composite:\n{}",
        s
    );
    assert!(
        s.contains("✗\twrap_in_transform"),
        "expected ✗ for wrap_in_transform (the divergence):\n{}",
        s
    );
}

#[test]
fn callers_among_unknown_cohort_exits_2() {
    ur().args([
        "--root",
        FIXTURE,
        "callers",
        "mark_pending",
        "--among",
        "no_such_cohort_*",
    ])
    .assert()
    .failure()
    .code(2)
    .stderr(predicates::str::contains(
        "no fn or method matching cohort pattern",
    ));
}

#[test]
fn callers_among_summary_mode() {
    assert_summary_silent_stdout(&[
        "--root",
        FIXTURE,
        "--summary",
        "callers",
        "mark_pending",
        "--among",
        "wrap_in_*",
    ]);
}

#[test]
fn cohort_callees_matrix_flags_divergence() {
    let out = ur_stdout(&["--root", FIXTURE, "cohort-callees", "wrap_in_*"]);
    let s = String::from_utf8_lossy(&out);
    // Header lists the cohort columns.
    assert!(
        s.contains("wrap_in_group"),
        "header should list cohort fns:\n{}",
        s
    );
    // `mark_pending` is called by 2/3 → flagged as divergence.
    let diverge_line = s.lines().find(|l| l.contains("mark_pending")).unwrap_or("");
    assert!(
        diverge_line.contains("divergence"),
        "mark_pending row should be flagged:\n{}",
        s
    );
    // `arena_insert` is unanimous → NOT flagged.
    let unanimous_line = s.lines().find(|l| l.contains("arena_insert")).unwrap_or("");
    assert!(
        !unanimous_line.contains("divergence"),
        "unanimous callee must not be flagged:\n{}",
        s
    );
}

#[test]
fn cohort_callees_unknown_cohort_exits_2() {
    ur().args(["--root", FIXTURE, "cohort-callees", "no_such_cohort_*"])
        .assert()
        .failure()
        .code(2)
        .stderr(predicates::str::contains(
            "no fn or method matching cohort pattern",
        ));
}

#[test]
fn cohort_callees_summary_mode() {
    assert_summary_silent_stdout(&[
        "--root",
        FIXTURE,
        "--summary",
        "cohort-callees",
        "wrap_in_*",
    ]);
}

// ─── co-call (paired-action invariant) ─────────────────────────────────────

#[test]
fn co_call_flags_asymmetric_caller() {
    // `wrap_in_group` / `wrap_in_composite` call both `arena_insert` and
    // `mark_pending`; `wrap_in_transform` (the defect) calls A but not B.
    let out = ur_stdout(&["--root", FIXTURE, "co-call", "arena_insert", "mark_pending"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.lines()
            .any(|l| l.starts_with("A-only") && l.contains("wrap_in_transform")),
        "expected wrap_in_transform flagged as A-only (calls A, not B):\n{}",
        s
    );
    // The canonical both-callers must NOT be listed as suspects.
    assert!(
        !s.contains("wrap_in_group") && !s.contains("wrap_in_composite"),
        "both-callers should not appear as rows:\n{}",
        s
    );
    // Each suspect row carries a `via file:line` pointer.
    assert!(s.contains("via "), "expected a `via` pointer:\n{}", s);
}

#[test]
fn co_call_flags_b_only_direction() {
    // Reverse the pair: now `mark_pending` is A and `arena_insert` is B, so
    // `wrap_in_transform` (calls arena_insert, not mark_pending) is B-only.
    let out = ur_stdout(&["--root", FIXTURE, "co-call", "mark_pending", "arena_insert"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.lines()
            .any(|l| l.starts_with("B-only") && l.contains("wrap_in_transform")),
        "expected wrap_in_transform flagged as B-only (calls B, not A):\n{}",
        s
    );
}

#[test]
fn co_call_summary_counts_both_callers() {
    // Summary goes to stderr; with --summary stdout is silent.
    ur().args([
        "--root",
        FIXTURE,
        "--summary",
        "co-call",
        "arena_insert",
        "mark_pending",
    ])
    .assert()
    .success()
    .stdout("")
    .stderr(predicates::str::contains("call both"));
}

#[test]
fn co_call_unknown_symbol_warns_and_exits_2() {
    ur().args([
        "--root",
        FIXTURE,
        "co-call",
        "no_such_fn_xyz",
        "mark_pending",
    ])
    .assert()
    .failure()
    .code(2)
    .stdout(predicates::str::contains("no fn, method, or macro `"));
}

// ─── field / fields ────────────────────────────────────────────────────────

#[test]
fn field_uses_strict_finds_self_writes() {
    ur().args(["--root", FIXTURE, "field-uses", "Document", "transform"])
        .assert()
        .success()
        .stdout(contains("Document::touch"));
}

#[test]
fn field_uses_candidates_includes_unknown_receivers() {
    ur().args([
        "--root",
        FIXTURE,
        "field-uses",
        "Document",
        "transform",
        "--candidates",
    ])
    .assert()
    .success();
}

#[test]
fn field_uses_writes_only_filter() {
    ur().args([
        "--root",
        FIXTURE,
        "field-uses",
        "Document",
        "transform",
        "--kind",
        "write",
    ])
    .assert()
    .success();
}

#[test]
fn field_uses_hint_when_strict_empty_but_candidates_match() {
    // No `impl NoSuchType { self.transform = ... }` exists, but many other
    // `self.transform` accesses do — strict matches 0, candidates would match
    // many. Exercises the hint code in field.rs.
    // The hint used to name `--candidates` and cost the rerun it described;
    // the candidates now print under a note that says what they are.
    let out = ur()
        .args(["--root", FIXTURE, "field-uses", "NoSuchType", "transform"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("strict matched 0") && stdout.contains("candidates"),
        "expected the candidate note on stdout:\n{}",
        stdout
    );
    assert!(
        rows_of(&out.stdout)
            .iter()
            .any(|l| l.contains("transform") || l.contains(".rs:")),
        "expected candidate rows:\n{}",
        stdout
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("unverified candidate(s) listed"),
        "{stderr}"
    );
}

#[test]
fn field_uses_via_receiver_filter() {
    ur().args([
        "--root",
        FIXTURE,
        "field-uses",
        "Document",
        "transform",
        "--candidates",
        "--via-receiver",
        "self",
    ])
    .assert()
    .success();
}

#[test]
fn fields_lists_struct_fields_with_counts() {
    ur().args(["--root", FIXTURE, "fields", "Document"])
        .assert()
        .success()
        .stdout(contains("transform"))
        .stdout(contains("name"));
}

#[test]
fn every_name_taking_command_takes_a_qualified_name() {
    // `show` prints the *qualified* path in its header row, the playbook says
    // targets resolve by last `::` segment, and `impls --of`/`callers` do — but
    // these commands compared the raw string against a bare `ident`, so the name
    // a reader had just copied off `show` matched nothing. `fields index::Defn`
    // answered "(0 field(s))" under a note contradicting itself ("not as a
    // struct with named fields — it is: struct"). A command that says "none"
    // for a copied name teaches the reader it does not work.
    //
    // Fixed once for `fields`/`field-uses`/`variants` and left there. The other
    // six kept the defect for six more releases: one refactoring session asked
    // `enum-coverage scene::Kind` — the enum it had just read with `show`, and
    // one carrying a `/// unruster: sealed` marker put there for this very
    // command — got "0 total variant(s)" under "not as an enum — it is: enum",
    // and went back to hand-typing `grep -rn 'Kind::Circle\|Kind::Ellipse\|…'`
    // for the rest of the refactor. So this covers every command that takes a
    // name, not the three that were broken the first time.
    //
    // Exit 2 is tolerated on purpose: it is what the *broken* form returns, and
    // a regression here should fail on the disagreement rather than on an
    // assertion about somebody's exit code.
    let rows = |args: &[&str]| -> usize {
        let mut full = vec!["--root", FIXTURE];
        full.extend(args);
        let out = ur().args(&full).output().unwrap();
        let code = out.status.code();
        assert!(
            matches!(code, Some(0) | Some(1) | Some(2)),
            "command errored (exit {:?}): {:?}",
            code,
            full
        );
        rows_of(&out.stdout).len()
    };
    // (command, bare target, qualified target, trailing args)
    let cases: [(&str, &str, &str, &[&str]); 9] = [
        ("fields", "Document", "main::Document", &[]),
        ("field-uses", "Document", "main::Document", &["transform"]),
        ("variants", "Token", "main::Token", &[]),
        ("type-refs", "Document", "main::Document", &[]),
        ("takes-mut", "Document", "main::Document", &[]),
        ("enum-coverage", "Token", "main::Token", &[]),
        ("catch-all-arms", "Token", "main::Token", &[]),
        ("parallel-matches", "Token", "main::Token", &[]),
        ("divergence", "Token", "main::Token", &[]),
    ];
    for (cmd, bare, qualified, rest) in cases {
        let with = |target: &str| -> usize {
            let mut args = vec![cmd, target];
            args.extend_from_slice(rest);
            rows(&args)
        };
        let n = with(bare);
        // Non-zero, or the equality below is satisfied by two empty answers.
        assert!(
            n > 0,
            "`{} {}` found nothing on the fixture — this case proves nothing",
            cmd,
            bare
        );
        assert_eq!(
            n,
            with(qualified),
            "`{}` disagreed with itself over a qualified name ({} vs {})",
            cmd,
            bare,
            qualified
        );
    }
}

#[test]
fn fields_exotic_field_types() {
    // Drives ast::type_to_string through Tuple / Array / Ptr / TraitObject /
    // BareFn / Parenthesized / QSelf / leading `::` / Never branches.
    ur().args(["--root", FIXTURE, "fields", "ExoticFields"])
        .assert()
        .success()
        .stdout(contains("tup"))
        .stdout(contains("fn_ptr"));
}

// (Was `type_refs_array_type` — actually called `impls`, redundant with
// `impls_lists_all_blocks`. Removed.)

// ─── variants ──────────────────────────────────────────────────────────────

#[test]
fn variants_lists_defs_and_sites() {
    ur().args(["--root", FIXTURE, "variants", "Token"])
        .assert()
        .success()
        .stdout(contains("Token::Eof"))
        .stdout(contains("Token::Resize"));
}

#[test]
fn variants_bare_matches_bare_paths() {
    ur().args(["--root", FIXTURE, "variants", "Token", "--bare"])
        .assert()
        .success();
}

// ─── impls ─────────────────────────────────────────────────────────────────

#[test]
fn impls_lists_all_blocks() {
    ur().args(["--root", FIXTURE, "impls"])
        .assert()
        .success()
        .stdout(contains("Document"));
}

#[test]
fn impls_filter_by_trait() {
    ur().args(["--root", FIXTURE, "impls", "--trait", "Render"])
        .assert()
        .success()
        .stdout(contains("Render"));
}

#[test]
fn impls_filter_by_self_type() {
    ur().args(["--root", FIXTURE, "impls", "--of", "Document"])
        .assert()
        .success();
}

#[test]
fn an_unfiltered_impls_listing_names_the_commands_that_narrow_it() {
    // The listing is a wall, and the escape people write is
    // `impls | grep -A30 "impl Mask"` — which returns the rows that sort after
    // `Mask`, not its members. Observed verbatim in a real session, followed by
    // `outline src/mask.rs`, which is what actually answered.
    let big = ur().args(["--root", FIXTURE, "impls"]).output().unwrap();
    let err = String::from_utf8_lossy(&big.stdout);
    assert!(
        err.contains("impls --of <Type>"),
        "no route offered:\n{}",
        err
    );
    assert!(err.contains("outline <file>"), "{}", err);
    // A caller who already narrowed does not need telling.
    let narrowed = ur()
        .args(["--root", FIXTURE, "impls", "--of", "Document"])
        .output()
        .unwrap();
    assert!(
        !all_output(&narrowed).contains("unfiltered"),
        "nagged a caller who had already filtered"
    );
}

#[test]
fn impls_header_carries_the_traits_generic_arguments() {
    // The header used to render the trait path without its arguments, so
    // `impl Tag<u32> for Boxx` and `impl Tag<String> for Boxx` both came out as
    // `impl Tag for Boxx` — two rows a reader could only tell apart by going and
    // opening the file, which is the one thing a header exists to prevent.
    let out = ur_stdout(&["--root", FIXTURE, "impls", "--of", "Boxx"]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("impl Tag<u32> for Boxx"), "{}", s);
    assert!(s.contains("impl Tag<String> for Boxx"), "{}", s);
    assert!(
        !s.contains("impl Tag for Boxx"),
        "trait arguments dropped again:\n{}",
        s
    );
}

#[test]
fn every_impl_header_in_the_fixture_is_distinct() {
    // The property, rather than the two examples: no two impl blocks may render
    // to the same string unless they really are two inherent blocks on one type
    // (which the fixture has none of).
    let out = ur_stdout(&["--root", FIXTURE, "inventory", "--kind", "impl"]);
    // Column 3, not 2: `inventory` now carries `loc` between `vis` and `name`,
    // the same five cells `outline` emits.
    let mut headers: Vec<String> = rows_of(&out)
        .iter()
        .map(|l| l.split('\t').nth(3).unwrap().to_string())
        .collect();
    assert!(!headers.is_empty(), "fixture should have impl blocks");
    headers.sort();
    let before = headers.len();
    headers.dedup();
    assert_eq!(
        before,
        headers.len(),
        "duplicate impl headers: {:?}",
        headers
    );
}

#[test]
fn impls_filters_still_take_the_bare_trait_name() {
    // The rendered header gained arguments; the filters did not. `--trait
    // Tag<u32>` is not a thing anyone would type, and requiring it would make
    // the common query unspellable.
    let out = ur_stdout(&["--root", FIXTURE, "impls", "--trait", "Tag"]);
    assert_eq!(rows_of(&out).len(), 2, "{}", String::from_utf8_lossy(&out));
}

#[test]
fn nested_and_elided_generics_render_without_panicking() {
    // `type_to_string` elides only what cannot distinguish two types (a
    // computed const generic, a variant syn added since). Whatever it writes,
    // it must never panic and never render empty — an impl header is a
    // `qpath`, and an empty one names nothing.
    let out = ur_stdout(&["--root", FIXTURE, "inventory", "--kind", "impl"]);
    for line in rows_of(&out) {
        let header = line.split('\t').nth(3).unwrap();
        assert!(header.starts_with("impl "), "{}", header);
        assert!(header.len() > "impl ".len(), "empty header: {:?}", header);
    }
}

// ─── type-refs ─────────────────────────────────────────────────────────────

#[test]
fn type_refs_resolves_aliases() {
    ur().args(["--root", FIXTURE, "type-refs", "Document"])
        .assert()
        .success()
        .stdout(contains("Document"));
}

#[test]
fn type_refs_via_alias() {
    ur().args(["--root", FIXTURE, "type-refs", "Doc"])
        .assert()
        .success();
}

#[test]
fn type_refs_unknown_warns_and_exits_2() {
    ur().args(["--root", FIXTURE, "type-refs", "NotAType"])
        .assert()
        .failure()
        .code(2)
        .stdout(predicates::str::contains("no type `NotAType`"));
}

#[test]
fn type_refs_in_submodule_file() {
    // Exercises the `module-not-empty` path inside RefVisitor::enclosing.
    ur().args(["--root", FIXTURE, "type-refs", "G1"])
        .assert()
        .success();
}

/// `--role ret` answers "which fns return a `T`" — the question one session
/// answered with `grep "pub fn .*ParentEdge\|-> Option<ParentEdge>"`.
#[test]
fn type_refs_labels_positions_and_filters_by_role() {
    let dir = scratch("type-refs-roles");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub struct ParentEdge;\n\
         pub struct Arena;\n\
         impl Arena {\n\
             pub fn parent(&self) -> Option<ParentEdge> { None }\n\
             pub fn reparent(&mut self, e: ParentEdge) { let _k: ParentEdge = e; }\n\
         }\n\
         pub struct Holder { pub e: ParentEdge }\n\
         pub trait T { fn get(&self) -> Result<ParentEdge, ()>; }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let role_of = |fn_name: &str, rows: &[String]| -> Vec<String> {
        rows.iter()
            .filter(|r| r.split('\t').nth(4) == Some(fn_name))
            .map(|r| r.split('\t').next().unwrap().to_string())
            .collect()
    };
    let rows = rows_of(&ur_stdout(&["--root", root, "type-refs", "ParentEdge"]));
    // Nested in `Option<…>` or `Result<…>`, still the return type.
    assert_eq!(role_of("Arena::parent", &rows), ["ret"], "{rows:?}");
    assert_eq!(role_of("get", &rows), ["ret"], "{rows:?}");
    // A parameter, and a `let` in the body, which is neither.
    let mut reparent = role_of("Arena::reparent", &rows);
    reparent.sort();
    assert_eq!(reparent, ["param", "type"], "{rows:?}");
    // A field row names the struct that holds it.
    assert_eq!(role_of("Holder", &rows), ["field"], "{rows:?}");

    let ret = rows_of(&ur_stdout(&[
        "--root",
        root,
        "type-refs",
        "ParentEdge",
        "--role",
        "ret",
    ]));
    assert_eq!(ret.len(), 2, "{ret:?}");
    assert!(ret.iter().all(|r| r.starts_with("ret\t")), "{ret:?}");
    let two = rows_of(&ur_stdout(&[
        "--root",
        root,
        "type-refs",
        "ParentEdge",
        "--role",
        "field,param",
    ]));
    assert_eq!(two.len(), 2, "{two:?}");
}

#[test]
fn type_refs_tuple_struct_ctor() {
    // `TupleS(1, 2)` is a single-segment Expr::Call — type_refs.rs len==1 branch.
    ur().args(["--root", FIXTURE, "type-refs", "TupleS"])
        .assert()
        .success()
        .stdout(contains("TupleS"));
}

// ─── takes-mut ─────────────────────────────────────────────────────────────

#[test]
fn takes_mut_finds_mut_params() {
    ur().args(["--root", FIXTURE, "takes-mut", "Document"])
        .assert()
        .success()
        .stdout(contains("Document::touch"));
}

#[test]
fn takes_mut_with_u8_param() {
    // Finds &mut u8 params in exotic.rs — exercises module-non-empty enclosing.
    ur().args(["--root", FIXTURE, "takes-mut", "u8"])
        .assert()
        .success();
}

#[test]
fn takes_mut_unknown_type_warns_and_exits_2() {
    // Exercises the knows_name false branch (warning + exit 2 on zero hits).
    let out = ur()
        .args(["--root", FIXTURE, "takes-mut", "NoSuchType"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("no type `NoSuchType`"));
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn callees_lists_homonyms_instead_of_pooling_them() {
    // Two fns named `step`, each calling something different. Pooled, the
    // answer is a body that does not exist.
    let root = std::env::temp_dir().join("unruster_callees_homonyms");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("src/lib.rs"),
        "pub mod a { pub fn step() { super::left(); } }\n\
         pub mod b { pub fn step() { super::right(); } }\n\
         pub fn left() {}\npub fn right() {}\n",
    )
    .unwrap();
    let r = root.to_str().unwrap();

    let out = ur_stdout(&["--root", r, "callees", "step"]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("names 2 functions"), "{s}");
    let rows = rows_of(&out);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(
        rows.iter().any(|r| r.contains("a::step")) && rows.iter().any(|r| r.contains("b::step"))
    );
    assert!(
        !s.contains("left") && !s.contains("right"),
        "callees must not be pooled:\n{s}"
    );

    // A qualified name picks one, and the summary says which.
    let out = ur()
        .args(["--root", r, "callees", "a::step"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("left") && !s.contains("right"), "{s}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("of `a::step`"));

    // `--all` is the pool, asked for on purpose.
    let out = ur()
        .args(["--root", r, "callees", "step", "--all"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("left") && s.contains("right"), "{s}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("pooled over 2 functions"));
}

#[test]
fn callees_says_when_a_homonym_makes_no_calls() {
    // `new` is `Document::new` (calls `vec!`) and `Atom::new` (calls nothing):
    // the one listed may not be the one meant, so it is named.
    ur().args(["--root", FIXTURE, "callees", "new"])
        .assert()
        .success()
        .stdout(contains("callees of `Document::new`"))
        .stdout(contains("1 other fn(s) named `new`"));
}

/// A miss on a kind-specific command offers only items of that kind, and says
/// no count first. `fields RoutingReport` printed `(0 field(s) on
/// RoutingReport)` above "no struct `RoutingReport`", then offered
/// `fn print::report` beside the `RouteReport` it meant.
#[test]
fn a_kind_specific_miss_suggests_only_that_kind() {
    let dir = scratch("kind-filtered-near-names");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub struct RouteReport { pub unrouted: Vec<String> }\n\
         pub fn report() {}\n\
         pub enum SortKey { Loc, Cyclo }\n\
         pub fn sort_keys() {}\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let out = ur()
        .args(["--root", root, "fields", "RoutingReport"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let all = all_output(&out);
    assert!(all.contains("struct RouteReport"), "{all}");
    assert!(!all.contains("fn report"), "a fn has no fields:\n{all}");
    assert!(
        !all.contains("0 field(s)"),
        "no count for a type that does not resolve:\n{all}"
    );

    let out = ur()
        .args(["--root", root, "variants", "SortKy"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let all = all_output(&out);
    assert!(all.contains("enum SortKey"), "{all}");
    assert!(!all.contains("sort_keys"), "a fn has no variants:\n{all}");
    assert!(!all.contains("0 variants"), "{all}");

    // No fn is close to `Documnet`, but a struct is: offered, and labelled as
    // another kind rather than passed off as a fn.
    let out = ur()
        .args(["--root", FIXTURE, "callers", "Documnet"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("but these other items are"), "{s}");
    assert!(s.contains("struct Document"), "{s}");
}

#[test]
fn callees_unknown_fn_warns_and_exits_2() {
    let out = ur()
        .args(["--root", FIXTURE, "callees", "no_such_fn_xyz"])
        .output()
        .unwrap();
    // The explanation is the answer, so it goes to stdout where `2>/dev/null`
    // cannot erase it; the summary line stays on stderr with every other summary.
    assert!(String::from_utf8_lossy(&out.stdout).contains("no fn or method `"));
    assert!(String::from_utf8_lossy(&out.stderr).contains("0 distinct callees"));
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn pass_through_method_call_form() {
    // wrap_method body is `d.render()` — Expr::MethodCall.
    ur().args(["--root", FIXTURE, "pass-through"])
        .assert()
        .success()
        .stdout(contains("wrap_method"));
}

#[test]
fn pass_through_macro_form() {
    // wrap_macro_call body is `println!("x")` — Expr::Macro.
    ur().args(["--root", FIXTURE, "pass-through"])
        .assert()
        .success()
        .stdout(contains("wrap_macro_call"));
}

// ─── metrics ───────────────────────────────────────────────────────────────

#[test]
fn metrics_sort_loc() {
    ur().args(["--root", FIXTURE, "metrics", "--sort", "loc"])
        .assert()
        .success()
        .stdout(contains("loc:"));
}

#[test]
fn metrics_sort_cyclo() {
    ur().args(["--root", FIXTURE, "metrics", "--sort", "cyclo"])
        .assert()
        .success()
        .stdout(contains("cyclo:"));
}

#[test]
fn metrics_sort_nesting() {
    ur().args(["--root", FIXTURE, "metrics", "--sort", "nesting"])
        .assert()
        .success()
        .stdout(contains("nesting:"));
}

#[test]
fn metrics_threshold_filters() {
    ur().args([
        "--root",
        FIXTURE,
        "metrics",
        "--sort",
        "cyclo",
        "--threshold",
        "3",
    ])
    .assert()
    .success();
}

// ─── dead-code ─────────────────────────────────────────────────────────────

#[test]
fn dead_code_finds_really_dead() {
    ur().args(["--root", FIXTURE, "dead-code"])
        .assert()
        .success()
        .stdout(contains("really_dead"));
}

#[test]
fn dead_code_skips_allow_dead_code_attr() {
    let out = ur()
        .args(["--root", FIXTURE, "dead-code"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        !s.contains("intentionally_dead"),
        "intentionally_dead should be filtered by #[allow(dead_code)], got:\n{}",
        s
    );
}

#[test]
fn dead_code_skips_macro_rules_referenced() {
    let out = ur()
        .args(["--root", FIXTURE, "dead-code"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        !s.contains("format_backtrace"),
        "format_backtrace is referenced inside macro_rules! body — should not be dead:\n{}",
        s
    );
}

#[test]
fn dead_code_sees_calls_inside_unparseable_macro_arms() {
    // `kv_row!("age" => age_label())`: the `=>` arm is not an expression, so
    // the chunk parse drops it while still succeeding on the other chunks —
    // no blind spot is even recorded. The call-set therefore reads raw macro
    // tokens too. Found by running unruster on itself, where `row!(…)` made
    // a live `age_str` look dead.
    let out = ur_stdout(&["--root", FIXTURE, "dead-code"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        !s.contains("age_label"),
        "age_label is called inside a `=>` macro arm — not dead:\n{}",
        s
    );
}

#[test]
fn dead_code_is_not_fooled_by_a_local_of_the_same_name() {
    // One real project's `pub fn dir(angle)` lost its last caller and stayed
    // off this list for as long as any test kept a `let dir = …` or a closure
    // named `dir`: the identifier sink counted every bare `dir` as a call,
    // while `callers` on the same name already knew those sites were locals.
    // The reader had to prove it dead with `grep`. Both checks now draw the
    // same line.
    let dir = scratch("dead-shadowed");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub fn dir(angle_deg: f64) -> (f64, f64) {
    let a = angle_deg.to_radians();
    (a.sin(), -a.cos())
}

pub fn render() -> f64 {
    let dir = 3.0;
    dir * 2.0
}

pub fn build() -> f64 {
    let dir = |x: f64| x + 1.0;
    dir(2.0)
}

pub fn walk(dirs: &[f64]) -> f64 {
    let mut t = 0.0;
    for dir in dirs {
        t += dir;
    }
    match dirs.first() {
        Some(dir) => t + dir,
        None => t,
    }
}

/// Still live: called through a path, and a bare call before any shadow.
pub fn live(x: f64) -> f64 { x }

pub fn uses_live() -> f64 {
    let a = live(1.0);
    let live = 2.0;
    let b = crate::live(live);
    a + b
}
"#,
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let s = String::from_utf8_lossy(&ur_stdout(&["--root", root, "dead-code"])).to_string();
    assert!(
        s.contains("\tdir\t"),
        "`dir` has only locals of its name, so it is dead:\n{s}"
    );
    assert!(
        !s.contains("\tlive\t"),
        "`live` is called before its shadow and by path:\n{s}"
    );
}

#[test]
fn dead_code_pub_only() {
    ur().args(["--root", FIXTURE, "dead-code", "--pub-only"])
        .assert()
        .success();
}

// ─── catch-all-arms / parallel-matches ─────────────────────────────────────

#[test]
fn catch_all_arms_finds_wildcard() {
    ur().args(["--root", FIXTURE, "catch-all-arms", "Token"])
        .assert()
        .success()
        .stdout(contains("classify"));
}

#[test]
fn parallel_matches_groups_match_sites() {
    ur().args(["--root", FIXTURE, "parallel-matches", "Token"])
        .assert()
        .success()
        .stdout(contains("group"));
}

#[test]
fn parallel_matches_partial_hides_exhaustive_group() {
    // `dispatch` covers all four Token variants (exhaustive). Default output
    // includes that group; --partial must drop it.
    let full = ur_stdout(&["--root", FIXTURE, "parallel-matches", "Token"]);
    let full = String::from_utf8_lossy(&full);
    assert!(
        full.contains("Eof,Number,Resize,Word"),
        "exhaustive group expected by default"
    );

    let part = ur_stdout(&[
        "--root",
        FIXTURE,
        "parallel-matches",
        "Token",
        "--hide-exhaustive",
    ]);
    let part = String::from_utf8_lossy(&part);
    assert!(
        !part.contains("Eof,Number,Resize,Word"),
        "--partial should hide the exhaustive group, got:\n{}",
        part
    );
    // Partial groups (with `_`) survive.
    assert!(
        part.contains(" | _"),
        "partial groups should remain:\n{}",
        part
    );
}

#[test]
fn parallel_matches_rank_by_gap_and_show_missing() {
    let out = ur_stdout(&[
        "--root",
        FIXTURE,
        "parallel-matches",
        "Token",
        "--rank-by-gap",
        "--show-missing",
        "--hide-exhaustive",
    ]);
    let s = String::from_utf8_lossy(&out);
    // rank-by-gap prefixes the [covered/total] ratio.
    assert!(s.contains("[3/4]"), "expected [3/4] ratio prefix:\n{}", s);
    // The 3/4 group must come before the 2/4 group (higher coverage = louder).
    let i3 = s.find("[3/4]").unwrap();
    let i2 = s.find("[2/4]").unwrap();
    assert!(i3 < i2, "3/4 group should rank above 2/4:\n{}", s);
    // show-missing names uncovered variants.
    assert!(
        s.contains("missing: Resize"),
        "expected missing list:\n{}",
        s
    );
}

#[test]
fn parallel_matches_include_matches_macro() {
    // `matches_guard` uses `matches!(t, Token::Number(...))` — only surfaced
    // with --include-matches-macro.
    let without = ur_stdout(&["--root", FIXTURE, "parallel-matches", "Token"]);
    assert!(!String::from_utf8_lossy(&without).contains("matches!"));

    let with = ur_stdout(&[
        "--root",
        FIXTURE,
        "parallel-matches",
        "Token",
        "--include-matches-macro",
    ]);
    assert!(
        String::from_utf8_lossy(&with).contains("matches!"),
        "expected a (matches!) site with --include-matches-macro"
    );
}

#[test]
fn parallel_matches_summary_mode_with_flags() {
    assert_summary_silent_stdout(&[
        "--root",
        FIXTURE,
        "--summary",
        "parallel-matches",
        "Token",
        "--hide-exhaustive",
        "--rank-by-gap",
        "--show-missing",
        "--include-matches-macro",
    ]);
}

// ─── enum-coverage ─────────────────────────────────────────────────────────

#[test]
fn enum_coverage_ranks_partials_by_gap() {
    let out = ur_stdout(&["--root", FIXTURE, "enum-coverage", "Token"]);
    let s = String::from_utf8_lossy(&out);
    // Highest-coverage partial (3/4) first, lowest (1/4) last.
    assert!(s.contains("0.75"), "expected a 0.75 gap_score row:\n{}", s);
    let i_high = s.find("0.75").unwrap();
    let i_low = s.find("0.25").unwrap();
    assert!(i_high < i_low, "rows must sort by gap_score desc:\n{}", s);
    // matches!() is always included in enum-coverage.
    assert!(s.contains("matches!"), "matches! must be included:\n{}", s);
    // Exhaustive `dispatch` site must NOT appear.
    assert!(
        !s.contains("Eof,Number,Resize,Word"),
        "exhaustive site must be hidden:\n{}",
        s
    );
}

#[test]
fn enum_coverage_lists_missing_variants() {
    ur().args(["--root", FIXTURE, "enum-coverage", "Token"])
        .assert()
        .success()
        .stdout(contains("Resize")); // the variant missing from the 3/4 site
}

#[test]
fn enum_coverage_unknown_enum_warns_and_exits_2() {
    ur().args(["--root", FIXTURE, "enum-coverage", "NotAnEnum"])
        .assert()
        .failure()
        .code(2)
        .stdout(predicates::str::contains("no enum `NotAnEnum`"));
}

#[test]
fn enum_coverage_summary_mode() {
    assert_summary_silent_stdout(&["--root", FIXTURE, "--summary", "enum-coverage", "Token"]);
}

// A partial match whose `_` arm calls a method on the scrutinee is a structural
// false positive: it's tagged, and --hide-trait-routed-catchalls drops it.
#[test]
fn enum_coverage_flags_and_hides_trait_routed_catchalls() {
    let tmp = std::env::temp_dir().join("unruster-trait-routed");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("src")).unwrap();
    std::fs::write(
        tmp.join("src/main.rs"),
        "pub enum Shape { Base, Composite, Constraint, Text }\n\
         trait Paint { fn paintable_kind(&self) -> u8; }\n\
         // Real defect: partial matches! with a plain false arm.\n\
         pub fn is_path(s: &Shape) -> bool {\n\
             matches!(s, Shape::Base | Shape::Composite | Shape::Constraint)\n\
         }\n\
         // False positive: catch-all routes through a method on the scrutinee.\n\
         pub fn classify(node: &Shape) -> u8 {\n\
             match node {\n\
                 Shape::Base => 1,\n\
                 Shape::Composite => 2,\n\
                 _ => node.paintable_kind(),\n\
             }\n\
         }\n",
    )
    .unwrap();
    let root = tmp.to_str().unwrap();

    // Without the flag: both rows show; the routed one carries the tag.
    let out = ur_stdout(&["--root", root, "enum-coverage", "Shape"]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("is_path"), "real defect must show:\n{}", s);
    assert!(
        s.contains("classify") && s.contains("catchall→method"),
        "trait-routed catch-all must be tagged:\n{}",
        s
    );

    // With the flag: the routed row is dropped, the real defect stays.
    let out = ur_stdout(&[
        "--root",
        root,
        "enum-coverage",
        "Shape",
        "--hide-trait-routed-catchalls",
    ]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("is_path"), "real defect must still show:\n{}", s);
    assert!(
        !s.contains("classify"),
        "trait-routed catch-all must be hidden:\n{}",
        s
    );
}

// The enum dispatch routinely hides one pattern level down — inside the
// `Some(...)` / `Ok(...)` wrapper a lookup returns, a tuple scrutinee, or a
// `binding @ Variant` subpattern. The scanner must recurse into nested
// patterns or these sites score as "no variants" and vanish from
// enum-coverage / parallel-matches / catch-all-arms entirely (the
// `Selection::reconcile` blind spot).
#[test]
fn enum_coverage_sees_variants_nested_in_wrapper_patterns() {
    let tmp = std::env::temp_dir().join("unruster-nested-patterns");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("src")).unwrap();
    std::fs::write(
        tmp.join("src/main.rs"),
        "pub enum Node { Base(u8), Composite(u8), Image, Text }\n\
         // Option-wrapped scrutinee: `match lookup(id) { Some(Node::X) => … }`.\n\
         pub fn via_option(n: Option<&Node>) -> bool {\n\
             match n {\n\
                 Some(Node::Base(_)) => true,\n\
                 Some(Node::Image) => true,\n\
                 _ => false,\n\
             }\n\
         }\n\
         // Tuple scrutinee dispatching on the enum in one position.\n\
         pub fn via_tuple(n: &Node, flag: bool) -> bool {\n\
             match (n, flag) {\n\
                 (Node::Base(_), true) => true,\n\
                 (Node::Composite(_), _) => true,\n\
                 _ => false,\n\
             }\n\
         }\n\
         // `binding @ Variant` subpattern.\n\
         pub fn via_binding(n: &Node) -> bool {\n\
             match n {\n\
                 b @ Node::Text => { let _ = b; true }\n\
                 Node::Image => true,\n\
                 _ => false,\n\
             }\n\
         }\n\
         // matches! with an Option-wrapped pattern.\n\
         pub fn via_matches(n: Option<&Node>) -> bool {\n\
             matches!(n, Some(Node::Base(_) | Node::Text))\n\
         }\n",
    )
    .unwrap();
    let root = tmp.to_str().unwrap();

    let out = ur_stdout(&["--root", root, "enum-coverage", "Node"]);
    let s = String::from_utf8_lossy(&out);
    let row = |f: &str| {
        s.lines()
            .find(|l| l.contains(f))
            .unwrap_or_else(|| panic!("expected a row for `{}`:\n{}", f, s))
            .to_string()
    };
    assert!(
        row("via_option").contains("2/4") && row("via_option").contains("Base,Image"),
        "Option-wrapped match must score its nested variants:\n{}",
        s
    );
    assert!(
        row("via_tuple").contains("Base,Composite"),
        "tuple-scrutinee match must score per-position variants:\n{}",
        s
    );
    assert!(
        row("via_binding").contains("Image,Text"),
        "`b @ Variant` subpattern must count:\n{}",
        s
    );
    assert!(
        row("via_matches").contains("Base,Text"),
        "matches! with wrapped pattern must count:\n{}",
        s
    );
}

// ─── if-chains (== / if-else-if dispatch) ───────────────────────────────────

/// The whole `if-chain` row for a given enclosing fn, or "" if absent.
fn coverage_row_for(out: &[u8], needle: &str) -> String {
    String::from_utf8_lossy(out)
        .lines()
        .find(|l| l.contains(needle))
        .unwrap_or("")
        .to_string()
}

#[test]
fn if_chain_two_arm_with_else_emitted() {
    let out = ur_stdout(&["--root", FIXTURE, "enum-coverage", "Mode"]);
    let row = coverage_row_for(&out, "two_arm_with_else");
    assert!(
        row.contains("(if-chain)"),
        "expected if-chain tag:\n{}",
        row
    );
    assert!(row.contains("2/4"), "expected 2 covered variants:\n{}", row);
    assert!(row.contains("A,B"), "expected A,B covered:\n{}", row);
}

#[test]
fn if_chain_no_trailing_else_still_emitted() {
    // No catch-all `else`, but the missing variants are still missed → partial.
    let out = ur_stdout(&["--root", FIXTURE, "enum-coverage", "Mode"]);
    let row = coverage_row_for(&out, "two_arm_no_else");
    assert!(row.contains("2/4"), "expected 2/4 site:\n{}", row);
    assert!(
        row.contains("(if-chain)"),
        "expected if-chain tag:\n{}",
        row
    );
}

#[test]
fn if_chain_three_arm_counts_all_variants() {
    let out = ur_stdout(&["--root", FIXTURE, "enum-coverage", "Mode"]);
    let row = coverage_row_for(&out, "three_arm");
    assert!(row.contains("3/4"), "expected 3 covered variants:\n{}", row);
    assert!(row.contains("A,B,C"), "expected A,B,C:\n{}", row);
}

#[test]
fn if_chain_reversed_operand_order_emitted() {
    // `Mode::A == *m` (variant on the left) is detected too.
    let out = ur_stdout(&["--root", FIXTURE, "enum-coverage", "Mode"]);
    let row = coverage_row_for(&out, "reversed");
    assert!(row.contains("2/4"), "reversed chain must emit:\n{}", row);
}

#[test]
fn if_chain_mixed_scrutinee_negated_and_single_not_emitted() {
    let out = ur_stdout(&["--root", FIXTURE, "enum-coverage", "Mode"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        !s.contains("mixed_scrutinee"),
        "mixed scrutinee must be skipped:\n{}",
        s
    );
    assert!(!s.contains("negated"), "`!=` chain must be skipped:\n{}", s);
    assert!(
        !s.contains("single_guard"),
        "single `if` must be skipped:\n{}",
        s
    );
}

#[test]
fn if_chain_nested_emits_outer_and_inner() {
    let out = ur_stdout(&["--root", FIXTURE, "enum-coverage", "Mode"]);
    let s = String::from_utf8_lossy(&out);
    // Outer chain covers A,B; inner chain (in the first arm's body) covers C,D.
    let nested: Vec<&str> = s.lines().filter(|l| l.contains("::nested ")).collect();
    assert_eq!(nested.len(), 2, "expected outer + inner site:\n{}", s);
    assert!(
        nested.iter().any(|l| l.contains("A,B\t")),
        "outer A,B:\n{}",
        s
    );
    assert!(
        nested.iter().any(|l| l.contains("C,D\t")),
        "inner C,D:\n{}",
        s
    );
}

#[test]
fn if_chain_trait_routed_else_tagged_and_hidden() {
    // The `else { m.rank() }` arm routes through a method on the scrutinee.
    let out = ur_stdout(&["--root", FIXTURE, "enum-coverage", "Mode"]);
    let row = coverage_row_for(&out, "trait_routed_else");
    assert!(
        row.contains("catchall→method"),
        "trait-routed else must be tagged:\n{}",
        row
    );

    let hidden = ur_stdout(&[
        "--root",
        FIXTURE,
        "enum-coverage",
        "Mode",
        "--hide-trait-routed-catchalls",
    ]);
    assert!(
        !String::from_utf8_lossy(&hidden).contains("trait_routed_else"),
        "trait-routed else must be dropped by the flag"
    );
}

#[test]
fn if_chain_wide_dispatcher_two_of_seventeen() {
    // Mirrors a real dispatcher's pre-fix shape: 2/17 coverage,
    // Center+Rotation covered, Start/End among the missing.
    let out = ur_stdout(&["--root", FIXTURE, "enum-coverage", "DragHandle"]);
    let row = coverage_row_for(&out, "apply_static_handle_drag");
    assert!(row.contains("2/17"), "expected 2/17 coverage:\n{}", row);
    assert!(
        row.contains("Center,Rotation"),
        "expected Center,Rotation:\n{}",
        row
    );
    assert!(
        row.contains("Start") && row.contains("End"),
        "Start/End missing:\n{}",
        row
    );
    assert!(
        row.contains("(if-chain)"),
        "expected if-chain tag:\n{}",
        row
    );
}

#[test]
fn parallel_matches_include_if_chains_toggle() {
    let without = ur_stdout(&["--root", FIXTURE, "parallel-matches", "Mode"]);
    assert!(
        !String::from_utf8_lossy(&without).contains("if-chain"),
        "if-chains must be off by default in parallel-matches"
    );
    let with = ur_stdout(&[
        "--root",
        FIXTURE,
        "parallel-matches",
        "Mode",
        "--include-if-chains",
    ]);
    assert!(
        String::from_utf8_lossy(&with).contains("(if-chain)"),
        "expected (if-chain) sites with --include-if-chains"
    );
}

#[test]
fn parallel_matches_include_if_chains_summary_silent() {
    assert_summary_silent_stdout(&[
        "--root",
        FIXTURE,
        "--summary",
        "parallel-matches",
        "Mode",
        "--include-if-chains",
    ]);
}

// ─── global flags ──────────────────────────────────────────────────────────

/// The same file must render one way, whatever `--root` was spelled as.
/// `--root .` used to yield `./src/a.rs:12` and `--root src` `src/a.rs:12` for
/// the same item, so two runs could not be diffed and a path grep had to allow
/// for both spellings.
#[test]
fn site_paths_do_not_depend_on_how_root_was_spelled() {
    let plain = ur_stdout_allow_findings(&["--root", FIXTURE, "inventory", "--top", "3"]);
    let dotted =
        ur_stdout_allow_findings(&["--root", &format!("./{FIXTURE}"), "inventory", "--top", "3"]);
    assert_eq!(
        String::from_utf8_lossy(&plain),
        String::from_utf8_lossy(&dotted),
        "`--root X` and `--root ./X` must render identical rows"
    );
    assert!(
        !String::from_utf8_lossy(&plain).contains("\t./"),
        "no site cell should carry a `./` prefix"
    );
}

/// `--top` is one global flag, so it has to work on every command — including
/// the enum sweeps, which emit rows while scanning and could not be capped at
/// all before the budget moved into the emitter.
#[test]
fn top_caps_every_command_and_announces_it() {
    for args in [
        vec!["error-swallows"],
        vec!["dead-code"],
        vec!["enum-coverage"],
        vec!["catch-all-arms"],
        vec!["inventory"],
        vec!["impls"],
        vec!["stringly"],
        vec!["casts"],
        vec!["metrics"],
    ] {
        let mut full = vec!["--root", FIXTURE];
        full.extend(args.iter().copied());
        full.extend(["--top", "1"]);
        let out = ur().args(&full).output().unwrap();
        let rows = rows_of(&out.stdout).len();
        assert!(rows <= 1, "{args:?} listed {rows} rows under --top 1");
        // The cut announces itself beside the rows it cut — on stdout, so a
        // `2>/dev/null` caller still learns the listing is partial.
        let said = String::from_utf8_lossy(&out.stdout);
        if rows == 1 && said.contains("showing") {
            assert!(
                said.contains("--top 0` for the rest"),
                "{args:?} truncated without naming the command that lists the rest: {said}"
            );
        }
    }
}

/// `-r`/`--root` is documented under GLOBAL FLAGS and has to behave like one.
/// It was the only flag on `Cli` without `global = true`, so every
/// `unruster <cmd> -r <path>` — the order the help implies — was a hard clap
/// error.
#[test]
fn root_is_accepted_after_the_subcommand() {
    for args in [
        vec!["metrics", "--root", FIXTURE],
        vec!["metrics", "-r", FIXTURE],
        vec!["error-swallows", "-r", FIXTURE],
        vec!["stringly", "-r", FIXTURE],
    ] {
        let out = ur().args(&args).output().unwrap();
        let code = out.status.code();
        assert!(
            code == Some(0) || code == Some(1),
            "{args:?} exited {code:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// `builder-drift` takes a positional constructor filter. It used to be called
/// `root`, which collided with the newly-global `--root` — and clap reports an
/// id/type mismatch by panicking at *access* time, so the subcommand built
/// fine and died on use.
#[test]
fn builder_drift_positional_does_not_collide_with_global_root() {
    ur().args([
        "--root",
        "tests/fixtures/drift/src",
        "builder-drift",
        "Cmd::new",
    ])
    .assert()
    .success()
    .stdout(contains("Cmd::new"));
    // And the same filter with the root supplied *after* the subcommand.
    ur().args([
        "builder-drift",
        "Cmd::new",
        "-r",
        "tests/fixtures/drift/src",
    ])
    .assert()
    .success()
    .stdout(contains("Cmd::new"));
}

/// The three enum views share one scan, so a consumer should not have to learn
/// three row shapes — and, more sharply, the shape must not change with the
/// *argument*. Naming an enum used to drop the `enum` column, so
/// `enum-coverage Foo` and `enum-coverage` returned rows of different widths
/// and a TSV consumer indexing by position silently read the wrong cell.
#[test]
fn enum_views_keep_one_row_shape_whether_or_not_an_enum_is_named() {
    for (cmd, enum_name) in [
        ("catch-all-arms", "Sig"),
        ("enum-coverage", "DragHandle"),
        ("parallel-matches", "Shape"),
    ] {
        let named = ur_stdout_allow_findings(&["--root", FIXTURE, cmd, enum_name]);
        let swept = ur_stdout_allow_findings(&["--root", FIXTURE, cmd]);
        let width = |b: &[u8]| -> Option<usize> {
            rows_of(b)
                .iter()
                .find(|l| !l.starts_with('#') && !l.starts_with(' '))
                .map(|l| l.split('\t').count())
        };
        let (a, b) = (width(&named), width(&swept));
        assert!(a.is_some(), "{cmd} {enum_name} produced no rows to compare");
        assert_eq!(a, b, "{cmd}: row width changes with the argument");
        // And every view leads with the enum it is talking about.
        let first = rows_of(&named)
            .into_iter()
            .find(|l| !l.starts_with('#') && !l.starts_with(' '))
            .unwrap();
        let lead = first.split('\t').next().unwrap();
        assert!(
            lead == enum_name || lead == "group",
            "{cmd}: expected the enum column to lead, got {lead:?}"
        );
    }
}

/// The blind-spot count is the tool's one statement about its own coverage, and
/// a count alone is not actionable: on a real 6k-item codebase "45 macro bodies
/// could not be parsed" left the reader unable to say which regions were dark,
/// and it talked a contributor out of an otherwise-idiomatic `macro_rules!`
/// because it would add one more unlocatable hole.
#[test]
fn blind_spots_can_be_located_not_just_counted() {
    let out = ur_stdout_allow_findings(&["--root", FIXTURE, "blind-spots"]);
    let rows = rows_of(&out);
    assert!(!rows.is_empty(), "the fixture has unparseable macro bodies");
    for line in &rows {
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), 2, "macro, at: {line:?}");
        assert!(
            cols[0].ends_with('!'),
            "first column names the macro: {line:?}"
        );
        assert!(
            cols[1].contains(".rs:"),
            "second column is a site: {line:?}"
        );
    }
    // And the count matches what every other command reports in its note.
    let note = String::from_utf8_lossy(
        &ur()
            .args(["--root", FIXTURE, "inventory"])
            .output()
            .unwrap()
            .stdout,
    )
    .to_string();
    let n = note
        .split("blind spots: ")
        .nth(1)
        .and_then(|t| t.split(' ').next())
        .and_then(|t| t.parse::<usize>().ok())
        .expect("every run reports a blind-spot count");
    assert_eq!(n, rows.len(), "the listing and the count must agree");
}

// ─── clones ────────────────────────────────────────────────────────────────

/// A fresh scratch tree under the system temp dir, named after the caller so
/// two tests never share one. Matches the inline pattern used elsewhere in this
/// file; extracted because the clone tests need four of them.
fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("unruster-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    dir
}

/// The finding the check exists for: one helper, several copies, locals
/// renamed. The fixture carries three copies of a `parse_id`-shaped body.
#[test]
fn clones_groups_copy_pasted_bodies() {
    let dir = scratch("clone-group");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod a {
    pub fn parse_id(bytes: &[u8], field: &'static str) -> Result<Id, Err> {
        let trimmed = bytes.strip_prefix(b"id:").unwrap_or(bytes);
        Id::from_slice(trimmed).map_err(|_| Err::bad(field))
    }
}
pub mod b {
    pub fn parse_id(raw: &[u8], name: &'static str) -> Result<Id, Err> {
        let cut = raw.strip_prefix(b"id:").unwrap_or(raw);
        Id::from_slice(cut).map_err(|_| Err::bad(name))
    }
}
pub mod c {
    pub fn parse_id(input: &[u8], label: &'static str) -> Result<Id, Err> {
        let body = input.strip_prefix(b"id:").unwrap_or(input);
        Id::from_slice(body).map_err(|_| Err::bad(label))
    }
}
pub fn unrelated(v: &[u8]) -> usize {
    v.iter().filter(|b| **b != 0).map(|b| *b as usize).sum()
}
"#,
    )
    .unwrap();
    let out = ur()
        .args(["--root", dir.to_str().unwrap(), "clones", "--all-stdout"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(text.contains("parse_id"), "expected the group: {text}");
    assert!(text.contains('\t'), "expected a TSV row, got: {text}");
    // Three copies, and the lone `unrelated` fn is not dragged in.
    let row = text.lines().find(|l| l.contains("parse_id")).unwrap();
    let cols: Vec<&str> = row.split('\t').collect();
    assert_eq!(cols[2], "3", "copies column: {row}");
    assert!(!text.contains("unrelated"), "false grouping: {text}");
}

/// Renaming what a function *calls* is a different function, not a clone.
/// Without this the check degrades into a shape-similarity metric.
#[test]
fn clones_does_not_group_different_callees() {
    let dir = scratch("clone-callees");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub fn area(s: &Shape) -> u32 {
    let w = s.width();
    let h = s.height();
    let border = s.width() + s.height();
    w * h + border * 2 + s.width()
}
pub fn cells(t: &Table) -> u32 {
    let r = t.rows();
    let c = t.cols();
    let edge = t.rows() + t.cols();
    r * c + edge * 2 + t.rows()
}
"#,
    )
    .unwrap();
    let out = ur()
        .args(["--root", dir.to_str().unwrap(), "clones", "--all-stdout"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        text.contains("2 fn(s) scanned"),
        "both bodies must clear --min-tokens or this proves nothing: {text}"
    );
    assert!(
        text.contains("across 0 group(s)"),
        "same shape, different callees — must not group: {text}"
    );
}

/// Run `clones --cascade` on one `src/lib.rs` and return stdout.
fn cascade_on(name: &str, src: &str) -> String {
    let dir = scratch(name);
    std::fs::write(dir.join("src/lib.rs"), src).unwrap();
    let out = ur()
        .args([
            "--root",
            dir.to_str().unwrap(),
            "clones",
            "--cascade",
            "--all-stdout",
        ])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// Clones modulo clones. `parse_id` and `parse_ident` are one body under two
/// names; `load_user`/`load_order` differ only in which of them they call, so
/// plain `clones` cannot group them, and `sync_users`/`sync_orders` differ only
/// in which loader they call. The cascade groups the loaders at depth 1 and
/// the syncs at depth 2, and names what it unified.
#[test]
fn clones_cascade_groups_callers_of_same_bodied_helpers() {
    let src = r#"
pub fn parse_id(raw: &str) -> Option<u64> {
    raw.trim().strip_prefix("id:").and_then(|s| s.parse().ok())
}
pub fn parse_ident(text: &str) -> Option<u64> {
    text.trim().strip_prefix("id:").and_then(|s| s.parse().ok())
}
pub fn load_user(db: &Db, key: &str) -> Result<Row, E> {
    let id = parse_id(key).ok_or(E::BadKey)?;
    let row = db.fetch("people", id)?;
    db.touch(id)?;
    Ok(row)
}
pub fn load_order(store: &Db, k: &str) -> Result<Row, E> {
    let n = parse_ident(k).ok_or(E::BadKey)?;
    let row = store.fetch("people", n)?;
    store.touch(n)?;
    Ok(row)
}
pub fn sync_users(db: &Db, keys: &[&str]) -> Result<usize, E> {
    let mut n = 0;
    for k in keys {
        let row = load_user(db, k)?;
        db.mirror(&row)?;
        n += 1;
    }
    Ok(n)
}
pub fn sync_orders(db: &Db, keys: &[&str]) -> Result<usize, E> {
    let mut n = 0;
    for k in keys {
        let row = load_order(db, k)?;
        db.mirror(&row)?;
        n += 1;
    }
    Ok(n)
}
"#;
    let dir = scratch("clone-cascade-plain");
    std::fs::write(dir.join("src/lib.rs"), src).unwrap();
    let plain = ur()
        .args(["--root", dir.to_str().unwrap(), "clones", "--all-stdout"])
        .output()
        .unwrap();
    let plain = String::from_utf8_lossy(&plain.stdout).to_string();
    assert!(
        !plain.contains("load_order") && !plain.contains("sync_orders"),
        "plain clones compares callee names verbatim and must not group the callers:\n{plain}"
    );

    let text = cascade_on("clone-cascade", src);
    let row = |what: &str| -> Vec<String> {
        text.lines()
            .find(|l| l.starts_with(what))
            .unwrap_or_else(|| panic!("expected a `{what}` row:\n{text}"))
            .split('\t')
            .map(str::to_string)
            .collect()
    };
    // what score copies tokens depth unified at fn others
    let loaders = row("load_order/load_user\t");
    assert_eq!(loaders.len(), 9, "row shape: {loaders:?}");
    assert_eq!(loaders[4], "1", "depth: {loaders:?}");
    assert_eq!(loaders[5], "parse_id=parse_ident", "unified: {loaders:?}");
    let syncs = row("sync_orders/sync_users\t");
    assert_eq!(syncs[4], "2", "depth: {syncs:?}");
    assert_eq!(syncs[5], "load_order=load_user", "unified: {syncs:?}");
    assert!(
        text.contains("2 round(s) to a fixed point"),
        "summary: {text}"
    );
}

/// Without type information a name with two different bodies (`fetch` below)
/// cannot be resolved, so the cascade must never unify it — and a callee
/// outside the tree (`width` vs `rows`) is never unified at all.
#[test]
fn clones_cascade_never_unifies_ambiguous_or_external_names() {
    let text = cascade_on(
        "clone-cascade-ambiguous",
        r#"
pub mod a {
    pub fn fetch(x: &str) -> usize { x.trim().len() + x.split(',').count() }
}
pub mod b {
    pub fn fetch(x: &str) -> usize { x.trim().len() * x.split(';').count() }
}
pub fn grab(x: &str) -> usize { x.trim().len() + x.split(',').count() }
pub fn first(s: &Src, k: &str) -> usize {
    let n = fetch(k);
    let m = s.width() + n;
    s.store(m, n)?;
    m * 2 + n
}
pub fn second(s: &Src, k: &str) -> usize {
    let n = grab(k);
    let m = s.width() + n;
    s.store(m, n)?;
    m * 2 + n
}
pub fn third(s: &Src, k: &str) -> usize {
    let n = grab(k);
    let m = s.rows() + n;
    s.store(m, n)?;
    m * 2 + n
}
pub struct Walker { seen: usize }
impl Visit for Walker {
    fn visit_const(&mut self, n: &Node) { self.seen += n.size(); self.walk(n); }
    fn visit_static(&mut self, n: &Node) { self.seen += n.size(); self.walk(n); }
}
"#,
    );
    assert!(
        text.contains("0 cascade group(s)") && text.contains("0 near pair(s)"),
        "`fetch` is ambiguous and `width`/`rows` are external — nothing may group:\n{text}"
    );
    // `grab` shares a body with one `fetch`, but `fetch` has two bodies, so
    // that is not one body under two names; and `visit_const`/`visit_static`
    // are named by the trait they implement, so they cannot become one.
    assert!(
        text.contains("0 seed set(s)"),
        "an ambiguous name is never a seed:\n{text}"
    );
    assert!(
        !text.contains("## "),
        "empty sections print no header in TSV:\n{text}"
    );
}

/// The cascade's reading of `near-clones`: `refund` and `credit` differ in
/// which copy of a helper they call *and* in one literal. `near-clones` sees
/// two differences and the cascade sees one plus a unification; `groups`
/// cannot have them (they are not identical), so `near` does, naming both.
/// The helper pair is the seed, and it unlocks that row.
#[test]
fn clones_cascade_near_pairs_and_seeds() {
    let text = cascade_on(
        "clone-cascade-near",
        r#"
pub fn cents_of(raw: &str) -> Option<i64> {
    raw.trim().trim_start_matches('$').replace(',', "").parse().ok()
}
pub fn to_cents(text: &str) -> Option<i64> {
    text.trim().trim_start_matches('$').replace(',', "").parse().ok()
}
pub fn refund(ledger: &Ledger, amount: &str) -> Result<i64, E> {
    let c = cents_of(amount).ok_or(E::Amount)?;
    ledger.post("refund", -c)?;
    ledger.flush()?;
    Ok(c)
}
pub fn credit(ledger: &Ledger, amount: &str) -> Result<i64, E> {
    let c = to_cents(amount).ok_or(E::Amount)?;
    ledger.post("credit", -c)?;
    ledger.flush()?;
    Ok(c)
}
"#,
    );
    let near = text
        .lines()
        .find(|l| l.starts_with("credit/refund\t") || l.starts_with("refund/credit\t"))
        .unwrap_or_else(|| panic!("expected the near pair:\n{text}"));
    // what diffs tokens unified delta at fn vs_at vs
    let cols: Vec<&str> = near.split('\t').collect();
    assert_eq!(cols.len(), 9, "near row shape: {near}");
    assert_eq!(cols[1], "1", "one difference left after unifying: {near}");
    assert_eq!(cols[3], "cents_of=to_cents", "unified: {near}");
    assert!(
        cols[4].contains("refund") && cols[4].contains("credit"),
        "delta names the literal: {near}"
    );

    let seed = text
        .lines()
        .find(|l| l.starts_with("cents_of=to_cents\t"))
        .unwrap_or_else(|| panic!("expected the seed row:\n{text}"));
    // what unlocks copies tokens at fn others
    let cols: Vec<&str> = seed.split('\t').collect();
    assert_eq!(cols.len(), 7, "seed row shape: {seed}");
    assert_eq!(cols[1], "1", "the seed unlocks the near pair: {seed}");
    assert_eq!(cols[2], "2", "copies: {seed}");

    assert!(
        text.contains("## near") && text.contains("## seeds"),
        "{text}"
    );
    assert!(
        text.contains("--max-diff") || text.contains("max_diff=2"),
        "summary states max_diff: {text}"
    );
}

// ─── similar ───────────────────────────────────────────────────────────────

/// Run one command on one `src/lib.rs` and return stdout.
fn run_on(name: &str, src: &str, args: &[&str]) -> String {
    let dir = scratch(name);
    std::fs::write(dir.join("src/lib.rs"), src).unwrap();
    let mut all = vec!["--root", dir.to_str().unwrap()];
    all.extend_from_slice(args);
    all.push("--all-stdout");
    let out = ur().args(&all).output().unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// The Type-3 clone: a copy that gained a statement. One inserted line
/// changes the skeleton, so `clones` and `near-clones` both go quiet;
/// `similar` reports the pair, and the unrelated function stays out of it.
const EDITED_COPY: &str = r#"
pub fn import_users(db: &Db, path: &str) -> Result<usize, E> {
    let text = std::fs::read_to_string(path)?;
    let mut n = 0;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        db.insert("users", &fields)?;
        n += 1;
    }
    db.commit()?;
    Ok(n)
}
pub fn import_orders(db: &Db, path: &str) -> Result<usize, E> {
    let text = std::fs::read_to_string(path)?;
    let mut n = 0;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        log::debug!("order {}", fields.len());
        db.insert("users", &fields)?;
        n += 1;
    }
    db.commit()?;
    Ok(n)
}
pub fn checksum(bytes: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for x in bytes {
        a = (a + u32::from(*x)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}
"#;

#[test]
fn similar_reports_the_edited_copy_clones_and_near_clones_miss() {
    for check in ["clones", "near-clones"] {
        let text = run_on(&format!("similar-miss-{check}"), EDITED_COPY, &[check]);
        assert!(
            !text.contains("import_orders"),
            "{check} must stay quiet on an edited copy, or this test proves nothing:\n{text}"
        );
    }
    let text = run_on("similar-edited", EDITED_COPY, &["similar"]);
    let row = text
        .lines()
        .find(|l| l.starts_with("import_users/import_orders\t"))
        .unwrap_or_else(|| panic!("expected the pair:\n{text}"));
    // what similarity family tokens vs_tokens at fn vs_at vs via
    let cols: Vec<&str> = row.split('\t').collect();
    assert_eq!(cols.len(), 10, "row shape: {row}");
    let sim: f64 = cols[1].parse().unwrap();
    assert!((0.7..1.0).contains(&sim), "similarity: {row}");
    assert_eq!(cols[9], "free", "via: {row}");
    assert!(!text.contains("checksum"), "false pairing: {text}");
}

/// Identical copies are `clones`' finding, one-leaf drift `near-clones'`;
/// `similar` leaves both to them rather than repeating every row.
#[test]
fn similar_leaves_exact_and_near_copies_to_their_checks() {
    let text = run_on(
        "similar-owned",
        r#"
pub fn purge_users(d: &D, n: usize) -> Result<usize, E> {
    let rows = d.query("DELETE FROM users WHERE age > ?", n)?;
    let logged = d.audit("purge", rows)?;
    Ok(rows + logged)
}
pub fn purge_users_again(x: &D, m: usize) -> Result<usize, E> {
    let rows = x.query("DELETE FROM users WHERE age > ?", m)?;
    let logged = x.audit("purge", rows)?;
    Ok(rows + logged)
}
pub fn purge_orders(d: &D, n: usize) -> Result<usize, E> {
    let rows = d.query("DELETE FROM orders WHERE age > ?", n)?;
    let logged = d.audit("purge", rows)?;
    Ok(rows + logged)
}
"#,
        &["similar", "--threshold", "0.1", "--min-tokens", "8"],
    );
    assert!(
        text.contains("0 similar pair(s)"),
        "exact and one-leaf copies belong to clones / near-clones:\n{text}"
    );
}

/// Hashed by hand with fixed seeds: two runs on one tree print the same rows,
/// which is what lets the check sit beside the others rather than flicker.
#[test]
fn similar_is_deterministic() {
    let a = run_on(
        "similar-det-a",
        EDITED_COPY,
        &["similar", "--threshold", "0.3"],
    );
    let b = run_on(
        "similar-det-b",
        EDITED_COPY,
        &["similar", "--threshold", "0.3"],
    );
    let rows = |t: &str| -> Vec<String> {
        t.lines()
            .filter(|l| l.contains('\t'))
            // The scratch directory differs between the two runs.
            .map(|l| {
                l.replace("similar-det-a", "X")
                    .replace("similar-det-b", "X")
            })
            .collect()
    };
    assert!(!rows(&a).is_empty(), "{a}");
    assert_eq!(rows(&a), rows(&b));
}

/// `audit` gates on the top tier of the ranked checks. Before this, five
/// row-gating checks returning zero meant `exit 0` on a tree whose
/// `error-swallows` section held a real defect.
#[test]
fn audit_gates_on_top_tier_of_ranked_checks() {
    let dir = scratch("audit-gate-on");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
// `#[allow(dead_code)]` so the dead-code check stays silent and the exit
// code isolates the tier under test.
#[allow(dead_code)]
pub fn settle(db: &Db, id: u64) {
    // A discarded external mutation: the gating tier.
    let _ = db.query("DELETE FROM events WHERE id = $1").bind(id).execute();
}
"#,
    )
    .unwrap();
    let out = ur()
        .args(["--root", dir.to_str().unwrap(), "audit", "--all-stdout"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(
        out.status.code(),
        Some(1),
        "a discarded DELETE must hold the loop open: {text}"
    );
    assert!(
        text.contains("exit 1: error-swallows"),
        "summary should say the gate is held: {text}"
    );
    // The section *header* also names the threshold, so match the summary's
    // own phrasing or this passes on every tree.
    assert!(
        text.contains("(discarded external effects"),
        "the error-swallows summary should report a gating tier: {text}"
    );
}

/// The converse: a tree whose only swallows are deliberate cause-collapsing
/// must not hold the loop open, or the gate is one nobody can clear.
#[test]
fn audit_does_not_gate_on_deliberate_sanitization() {
    let dir = scratch("audit-gate-off");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
#[allow(dead_code)]
pub fn verify(raw: &[u8]) -> Result<Id, Bad> {
    Id::from_slice(raw).map_err(|_| Bad::Malformed)
}
#[allow(dead_code)]
pub fn decode_count(text: &str) -> Result<u32, Bad> {
    text.parse::<u32>().map_err(|_| Bad::Malformed)
}
"#,
    )
    .unwrap();
    let out = ur()
        .args(["--root", dir.to_str().unwrap(), "audit", "--all-stdout"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(
        out.status.code(),
        Some(0),
        "collapsing a decode cause is correct and must not gate: {text}"
    );
    assert!(
        !text.contains("(discarded external effects"),
        "no row should have reached the gating tier: {text}"
    );
}

// ─── error-swallows ────────────────────────────────────────────────────────

/// The list is long and converts at a few percent, so order is the product.
/// A discarded external mutation must outrank a deliberately-collapsed decode
/// error no matter where either sits in the file.
#[test]
fn error_swallows_ranks_discarded_effects_first() {
    let out = ur_stdout_allow_findings(&["--root", FIXTURE, "error-swallows"]);
    let scores: Vec<f64> = rows_of(&out)
        .iter()
        .filter_map(|l| l.split('\t').nth(1)?.parse().ok())
        .collect();
    assert!(scores.len() > 1, "expected several ranked rows");
    assert!(
        scores.windows(2).all(|w| w[0] >= w[1]),
        "rows are not in descending score order: {scores:?}"
    );
}

#[test]
fn error_swallows_finds_methods() {
    ur().args(["--root", FIXTURE, "error-swallows"])
        .assert()
        .success()
        .stdout(contains(".ok"))
        .stdout(contains(".unwrap_or_default"));
}

#[test]
fn error_swallows_include_unwrap_or() {
    ur().args(["--root", FIXTURE, "error-swallows", "--include-unwrap-or"])
        .assert()
        .success();
}

#[test]
fn error_swallows_finds_match_err_wild() {
    ur().args(["--root", FIXTURE, "error-swallows"])
        .assert()
        .success()
        .stdout(contains("match-err-wild"));
}

#[test]
fn error_swallows_finds_if_let_ok() {
    ur().args(["--root", FIXTURE, "error-swallows"])
        .assert()
        .success()
        .stdout(contains("if-let-ok"));
}

#[test]
fn error_swallows_finds_let_underscore() {
    ur().args(["--root", FIXTURE, "error-swallows"])
        .assert()
        .success()
        .stdout(contains("let-_"));
}

#[test]
fn error_swallows_finds_while_let_ok() {
    ur().args(["--root", FIXTURE, "error-swallows"])
        .assert()
        .success()
        .stdout(contains("while-let-ok"));
}

#[test]
fn error_swallows_finds_map_err_wildcard() {
    ur().args(["--root", FIXTURE, "error-swallows"])
        .assert()
        .success()
        .stdout(contains(".map_err"));
}

// Exercises parse_dir's read-failure / parse-failure error paths.
#[test]
fn parse_failure_surfaces_in_summary() {
    let tmp = std::env::temp_dir().join("unruster-parse-fail");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("src")).unwrap();
    std::fs::write(tmp.join("src/main.rs"), "fn x() { unclosed").unwrap();
    let out = ur()
        .args(["--root", tmp.to_str().unwrap(), "inventory"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("parse failed") || stderr.contains("1 parse errors"),
        "expected parse-failure warning, got:\n{}",
        stderr
    );
}

// Exercises NameIndex glob-import resolution path in semantic.rs.
#[test]
fn type_refs_via_glob_import() {
    let tmp = std::env::temp_dir().join("unruster-glob-import");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("src")).unwrap();
    std::fs::write(
        tmp.join("src/main.rs"),
        "pub mod m { pub struct Thing; }\n\
         use crate::m::*;\n\
         fn use_thing() { let _: Thing; }\n\
         fn main() { use_thing(); }",
    )
    .unwrap();
    ur().args(["--root", tmp.to_str().unwrap(), "type-refs", "Thing"])
        .assert()
        .success();
}

#[test]
fn callers_by_module_groups() {
    ur().args([
        "--root",
        FIXTURE,
        "callers",
        "--by",
        "module",
        "Document::new",
    ])
    .assert()
    .success();
}

#[test]
fn callers_dot_method_form() {
    ur().args(["--root", FIXTURE, "callers", ".touch"])
        .assert()
        .success();
}

#[test]
fn callers_double_colon_form_skips_methods() {
    ur().args(["--root", FIXTURE, "callers", "::new"])
        .assert()
        .success();
}

#[test]
fn callees_summary_mode() {
    ur().args(["--root", FIXTURE, "--summary", "callees", "main"])
        .assert()
        .success();
}

#[test]
fn variants_summary_mode() {
    ur().args(["--root", FIXTURE, "--summary", "variants", "Token"])
        .assert()
        .success();
}

#[test]
fn fields_summary_mode() {
    ur().args(["--root", FIXTURE, "--summary", "fields", "Document"])
        .assert()
        .success();
}

#[test]
fn impls_summary_mode() {
    ur().args(["--root", FIXTURE, "--summary", "impls"])
        .assert()
        .success();
}

#[test]
fn type_refs_summary_mode() {
    ur().args(["--root", FIXTURE, "--summary", "type-refs", "Document"])
        .assert()
        .success();
}

#[test]
fn metrics_invalid_sort_rejected_by_clap() {
    ur().args(["--root", FIXTURE, "metrics", "--sort", "bogus"])
        .assert()
        .failure()
        .stderr(contains("invalid value 'bogus'"));
}

#[test]
fn callers_unknown_symbol_emits_note() {
    let out = ur()
        .args(["--root", FIXTURE, "callers", "nonexistent_xyz"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("not defined") || stderr.contains("0 call"));
}

#[test]
fn variants_unknown_enum_warns_and_exits_2() {
    ur().args(["--root", FIXTURE, "variants", "NotAnEnum"])
        .assert()
        .failure()
        .code(2)
        .stdout(predicates::str::contains("no enum `NotAnEnum`"));
}

#[test]
fn catch_all_unknown_enum_warns_and_exits_2() {
    ur().args(["--root", FIXTURE, "catch-all-arms", "NotAnEnum"])
        .assert()
        .failure()
        .code(2)
        .stdout(predicates::str::contains("no enum `NotAnEnum`"));
}

#[test]
fn parallel_matches_unknown_enum_warns_and_exits_2() {
    ur().args(["--root", FIXTURE, "parallel-matches", "NotAnEnum"])
        .assert()
        .failure()
        .code(2)
        .stdout(predicates::str::contains("no enum `NotAnEnum`"));
}

#[test]
fn dead_code_scope_all() {
    ur().args(["--root", FIXTURE, "--scope", "all", "dead-code"])
        .assert()
        .success();
}

// ─── pass-through ──────────────────────────────────────────────────────────

#[test]
fn pass_through_finds_wrapper() {
    ur().args(["--root", FIXTURE, "pass-through"])
        .assert()
        .success()
        .stdout(contains("wrapper"));
}

// ─── casts ─────────────────────────────────────────────────────────────────

#[test]
fn casts_finds_narrowing() {
    ur().args(["--root", FIXTURE, "casts"])
        .assert()
        .success()
        .stdout(contains("narrow-int"));
}

#[test]
fn casts_class_filter() {
    ur().args(["--root", FIXTURE, "casts", "--class", "narrow-int"])
        .assert()
        .success()
        .stdout(contains("narrow-int"));
}

#[test]
fn casts_by_fn_groups() {
    ur().args(["--root", FIXTURE, "casts", "--by", "fn"])
        .assert()
        .success();
}

#[test]
fn casts_no_widen() {
    ur().args(["--root", FIXTURE, "casts", "--hide-widen"])
        .assert()
        .success();
}

#[test]
fn casts_class_signed_flip_and_narrow_float() {
    ur().args(["--root", FIXTURE, "casts"])
        .assert()
        .success()
        .stdout(contains("signed-flip"))
        .stdout(contains("narrow-float"))
        .stdout(contains("ptr"));
}

#[test]
fn casts_by_file_groups() {
    ur().args(["--root", FIXTURE, "casts", "--by", "file"])
        .assert()
        .success();
}

#[test]
fn casts_by_module_groups() {
    ur().args(["--root", FIXTURE, "casts", "--by", "module"])
        .assert()
        .success();
}

// ─── conversions / conversion-pairs ────────────────────────────────────────

#[test]
fn conversions_finds_methods() {
    ur().args(["--root", FIXTURE, "conversions"])
        .assert()
        .success()
        .stdout(contains(".to_string"));
}

#[test]
fn conversions_by_fn_top() {
    ur().args(["--root", FIXTURE, "conversions", "--by", "fn", "--top", "5"])
        .assert()
        .success();
}

#[test]
fn conversions_by_file_top() {
    ur().args([
        "--root",
        FIXTURE,
        "conversions",
        "--by",
        "file",
        "--top",
        "3",
    ])
    .assert()
    .success();
}

#[test]
fn conversions_by_module_top() {
    ur().args(["--root", FIXTURE, "conversions", "--by", "module"])
        .assert()
        .success();
}

#[test]
fn conversions_kind_filter() {
    ur().args([
        "--root",
        FIXTURE,
        "conversions",
        "--kind",
        ".to_string,.into",
    ])
    .assert()
    .success();
}

#[test]
fn conversion_pairs_finds_bidirectional() {
    ur().args(["--root", FIXTURE, "conversion-pairs"])
        .assert()
        .success()
        .stdout(contains("Document"))
        .stdout(contains("LegacyDoc"));
}

// ─── stringly ──────────────────────────────────────────────────────────────

#[test]
fn stringly_default_finds_cmp_and_match() {
    ur().args(["--root", FIXTURE, "stringly"])
        .assert()
        .success()
        .stdout(contains("cmp-eq"))
        .stdout(contains("match-lit"));
}

#[test]
fn stringly_include_substring() {
    ur().args(["--root", FIXTURE, "stringly", "--include-substring"])
        .assert()
        .success();
}

#[test]
fn stringly_by_fn() {
    ur().args(["--root", FIXTURE, "stringly", "--by", "fn"])
        .assert()
        .success();
}

#[test]
fn stringly_include_map_keys() {
    ur().args(["--root", FIXTURE, "stringly", "--include-map-keys"])
        .assert()
        .success()
        .stdout(contains("map-lit-key"));
}

// (Was `stringly_substr_via_starts_with` — exact duplicate of
// `stringly_include_substring`. Removed.)

#[test]
fn stringly_by_file_groups() {
    ur().args(["--root", FIXTURE, "stringly", "--by", "file"])
        .assert()
        .success();
}

#[test]
fn stringly_by_module_groups() {
    ur().args(["--root", FIXTURE, "stringly", "--by", "module"])
        .assert()
        .success();
}

// ─── scope / cfg / summary ─────────────────────────────────────────────────

#[test]
fn scope_all_includes_tests_module() {
    ur().args([
        "--root",
        FIXTURE,
        "--scope",
        "all",
        "inventory",
        "--kind",
        "fn",
    ])
    .assert()
    .success()
    .stdout(contains("it_runs"));
}

#[test]
fn scope_production_excludes_tests_module() {
    let out = ur()
        .args([
            "--root",
            FIXTURE,
            "--scope",
            "production",
            "inventory",
            "--kind",
            "fn",
        ])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(!s.contains("it_runs"));
}

#[test]
fn scope_tests_includes_test_module() {
    ur().args([
        "--root",
        FIXTURE,
        "--scope",
        "tests",
        "inventory",
        "--kind",
        "fn",
    ])
    .assert()
    .success();
}

#[test]
fn cfg_flag_accepted() {
    ur().args(["--root", FIXTURE, "--cfg", "feature=test", "inventory"])
        .assert()
        .success();
}

#[test]
fn cfg_feature_gpu_keeps_gpu_only() {
    ur().args([
        "--root",
        FIXTURE,
        "--cfg",
        "feature=gpu",
        "inventory",
        "--kind",
        "fn",
    ])
    .assert()
    .success()
    .stdout(contains("gpu_only"));
}

#[test]
fn cfg_feature_gpu_strips_cpu_only() {
    let out = ur()
        .args([
            "--root",
            FIXTURE,
            "--cfg",
            "feature=gpu",
            "inventory",
            "--kind",
            "fn",
        ])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        !s.contains("cpu_only"),
        "cpu_only should be stripped, got:\n{}",
        s
    );
}

#[test]
fn cfg_default_keeps_both_unknown_features() {
    ur().args(["--root", FIXTURE, "inventory", "--kind", "fn"])
        .assert()
        .success()
        .stdout(contains("gpu_only"))
        .stdout(contains("cpu_only"));
}

#[test]
fn cfg_multi_flags_unix_macos() {
    ur().args([
        "--root",
        FIXTURE,
        "--cfg",
        "unix",
        "--cfg",
        "target_os=macos",
        "inventory",
        "--kind",
        "fn",
    ])
    .assert()
    .success()
    .stdout(contains("macos_only"));
}

#[test]
fn cfg_any_keeps_with_gpu() {
    ur().args([
        "--root",
        FIXTURE,
        "--cfg",
        "feature=gpu",
        "inventory",
        "--kind",
        "fn",
    ])
    .assert()
    .success()
    .stdout(contains("any_gfx_backend"));
}

#[test]
fn cfg_any_keeps_with_metal_too() {
    ur().args([
        "--root",
        FIXTURE,
        "--cfg",
        "feature=metal",
        "inventory",
        "--kind",
        "fn",
    ])
    .assert()
    .success()
    .stdout(contains("any_gfx_backend"));
}

#[test]
fn cfg_not_inverts() {
    let out = ur()
        .args([
            "--root",
            FIXTURE,
            "--cfg",
            "feature=no_color",
            "inventory",
            "--kind",
            "fn",
        ])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        !s.contains("with_color"),
        "with_color should be stripped under --cfg feature=no_color"
    );
}

#[test]
fn cfg_quoted_value_parses() {
    // `--cfg feature="gpu"` (with quotes) should behave the same as bare.
    ur().args([
        "--root",
        FIXTURE,
        "--cfg",
        "feature=\"gpu\"",
        "inventory",
        "--kind",
        "fn",
    ])
    .assert()
    .success()
    .stdout(contains("gpu_only"));
}

#[test]
fn cfg_multi_flags_not_macos_strips() {
    let out = ur()
        .args([
            "--root",
            FIXTURE,
            "--cfg",
            "unix",
            "--cfg",
            "target_os=linux",
            "inventory",
            "--kind",
            "fn",
        ])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(!s.contains("macos_only"));
}

#[test]
fn cfg_invalid_scope_errors() {
    ur().args(["--root", FIXTURE, "--scope", "bogus", "inventory"])
        .assert()
        .failure();
}

#[test]
fn summary_suppresses_rows() {
    let out = ur()
        .args(["--root", FIXTURE, "--summary", "inventory"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    // Summary mode suppresses per-row stdout; nothing on stdout, summary on stderr.
    assert!(
        stdout.trim().is_empty(),
        "summary should suppress stdout, got:\n{}",
        stdout
    );
}

// ════════════════════════════════════════════════════════════════════════════
//  --summary parity tests: every subcommand must silence stdout under --summary.
// ════════════════════════════════════════════════════════════════════════════

#[test]
fn inventory_summary_mode() {
    assert_summary_silent_stdout(&["--root", FIXTURE, "--summary", "inventory"]);
}

#[test]
fn callers_summary_mode() {
    assert_summary_silent_stdout(&["--root", FIXTURE, "--summary", "callers", "Document::new"]);
}

#[test]
fn field_uses_summary_mode() {
    assert_summary_silent_stdout(&[
        "--root",
        FIXTURE,
        "--summary",
        "field-uses",
        "Document",
        "transform",
    ]);
}

#[test]
fn takes_mut_summary_mode() {
    assert_summary_silent_stdout(&["--root", FIXTURE, "--summary", "takes-mut", "Document"]);
}

#[test]
fn metrics_summary_mode() {
    assert_summary_silent_stdout(&["--root", FIXTURE, "--summary", "metrics"]);
}

#[test]
fn dead_code_summary_mode() {
    assert_summary_silent_stdout(&["--root", FIXTURE, "--summary", "dead-code"]);
}

#[test]
fn catch_all_arms_summary_mode() {
    assert_summary_silent_stdout(&["--root", FIXTURE, "--summary", "catch-all-arms", "Token"]);
}

#[test]
fn parallel_matches_summary_mode() {
    assert_summary_silent_stdout(&["--root", FIXTURE, "--summary", "parallel-matches", "Token"]);
}

#[test]
fn error_swallows_summary_mode() {
    assert_summary_silent_stdout(&["--root", FIXTURE, "--summary", "error-swallows"]);
}

#[test]
fn pass_through_summary_mode() {
    assert_summary_silent_stdout(&["--root", FIXTURE, "--summary", "pass-through"]);
}

#[test]
fn casts_summary_mode() {
    assert_summary_silent_stdout(&["--root", FIXTURE, "--summary", "casts"]);
}

#[test]
fn conversions_summary_mode() {
    assert_summary_silent_stdout(&["--root", FIXTURE, "--summary", "conversions"]);
}

#[test]
fn conversion_pairs_summary_mode() {
    assert_summary_silent_stdout(&["--root", FIXTURE, "--summary", "conversion-pairs"]);
}

#[test]
fn stringly_summary_mode() {
    assert_summary_silent_stdout(&["--root", FIXTURE, "--summary", "stringly"]);
}

// ════════════════════════════════════════════════════════════════════════════
//  inventory --vis and --kind: cover all values, not just the most common.
// ════════════════════════════════════════════════════════════════════════════

#[test]
fn inventory_vis_crate() {
    ur().args(["--root", FIXTURE, "inventory", "--vis", "crate"])
        .assert()
        .success();
}

#[test]
fn inventory_vis_priv() {
    ur().args(["--root", FIXTURE, "inventory", "--vis", "priv"])
        .assert()
        .success();
}

#[test]
fn inventory_vis_unknown_rejected_by_clap() {
    ur().args(["--root", FIXTURE, "inventory", "--vis", "bogus"])
        .assert()
        .failure()
        .stderr(contains("invalid value 'bogus'"));
}

#[test]
fn inventory_kind_trait() {
    ur().args(["--root", FIXTURE, "inventory", "--kind", "trait"])
        .assert()
        .success()
        .stdout(contains("Render"));
}

#[test]
fn inventory_kind_impl() {
    ur().args(["--root", FIXTURE, "inventory", "--kind", "impl"])
        .assert()
        .success();
}

#[test]
fn inventory_kind_mod() {
    ur().args(["--root", FIXTURE, "inventory", "--kind", "mod"])
        .assert()
        .success()
        .stdout(contains("inner"));
}

#[test]
fn inventory_kind_const() {
    ur().args(["--root", FIXTURE, "inventory", "--kind", "const"])
        .assert()
        .success();
}

#[test]
fn inventory_kind_static() {
    ur().args(["--root", FIXTURE, "inventory", "--kind", "static"])
        .assert()
        .success();
}

#[test]
fn inventory_kind_type() {
    ur().args(["--root", FIXTURE, "inventory", "--kind", "type"])
        .assert()
        .success()
        .stdout(contains("Doc"));
}

#[test]
fn inventory_kind_trait_fn() {
    ur().args(["--root", FIXTURE, "inventory", "--kind", "trait-fn"])
        .assert()
        .success();
}

#[test]
fn inventory_kind_impl_fn() {
    ur().args(["--root", FIXTURE, "inventory", "--kind", "impl-fn"])
        .assert()
        .success();
}

#[test]
fn inventory_tree_with_vis() {
    // Cross-flag combo: tree + vis. Catches per-flag composition regressions.
    ur().args(["--root", FIXTURE, "inventory", "--tree", "--vis", "pub"])
        .assert()
        .success()
        .stdout(contains("crate"));
}

// ════════════════════════════════════════════════════════════════════════════
//  field-uses kind filters: all three should be tested, not just --kind write.
// ════════════════════════════════════════════════════════════════════════════

#[test]
fn field_uses_reads_only_filter() {
    // Only the read rows should appear; writes/inits filtered out.
    let out = ur_stdout(&[
        "--root",
        FIXTURE,
        "field-uses",
        "Document",
        "transform",
        "--kind",
        "read",
    ]);
    for line in rows_of(&out) {
        let first_col = line.split('\t').next().unwrap_or("");
        assert_eq!(first_col, "read", "non-read row leaked through: {:?}", line);
    }
}

#[test]
fn field_uses_inits_only_filter() {
    let out = ur_stdout(&[
        "--root",
        FIXTURE,
        "field-uses",
        "Document",
        "transform",
        "--kind",
        "init",
    ]);
    for line in rows_of(&out) {
        let first_col = line.split('\t').next().unwrap_or("");
        assert_eq!(first_col, "init", "non-init row leaked through: {:?}", line);
    }
}

#[test]
fn field_uses_unknown_type_no_results_exits_2() {
    // Querying a non-existent type: zero data rows, an explanation, exit 2.
    let out = ur()
        .args(["--root", FIXTURE, "field-uses", "NoSuchType", "no_field"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        !s.lines().any(|l| l.contains('\t')),
        "expected no data rows for an unknown type:\n{}",
        s
    );
    assert!(s.contains("NoSuchType"), "no explanation printed:\n{}", s);
    assert_eq!(out.status.code(), Some(2));
}

// ════════════════════════════════════════════════════════════════════════════
//  metrics: --sort params and --top behavior.
// ════════════════════════════════════════════════════════════════════════════

#[test]
fn metrics_sort_params() {
    ur().args(["--root", FIXTURE, "metrics", "--sort", "params"])
        .assert()
        .success()
        .stdout(contains("params:"));
}

#[test]
fn metrics_top_truncates() {
    // --top 1 should yield at most 1 fn row + at most 1 struct row + at most 1 enum row.
    let out = ur_stdout(&["--root", FIXTURE, "metrics", "--top", "1"]);
    let fn_rows = rows_of(&out)
        .into_iter()
        .filter(|l| l.starts_with("fn\t"))
        .count();
    let struct_rows = rows_of(&out)
        .into_iter()
        .filter(|l| l.starts_with("struct\t"))
        .count();
    let enum_rows = rows_of(&out)
        .into_iter()
        .filter(|l| l.starts_with("enum\t"))
        .count();
    assert!(fn_rows <= 1, "fn rows {} > 1", fn_rows);
    assert!(struct_rows <= 1, "struct rows {} > 1", struct_rows);
    assert!(enum_rows <= 1, "enum rows {} > 1", enum_rows);
}

// ════════════════════════════════════════════════════════════════════════════
//  Unknown-input warnings for commands that take a name argument.
// ════════════════════════════════════════════════════════════════════════════

#[test]
fn fields_unknown_type_warns_and_exits_2() {
    let out = ur()
        .args(["--root", FIXTURE, "fields", "NoSuchStruct"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stdout);
    assert!(
        stderr.contains("no struct with named fields `NoSuchStruct`"),
        "expected unknown-struct warning, got:\n{}",
        stderr
    );
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn impls_unknown_of_no_results_but_success() {
    let out = ur_stdout(&["--root", FIXTURE, "impls", "--of", "NoSuchType"]);
    assert!(rows_of(&out).is_empty());
}

#[test]
fn impls_unknown_trait_no_results_but_success() {
    let out = ur_stdout(&["--root", FIXTURE, "impls", "--trait", "NoSuchTrait"]);
    assert!(rows_of(&out).is_empty());
}

// ════════════════════════════════════════════════════════════════════════════
//  Output-shape assertions (catches row-count or column-shuffle regressions).
// ════════════════════════════════════════════════════════════════════════════

#[test]
fn inventory_kind_struct_row_shape() {
    // Five tab-separated columns: kind, vis, loc, name, file:line — the same
    // five `outline` emits, so one parser reads both listings.
    let out = ur_stdout(&["--root", FIXTURE, "inventory", "--kind", "struct"]);
    assert!(
        !rows_of(&out).is_empty(),
        "expected at least one struct row"
    );
    assert_tsv_cols(&out, 5);
}

/// `--attrs` prints each field's attributes; without it the column is absent
/// and a line says there is something to show. What a session wanted from
/// `fields` was whether `unrouted` carried `skip_serializing_if`, and it went
/// to `grep -B1` for it.
#[test]
fn fields_attrs_prints_attributes_and_is_offered_when_there_are_some() {
    let dir = scratch("fields-attrs");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub struct RouteReport {\n\
             /// Doc comments are not attributes worth a column.\n\
             #[serde(skip_serializing_if = \"Vec::is_empty\", default)]\n\
             pub unrouted: Vec<String>,\n\
             #[serde(rename = \"a, b\")]\n\
             pub vias: usize,\n\
             pub routed: u32,\n\
         }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let plain = ur()
        .args(["--root", root, "fields", "RouteReport"])
        .output()
        .unwrap();
    assert_tsv_cols(&plain.stdout, 7);
    assert!(String::from_utf8_lossy(&plain.stderr).contains("2 of these field(s) carry attributes"));

    let out = ur_stdout(&["--root", root, "fields", "RouteReport", "--attrs"]);
    assert_tsv_cols(&out, 8);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains("\t#[serde(skip_serializing_if = \"Vec::is_empty\", default)]"),
        "{s}"
    );
    // A string literal is printed as written, not re-spaced.
    assert!(s.contains("#[serde(rename = \"a, b\")]"), "{s}");
    assert!(!s.contains("#[doc"), "{s}");
    assert!(
        s.lines()
            .any(|l| l.starts_with("pub\trouted\t") && l.ends_with("\t—")),
        "{s}"
    );

    // The column is an annotation: it does not change which finding a row is.
    let fp = |args: &[&str]| -> Vec<String> {
        rows_of(&ur_stdout(args))
            .iter()
            .map(|r| r.rsplit('\t').next().unwrap().to_string())
            .collect()
    };
    assert_eq!(
        fp(&["--root", root, "--fingerprints", "fields", "RouteReport"]),
        fp(&[
            "--root",
            root,
            "--fingerprints",
            "fields",
            "RouteReport",
            "--attrs"
        ]),
    );
}

#[test]
fn fields_row_shape() {
    // Every row: vis, name, type, r:N, w:M, i:K, file:line  → 7 cols.
    let out = ur_stdout(&["--root", FIXTURE, "fields", "Document"]);
    assert!(!rows_of(&out).is_empty());
    assert_tsv_cols(&out, 7);
}

#[test]
fn variants_def_row_shape() {
    // def rows: "def", "Enum::Variant", shape, file:line → 4 cols.
    let out = ur_stdout(&["--root", FIXTURE, "variants", "Token"]);
    let def_rows: Vec<_> = rows_of(&out)
        .into_iter()
        .filter(|l| l.starts_with("def\t"))
        .collect();
    assert!(!def_rows.is_empty());
    for line in def_rows {
        assert_eq!(
            line.split('\t').count(),
            4,
            "def row col-count drift: {:?}",
            line
        );
    }
}

#[test]
fn casts_row_shape() {
    // class, src, dst, context, file:line → 5 cols.
    let out = ur_stdout(&["--root", FIXTURE, "casts"]);
    assert!(!rows_of(&out).is_empty());
    assert_tsv_cols(&out, 5);
}

#[test]
fn conversions_row_shape() {
    // kind, target, context, file:line → 4 cols.
    let out = ur_stdout(&["--root", FIXTURE, "conversions"]);
    assert!(!rows_of(&out).is_empty());
    assert_tsv_cols(&out, 4);
}

#[test]
fn stringly_row_shape() {
    // class, literal, context, file:line → 4 cols.
    let out = ur_stdout(&["--root", FIXTURE, "stringly"]);
    assert!(!rows_of(&out).is_empty());
    assert_tsv_cols(&out, 4);
}

#[test]
fn casts_class_filter_excludes_others() {
    // Filter to narrow-int — output must have only "narrow-int" in class column.
    let out = ur_stdout(&["--root", FIXTURE, "casts", "--class", "narrow-int"]);
    for line in rows_of(&out) {
        let c = line.split('\t').next().unwrap_or("");
        assert_eq!(c, "narrow-int", "non-narrow-int class leaked: {:?}", line);
    }
}

#[test]
fn casts_no_widen_excludes_widen_classes() {
    let out = ur_stdout(&["--root", FIXTURE, "casts", "--hide-widen"]);
    for line in rows_of(&out) {
        let c = line.split('\t').next().unwrap_or("");
        assert!(
            c != "widen-int" && c != "widen-float",
            "widening leaked: {:?}",
            line
        );
    }
}

// ════════════════════════════════════════════════════════════════════════════
//  Playbook chains: compose the workflows documented in --help long_about.
// ════════════════════════════════════════════════════════════════════════════

#[test]
fn playbook_extract_trait_audit() {
    // From --help: "EXTRACT A TRAIT" workflow uses takes-mut + type-refs +
    // callers + inventory. Each must produce evidence for Document.
    let mut_takers = ur_stdout(&["--root", FIXTURE, "takes-mut", "Document"]);
    assert!(!rows_of(&mut_takers).is_empty(), "no &mut Document takers");

    let refs = ur_stdout(&["--root", FIXTURE, "type-refs", "Document"]);
    assert!(!rows_of(&refs).is_empty(), "no Document type refs");

    let methods = ur_stdout(&["--root", FIXTURE, "inventory", "--kind", "impl-fn"]);
    let doc_methods: Vec<_> = rows_of(&methods)
        .into_iter()
        .filter(|l| l.contains("Document::"))
        .collect();
    assert!(!doc_methods.is_empty(), "no Document methods in inventory");
}

#[test]
fn playbook_match_to_polymorphism() {
    // From --help: "REPLACE ENUM-MATCH WITH POLYMORPHISM" — parallel-matches
    // should surface ≥2 match sites covering the same variant set.
    let out = ur_stdout(&["--root", FIXTURE, "parallel-matches", "Token"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains("2 site(s)") || s.contains("3 site(s)") || s.contains("4 site(s)"),
        "expected at least one group with ≥2 sites, got:\n{}",
        s
    );
}

#[test]
fn playbook_pub_surface_audit() {
    // From --help: "SHRINK A PUB SURFACE" — inventory --vis pub + dead-code --pub-only.
    let inv = ur_stdout(&[
        "--root",
        FIXTURE,
        "inventory",
        "--vis",
        "pub",
        "--kind",
        "fn",
    ]);
    assert!(!rows_of(&inv).is_empty(), "no pub fns in inventory");

    // dead-code may legitimately find 0 (clean tree) — just assert it ran.
    ur().args([
        "--root",
        FIXTURE,
        "--scope",
        "all",
        "dead-code",
        "--pub-only",
    ])
    .assert()
    .success();
}

// ════════════════════════════════════════════════════════════════════════════
//  `tests` subcommand itself.
// ════════════════════════════════════════════════════════════════════════════

#[test]
fn tests_lists_test_fns() {
    // Self-referential: against the unruster root, must find the fixture's
    // `#[test] fn it_runs` and direct test attrs.
    ur().args(["--root", "tests/fixtures/sample", "tests"])
        .assert()
        .success()
        .stdout(contains("it_runs"));
}

#[test]
fn tests_with_hint_includes_args() {
    // Against unruster's own tests dir, hints should expose the args fingerprint.
    ur().args(["--root", ".", "tests", "--with-hint"])
        .assert()
        .success()
        .stdout(contains("inventory"));
}

#[test]
fn tests_by_subcommand_groups() {
    // Histogram should mention inventory (heavily tested subcommand).
    ur().args(["--root", ".", "tests", "--by-subcommand"])
        .assert()
        .success()
        .stdout(contains("inventory"));
}

#[test]
fn tests_summary_mode() {
    assert_summary_silent_stdout(&["--root", ".", "--summary", "tests"]);
}

#[test]
fn tests_subcommand_names_the_tests_the_histogram_only_counted() {
    // `--by-subcommand` says `8  impls`; this says which eight. Without it the
    // only route from the count to the tests was to grep the test file for the
    // subcommand string — the locate-by-guessing this tool exists to end.
    let out = ur_stdout(&["--root", ".", "tests", "--subcommand", "impls"]);
    let rows = rows_of(&out);
    assert!(!rows.is_empty(), "expected the impls tests");
    for r in &rows {
        assert!(r.contains("impls_"), "not an impls test: {}", r);
    }
    assert_tsv_cols(&out, 3);
}

#[test]
fn tests_subcommand_count_agrees_with_the_histogram() {
    // The drill-in and the overview must not be able to disagree — a listing
    // that quietly dropped a row would be worse than no listing.
    let hist = ur_stdout(&["--root", ".", "tests", "--by-subcommand"]);
    let counted: usize = rows_of(&hist)
        .iter()
        .find(|l| l.ends_with("\timpls"))
        .and_then(|l| l.split('\t').next())
        .and_then(|n| n.parse().ok())
        .expect("expected an `impls` row in the histogram");
    let listed = rows_of(&ur_stdout(&[
        "--root",
        ".",
        "tests",
        "--subcommand",
        "impls",
    ]))
    .len();
    assert_eq!(counted, listed);
}

#[test]
fn tests_subcommand_none_lists_the_undetected_bucket() {
    // The histogram reports these as `<no detectable subcommand>`, which is not
    // a string anyone would type at a shell.
    let out = ur_stdout(&["--root", FIXTURE, "tests", "--subcommand", "none"]);
    assert!(!rows_of(&out).is_empty());
}

#[test]
fn tests_subcommand_composes_with_with_hint() {
    let out = ur_stdout(&[
        "--root",
        ".",
        "tests",
        "--subcommand",
        "outline",
        "--with-hint",
    ]);
    assert!(!rows_of(&out).is_empty());
    assert_tsv_cols(&out, 4);
}

#[test]
fn tests_subcommand_typo_suggests_the_real_one() {
    ur().args(["--root", ".", "tests", "--subcommand", "impl"])
        .assert()
        .failure()
        .code(2)
        .stdout(contains("Did you mean"))
        .stdout(contains("impls"));
}

#[test]
fn tests_subcommand_with_no_coverage_lists_what_is_covered() {
    // Distinct from a typo: the name may be a real subcommand that simply has
    // no test. An empty listing could not tell the two apart.
    ur().args(["--root", ".", "tests", "--subcommand", "zzzznotasubcommand"])
        .assert()
        .failure()
        .code(2)
        .stdout(contains("Subcommands with tests:"));
}

#[test]
fn tests_subcommand_conflicts_with_by() {
    ur().args([
        "--root",
        ".",
        "tests",
        "--by-subcommand",
        "--subcommand",
        "impls",
    ])
    .assert()
    .failure();
}

#[test]
fn tests_range_is_a_real_site_so_context_can_find_it() {
    // The range column was a hand-built `format!("{}:{}-{}")` string, which
    // meant `--context` could not locate the row and silently printed nothing.
    ur().args([
        "--root",
        ".",
        "--context",
        "1",
        "tests",
        "--subcommand",
        "impls",
    ])
    .assert()
    .success()
    .stdout(contains(">"));
}

#[test]
fn tests_json_carries_file_line_and_end_line_not_one_opaque_string() {
    let out = ur_stdout(&["--root", FIXTURE, "--json", "tests"]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("\"end_line\""), "{}", s);
    assert!(!s.contains("\"range\""), "range is still a string:\n{}", s);
}

#[test]
fn a_tests_fingerprint_survives_an_edit_above_it() {
    // The documented contract for every fingerprint: "findings key on a
    // line-number-free fingerprint, so an edit above one doesn't make it look
    // new". `tests` violated it — its range column was a `Val::Str`, so the
    // line numbers went straight into the hash.
    let tmp = std::env::temp_dir().join("unruster_tests_fp_stability");
    let src = tmp.join("src");
    std::fs::create_dir_all(&src).unwrap();
    let write = |body: &str| std::fs::write(src.join("lib.rs"), body).unwrap();
    let fp = || -> String {
        let out = ur_stdout(&[
            "--root",
            tmp.to_str().unwrap(),
            "--scope",
            "all",
            "--fingerprints",
            "tests",
        ]);
        rows_of(&out)
            .first()
            .and_then(|l| l.split('\t').next_back())
            .expect("expected one test row")
            .to_string()
    };
    write("#[test]\nfn t() { let _ = 1; }\n");
    let before = fp();
    write("\n\n\n#[test]\nfn t() { let _ = 1; }\n");
    assert_eq!(before, fp(), "fingerprint moved with the line number");
    std::fs::remove_dir_all(&tmp).ok();
}

#[test]
fn tests_row_shape_default() {
    // Default rows: attr, file:start-end, qpath  → 3 cols.
    let out = ur_stdout(&["--root", "tests/fixtures/sample", "tests"]);
    assert!(!rows_of(&out).is_empty());
    assert_tsv_cols(&out, 3);
}

#[test]
fn tests_row_shape_with_hint() {
    // With-hint rows: attr, file:start-end, qpath, hint  → 4 cols.
    let out = ur_stdout(&["--root", "tests/fixtures/sample", "tests", "--with-hint"]);
    assert!(!rows_of(&out).is_empty());
    assert_tsv_cols(&out, 4);
}

#[test]
fn playbook_field_bleed_audit() {
    // From --help: "PRIVATIZE A FIELD" — fields + field-uses --candidates.
    let f = ur_stdout(&["--root", FIXTURE, "fields", "Document"]);
    assert!(!rows_of(&f).is_empty(), "no Document fields");

    let cand = ur_stdout(&[
        "--root",
        FIXTURE,
        "field-uses",
        "Document",
        "transform",
        "--candidates",
    ]);
    // At least one strict-confirmed and one inferred or candidate hit.
    assert!(!rows_of(&cand).is_empty(), "no candidate field uses");
}

// ════════════════════════════════════════════════════════════════════════════
//  Agent-loop surface: exit codes, --all, sealed, --spans, explain, audit,
//  --exclude, --min-confidence, --changed-since, --context, blind spots.
// ════════════════════════════════════════════════════════════════════════════

#[test]
fn fail_on_findings_exits_1_when_findings() {
    ur().args(["--root", FIXTURE, "--fail-on-findings", "error-swallows"])
        .assert()
        .failure()
        .code(1);
}

#[test]
fn fail_on_findings_exits_0_when_clean() {
    // SealedGear has no `match` wildcard arms (only a matches! site, which
    // catch-all-arms doesn't scan) → zero findings → exit 0.
    ur().args([
        "--root",
        FIXTURE,
        "--fail-on-findings",
        "catch-all-arms",
        "SealedGear",
    ])
    .assert()
    .success();
}

#[test]
fn exclude_glob_drops_files() {
    // Excluding the whole fixture src leaves nothing to scan.
    let out = ur()
        .args(["--root", FIXTURE, "--exclude", "src/**", "inventory"])
        .output()
        .unwrap();
    assert!(
        rows_of(&out.stdout).is_empty(),
        "expected no rows with src/** excluded"
    );
}

#[test]
fn enum_coverage_all_scans_every_enum() {
    ur().args(["--root", FIXTURE, "enum-coverage", "--all"])
        .assert()
        .success()
        .stdout(contains("SealedGear"))
        .stdout(contains("Token"));
}

#[test]
fn enum_coverage_all_conflicts_with_name() {
    ur().args(["--root", FIXTURE, "enum-coverage", "Token", "--all"])
        .assert()
        .failure();
}

#[test]
fn catch_all_arms_all_prefixes_enum_column() {
    let out = ur_stdout(&["--root", FIXTURE, "catch-all-arms", "--all"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.lines().any(|l| l.starts_with("Token\t")),
        "expected enum-name column in --all rows:\n{}",
        s
    );
}

#[test]
fn parallel_matches_all_mode() {
    ur().args(["--root", FIXTURE, "parallel-matches", "--all"])
        .assert()
        .success()
        .stdout(contains("group"));
}

#[test]
fn sealed_enum_partial_site_tagged() {
    ur().args(["--root", FIXTURE, "enum-coverage", "SealedGear"])
        .assert()
        .success()
        .stdout(contains("SEALED"))
        .stdout(contains("gear_is_moving"));
}

#[test]
fn spans_flag_adds_fn_ranges() {
    let out = ur_stdout(&["--root", FIXTURE, "--spans", "error-swallows"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.lines().any(|l| l.contains('@') && l.contains('-')),
        "expected @start-end spans in context labels:\n{}",
        s
    );
}

#[test]
fn explain_prints_one_topic() {
    ur().args(["explain", "stringly"])
        .assert()
        .success()
        .stdout(contains("STRINGLY-TYPED CODE"));
}

#[test]
fn explain_lists_topics_without_arg() {
    ur().args(["explain"])
        .assert()
        .success()
        .stdout(contains("PARTIAL-ENUMERATION"));
}

#[test]
fn explain_unknown_topic_exits_2() {
    ur().args(["explain", "nosuchtopiczzz"])
        .assert()
        .failure()
        .code(2);
}

#[test]
fn audit_runs_all_sections_and_exits_1_on_findings() {
    let out = ur().args(["--root", FIXTURE, "audit"]).output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "fixtures have findings → exit 1"
    );
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("## [high]"),
        "expected severity section headers:\n{}",
        s
    );
    // The digest rides *stdout*: it is the verdict a pipe has to be able to
    // reach, not a count a reader can lose. See `Out::summary_stdout`.
    assert!(
        s.contains("(audit:"),
        "expected audit summary on stdout:\n{}",
        s
    );
}

/// `--summary` drops the rows and keeps the verdict — on stdout, where a pipe
/// can reach it.
///
/// It used to leave stdout completely empty, which made the flag useless in the
/// shape everybody writes: `unruster audit --summary | grep …` printed nothing
/// at all, silently, because the one line it produces went to stderr. Across
/// one project's sessions 50 of 71 audit runs hand-rolled that line with
/// `2>&1 | grep "audit:"` or `2>&1 | tail -2`, and `--summary` was used zero
/// times.
#[test]
fn audit_summary_mode_keeps_the_verdict_and_drops_the_rows() {
    let out = ur()
        .args(["--root", FIXTURE, "--summary", "audit"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(
        lines.len(),
        1,
        "--summary is the verdict and nothing else:\n{}",
        s
    );
    assert!(
        lines[0].starts_with("(audit:"),
        "and the verdict is the audit line:\n{}",
        s
    );
}

/// …but only `audit`'s. Every other command's summary is a *count*, and a
/// reader who lost it to `2>/dev/null` still holds a correct answer — so it
/// stays on stderr, where it has always been.
#[test]
fn summary_mode_still_silences_stdout_for_other_commands() {
    let out = ur()
        .args(["--root", FIXTURE, "--summary", "dead-code"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.trim().is_empty(),
        "expected --summary to silence stdout:\n{}",
        s
    );
    let e = String::from_utf8_lossy(&out.stderr);
    assert!(
        e.contains("candidate dead fn(s)"),
        "the count belongs on stderr:\n{}",
        e
    );
}

#[test]
fn callers_rows_carry_confidence_column() {
    let out = ur_stdout(&["--root", FIXTURE, "callers", "mark_pending"]);
    let rows = rows_of(&out);
    assert!(!rows.is_empty());
    assert!(
        rows.iter()
            .all(|l| l.contains("\tresolved\t") || l.contains("\theuristic\t")),
        "every callers row should carry a confidence column:\n{:?}",
        rows
    );
}

#[test]
fn field_uses_min_confidence_exact_drops_inferred() {
    // Document.transform has 1 ti (inferred) hit; exact-only must drop it.
    let all = ur_stdout(&["--root", FIXTURE, "field-uses", "Document", "transform"]);
    let exact = ur_stdout(&[
        "--root",
        FIXTURE,
        "field-uses",
        "Document",
        "transform",
        "--min-confidence",
        "exact",
    ]);
    assert!(
        rows_of(&exact).len() < rows_of(&all).len(),
        "exact filter should drop the type-inferred row"
    );
}

#[test]
fn changed_since_invalid_ref_exits_2() {
    ur().args([
        "--root",
        FIXTURE,
        "--changed-since",
        "no-such-ref-zzz",
        "dead-code",
    ])
    .assert()
    .failure()
    .code(2)
    .stderr(contains("git"));
}

#[test]
fn changed_since_head_runs() {
    ur().args(["--root", FIXTURE, "--changed-since", "HEAD", "dead-code"])
        .assert()
        .success();
}

/// A committed two-file tree, each file carrying one waiver that hits, with
/// only `touched.rs` dirty. The shape both `--changed-since` waiver bugs need:
/// one waiver inside the diff and one outside it, and both genuinely live.
fn scoped_waiver_repo(name: &str) -> std::path::PathBuf {
    let dir = scratch(name);
    let body = |fname: &str| {
        format!(
            "pub fn {fname}(p: &std::path::Path) {{\n    \
             let _ = std::fs::remove_file(p); // unruster: ok(error-swallows/let-_) \
             2026-01-01 — absence is fine\n}}\n"
        )
    };
    std::fs::write(dir.join("src/kept.rs"), body("kept")).unwrap();
    std::fs::write(dir.join("src/touched.rs"), body("touched")).unwrap();
    std::fs::write(dir.join("src/lib.rs"), "pub mod kept;\npub mod touched;\n").unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@t",
        "-c",
        "user.name=t",
        "commit",
        "-qm",
        "init",
    ]);
    // Dirty exactly one file, without disturbing its waiver.
    std::fs::write(
        dir.join("src/touched.rs"),
        format!("{}\npub const EDIT: u8 = 1;\n", body("touched")),
    )
    .unwrap();
    dir
}

#[test]
fn a_usage_question_says_when_the_default_scope_walked_past_the_tests() {
    // `--scope production` is right for the checks and wrong for "who uses
    // this", which is the question asked immediately before a signature
    // changes. A real session widening a struct by one field found its
    // construction sites with `grep -rn "Options {" src/ tests/`; eight of
    // ~fourteen were in `tests/`. The AST answer would have been better in
    // every way except that by default it would not have looked there — and
    // would have said so nowhere.
    let dir = scratch("scope-gap");
    std::fs::create_dir_all(dir.join("tests")).unwrap();
    std::fs::write(dir.join("src/lib.rs"), "pub struct Cfg { pub a: u8 }\n").unwrap();
    std::fs::write(
        dir.join("tests/it.rs"),
        "#[test]\nfn t() { let _ = demo::Cfg { a: 1 }; }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let err = |args: &[&str]| -> String {
        let mut full = vec!["--root", root];
        full.extend(args);
        all_output(&ur().args(&full).output().unwrap())
    };
    // A usage query nobody scoped is answered over the whole tree, and says so
    // in one line.
    let default = err(&["type-refs", "Cfg"]);
    assert!(
        default.contains("tests included by default") && !default.contains("--scope all` adds"),
        "the default should be `all`, said once:\n{}",
        default
    );
    // Narrowed on purpose: the gap is reported, briefly.
    let usage = err(&["type-refs", "Cfg", "--scope", "production"]);
    assert!(
        usage.contains("test file(s)") && usage.contains("--scope all"),
        "a usage question answered production-only in silence:\n{}",
        usage
    );
    // Asking for the wider scope by name is not then told anything about it.
    let named = err(&["type-refs", "Cfg", "--scope", "all"]);
    assert!(
        !named.contains("were not scanned") && !named.contains("by default"),
        "nagged a caller who had already widened:\n{}",
        named
    );
    // A catalogue is not a usage question: `--scope` narrowing the catalogue is
    // the flag doing its job, and saying so on every listing is the noise that
    // got the blind-spot line gated in the first place.
    assert!(
        !err(&["inventory"]).contains("were not scanned"),
        "a catalogue does not need the warning"
    );
}

#[test]
fn changed_since_asks_the_root_s_repository_and_not_the_cwd_s() {
    // The scope was computed by running git in the process CWD, so
    // `unruster -r <another checkout> --changed-since HEAD` diffed *this* repo
    // and matched nothing under `--root`: every check dropped every row and the
    // run reported clean over a tree it had not looked at. Same shape as the
    // empty-`files` guard in `main`, one layer down and without the error.
    let dir = scoped_waiver_repo("changed-since-root");
    let rows = rows_of(&ur_stdout_allow_findings(&[
        "--root",
        dir.to_str().unwrap(),
        "--changed-since",
        "HEAD",
        "--no-suppress",
        "error-swallows",
    ]));
    assert!(
        rows.iter().any(|r| r.contains("touched.rs")),
        "the changed file's items went missing:\n{:?}",
        rows
    );
    assert!(
        !rows.iter().any(|r| r.contains("kept.rs")),
        "the unchanged file was not scoped out:\n{:?}",
        rows
    );
}

#[test]
fn conversion_pairs_honours_changed_since_like_every_other_gating_check() {
    // It was the one check in the battery that never called `retain_changed`,
    // and it gates — so `audit --changed-since HEAD` exited 1 over a pair in a
    // file the caller had not touched, and the documented
    // `until unruster --fail-on-findings audit` loop could not go green no
    // matter what the caller fixed.
    let dir = scratch("conv-pairs-scope");
    std::fs::write(
        dir.join("src/kept.rs"),
        "pub struct A;\npub struct B;\n\
         impl From<A> for B { fn from(_: A) -> B { B } }\n\
         impl From<B> for A { fn from(_: B) -> A { A } }\n",
    )
    .unwrap();
    std::fs::write(dir.join("src/touched.rs"), "pub fn touched() {}\n").unwrap();
    std::fs::write(dir.join("src/lib.rs"), "pub mod kept;\npub mod touched;\n").unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@t",
        "-c",
        "user.name=t",
        "commit",
        "-qm",
        "init",
    ]);
    std::fs::write(
        dir.join("src/touched.rs"),
        "pub fn touched() {}\npub fn more() {}\n",
    )
    .unwrap();

    let root = dir.to_str().unwrap();
    let unscoped = rows_of(&ur_stdout_allow_findings(&[
        "--root",
        root,
        "conversion-pairs",
    ]));
    assert_eq!(
        unscoped.len(),
        1,
        "fixture should hold one pair:\n{:?}",
        unscoped
    );
    let scoped = rows_of(&ur_stdout_allow_findings(&[
        "--root",
        root,
        "--changed-since",
        "HEAD",
        "conversion-pairs",
    ]));
    assert!(
        scoped.is_empty(),
        "a pair in an untouched file leaked into a scoped run:\n{:?}",
        scoped
    );
}

#[test]
fn a_scoped_audit_does_not_report_out_of_scope_waivers_as_dead() {
    // Every check calls `retain_changed` *before* `retain_unsuppressed`, so
    // under `--changed-since` a waiver in an unchanged file never sees a
    // finding — its hit count is zero by construction, not by decay. Tallied
    // whole-ledger, a scoped run on unruster's own tree said "25 waiver(s) …,
    // 24 of them suppressing nothing" where the unscoped answer is 4: a line
    // that reads as a demand to delete two dozen live waivers.
    let dir = scoped_waiver_repo("scoped-waivers-audit");
    let out = ur()
        .args([
            "--root",
            dir.to_str().unwrap(),
            "--changed-since",
            "HEAD",
            "audit",
        ])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    let line = s
        .lines()
        .find(|l| l.starts_with("(audit:"))
        .unwrap_or_else(|| panic!("no audit summary in:\n{}", s));
    assert!(
        !line.contains("suppressing nothing"),
        "the waiver outside the diff was called dead:\n{}",
        line
    );
    assert!(
        line.contains("1 waiver(s) in the changed files"),
        "the count should name its scope:\n{}",
        line
    );
}

#[test]
fn waivers_honours_changed_since_on_its_rows_but_not_on_orphanhood() {
    // `--changed-since` is global and its help promises it "applies to
    // site-listing commands"; `waivers` used to fall through and list the whole
    // ledger, so it disagreed with the scoped `audit` line that sent the reader
    // over. Scoping the rows is the fix — scoping the *hit counts* would not be,
    // since it would report every waiver outside the diff as orphaned, which is
    // the bug this command exists to detect.
    let dir = scoped_waiver_repo("scoped-waivers-list");
    let root = dir.to_str().unwrap();
    let out = ur()
        .args([
            "--root",
            root,
            "--changed-since",
            "HEAD",
            "waivers",
            "--scope",
            "all",
        ])
        .output()
        .unwrap();
    let (rows, err) = (rows_of(&out.stdout), all_output(&out));
    assert_eq!(
        rows.len(),
        1,
        "expected only the changed file's waiver:\n{:?}",
        rows
    );
    assert!(rows[0].contains("touched.rs"), "{:?}", rows);
    assert!(
        err.contains("held back 1 waiver(s)"),
        "the drop was silent:\n{}",
        err
    );
    // Judged against the whole tree: the out-of-scope waiver is live, so
    // nothing is reported orphaned.
    assert!(
        err.contains("2 waiver(s) shown") || err.contains("of 2 waiver(s) shown"),
        "the ledger total should stay whole-tree:\n{}",
        err
    );
    assert!(
        err.contains("0 orphaned — earning nothing in `audit`"),
        "a live waiver outside the diff was scored as orphaned:\n{}",
        err
    );
}

#[test]
fn context_flag_prints_snippets() {
    let out = ur_stdout(&["--root", FIXTURE, "--context", "1", "casts"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.lines().any(|l| l.trim_start().starts_with('>')),
        "expected `>`-marked snippet lines:\n{}",
        s
    );
}

#[test]
fn blind_spots_reported_with_the_rows() {
    // The fixture contains a macro whose tokens don't parse as expressions.
    // On a sweep the count rides stdout with the rows: it says what the rows
    // leave out, and the rows are about the whole tree.
    let out = ur()
        .args(["--root", FIXTURE, "dead-code"])
        .output()
        .unwrap();
    let e = String::from_utf8_lossy(&out.stdout);
    assert!(
        e.contains("blind spots:"),
        "expected blind-spot count:\n{}",
        e
    );
}

#[test]
fn a_targeted_query_names_the_dark_bodies_that_bear_on_it() {
    // `state_machine! { idle -> running on start; … }` spells `start`: a
    // `callers start` cannot see it, so the line says so, on stdout, by site.
    let out = ur()
        .args(["--root", FIXTURE, "callers", "start"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("name `start`"), "{s}");
    assert!(
        s.contains("state_machine! at tests/fixtures/sample/src/main.rs:"),
        "{s}"
    );
    // `callees transitions` reads the body the macro sits in.
    let out = ur()
        .args(["--root", FIXTURE, "callees", "transitions"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("name `transitions` or sit inside it"));
}

#[test]
fn a_targeted_query_keeps_an_unrelated_blind_spot_off_stdout() {
    // Nothing dark mentions `println`, so the tree-wide caveat is advice: on
    // stderr, where it cannot land in a pipe, and still said. (Two: the
    // `state_machine!`, and the `vec![ $(…),+ ]` nested in `kv_row!`'s
    // template, which the survey reaches since it descends into macro
    // arguments — its metavariables are not Rust.)
    let out = ur()
        .args(["--root", FIXTURE, "callers", "println"])
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&out.stdout).contains("blind spots"));
    assert!(String::from_utf8_lossy(&out.stderr)
        .contains("blind spots: 2 macro body(ies) not analyzed"));
}

#[test]
fn dead_code_include_trait_impls_reports_more() {
    let base = ur()
        .args(["--root", FIXTURE, "dead-code"])
        .output()
        .unwrap();
    let more = ur()
        .args(["--root", FIXTURE, "dead-code", "--include-trait-impls"])
        .output()
        .unwrap();
    assert!(
        rows_of(&more.stdout).len() >= rows_of(&base.stdout).len(),
        "trait-impl mode must be a superset"
    );
}

#[test]
fn callers_transitive_unlimited_depth_terminates() {
    // Regression: the BFS re-enqueued names forever on cyclic call graphs, so
    // `--transitive` WITHOUT `--depth` hung. Found by the full-option sweep.
    ur().args([
        "--root",
        FIXTURE,
        "callers",
        "--transitive",
        "Document::new",
    ])
    .timeout(std::time::Duration::from_secs(20))
    .assert()
    .success();
}

#[test]
fn audit_strict_gates_advisory_findings() {
    ur().args(["--root", FIXTURE, "audit", "--strict"])
        .assert()
        .failure()
        .code(1)
        .stdout(contains("--strict: all gate"));
}

#[test]
fn enum_coverage_all_tags_sealed_rows() {
    ur().args(["--root", FIXTURE, "enum-coverage", "--all"])
        .assert()
        .stdout(contains("SEALED"));
}

#[test]
fn explain_matches_multi_word_topic() {
    ur().args(["explain", "god", "function"]).assert().failure(); // clap: one positional — multi-word must be quoted
    ur().args(["explain", "god function"])
        .assert()
        .success()
        .stdout(contains("GOD FUNCTION TO SPLIT"));
}

// ════════════════════════════════════════════════════════════════════════════
//  Divergence, waivers, output format, and the noise-reduction defaults.
//  These assert the behaviours added after an audit of two real-codebase runs;
//  each one corresponds to a failure mode observed in that transcript.
// ════════════════════════════════════════════════════════════════════════════

/// Second fixture, kept apart from `sample` so new cases here can't shift the
/// row counts the sample-fixture tests assert on.
const DIV: &str = "tests/fixtures/divergence";

#[test]
fn audit_prints_each_section_header_before_its_rows() {
    // The regression this guards: `section(title, gate, count)` evaluated
    // `count` — which printed the rows — before the call that printed the
    // header, so every header landed after its own section.
    let out = ur_stdout_allow_findings(&["--root", FIXTURE, "audit"]);
    let s = String::from_utf8_lossy(&out);
    let lines: Vec<&str> = s.lines().collect();
    let first_header = lines
        .iter()
        .position(|l| l.starts_with("## "))
        .expect("expected at least one section header");
    assert_eq!(
        first_header,
        0,
        "the first line of audit output must be a section header, got:\n{}",
        lines[..5.min(lines.len())].join("\n")
    );
}

#[test]
fn audit_puts_each_sections_summary_in_the_section() {
    // Rows on stdout and counts on stderr forced a re-run with split
    // redirection just to read the output once.
    let out = ur_stdout_allow_findings(&["--root", FIXTURE, "audit"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains("partial site(s)"),
        "expected per-check summary lines on stdout:\n{}",
        s
    );
}

#[test]
fn audit_findings_only_drops_clean_sections_and_says_how_many() {
    // Two thirds of a healthy battery is sections reporting that they found
    // nothing, which is what pushed one session's real findings past its own
    // `| head -60` and made it run the whole battery again with `| tail -40`.
    // Hiding them must never hide a finding, so the count and the closing
    // tallies have to be identical either way.
    // Lean is now the default; `--full` is the long form.
    let full = ur_stdout_allow_findings(&["--root", FIXTURE, "audit", "--full"]);
    let lean = ur_stdout_allow_findings(&["--root", FIXTURE, "audit"]);
    let headers = |o: &[u8]| -> Vec<String> {
        rows_of(o)
            .into_iter()
            .filter(|l| l.starts_with("## "))
            .collect()
    };
    assert!(
        headers(&lean).len() < headers(&full).len(),
        "nothing was dropped: {} vs {}",
        headers(&lean).len(),
        headers(&full).len()
    );
    // Every surviving header is one that also appears in the full run — the
    // flag omits, it does not rewrite.
    for h in headers(&lean) {
        assert!(headers(&full).contains(&h), "invented a section: {}", h);
    }
    let err = |args: &[&str]| -> String {
        let mut full = vec!["--root", FIXTURE];
        full.extend(args);
        String::from_utf8_lossy(&ur().args(&full).output().unwrap().stdout).into_owned()
    };
    let line = err(&["audit", "--findings-only"]);
    let summary = line.lines().find(|l| l.starts_with("(audit:")).unwrap();
    assert!(
        summary.contains("clean section(s) not shown"),
        "the omission is silent:\n{}",
        summary
    );
    // …and it names the flag that restores them, not the hidden one that
    // caused them. `--findings-only` is `hide = true` in the CLI, so a reader
    // who followed the old sentence into `--help` found nothing.
    assert!(
        summary.contains("`--full` shows them") && !summary.contains("--findings-only"),
        "the digest must point at a documented flag:\n{}",
        summary
    );
    // The finding counts and check count are the run's, not the listing's.
    let counts = |s: &str| s.split(';').next().unwrap().to_string();
    let plain = err(&["audit"]);
    assert_eq!(
        counts(plain.lines().find(|l| l.starts_with("(audit:")).unwrap()),
        counts(summary),
        "--findings-only changed what was counted"
    );
}

#[test]
fn a_failing_audit_says_the_exit_code_is_the_process_s() {
    // The documented loop is `until unruster audit; do …; done`, and the habit
    // around it is a pipe: one session ran `audit … | tail -40; echo "EXIT=$?"`
    // and read back `EXIT=0`, which was tail's. It happened to be clean.
    let out = ur().args(["--root", FIXTURE, "audit"]).output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "fixture should have gating findings"
    );
    let err = String::from_utf8_lossy(&out.stdout);
    assert!(
        err.contains("after a pipe `$?` is the pipe's"),
        "the trap is unsaid:\n{}",
        err
    );
}

#[test]
fn a_note_stays_under_the_rows_it_qualifies_when_the_streams_are_merged() {
    // Under the `2>&1` a reader actually writes, the sibling note printed a
    // line *above* the header row it was about — `show cmd::isolate 2>&1 |
    // head -160` opened with "note: 1 other item(s) … also named `isolate`",
    // reading as though the tool had answered before it was asked. Not a
    // buffering race (Rust line-buffers stdout through a pipe too): it was
    // emitted during name resolution, before anything had been printed.
    //
    // Goes through a shell and a pipe because the merge is the whole
    // condition — the harness captures the two streams separately and would
    // show any ordering as passing.
    let bin = assert_cmd::cargo::cargo_bin("unruster");
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!(
            "{} --root {} show Document::render 2>&1 | cat",
            bin.display(),
            FIXTURE
        ))
        .output()
        .unwrap();
    let merged = String::from_utf8_lossy(&out.stdout);
    let at = |pat: &str| -> usize {
        merged
            .lines()
            .position(|l| l.contains(pat))
            .unwrap_or_else(|| panic!("no {:?} in:\n{}", pat, merged))
    };
    assert!(
        at("also named") > at("Document::render"),
        "the note overtook the row it qualifies:\n{}",
        merged
    );
}

#[test]
fn help_shows_the_command_list_within_the_first_screen() {
    // The playbook used to occupy the first 296 lines of `--help`, so the
    // command list was invisible to anyone piping through `head`. That is the
    // failure this guards against — the exact bound is a budget, not a
    // measurement, and it is deliberately tight so that adding preamble is a
    // decision someone makes rather than one that happens.
    //
    // Raised 60 → 62 when `show` and `outline` were added: two new top-level
    // commands earn their two lines in a list of commands, and the rest of that
    // feature's documentation went to `explain reading-code` rather than here.
    //
    // Raised 62 → 63 for `contract-drift`, on the same terms: one quickstart
    // line for the command, and the rest of it in `explain contract-drift`.
    //
    // Raised 63 → 71 for `concepts`, `near-clones` and `gate`: three commands
    // earn their three lines and `--no-cache` its one, and `gate` earns three
    // more because it is a new *mode* of use rather than another check —
    // nobody discovers a PreToolUse hook from a command list. Everything else
    // about them went to `explain pre-write-gate` / `explain concept-drift`,
    // which is where the last three raises sent their features too.
    //
    // Raised 71 → 75 for `doc-drift`, `vocabulary`, `validation-drift` and
    // `asserts`: two quickstart lines for the two a reader reaches for first,
    // and two for the `concept(…)` marker, which is the one thing here nobody
    // can discover from a command list because it is written in *their*
    // source. The other two commands and every repair recipe went to
    // `explain vocabulary` / `explain doc-drift` / `explain validation-drift`.
    //
    // Raised 75 → 76 for `module-uses` and `at`, which cost one line between
    // them: `at` shares `outline`'s line because a reader who has found one has
    // found the other, and `module-uses` earns the remaining line on the same
    // terms as `gate` — it answers a question no other command answers, so a
    // reader who does not see it here reaches for `grep -rn 'mod::'` instead,
    // which is exactly what it exists to replace.
    let out = ur_stdout(&["--help"]);
    let s = String::from_utf8_lossy(&out);
    let idx = s
        .lines()
        .position(|l| l.starts_with("Commands:"))
        .expect("expected a Commands: section in --help");
    assert!(
        idx < 76,
        "Commands: must appear within the first 76 help lines, found at {}",
        idx
    );
}

#[test]
fn playbook_subcommand_prints_the_full_text() {
    ur().args(["playbook"])
        .assert()
        .success()
        .stdout(contains("DESIGN AUDIT PLAYBOOK"))
        .stdout(contains("GOD FUNCTION TO SPLIT"));
}

#[test]
fn the_playbook_names_the_habits_that_cost_real_sessions() {
    // Each of these is in the text because a measured session paid for not
    // knowing it. They are cheap to delete in a reflow and expensive to
    // rediscover, so they are pinned.
    let s = String::from_utf8_lossy(&ur_stdout(&["playbook"])).into_owned();
    for (needle, why) in [
        // A `grep -A<N>` on a type is `+70` under another name — written three
        // times in one session that used `show` correctly eight times.
        ("-A45", "the grep -A<N> form `show` replaces"),
        // Three full batteries: two to page the report, one for the exit code
        // the pipes had thrown away.
        (
            "unruster audit --changed-since HEAD\n",
            "the bounded audit invocation",
        ),
        (
            "$?` is the *last* command's status",
            "the piped-exit-code trap",
        ),
        // A prose sweep stopped at a waiver, unsure what was load-bearing.
        (
            "The reason is prose and nothing keys off it",
            "the waiver contract",
        ),
    ] {
        assert!(s.contains(needle), "the playbook lost {}", why);
    }
}

#[test]
fn divergence_pairs_the_sibling_that_forgot_a_variant() {
    let out = ur_stdout(&["--root", DIV, "divergence"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains("handle_anchor_delete_anim") && s.contains("MiddleKnot"),
        "expected the lean sibling and its missing variant:\n{}",
        s
    );
    assert!(
        s.contains("handle_anchor_delete "),
        "expected the rich sibling named on the same row:\n{}",
        s
    );
}

#[test]
fn divergence_handling_finds_the_careless_sibling() {
    let out = ur_stdout(&["--root", DIV, "divergence", "--handling"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains("handle_open_file") && s.contains("take_open_file"),
        "expected both sides of the poisoned-lock divergence:\n{}",
        s
    );
    assert!(
        s.contains("lock"),
        "expected the callee column to name what diverged:\n{}",
        s
    );
}

#[test]
fn divergence_row_shape() {
    // score, kin, missing, lean, at, vs, vs_at → 7 cols (8 with the enum
    // prefix in all-enums mode, which is the default).
    let out = ur_stdout(&["--root", DIV, "divergence"]);
    assert!(!rows_of(&out).is_empty());
    assert_tsv_cols(&out, 8);
}

#[test]
fn enum_coverage_max_missing_isolates_the_forgot_one_shape() {
    let all = ur_stdout(&["--root", FIXTURE, "enum-coverage", "Token"]);
    let one = ur_stdout(&[
        "--root",
        FIXTURE,
        "enum-coverage",
        "Token",
        "--max-missing",
        "1",
    ]);
    assert!(
        rows_of(&one).len() < rows_of(&all).len(),
        "--max-missing 1 should drop wider-gap rows"
    );
    for line in rows_of(&one) {
        // Column 5 is the missing-variant list; exactly one entry. (Index 4,
        // not 3: every enum row now leads with the `enum` column whether or not
        // one was named, so the width no longer depends on the argument.)
        let missing = line.split('\t').nth(4).unwrap_or("");
        assert_eq!(
            missing.split(',').count(),
            1,
            "row kept by --max-missing 1 has >1 missing variant: {:?}",
            line
        );
    }
}

#[test]
fn enum_coverage_reports_what_max_missing_hid() {
    // A filter that silently shrinks the result set reads as a clean codebase.
    ur().args([
        "--root",
        FIXTURE,
        "enum-coverage",
        "Token",
        "--max-missing",
        "1",
    ])
    .assert()
    .success()
    .stderr(contains("hidden by --max-missing"));
}

#[test]
fn enum_coverage_rank_enums_gives_one_row_per_enum() {
    let out = ur_stdout(&["--root", FIXTURE, "enum-coverage", "--rank-enums"]);
    let rows = rows_of(&out);
    assert!(!rows.is_empty());
    assert_tsv_cols(&out, 4);
    let names: Vec<&str> = rows.iter().map(|l| l.split('\t').next().unwrap()).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(names.len(), sorted.len(), "each enum should appear once");
}

#[test]
fn enum_coverage_compact_drops_the_repeated_variant_columns() {
    let out = ur_stdout(&["--root", FIXTURE, "enum-coverage", "Token", "--compact"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.starts_with("# Token ["),
        "compact mode should state the variant set once, in a header:\n{}",
        s
    );
    for line in rows_of(&out).into_iter().filter(|l| !l.starts_with('#')) {
        // enum, gap, covered, at, context — `enum` is always present now.
        assert_eq!(line.split('\t').count(), 5, "compact row shape: {:?}", line);
    }
}

#[test]
fn casts_hide_lossless_usize_widening_by_default() {
    let out = ur_stdout(&["--root", DIV, "casts"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        !s.contains("usize-widen"),
        "u32 as usize is lossless on 64-bit and should be off by default:\n{}",
        s
    );
    assert!(
        s.contains("usize-cross\tf64\tusize"),
        "genuinely lossy f64 as usize must still be reported:\n{}",
        s
    );
}

#[test]
fn casts_can_ask_for_the_widening_rows_by_name() {
    ur().args(["--root", DIV, "casts", "--class", "usize-widen"])
        .assert()
        .success()
        .stdout(contains("usize-widen\tu32\tusize"));
}

#[test]
fn casts_never_state_a_guessed_source_type() {
    // `Bitmap::width()` returns u32, but the fixture also defines
    // `Rect::width() -> f64`. Resolving the method by bare name reported f64
    // here — a confidently wrong type that cost the whole check its credibility.
    let out = ur_stdout(&["--root", DIV, "casts"]);
    let s = String::from_utf8_lossy(&out);
    let stride_row = s
        .lines()
        .find(|l| l.contains("casting::stride"))
        .expect("expected a cast row in casting::stride");
    assert!(
        stride_row.starts_with("unknown\t_\t"),
        "an ungrounded source must render as `_`, not a guess: {:?}",
        stride_row
    );
}

#[test]
fn error_swallows_keeps_benign_families_by_default_and_audit_drops_them() {
    let default = ur_stdout(&["--root", DIV, "error-swallows"]);
    let strict = ur_stdout(&[
        "--root",
        DIV,
        "error-swallows",
        "--hide-infallible",
        "--hide-logged",
    ]);
    assert!(
        rows_of(&strict).len() < rows_of(&default).len(),
        "hiding infallible writes and logged fallbacks should shrink the set"
    );
    let s = String::from_utf8_lossy(&strict);
    assert!(
        !s.contains("swallows::render"),
        "`let _ = write!(String, …)` is infallible and should be hidden:\n{}",
        s
    );
}

/// The kind scale claims to measure *how completely the failure vanished*, and
/// it used to contradict itself: `.unwrap_or_default` scored 0.15 and `.ok`
/// scored 0.20, so a value nothing can tell from a success ranked below an
/// `Option` the caller can still branch on.
///
/// It cost a real bug. `ZoneServiceImpl::display_name` (`.ok`, io) scored 0.55
/// and gated; its sibling `looks` (`.unwrap_or_default`, io) scored 0.50 and did
/// not — the same failure in the same impl, one fixed and one left silent until
/// somebody read the advisory tier by hand.
#[test]
fn a_substituted_value_outranks_an_option_the_caller_can_still_check() {
    let dir = scratch("swallow-kind-order");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub struct S;\n\
         impl S {\n\
         pub fn named(&self) -> String {\n\
         sqlx_query_scalar().fetch_optional().ok().flatten().unwrap_or_else(|| \"x\".to_string())\n\
         }\n\
         pub fn looks(&self) -> Vec<u8> {\n\
         sqlx_query_scalar().fetch_all().unwrap_or_default()\n\
         }\n\
         }\n\
         fn sqlx_query_scalar() -> S { S }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let text = String::from_utf8(ur_stdout_allow_findings(&[
        "--root",
        root,
        "error-swallows",
        "--top",
        "0",
    ]))
    .unwrap();
    let score = |kind: &str| -> f64 {
        text.lines()
            .find(|l| l.starts_with(kind))
            .unwrap_or_else(|| panic!("no {kind} row:\n{text}"))
            .split('\t')
            .nth(1)
            .unwrap()
            .parse()
            .unwrap()
    };
    let substituted = score(".unwrap_or_default");
    let optioned = score(".ok");
    assert!(
        substituted > optioned,
        "a substituted value hides the failure more completely than an Option: \
         .unwrap_or_default={substituted} .ok={optioned}\n{text}"
    );
    // Both sides of the same io failure now land on the same side of the gate,
    // which is the whole point: fixing one must not leave its sibling silent.
    assert!(
        substituted >= 0.55 && optioned >= 0.55,
        "both gate: .unwrap_or_default={substituted} .ok={optioned}\n{text}"
    );
}

/// Raising the fallback kinds must not drag the poisoned-lock idiom into the
/// gating tier with them. `.lock().unwrap_or_else(|e| e.into_inner())` computes
/// its fallback *from* the error — the guard is the data, intact, and
/// `into_inner` is what std prescribes. Seven of ten `io` fallbacks on unruster
/// itself are that one line.
#[test]
fn a_fallback_built_from_the_error_is_benign() {
    let dir = scratch("swallow-error-used");
    std::fs::write(
        dir.join("src/lib.rs"),
        "use std::sync::Mutex;\n\
         pub static LOCK: Mutex<Vec<u8>> = Mutex::new(Vec::new());\n\
         pub fn recovered() -> usize { LOCK.lock().unwrap_or_else(|e| e.into_inner()).len() }\n\
         pub fn dropped() -> Vec<u8> { fetch_rows().unwrap_or_else(|_| Vec::new()) }\n\
         fn fetch_rows() -> std::io::Result<Vec<u8>> { std::fs::read(\"x\") }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let shown = String::from_utf8(ur_stdout_allow_findings(&[
        "--root",
        root,
        "error-swallows",
        "--top",
        "0",
    ]))
    .unwrap();
    assert!(
        shown.contains("recovered"),
        "the dedicated command still shows benign families:\n{shown}"
    );

    let gated = String::from_utf8(ur_stdout_allow_findings(&[
        "--root",
        root,
        "error-swallows",
        "--hide-infallible",
        "--hide-logged",
        "--top",
        "0",
    ]))
    .unwrap();
    assert!(
        !gated.contains("recovered"),
        "`|e| e.into_inner()` consulted the error, so `audit` drops it:\n{gated}"
    );
    assert!(
        gated.contains("dropped"),
        "`|_|` names no error and reads none — still a swallow:\n{gated}"
    );
}

#[test]
fn ok_under_a_question_mark_is_propagation_not_a_swallow() {
    // `parse().ok()?` discards the error value but propagates the failure, so
    // control never continues past it. Found by running unruster on itself,
    // where six of seven `.ok` rows were this idiom. `audit` drops them; the
    // bare command shows them but says how many are benign.
    let audit = ur_stdout_allow_findings(&["--root", DIV, "--no-suppress", "audit"]);
    let s = String::from_utf8_lossy(&audit);
    assert!(
        s.contains(".ok=1"),
        "only the bare `.ok()` should reach audit, got:\n{}",
        s.lines().find(|l| l.contains("swallow site")).unwrap_or("")
    );
    // …and the bare command must not read as "nothing changed".
    let bare = ur()
        .args(["--root", DIV, "--no-suppress", "error-swallows"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&bare.stderr);
    assert!(
        err.contains("are benign"),
        "summary should own up:\n{}",
        err
    );
}

#[test]
fn waiver_comment_suppresses_exactly_its_own_site() {
    let with = ur_stdout(&["--root", DIV, "error-swallows"]);
    let without = ur_stdout(&["--root", DIV, "--no-suppress", "error-swallows"]);
    assert_eq!(
        rows_of(&without).len(),
        rows_of(&with).len() + 1,
        "the single `// unruster: ok` waiver should hide exactly one row"
    );
}

#[test]
fn rewording_a_waivers_reason_does_not_stop_it_matching() {
    // A session doing a prose sweep over its own comments hit an
    // `// unruster: ok(...)` line and stopped, unsure: "there's a small risk
    // that unruster might hash the entire line". It had to run an audit to
    // find out. Nothing in the help, the grammar or the playbook said which
    // parts of the comment are load-bearing — and the reason, the one part a
    // human is meant to keep current, is the part nothing keys off.
    let dir = scratch("waiver-reword");
    let src = |reason: &str| {
        format!(
            "pub fn cleanup(p: &std::path::Path) {{\n    \
             let _ = std::fs::remove_file(p); // unruster: ok(error-swallows/let-_) \
             2026-01-01 — {}\n}}\n",
            reason
        )
    };
    let root = dir.to_str().unwrap();
    let hidden = |reason: &str| -> usize {
        std::fs::write(dir.join("src/lib.rs"), src(reason)).unwrap();
        let with = rows_of(&ur_stdout_allow_findings(&[
            "--root",
            root,
            "error-swallows",
        ]))
        .len();
        let without = rows_of(&ur_stdout_allow_findings(&[
            "--root",
            root,
            "--no-suppress",
            "error-swallows",
        ]))
        .len();
        without - with
    };
    assert_eq!(hidden("absence is fine"), 1, "the waiver never worked");
    assert_eq!(
        hidden("the file may already be gone, and that is the success case"),
        1,
        "rewording the reason stopped the waiver matching"
    );
    // Including across a wrap onto a second comment line.
    assert_eq!(
        hidden("the file may already be gone\n    // and that is the success case"),
        1,
        "a wrapped reason stopped the waiver matching"
    );
}

// ── waiver grammar: scope, keys, lifecycle ────────────────────────────────
//
// `tests/fixtures/waivers` is separate from `tests/fixtures/divergence` so these cases
// can't shift the row counts asserted above.

const WV: &str = "tests/fixtures/waivers/src";
const SCOPE_FIXTURE: &str = "tests/fixtures/scope/src";
const DIVGROUP: &str = "tests/fixtures/divgroup/src";
const TYPO_FIXTURE: &str = "tests/fixtures/typo/src";
const DRIFT: &str = "tests/fixtures/drift/src";
/// Pinned "today" — the system clock is the only non-deterministic input in
/// the tool, and an unpinned age would make these assertions rot.
const TODAY: &str = "2026-08-06";

/// stderr as a String, for summary-line assertions.
fn ur_stderr(args: &[&str]) -> String {
    let out = ur().args(args).output().unwrap();
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// Copy the waiver fixture into a scratch dir so mutating tests can't touch
/// the checked-in source. Returns the scratch root.
fn scratch_fixture(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::copy(
        "tests/fixtures/waivers/src/lib.rs",
        dir.join("src").join("lib.rs"),
    )
    .unwrap();
    dir.join("src")
}

// ── stable finding identity ───────────────────────────────────────────────

/// A throwaway git repo with `src/lib.rs` containing `body`, committed.
fn git_fixture(name: &str, body: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/lib.rs"), body).unwrap();
    for args in [
        vec!["init", "-q", "."],
        vec!["config", "user.email", "t@t"],
        vec!["config", "user.name", "t"],
        vec!["add", "-A"],
        vec!["commit", "-qm", "base"],
    ] {
        let ok = std::process::Command::new("git")
            .args(&args)
            .current_dir(&dir)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?} failed");
    }
    dir
}

/// `--since` scans the ref from a temp directory. Two checks used to make
/// every run against an unchanged tree report findings as gone-and-new:
/// `concepts`, whose members cell carried the temp directory's path (and every
/// other member's line number), and `metrics-params`, which `audit` showed but
/// the baseline battery never ran. A shift of every line must be invisible.
#[test]
fn since_reports_nothing_new_for_an_unchanged_tree() {
    let body = "\
pub mod a { pub fn parse_user(s: &str) -> Result<u64, ()> { s.parse().map_err(|_| ()) } }
pub mod b { pub fn parse_owner(s: &str) -> Result<u64, ()> { s.trim().parse().map_err(|_| ()) } }
pub fn many(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8) -> u8 { a ^ b ^ c ^ d ^ e ^ f ^ g ^ h }
";
    let dir = git_fixture("since-unchanged", body);
    let src = dir.join("src");
    let root = src.to_str().unwrap();
    // The fixture must actually exercise both checks, or this proves nothing.
    let plain = String::from_utf8(ur_stdout_allow_findings(&[
        "--root",
        root,
        "--all-stdout",
        "audit",
        "--full",
        "--only",
        "concepts,metrics-params",
    ]))
    .unwrap();
    assert!(
        plain.contains("parse_owner") && plain.contains("many"),
        "fixture finds nothing:\n{plain}"
    );

    std::fs::write(src.join("lib.rs"), format!("//! 1\n//! 2\n{body}")).unwrap();
    let out =
        ur_stdout_allow_findings(&["--root", root, "--all-stdout", "audit", "--since", "HEAD"]);
    let line = baseline_line(&out);
    assert!(
        line.contains("0 gone, 0 new"),
        "an unchanged tree compared to itself: {line}"
    );
}

/// A `concepts` cluster spans files, and `--changed-since` keeps it when *any*
/// member's file changed — while the row's own site is the first member. The
/// baseline used to be scoped by that site alone, so an edit to the second
/// member's file dropped the cluster from the baseline but not from the run,
/// and an untouched cluster read as `new` (Merquette: three `*ServiceImpl`
/// structs, none of them edited).
#[test]
fn a_cluster_touched_through_another_member_is_not_new() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("cluster-other-member");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/lib.rs"), "pub mod a;\npub mod b;\n").unwrap();
    std::fs::write(
        dir.join("src/a.rs"),
        "pub struct UserRec { pub id: u64, pub name: String, pub email: String }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/b.rs"),
        "pub struct Account { pub id: u64, pub name: String, pub email: String }\n",
    )
    .unwrap();
    for args in [
        vec!["init", "-q", "."],
        vec!["config", "user.email", "t@t"],
        vec!["config", "user.name", "t"],
        vec!["add", "-A"],
        vec!["commit", "-qm", "base"],
    ] {
        assert!(std::process::Command::new("git")
            .args(&args)
            .current_dir(&dir)
            .status()
            .unwrap()
            .success());
    }
    let src = dir.join("src");
    let root = src.to_str().unwrap();
    let plain = String::from_utf8(ur_stdout_allow_findings(&[
        "--root",
        root,
        "--all-stdout",
        "audit",
        "--full",
        "--only",
        "concepts",
    ]))
    .unwrap();
    assert!(
        plain.contains("UserRec") && plain.contains("Account"),
        "fixture must cluster:\n{plain}"
    );

    // Touch only the *second* member's file, nowhere near the struct.
    std::fs::write(
        src.join("b.rs"),
        "pub struct Account { pub id: u64, pub name: String, pub email: String }\npub const X: u8 = 1;\n",
    )
    .unwrap();
    let out = ur_stdout_allow_findings(&[
        "--root",
        root,
        "--all-stdout",
        "audit",
        "--changed-since",
        "HEAD",
        "--fail-on-new",
    ]);
    let line = baseline_line(&out);
    assert!(
        line.contains(" 0 new"),
        "an unchanged cluster must not be new: {line}\n{}",
        String::from_utf8_lossy(&out)
    );
}

/// A waiver whose key is misspelled (or was renamed) suppresses nothing, but
/// its finding is not gone — the same check still reports a row on its lines
/// under another key. It must be called mis-keyed, named with the right key,
/// and left alone by `--remove`; deleting it throws away a verified judgment.
#[test]
fn a_mis_keyed_waiver_is_reported_and_never_removed() {
    let dir = scratch("waiver-mis-keyed");
    let body = "pub fn purge(p: &std::path::Path) {\n    \
                // unruster: ok(error-swallows/let-underscore) 2026-01-01 — may already be gone\n    \
                let _ = std::fs::remove_file(p);\n}\n";
    std::fs::write(dir.join("src/lib.rs"), body).unwrap();
    let root = dir.to_str().unwrap();
    let w = String::from_utf8(ur_stdout_allow_findings(&[
        "--root",
        root,
        "--all-stdout",
        "waivers",
    ]))
    .unwrap();
    assert!(w.contains("mis-keyed") || w.contains("misspelled"), "{w}");
    assert!(w.contains("`let-_`"), "the right key must be named:\n{w}");
    assert!(
        w.contains("0 suppress nothing at all"),
        "it is not a dead waiver:\n{w}"
    );
    let r = String::from_utf8(ur_stdout_allow_findings(&[
        "--root",
        root,
        "--all-stdout",
        "waivers",
        "--orphaned",
        "--remove",
        "--write",
    ]))
    .unwrap();
    assert!(r.contains("0 waiver(s) removed"), "{r}");
    assert!(
        std::fs::read_to_string(dir.join("src/lib.rs"))
            .unwrap()
            .contains("let-underscore"),
        "the waiver must still be in the source"
    );
}

/// A one-string edit inside an old finding puts it "in changed lines", which
/// is all `--changed-since` compares — so the gate fails on a row the edit did
/// not create. The run says so and names `--fail-on-new`, which compares
/// findings instead and lets the same edit through.
#[test]
fn a_touched_old_finding_points_at_fail_on_new() {
    let body = "pub fn b(n: u64) -> u32 {\n    let _m = \"old\";\n    n as u32\n}\n";
    let dir = git_fixture("touched-old-finding", body);
    let src = dir.join("src");
    std::fs::write(src.join("lib.rs"), body.replace("old", "new")).unwrap();
    let root = src.to_str().unwrap();

    let out = ur()
        .args([
            "--root",
            root,
            "--all-stdout",
            "audit",
            "--changed-since",
            "HEAD",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(1),
        "the touched row gates by lines:\n{text}"
    );
    assert!(
        text.contains("--changed-since HEAD --fail-on-new"),
        "the gate that answers 'did I make it worse' must be named:\n{text}"
    );

    let out = ur()
        .args([
            "--root",
            root,
            "--all-stdout",
            "audit",
            "--changed-since",
            "HEAD",
            "--fail-on-new",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(0),
        "no new finding, no failure:\n{text}"
    );
    assert!(
        !text.contains("compares findings against"),
        "no hint once it is in use:\n{text}"
    );
    assert!(
        text.contains("(baseline: 0 gone, 0 new"),
        "the baseline is scoped like the run — nothing outside the diff reads as gone:\n{text}"
    );
}

/// Every re-run command is printed, the reason for it once: the sentence under
/// all twelve sections was boilerplate readers learned to skip.
#[test]
fn audit_explains_section_commands_once() {
    let text = String::from_utf8(ur_stdout_allow_findings(&[
        "--root",
        FIXTURE,
        "--all-stdout",
        "audit",
        "--full",
    ]))
    .unwrap();
    let notes: Vec<&str> = text
        .lines()
        .filter(|l| l.starts_with("(note: this section is"))
        .collect();
    assert!(
        notes.len() >= 2,
        "expected several sections with their own commands:\n{text}"
    );
    assert_eq!(
        notes
            .iter()
            .filter(|l| l.contains("runs on its own defaults"))
            .count(),
        1,
        "the explanation once, on the first:\n{}",
        notes.join("\n")
    );
    assert!(
        notes[0].contains("runs on its own defaults"),
        "{}",
        notes[0]
    );
}

fn baseline_line(out: &[u8]) -> String {
    String::from_utf8_lossy(out)
        .lines()
        .find(|l| l.starts_with("(baseline:"))
        .unwrap_or("<no baseline line>")
        .to_string()
}

const BODY: &str = "\
pub fn a(p: &std::path::Path) { let _ = std::fs::remove_file(p); }
pub fn b(n: u64) -> u32 { n as u32 }
";

#[test]
fn inserting_lines_does_not_manufacture_findings() {
    // The whole reason fingerprints exist. Before them, a diff of two runs
    // across a five-line insertion reported every finding below it as one
    // deletion plus one addition; five of six apparent regressions in a real
    // session were this and nothing else.
    let dir = git_fixture("fp-shift", BODY);
    let src = dir.join("src");
    std::fs::write(
        src.join("lib.rs"),
        format!("//! 1\n//! 2\n//! 3\n//! 4\n//! 5\n{BODY}"),
    )
    .unwrap();
    let out = ur_stdout_allow_findings(&[
        "--root",
        src.to_str().unwrap(),
        "--all-stdout",
        "audit",
        "--since",
        "HEAD",
    ]);
    let line = baseline_line(&out);
    assert!(
        line.contains("0 gone, 0 new, 0 moved"),
        "a pure line shift must be invisible: {line}"
    );
}

#[test]
fn fixed_new_and_moved_land_in_the_right_buckets() {
    let dir = git_fixture("fp-buckets", BODY);
    let src = dir.join("src");
    // Waive one, add one, relocate one into a submodule.
    std::fs::write(
        src.join("lib.rs"),
        "pub mod moved;\n\
         // unruster: ok(error-swallows/let-_) 2026-08-06 — absence is fine\n\
         pub fn a(p: &std::path::Path) { let _ = std::fs::remove_file(p); }\n\
         pub fn d(x: u64) -> u32 { x as u32 }\n",
    )
    .unwrap();
    std::fs::create_dir_all(src.join("moved")).unwrap();
    std::fs::write(
        src.join("moved/mod.rs"),
        "pub fn b(n: u64) -> u32 { n as u32 }\n",
    )
    .unwrap();

    let out = ur_stdout_allow_findings(&[
        "--root",
        src.to_str().unwrap(),
        "--all-stdout",
        "audit",
        "--since",
        "HEAD",
    ]);
    let s = String::from_utf8_lossy(&out);
    // The waived swallow is gone; `b` relocated, so it must read as moved
    // rather than as a fix plus a regression; `d` is genuinely new.
    assert!(
        s.contains("gone\terror-swallows"),
        "expected the waiver to retire one:\n{s}"
    );
    assert!(
        s.contains("moved\t"),
        "a relocation is not a fix + a regression:\n{s}"
    );
    assert!(
        s.contains("new\t"),
        "a genuinely new finding must show:\n{s}"
    );
}

#[test]
fn a_baseline_file_round_trips_and_gates_on_regressions() {
    let dir = git_fixture("fp-baseline", BODY);
    let src = dir.join("src");
    let bl = dir.join("bl.tsv");
    let (s, b) = (src.to_str().unwrap(), bl.to_str().unwrap());

    ur_stdout_allow_findings(&["--root", s, "audit", "--write-baseline", b]);
    let same = ur_stdout_allow_findings(&["--root", s, "--all-stdout", "audit", "--baseline", b]);
    assert!(
        baseline_line(&same).contains("0 gone, 0 new, 0 moved"),
        "an unchanged tree must diff clean: {}",
        baseline_line(&same)
    );
    // The gate an agent wants: "did I make it worse", not "is it perfect".
    ur().args(["--root", s, "audit", "--baseline", b, "--fail-on-new"])
        .assert()
        .success();
    // A new *advisory* row (a narrowing cast) is listed but does not fail it,
    // exactly as the plain audit would not; `--strict` counts it.
    std::fs::write(
        src.join("lib.rs"),
        format!("{BODY}pub fn e(v: u64) -> u32 {{ v as u32 }}\nfn main() {{ println!(\"{{}}\", e(1)); }}\n"),
    )
    .unwrap();
    let out = ur()
        .args([
            "--root",
            s,
            "--all-stdout",
            "audit",
            "--baseline",
            b,
            "--fail-on-new",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(0),
        "a new advisory row must not fail it:\n{text}"
    );
    assert!(
        text.contains("new advisory row(s)"),
        "and it says what it did not count:\n{text}"
    );
    ur().args([
        "--root",
        s,
        "audit",
        "--baseline",
        b,
        "--fail-on-new",
        "--strict",
    ])
    .assert()
    .failure();
    // A new *gating* row (a private fn nothing calls) fails it.
    std::fs::write(
        src.join("lib.rs"),
        format!("{BODY}fn never_called() -> u8 {{ 1 }}\n"),
    )
    .unwrap();
    ur().args(["--root", s, "audit", "--baseline", b, "--fail-on-new"])
        .assert()
        .failure();
}

#[test]
fn fingerprints_are_emitted_in_json_and_behind_a_tsv_flag() {
    let json = ur_stdout(&["--root", WV, "--json", "casts"]);
    assert!(
        String::from_utf8_lossy(&json).contains("\"fp\""),
        "JSON always carries the fingerprint"
    );
    // TSV stays byte-compatible unless asked: a new column breaks callers.
    let plain = ur_stdout(&["--root", WV, "casts"]);
    let flagged = ur_stdout(&["--root", WV, "--fingerprints", "casts"]);
    let cols = |o: &[u8]| {
        rows_of(o)
            .first()
            .map(|r| r.split('\t').count())
            .unwrap_or(0)
    };
    assert_eq!(
        cols(&flagged),
        cols(&plain) + 1,
        "--fingerprints adds exactly one column"
    );
}

// ── config-drift ──────────────────────────────────────────────────────────

#[test]
fn config_drift_ignores_a_naming_field_and_an_import_spelling() {
    // Seven of the nine false positives on a real codebase were these two
    // shapes: descriptors differing only in `label`, and the same constant
    // written `Margin::Percent(0)` at one site and
    // `crate::…::Margin::Percent(0)` at another.
    let out = ur_stdout(&["--root", DRIFT, "config-drift", "--min-score", "0.0"]);
    let s = String::from_utf8_lossy(&out);
    assert!(!s.contains("Desc\t"), "a label is meant to differ:\n{s}");
    assert!(
        !s.contains("Pending\t"),
        "same value, two import spellings:\n{s}"
    );
    // …and the label-only case is counted, never silently dropped.
    let err = ur_stderr(&["--root", DRIFT, "config-drift", "--min-score", "0.0"]);
    assert!(err.contains("naming field"), "{err}");
}

#[test]
fn an_empty_scan_is_an_error_not_a_clean_result() {
    // A typo'd --root reported "0 gating + 0 advisory; clean; exit 0", so
    // `until unruster audit; do fix; done` terminated immediately and a CI
    // gate passed vacuously. Seen in the wild.
    let out = ur()
        .args(["--root", "no/such/dir", "audit"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "an empty scan must exit 2");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("nothing was analysed"), "{err}");
}

#[test]
fn builder_drift_finds_the_chain_that_forgot_a_step() {
    // Two `git` chains alike but for one call — the shape that made
    // `--since` resolve the wrong repository. `co-call` could not see it:
    // the enclosing fn calls both the constructor and the missing method.
    let out = ur_stdout(&["--root", DRIFT, "builder-drift"]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("dir{1/2}"), "expected the missing call:\n{s}");
    assert!(
        s.contains("chains::resolve"),
        "row must name the lean chain:\n{s}"
    );
}

#[test]
fn builder_drift_groups_by_the_constructors_constant_args() {
    // `Cmd::new("tar")` configures a different program; comparing its chain
    // with the `git` ones would be noise, and it is the only `tar` chain so it
    // cannot drift against anything.
    let out = ur_stdout(&["--root", DRIFT, "builder-drift", "--min-score", "0.0"]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("Cmd::new(\"git\")"), "{s}");
    assert!(
        !s.contains("Cmd::new(\"tar\")"),
        "a lone chain cannot drift:\n{s}"
    );
}

#[test]
fn config_drift_finds_two_presets_that_agree_on_nothing() {
    // The shape of the real defect: two modules building the same options
    // struct for the same operation, with every field diverged.
    let out = ur_stdout(&["--root", DRIFT, "config-drift"]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("Opts"), "expected the drifted struct:\n{s}");
    assert!(
        s.contains("gating::build") && s.contains("probe::build"),
        "row must name a concrete pair to diff:\n{s}"
    );
    // A field left to `..Default::default()` on one side and spelled out on
    // the other is a difference, and the easiest kind to skim past.
    assert!(s.contains("compact{(default)|true}"), "{s}");
}

#[test]
fn config_drift_ignores_a_types_own_constructors() {
    // `Sink::new` / `Sink::silent` differ on purpose — that is the type's API.
    // Without this rule every two-constructor type tops the ranking forever.
    let out = ur_stdout(&["--root", DRIFT, "config-drift"]);
    assert!(
        !String::from_utf8_lossy(&out).contains("Sink"),
        "constructors are not drift:\n{}",
        String::from_utf8_lossy(&out)
    );
}

#[test]
fn config_drift_lets_a_computed_site_abstain() {
    // `cli::build` sets every field from a parameter. It must not suppress the
    // comparison between the two sites that do spell out constants.
    let out = ur_stdout(&["--root", DRIFT, "config-drift"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains("hide_routed{false|true}"),
        "a computed third site must not erase the field:\n{s}"
    );
}

#[test]
fn config_drift_ranks_a_narrow_disagreement_above_a_broad_one() {
    let out = ur_stdout(&["--root", DRIFT, "config-drift", "--min-score", "0.0"]);
    let scores: Vec<f64> = rows_of(&out)
        .iter()
        .filter_map(|r| r.split('\t').nth(1)?.parse().ok())
        .collect();
    assert!(
        scores.windows(2).all(|w| w[0] >= w[1]),
        "rows must be ranked loudest-first: {scores:?}"
    );
}

#[test]
fn the_two_gating_checks_that_had_no_waiver_support_now_have_it() {
    // `dead-code` and `conversion-pairs` gate the audit loop but ignored
    // waivers entirely, so a verified false positive in either could never be
    // retired and `audit` could never exit 0. On a real codebase that dead end
    // pushed someone into maintaining a parallel `// NOTE (unruster …)`
    // convention this tool cannot read.
    for (check, marker) in [
        ("dead-code", "named_by_attribute"),
        ("conversion-pairs", "Foreign"),
    ] {
        let without = ur_stdout(&["--root", WV, "--no-suppress", check]);
        let with = ur_stdout(&["--root", WV, check]);
        let s_without = String::from_utf8_lossy(&without);
        let s_with = String::from_utf8_lossy(&with);
        assert!(
            s_without.contains(marker),
            "{check} should flag {marker} unwaived:\n{s_without}"
        );
        assert!(
            !s_with.contains(marker),
            "{check} waiver should retire it:\n{s_with}"
        );
    }
}

#[test]
fn the_waiver_a_check_suggests_is_the_waiver_it_honours() {
    // `clones` printed `ok(clones/<label>)` and then matched on an *empty* key,
    // so the comment the tool told you to write did nothing and only a bare
    // `ok(clones)` worked. A suggestion that is silently inert is worse than no
    // suggestion: it looks like it succeeded.
    //
    // Asserted for every check that offers one — a key can only drift on the
    // check where suggestion and filter are written apart.
    let root = std::env::temp_dir().join("unruster_suggest_honoured");
    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    // One duplicated body (clones) and one literal comparison (stringly).
    // Bodies wide enough to clear `--min-tokens`, differing only in local names.
    std::fs::write(
        src.join("lib.rs"),
        r#"
pub fn one(v: &[u8]) -> usize {
    let mut n = 0usize;
    for b in v {
        if *b > 3 && *b < 200 { n += 1; } else { n += 2; }
    }
    n * 3 + v.len()
}
pub fn two(w: &[u8]) -> usize {
    let mut m = 0usize;
    for c in w {
        if *c > 3 && *c < 200 { m += 1; } else { m += 2; }
    }
    m * 3 + w.len()
}
pub fn pick(k: &str) -> u8 { if k == "alpha" { 1 } else { 0 } }
"#,
    )
    .unwrap();
    let r = root.to_str().unwrap();

    let original = std::fs::read_to_string(src.join("lib.rs")).unwrap();

    for check in ["clones", "stringly"] {
        let suggested = ur_stdout(&["--root", r, "--suggest-waivers", check]);
        let s = String::from_utf8_lossy(&suggested);
        let mut lines = s.lines();
        let row = lines
            .by_ref()
            .find(|l| l.contains('\t'))
            .unwrap_or_else(|| panic!("{check} produced no row:\n{s}"))
            .to_string();
        let waiver = s
            .lines()
            .find(|l| l.contains("unruster: ok("))
            .unwrap_or_else(|| panic!("{check} offered no waiver:\n{s}"))
            .trim()
            .replace("WHY?", "verified false positive");

        // Paste it where the row points — above that line, which is what the
        // waiver grammar means by "above the item" for a site-scoped finding.
        let at = row
            .split('\t')
            .find_map(|c| {
                c.rsplit_once(':')
                    .and_then(|(_, n)| n.parse::<usize>().ok())
            })
            .unwrap_or_else(|| panic!("no file:line in row: {row}"));
        let mut out: Vec<String> = original.lines().map(str::to_string).collect();
        out.insert(at - 1, waiver.clone());
        std::fs::write(src.join("lib.rs"), out.join("\n") + "\n").unwrap();

        let after = rows_of(&ur_stdout(&["--root", r, check])).len();
        let unwaived = rows_of(&ur_stdout(&["--root", r, "--no-suppress", check])).len();
        assert!(
            after < unwaived,
            "{check} suggested `{waiver}` and then ignored it ({after} of {unwaived} rows remain)"
        );
        std::fs::write(src.join("lib.rs"), &original).unwrap();
    }
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn suggest_waivers_says_so_when_a_check_cannot_use_them() {
    // Silence here is what sent a real agent off to invent its own format.
    //
    // The check named here must be one that genuinely ignores waivers.
    // `stringly` used to stand in for that and does not: it filters on them and
    // honours the key `--suggest-waivers` prints, so the note was false and the
    // test was pinning the falsehood. `conversions` neither suggests nor filters.
    let out = ur()
        .args(["--root", WV, "--suggest-waivers", "conversions"])
        .output()
        .unwrap();
    let err = all_output(&out);
    assert!(
        err.contains("does not support waivers"),
        "expected a note, got:\n{}",
        err
    );
    // And it must not cry wolf on a check that does support them.
    let ok = ur()
        .args(["--root", WV, "--suggest-waivers", "dead-code"])
        .output()
        .unwrap();
    assert!(
        !all_output(&ok).contains("does not support waivers"),
        "dead-code supports waivers now"
    );
}

#[test]
fn one_enum_named_waiver_covers_every_missing_variant() {
    // `ok(enum-coverage/Modal)` against findings keyed `Modal::None`,
    // `Modal::NewDoc`, … Before the prefix match this needed one comment per
    // missing variant — four, on a real row.
    let without = ur_stdout(&["--root", WV, "--no-suppress", "enum-coverage", "Modal"]);
    let with = ur_stdout(&["--root", WV, "enum-coverage", "Modal"]);
    assert_eq!(rows_of(&without).len(), 1);
    assert!(rows_of(&with).is_empty(), "one waiver should clear the row");

    // …and the count lands in `below_audit`, not `suppresses`: this row misses
    // four of five variants, so `audit`'s `--max-missing 1` filters it out and
    // the waiver earns nothing there. That distinction is the whole point of
    // the two columns — a real ledger was a third full of waivers like this
    // while reporting "0 orphaned".
    let waivers = ur_stdout(&[
        "--root",
        WV,
        "waivers",
        "--check",
        "enum-coverage",
        "--today",
        TODAY,
    ]);
    let s = String::from_utf8_lossy(&waivers);
    let row = s.lines().find(|l| l.contains("Modal")).expect("Modal row");
    let cols: Vec<&str> = row.split('\t').collect();
    assert_eq!(cols[5], "0", "earns nothing in audit: {row}");
    assert_eq!(cols[6], "4", "one comment, four variants: {row}");
}

/// The false alarm this split exists to end: `audit` used to lump every
/// zero-hit waiver under "suppressing nothing", including ones suppressing
/// real rows that merely score below the gate. It could not do better, because
/// the battery it runs only counts gating hits — the permissive pass that
/// tells the two apart was something only `waivers` ran.
#[test]
fn audit_separates_dead_waivers_from_merely_below_threshold_ones() {
    let audit = ur_stdout_allow_findings(&["--root", WV, "--all-stdout", "audit"]);
    let a = String::from_utf8_lossy(&audit);
    let line = a
        .lines()
        .find(|l| l.starts_with("(audit:"))
        .unwrap_or_else(|| panic!("no audit summary line:\n{a}"));
    assert!(
        line.contains("1 of them suppressing nothing"),
        "the genuinely dead one, named as such:\n{line}"
    );
    // `ok(error-swallows/.ok)` over a `let-_` row — "deliberately the wrong
    // kind" — suppresses nothing, but its finding is not gone: it is
    // mis-keyed, and must not be counted with the dead.
    assert!(
        line.contains("1 mis-keyed"),
        "the wrong-key waiver, told apart:\n{line}"
    );
    assert!(
        line.contains("1 suppressing only below audit's thresholds"),
        "and the working one, not accused:\n{line}"
    );
    // Two is few enough to name: the count alone sent nobody to the ledger.
    let named = a
        .lines()
        .find(|l| l.starts_with("note: waiver(s) suppressing nothing"))
        .unwrap_or_else(|| panic!("the dead waivers were counted but not named:\n{a}"));
    assert_eq!(
        named.matches(".rs:").count(),
        1,
        "the dead site, file:line:\n{named}"
    );
    // The same two numbers `waivers` reports, from a run that costs one extra
    // pass instead of a second command.
    let w = ur_stdout(&["--root", WV, "--all-stdout", "waivers", "--today", TODAY]);
    let w = String::from_utf8_lossy(&w);
    assert!(
        w.contains("1 waiver(s) suppress nothing at all"),
        "waivers must still agree:\n{w}"
    );
    assert!(
        w.contains("1 waiver(s) suppress only findings below audit's thresholds"),
        "waivers must still agree:\n{w}"
    );
}

/// A waiver the parser read but nobody can review — no date, no reason — hides
/// its finding exactly as well as a good one, and the digest used to read
/// byte-for-byte the same either way.
///
/// One session's waivers were written by a script whose `^(\s*)` matched the
/// preceding newline, so a blank line landed between each `ok(...)` key and its
/// date. `is_continuation` stops at a blank line, so the date and the reason
/// were lost; `is_codeless` walks past it to the item, so the suppression
/// landed anyway. Seven of them took a tree from 13 gating findings to zero.
/// The hygiene note said so — below the digest, and the command consuming it
/// was `audit | grep -E "^\(audit:"`.
#[test]
fn the_audit_line_says_when_a_waiver_cannot_be_reviewed() {
    let dir = scratch("audit-waiver-hygiene");
    std::fs::write(
        dir.join("src/lib.rs"),
        "// unruster: ok(dead-code)\n\
         \n\
         // 2026-09-13 — a reason the parser never reaches, past the blank line.\n\
         \n\
         pub fn split_from_its_date() -> u32 { 7 }\n\
         \n\
         // unruster: ok(dead-code) 2026-09-13 — adjacent, and so readable.\n\
         pub fn well_formed() -> u32 { 8 }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let out = ur_stdout(&["--root", root, "--all-stdout", "audit"]);
    let text = String::from_utf8(out).unwrap();
    let line = text
        .lines()
        .find(|l| l.starts_with("(audit:"))
        .unwrap_or_else(|| panic!("no audit summary line:\n{text}"));
    assert!(
        line.contains("2 waiver(s) hiding 2 finding(s)"),
        "both still suppress — that half is deliberate:\n{line}"
    );
    assert!(
        line.contains("1 undated") && line.contains("1 with no reason"),
        "and the digest says which one cannot be reviewed:\n{line}"
    );
    assert!(
        line.contains("`unruster waivers` to review"),
        "with the command that can rewrite it:\n{line}"
    );

    // The same tree with both waivers written properly: nothing extra, because
    // appending an alarm to every run is what teaches readers to ignore it.
    std::fs::write(
        dir.join("src/lib.rs"),
        "// unruster: ok(dead-code)\n\
         // 2026-09-13 — the date on the continuation line, where the parser reads it.\n\
         pub fn split_from_its_date() -> u32 { 7 }\n\
         \n\
         // unruster: ok(dead-code) 2026-09-13 — adjacent, and so readable.\n\
         pub fn well_formed() -> u32 { 8 }\n",
    )
    .unwrap();
    let clean = String::from_utf8(ur_stdout(&["--root", root, "--all-stdout", "audit"])).unwrap();
    let line = clean
        .lines()
        .find(|l| l.starts_with("(audit:"))
        .unwrap_or_else(|| panic!("no audit summary line:\n{clean}"));
    assert!(
        line.contains("2 waiver(s) hiding 2 finding(s)"),
        "same suppression:\n{line}"
    );
    assert!(
        !line.contains("undated") && !line.contains("no reason"),
        "and nothing to say about it:\n{line}"
    );
}

#[test]
fn orphan_detection_agrees_with_the_audit_line() {
    // These two used to contradict each other in the same run: `audit` counted
    // hits under its own (strict) config while `waivers` counted them wide
    // open, so a ledger could report "0 orphaned" next to an audit line saying
    // several suppressed nothing.
    //
    // The audit line now splits that set in two, because calling all of it
    // "suppressing nothing" cried wolf at waivers that suppress real
    // below-threshold rows. `--orphaned` deliberately keeps selecting the
    // whole `hits() == 0` set — for a *listing* the useful question is "what
    // is not holding the gate open" — so the invariant is that the two audit
    // numbers partition exactly what `--orphaned` lists. A drift either way
    // means one surface has changed its mind about what a dead waiver is.
    // `--all-stdout`: the audit summary rides stderr by default.
    let audit = ur_stdout_allow_findings(&["--root", WV, "--all-stdout", "audit"]);
    let a = String::from_utf8_lossy(&audit);
    let line = a
        .lines()
        .find(|l| l.starts_with("(audit:"))
        .unwrap_or_else(|| panic!("no audit summary line:\n{a}"));
    let count_before = |needle: &str| -> usize {
        line.split(", ")
            .find(|p| p.contains(needle))
            .and_then(|p| p.trim().split(' ').next()?.parse().ok())
            .unwrap_or(0)
    };
    // Mis-keyed waivers suppress nothing too, so `--orphaned` lists them —
    // with the right key — though they are not dead.
    let dead = count_before("suppressing nothing") + count_before("mis-keyed");
    let below_only = count_before("suppressing only below audit's thresholds");
    let orphaned = rows_of(&ur_stdout(&[
        "--root",
        WV,
        "waivers",
        "--orphaned",
        "--today",
        TODAY,
    ]));
    assert_eq!(
        dead,
        orphaned.len(),
        "audit's dead count must be what `waivers --orphaned` lists:\naudit said \
         {dead} dead + {below_only} below-threshold, waivers listed {}\n{line}",
        orphaned.len()
    );
    let widened = rows_of(&ur_stdout(&[
        "--root",
        WV,
        "waivers",
        "--orphaned",
        "--include-below-audit",
        "--today",
        TODAY,
    ]));
    assert_eq!(
        dead + below_only,
        widened.len(),
        "and the two counts together must be the widened listing:\n{line}"
    );
    // And the alarming half must not be the whole half: the call to action is
    // only earned when a comment genuinely describes nothing.
    if dead == 0 {
        assert!(
            !line.contains("`unruster waivers` to review"),
            "nothing is dead, so nothing to review:\n{line}"
        );
    }
}

#[test]
fn a_group_key_waives_every_check_in_the_group() {
    // `divergence` and `enum-coverage` ask the same question of the same site.
    // Six of thirty-three waivers on a real ledger had the reason `same.`,
    // written only because the check name differed.
    let div_off = ur_stdout(&["--root", WV, "--no-suppress", "divergence", "G"]);
    let cov_off = ur_stdout(&["--root", WV, "--no-suppress", "enum-coverage", "G"]);
    assert!(
        !rows_of(&div_off).is_empty(),
        "fixture needs a divergence pair"
    );
    assert!(
        String::from_utf8_lossy(&cov_off).contains("narrow"),
        "fixture needs an enum-coverage row on the same fn"
    );
    // One comment, both checks.
    let div_on =
        String::from_utf8_lossy(&ur_stdout(&["--root", WV, "divergence", "G"])).into_owned();
    let cov_on =
        String::from_utf8_lossy(&ur_stdout(&["--root", WV, "enum-coverage", "G"])).into_owned();
    assert!(
        !div_on.contains("narrow"),
        "group key must cover divergence:\n{div_on}"
    );
    assert!(!cov_on.contains("narrow"), "…and enum-coverage:\n{cov_on}");
}

#[test]
fn a_waiver_naming_an_unknown_check_is_reported() {
    // A typo'd check name waives nothing, silently — the same dead weight as an
    // orphan, but catchable the moment the comment is read.
    let out = ur()
        .args(["--root", TYPO_FIXTURE, "casts", "--summary"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("does not have") && err.contains("divergance"),
        "expected an unknown-check note, got:\n{}",
        err
    );
}

#[test]
fn a_fn_named_only_by_an_attribute_string_is_not_dead() {
    // `#[serde(default = "default_true")]` is a real call the derive expands,
    // but the name lives in a string literal.
    let out = ur_stdout(&["--root", WV, "--no-suppress", "dead-code"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        !s.contains("default_true"),
        "attribute-named fn must not read as dead:\n{}",
        s
    );
}

#[test]
fn pointer_casts_inside_unsafe_are_the_ffi_boundary_not_a_defect() {
    let hidden = ur_stdout(&["--root", WV, "casts", "--class", "ptr"]);
    let shown = ur_stdout(&[
        "--root",
        WV,
        "casts",
        "--class",
        "ptr",
        "--include-unsafe-ptr",
    ]);
    assert_eq!(rows_of(&hidden).len(), 1, "only the safe cast");
    assert_eq!(
        rows_of(&shown).len(),
        3,
        "--include-unsafe-ptr restores them"
    );
}

#[test]
fn test_named_files_are_not_production_code() {
    // `looks_like_test_named` only ever widened `--scope tests`; under
    // `production` a `foo_tests.rs` was analysed as production, so swallows in
    // test helpers were reported as defects. Per-file cfg stripping cannot
    // catch it — the `#[cfg(test)] mod` gate lives in the *parent* file.
    let prod = ur_stdout(&["--root", SCOPE_FIXTURE, "error-swallows"]);
    let all = ur_stdout(&["--root", SCOPE_FIXTURE, "--scope", "all", "error-swallows"]);
    let tests = ur_stdout(&[
        "--root",
        SCOPE_FIXTURE,
        "--scope",
        "tests",
        "error-swallows",
    ]);
    assert_eq!(rows_of(&prod).len(), 1, "only lib.rs is production");
    assert_eq!(rows_of(&all).len(), 3);
    assert_eq!(rows_of(&tests).len(), 2, "tests.rs + foo_tests.rs");
}

#[test]
fn divergence_collapses_one_decision_into_one_row() {
    // The scan is an N×M cross-product by construction, but "this fn omits
    // Group" is one decision no matter how many siblings handle Group. On a
    // real tree three such decisions filled seventeen rows.
    let out = ur_stdout(&["--root", DIVGROUP, "divergence"]);
    let rows = rows_of(&out);
    let collapsed: usize = rows
        .iter()
        .filter_map(|r| r.split("(+").nth(1))
        .filter_map(|r| r.split(' ').next())
        .filter_map(|n| n.parse::<usize>().ok())
        .sum();
    assert!(
        collapsed > 0,
        "expected some rows to absorb siblings:\n{:?}",
        rows
    );
    assert!(
        rows.len() < rows.len() + collapsed,
        "grouping must reduce the row count"
    );
    // Every lean site appears at most once per (enum, delta).
    let mut keys: Vec<String> = rows
        .iter()
        .map(|r| {
            let c: Vec<&str> = r.split('\t').collect();
            format!("{}|{}|{}", c[0], c[3], c[5])
        })
        .collect();
    let before = keys.len();
    keys.sort();
    keys.dedup();
    assert_eq!(
        before,
        keys.len(),
        "duplicate (enum, delta, lean) rows remain"
    );
}

#[test]
fn item_scoped_variant_keyed_waiver_retires_a_divergence_pair() {
    // The arena `NodeContent::Group` shape: one comment on the lean side,
    // scoped to the whole fn, keyed to the one variant it means.
    // Scoped to `Node`: the fixture carries other enums for other cases.
    let without = ur_stdout(&["--root", WV, "--no-suppress", "divergence", "Node"]);
    let with = ur_stdout(&["--root", WV, "divergence", "Node"]);
    assert_eq!(rows_of(&without).len(), 1, "fixture should have one pair");
    assert!(
        rows_of(&with).is_empty(),
        "the variant-keyed waiver should retire it:\n{}",
        String::from_utf8_lossy(&with)
    );
    assert!(
        ur_stderr(&["--root", WV, "divergence", "Node"]).contains("1 waived"),
        "the summary must report what it hid — a silent drop reads as clean"
    );
}

#[test]
fn a_keyed_waiver_naming_the_wrong_key_suppresses_nothing() {
    // `ok(error-swallows/.ok)` sits on a `let _ =` line. Matching it would be
    // the over-suppression the key exists to prevent.
    let out = ur_stdout(&["--root", WV, "error-swallows"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains("wrong_key"),
        "the mismatched-key row must survive:\n{}",
        s
    );
}

#[test]
fn a_waiver_for_one_check_does_not_silence_another_on_the_same_line() {
    // Two checks, one line, one waiver: only the named check is waived.
    let swallows = ur_stdout(&["--root", WV, "error-swallows"]);
    assert_eq!(
        rows_of(&swallows).len(),
        1,
        "two of three swallows are waived, the wrong-key one is not"
    );
    // The divergence waiver must not touch error-swallows, and vice versa.
    let s = String::from_utf8_lossy(&swallows);
    assert!(!s.contains("strip_incoming_refs"), "check leaked: {}", s);
}

#[test]
fn a_reason_wrapped_across_lines_is_rejoined() {
    // Reflow tolerance: a human (or rustfmt) breaking a long waiver must not
    // truncate what the listing reports.
    let out = ur_stdout(&["--root", WV, "waivers", "--today", TODAY]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains(
            "Group is a structural child edge, not a consumer reference; \
                    every consumer walk in this impl excludes it deliberately."
        ),
        "three-line reason should come back as one string:\n{}",
        s
    );
}

#[test]
fn waivers_listing_reports_scope_key_and_suppression_count() {
    let out = ur_stdout(&["--root", WV, "waivers", "--today", TODAY]);
    assert_tsv_cols(&out, 9);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("\titem\t"), "item scope must be visible:\n{}", s);
    assert!(s.contains("\tsite\t"), "site scope must be visible:\n{}", s);
    assert!(
        s.contains("Node::Group"),
        "the key belongs in its own column:\n{}",
        s
    );
    // The guardrail on item scope: a waiver that hides a lot must say so.
    let summary = ur_stderr(&["--root", WV, "waivers", "--today", TODAY]);
    assert!(summary.contains("item-scoped"), "{}", summary);
    assert!(summary.contains("orphaned"), "{}", summary);
}

#[test]
fn orphaned_finds_waivers_that_suppress_nothing() {
    // Dead by default: the ones whose comment now lies. The below-threshold
    // one is a working waiver and is reached only by name.
    let out = ur_stdout(&["--root", WV, "waivers", "--orphaned", "--today", TODAY]);
    let rows = rows_of(&out);
    assert_eq!(rows.len(), 2, "two dead:\n{:?}", rows);
    for r in &rows {
        let cols: Vec<&str> = r.split('\t').collect();
        assert_eq!(cols[5], "0", "orphaned rows earn nothing in audit: {}", r);
        assert_eq!(cols[6], "0", "a below-audit waiver is not an orphan: {}", r);
    }
    let out = ur_stdout(&[
        "--root",
        WV,
        "waivers",
        "--orphaned",
        "--include-below-audit",
        "--today",
        TODAY,
    ]);
    let rows = rows_of(&out);
    assert_eq!(rows.len(), 3, "two dead + one below-audit:\n{:?}", rows);
    // The two sub-cases must be distinguishable, or "delete it" and "it is
    // below your thresholds" collapse into one unactionable bucket.
    let below: Vec<&String> = rows
        .iter()
        .filter(|r| r.split('\t').nth(6) != Some("0"))
        .collect();
    assert_eq!(
        below.len(),
        1,
        "exactly one is below-audit rather than dead:\n{:?}",
        rows
    );
}

#[test]
fn stale_measures_against_the_pinned_date() {
    // Fixture ages at TODAY: 2650d, 208d, 186d, 186d, and one undated.
    let over_365 = rows_of(&ur_stdout(&[
        "--root", WV, "waivers", "--stale", "365", "--today", TODAY,
    ]));
    assert_eq!(over_365.len(), 2, "2650d + the undated one: {:?}", over_365);
    let over_200 = rows_of(&ur_stdout(&[
        "--root", WV, "waivers", "--stale", "200", "--today", TODAY,
    ]));
    assert_eq!(over_200.len(), 3, "208d joins them: {:?}", over_200);
}

#[test]
fn an_undated_waiver_counts_as_stale_at_every_threshold() {
    // Deliberate: a waiver with no date cannot be shown to be fresh, so
    // treating it as fresh would make dating optional in practice. `--stale`
    // and `--fail-on-stale` agree on this.
    let huge = rows_of(&ur_stdout(&[
        "--root", WV, "waivers", "--stale", "99999", "--today", TODAY,
    ]));
    assert_eq!(huge.len(), 1, "only the undated one survives: {:?}", huge);
    assert!(
        huge[0].starts_with("—\t"),
        "and it is the undated one: {:?}",
        huge
    );
}

#[test]
fn fail_on_stale_gates_the_exit_code() {
    ur().args([
        "--root",
        WV,
        "waivers",
        "--fail-on-stale",
        "365",
        "--today",
        TODAY,
    ])
    .assert()
    .failure();
    // A tree whose waivers are all dated and fresh passes the gate. Upgrading
    // stamps today's date on the legacy one; removing the 2019 orphan clears
    // the rest.
    let root = scratch_fixture("waivers-gate");
    let r = root.to_str().unwrap();
    ur_stdout(&[
        "--root",
        r,
        "waivers",
        "--upgrade",
        "--write",
        "--today",
        TODAY,
    ]);
    ur_stdout(&[
        "--root", r, "waivers", "--stale", "365", "--remove", "--write", "--today", TODAY,
    ]);
    ur().args([
        "--root",
        r,
        "waivers",
        "--fail-on-stale",
        "365",
        "--today",
        TODAY,
    ])
    .assert()
    .success();
}

#[test]
fn suggest_waivers_prints_a_line_that_actually_works() {
    // The suggestion is the only place the grammar is spelled out at the point
    // of use, so it has to be exactly right — key included.
    let out = ur_stdout(&[
        "--root",
        WV,
        "--no-suppress",
        "--suggest-waivers",
        "divergence",
    ]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains("// unruster: ok(divergence/Node::Group)"),
        "suggestion must carry the qualified key:\n{}",
        s
    );
    // And it must be the same spelling the fixture already proves works.
    let suggested = s
        .lines()
        .find(|l| l.contains("unruster: ok("))
        .unwrap()
        .trim();
    assert!(suggested.contains(" — WHY?"), "{}", suggested);
}

#[test]
fn mutating_actions_are_dry_runs_until_write_is_given() {
    let root = scratch_fixture("waivers-dryrun");
    let file = root.join("lib.rs");
    let before = std::fs::read_to_string(&file).unwrap();
    let r = root.to_str().unwrap();

    let out = ur_stdout(&["--root", r, "waivers", "--upgrade", "--today", TODAY]);
    assert!(
        String::from_utf8_lossy(&out).contains("+"),
        "a dry run should still show the diff"
    );
    ur_stdout(&[
        "--root",
        r,
        "waivers",
        "--orphaned",
        "--remove",
        "--today",
        TODAY,
    ]);
    assert_eq!(
        before,
        std::fs::read_to_string(&file).unwrap(),
        "neither action may touch the file without --write"
    );
}

#[test]
fn upgrade_qualifies_a_legacy_waiver_with_the_check_that_hit_it() {
    let root = scratch_fixture("waivers-upgrade");
    let file = root.join("lib.rs");
    let r = root.to_str().unwrap();

    ur_stdout(&[
        "--root",
        r,
        "waivers",
        "--upgrade",
        "--write",
        "--today",
        TODAY,
    ]);
    let after = std::fs::read_to_string(&file).unwrap();
    assert!(
        after.contains("// unruster: ok(error-swallows) 2026-08-06 — best effort"),
        "check inferred, date stamped, reason preserved:\n{}",
        after
    );
    // The upgraded waiver must still do its job, and no longer be legacy.
    assert_eq!(
        rows_of(&ur_stdout(&["--root", r, "error-swallows"])).len(),
        1
    );
    assert!(!ur_stderr(&["--root", r, "error-swallows"]).contains("predate"));
}

#[test]
fn remove_strips_a_multi_line_waiver_and_leaves_valid_source() {
    let root = scratch_fixture("waivers-remove");
    let file = root.join("lib.rs");
    let r = root.to_str().unwrap();

    ur_stdout(&[
        "--root",
        r,
        "waivers",
        "--check",
        "divergence",
        "--remove",
        "--write",
        "--today",
        TODAY,
    ]);
    let after = std::fs::read_to_string(&file).unwrap();
    assert!(
        !after.contains("unruster: ok(divergence"),
        "all three lines of the wrapped waiver should be gone:\n{}",
        after
    );
    assert!(
        !after.contains("child edge, not a consumer reference"),
        "continuation lines must go too, not just the head:\n{}",
        after
    );
    // Still parses, and the finding it was hiding comes back.
    assert!(syn::parse_file(&after).is_ok(), "removal broke the source");
    assert_eq!(rows_of(&ur_stdout(&["--root", r, "divergence"])).len(), 1);
}

#[test]
fn removing_a_trailing_waiver_keeps_the_code_on_its_line() {
    let root = scratch_fixture("waivers-trailing");
    let file = root.join("lib.rs");
    let r = root.to_str().unwrap();

    ur_stdout(&[
        "--root",
        r,
        "waivers",
        "--check",
        "error-swallows",
        "--remove",
        "--write",
        "--today",
        TODAY,
    ]);
    let after = std::fs::read_to_string(&file).unwrap();
    assert!(
        after.contains("let _ = std::fs::remove_file(p);"),
        "the statement must survive its comment:\n{}",
        after
    );
    assert!(!after.contains("absence is fine"), "{}", after);
    // A trailing waiver can carry continuation lines too; leaving them behind
    // would strand prose that no longer refers to anything.
    assert!(
        !after.contains("directory already existing is the common case"),
        "continuation of a trailing waiver must go with it:\n{}",
        after
    );
    assert!(
        after.contains("let _ = std::fs::create_dir(p);"),
        "…but its statement stays:\n{}",
        after
    );
    assert!(syn::parse_file(&after).is_ok(), "removal broke the source");
}

#[test]
fn takes_mut_without_a_type_ranks_candidates_instead_of_erroring() {
    let out = ur_stdout(&["--root", FIXTURE, "takes-mut"]);
    let rows = rows_of(&out);
    assert!(!rows.is_empty(), "expected candidate types, got nothing");
    assert_tsv_cols(&out, 2);
    let first = rows[0].split('\t').next().unwrap().parse::<usize>();
    assert!(
        first.is_ok(),
        "first column should be a count: {:?}",
        rows[0]
    );
}

#[test]
fn catch_all_arms_without_a_name_scans_every_enum() {
    let out = ur_stdout(&["--root", FIXTURE, "catch-all-arms"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.lines().any(|l| l.starts_with("Token\t")),
        "bare invocation should behave like --all:\n{}",
        s
    );
}

#[test]
fn json_output_is_parseable_and_keeps_line_numbers_numeric() {
    let out = ur_stdout(&["--root", FIXTURE, "--json", "enum-coverage", "Token"]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.trim_start().starts_with('{') && s.trim_end().ends_with('}'));
    assert!(s.contains("\"command\": \"enum-coverage\""));
    assert!(
        s.contains("\"line\": "),
        "line must be a number field, not part of a file:line string:\n{}",
        s
    );
    assert!(
        !s.contains("\"line\": \""),
        "line must not be quoted:\n{}",
        s
    );
    // Balanced braces is a cheap structural check that catches a truncated or
    // double-closed document without pulling in a JSON parser.
    let opens = s.chars().filter(|c| *c == '{').count();
    let closes = s.chars().filter(|c| *c == '}').count();
    assert_eq!(opens, closes, "unbalanced braces in JSON output:\n{}", s);
}

#[test]
fn json_output_survives_a_command_with_no_findings() {
    let out = ur_stdout(&["--root", DIV, "--json", "pass-through"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains("\"rows\": []"),
        "expected an empty rows array:\n{}",
        s
    );
}

#[test]
fn json_audit_labels_every_section() {
    let out = ur()
        .args(["--root", FIXTURE, "--json", "audit"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("\"title\": \"[high] divergence"),
        "sections need titles:\n{}",
        s
    );
    assert!(
        s.contains("\"summary\": \""),
        "sections need summaries:\n{}",
        s
    );
}

#[test]
fn all_stdout_moves_the_summary_line_off_stderr() {
    let out = ur()
        .args(["--root", FIXTURE, "--all-stdout", "inventory"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("items)"),
        "expected the summary on stdout"
    );
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains("items)"),
        "summary should not be duplicated on stderr"
    );
}

#[test]
fn row_capped_checks_announce_what_they_dropped() {
    // A capped list reads as the whole result set: "20 rows" gets treated as
    // "20 hits". The cap has to say so.
    ur().args(["--root", FIXTURE, "stringly", "--top", "1"])
        .assert()
        .success()
        .stdout(contains("note: showing 1 of"));
}

#[test]
fn the_truncation_note_survives_the_redirect_callers_actually_write() {
    // Everything on stderr is commentary a caller can discard and still hold a
    // correct answer — except this. One real session paired `2>/dev/null` with
    // `| head -N` on five of seven invocations, so the line saying the answer
    // was cut short was the first thing thrown away, and three rows of
    // thirty-seven read as the whole tree. The cut goes where the rows go.
    let out = ur()
        .args(["--root", FIXTURE, "--top", "1", "inventory"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("`unruster inventory --top 0` for the rest"),
        "the cut did not survive `2>/dev/null`, or stopped naming the command:\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
    // And it stays out of the row stream a consumer parses.
    assert_eq!(rows_of(&out.stdout).len(), 1);
    assert_tsv_cols(&out.stdout, 5);
}

// ════════════════════════════════════════════════════════════════════════════
//  Divergence — regressions from the 0.1.30 field run (see impl_logs/).
// ════════════════════════════════════════════════════════════════════════════

#[test]
fn divergence_accepts_the_all_flag_documented_in_the_quickstart() {
    // The quickstart advertised `divergence --all`; the command rejected it,
    // so the first thing an agent typed after reading help was an error.
    ur().args(["--root", FIXTURE, "divergence", "--all"])
        .assert()
        .success();
}

#[test]
fn divergence_drops_pairs_with_no_shared_variant() {
    // Two sites naming disjoint variants are a family of single-purpose fns,
    // not a disagreement. Scoring them by |lean|/|rich| gave every such pair
    // 1.00 — the top of the ranking — so the loudest rows were all noise.
    let out = ur_stdout(&["--root", FIXTURE, "divergence", "--min-score", "0.0"]);
    for line in rows_of(&out) {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 2 {
            continue;
        }
        let score: f64 = cols[1].parse().unwrap_or(0.0);
        assert!(
            score < 1.0,
            "a 1.00 score means |lean|/|rich|, not a real intersection: {:?}",
            line
        );
    }
}

#[test]
fn divergence_top_caps_the_ranking_not_the_scan() {
    // Capping mid-scan made `--top` a prefix by enum name: on a 170-enum tree
    // only the first six enums alphabetically were ever reachable.
    let capped = ur_stdout(&[
        "--root",
        FIXTURE,
        "divergence",
        "--min-score",
        "0.0",
        "--top",
        "1",
    ]);
    let full = ur_stdout(&["--root", FIXTURE, "divergence", "--min-score", "0.0"]);
    let capped_rows = rows_of(&capped);
    let full_rows = rows_of(&full);
    if !full_rows.is_empty() {
        assert_eq!(capped_rows.len(), 1, "--top 1 must yield exactly one row");
        assert_eq!(
            capped_rows[0], full_rows[0],
            "the capped row must be the globally highest-scoring one"
        );
    }
}

#[test]
fn handling_divergence_reports_one_row_per_careless_site() {
    // One careless site with N careful siblings is one decision, not N rows.
    let out = ur_stdout(&["--root", FIXTURE, "divergence", "--handling"]);
    let mut sites: Vec<String> = rows_of(&out)
        .iter()
        .filter_map(|l| l.split('\t').nth(4).map(str::to_string))
        .collect();
    let before = sites.len();
    sites.sort();
    sites.dedup();
    assert_eq!(before, sites.len(), "duplicate careless sites in output");
}

// ─── coverage: outline filters, ambiguity, conversions classes ─────────────

#[test]
fn outline_kind_filter_keeps_only_that_kind() {
    let out = ur_stdout(&[
        "--root",
        FIXTURE,
        "outline",
        "src/main.rs",
        "--kind",
        "struct",
    ]);
    let rows = rows_of(&out);
    assert!(!rows.is_empty(), "fixture main.rs defines structs");
    for r in &rows {
        assert!(
            r.starts_with("struct"),
            "non-struct row leaked through: {r}"
        );
    }
}

#[test]
fn outline_name_filter_lists_one_types_members_in_a_file() {
    // The one filter `inventory` had and `outline` did not. Asked for a type's
    // members inside a long file, a session wrote
    // `outline app_state.rs | grep -iE 'editopstate|take_drag|cancel'`, which
    // dropped every member the filter did not happen to name, then retried
    // with `sed -n '/impl EditOpState/,/^impl /p'` — whose `^impl ` never
    // matches the tab-separated `impl` row, so the range ran into three
    // unrelated types. Two calls and a wrong answer.
    let out = ur_stdout(&[
        "--root",
        FIXTURE,
        "outline",
        "src/main.rs",
        "--name",
        "Document::*",
    ]);
    let rows = rows_of(&out);
    assert!(!rows.is_empty(), "Document has members in the fixture");
    for r in &rows {
        assert!(r.starts_with("impl-fn"), "not a member of Document: {r}");
    }
    assert!(
        rows.iter().any(|r| r.contains("classify_token")),
        "{rows:?}"
    );
}

#[test]
fn outline_and_inventory_agree_on_what_name_selects() {
    // The two listings are meant to differ in their defaults, not in what they
    // can show — the invariant `--vis`/`--pub-only` already state. A second,
    // drifting copy of the matcher is how that stops being true.
    let by_outline = rows_of(&ur_stdout(&[
        "--root",
        FIXTURE,
        "outline",
        "src/main.rs",
        "--name",
        "Document::*",
    ]))
    .len();
    let by_inventory = rows_of(&ur_stdout(&[
        "--root",
        FIXTURE,
        "inventory",
        "--name",
        "Document::*",
    ]))
    .len();
    assert_eq!(
        by_outline, by_inventory,
        "the same glob selected different sets"
    );
}

#[test]
fn outline_name_that_matches_nothing_says_why() {
    ur().args([
        "--root",
        FIXTURE,
        "outline",
        "src/main.rs",
        "--name",
        "Nope::*",
    ])
    .assert()
    .success()
    .stdout(contains("nothing matches `Nope::*`"))
    .stdout(contains("`*` is the only metacharacter"));
}

#[test]
fn outline_sort_kind_groups_rows_into_a_census() {
    let out = ur_stdout(&[
        "--root",
        FIXTURE,
        "outline",
        "src/main.rs",
        "--sort",
        "kind",
    ]);
    let kinds: Vec<String> = rows_of(&out)
        .iter()
        .map(|r| r.split('\t').next().unwrap().to_string())
        .collect();
    // Grouped means each kind appears in one contiguous run.
    let mut seen: Vec<&String> = Vec::new();
    for k in &kinds {
        if seen.last() != Some(&k) {
            assert!(
                !seen.contains(&k),
                "kind `{k}` appears in two separate runs: {kinds:?}"
            );
            seen.push(k);
        }
    }
}

#[test]
fn outline_names_every_file_an_ambiguous_suffix_matches() {
    let root = std::env::temp_dir().join("unruster_outline_ambig");
    let _ = std::fs::remove_dir_all(&root);
    for m in ["alpha", "beta"] {
        let d = root.join("src").join(m);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("util.rs"), "pub fn helper() {}\n").unwrap();
    }
    let out = ur()
        .args(["--root", root.to_str().unwrap(), "outline", "util.rs"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let err = String::from_utf8_lossy(&out.stdout);
    assert!(
        err.contains("matches 2 files"),
        "expected ambiguity note, got: {err}"
    );
    // Both files are outlined rather than one silently winning.
    let rows = rows_of(&out.stdout);
    assert_eq!(rows.len(), 2, "{rows:?}");
}

#[test]
fn conversions_class_filter_accepts_every_kind() {
    for k in [
        ".into",
        ".try_into",
        ".to_string",
        ".to_owned",
        ".to_vec",
        ".as_str",
        ".as_bytes",
        ".as_ref",
        ".as_mut",
        ".parse",
        ".cloned",
        ".copied",
        ".collect",
        "::from",
        "::try_from",
    ] {
        ur().args(["--root", FIXTURE, "conversions", "--class", k])
            .assert()
            .success();
    }
}

// ─── coverage: config-drift targeting, ranking, waivers ────────────────────

#[test]
fn config_drift_unknown_type_reports_and_exits_2() {
    let out = ur()
        .args([
            "--root",
            "tests/fixtures/drift",
            "config-drift",
            "NoSuchOpts",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("NoSuchOpts"), "{err}");
}

#[test]
fn config_drift_min_score_gate_drops_everything_below_it() {
    let out = ur_stdout(&[
        "--root",
        "tests/fixtures/drift",
        "config-drift",
        "--min-score",
        "9999",
    ]);
    assert!(rows_of(&out).is_empty(), "a 9999 gate must drop every row");
}

/// Two drifting types rank against each other; identical literals and
/// single-site types stay silent; a waiver retires its row.
fn drift_pair_fixture(name: &str, waiver: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&root);
    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    let waiver_line = if waiver.is_empty() {
        String::new()
    } else {
        format!("        {waiver}\n")
    };
    std::fs::write(
        src.join("lib.rs"),
        format!(
            "pub struct A {{ pub depth: u32, pub wide: bool }}\n\
             pub struct B {{ pub max: u32, pub loud: bool }}\n\
             pub struct C {{ pub k: u32 }}\n\
             pub struct D {{ pub only: u32 }}\n\
             pub struct T(pub u32);\n\
             pub mod one {{\n\
                 pub fn a() -> crate::A {{\n\
             {waiver_line}        crate::A {{ depth: 3, wide: true }}\n\
                 }}\n\
                 pub fn b() -> crate::B {{ crate::B {{ max: 10, loud: true }} }}\n\
                 pub fn c() -> crate::C {{ crate::C {{ k: 1 }} }}\n\
                 pub fn t() -> crate::T {{ crate::T {{ 0: 1 }} }}\n\
             }}\n\
             pub mod two {{\n\
                 pub fn a() -> crate::A {{ crate::A {{ depth: 9, wide: true }} }}\n\
                 pub fn b() -> crate::B {{ crate::B {{ max: 99, loud: false }} }}\n\
                 pub fn c() -> crate::C {{ crate::C {{ k: 1 }} }}\n\
                 pub fn d() -> crate::D {{ crate::D {{ only: 7 }} }}\n\
             }}\n"
        ),
    )
    .unwrap();
    root
}

#[test]
fn config_drift_ranks_two_drifting_types_and_stays_quiet_on_agreement() {
    let root = drift_pair_fixture("unruster_drift_two", "");
    let out = ur_stdout(&["--root", root.to_str().unwrap(), "config-drift"]);
    let rows = rows_of(&out);
    let tys: Vec<&str> = rows.iter().map(|r| r.split('\t').next().unwrap()).collect();
    // Both drifting types rank; the agreeing pair (C), the single-site
    // type (D), and the tuple-struct literal (T) do not.
    assert!(rows.len() >= 2, "{rows:?}");
    assert!(tys.contains(&"A") && tys.contains(&"B"), "{rows:?}");
    assert!(
        !tys.contains(&"C") && !tys.contains(&"D") && !tys.contains(&"T"),
        "{rows:?}"
    );
}

#[test]
fn config_drift_honours_a_site_waiver() {
    let root = drift_pair_fixture(
        "unruster_drift_waived",
        "// unruster: ok(config-drift/A) 2026-01-01 — presets differ on purpose\n                 ",
    );
    let out = ur_stdout(&["--root", root.to_str().unwrap(), "config-drift"]);
    let tys: Vec<String> = rows_of(&out)
        .iter()
        .map(|r| r.split('\t').next().unwrap().to_string())
        .collect();
    assert!(
        !tys.contains(&"A".to_string()),
        "waived type still listed: {tys:?}"
    );
    assert!(
        tys.contains(&"B".to_string()),
        "unwaived type must survive: {tys:?}"
    );
}

// ─── coverage: waiver ledger edges ─────────────────────────────────────────

#[test]
fn waivers_with_no_ledger_says_how_to_start_one() {
    let err = ur_stderr(&["--root", FIXTURE, "waivers", "--today", TODAY]);
    assert!(err.contains("0 waiver(s)"), "{err}");
    assert!(err.contains("--suggest-waivers"), "{err}");
}

/// A scratch tree whose ledger has: a future-dated waiver, a reasonless one,
/// and one whose check differs from the other rows'.
fn waiver_edges_fixture() -> std::path::PathBuf {
    let root = std::env::temp_dir().join("unruster_waiver_edges");
    let _ = std::fs::remove_dir_all(&root);
    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("lib.rs"),
        "// unruster: ok(dead-code) 2030-01-01\n\
         fn unused_future() {}\n\
         // unruster: ok(dead-code) 2026-01-01 — verified: called from build.rs\n\
         fn unused_dated() {}\n\
         pub fn keep(p: &std::path::Path) {\n\
             let _ = std::fs::remove_file(p); // unruster: ok(error-swallows/let-_) 2026-01-01 — absence is fine\n\
         }\n",
    )
    .unwrap();
    root
}

#[test]
fn waiver_listing_flags_future_dates_and_missing_reasons() {
    let root = waiver_edges_fixture();
    let out = ur_stdout(&[
        "--root",
        root.to_str().unwrap(),
        "waivers",
        "--today",
        TODAY,
    ]);
    let s = String::from_utf8_lossy(&out);
    // A date ahead of the clock renders `+Nd`, not a silent `0d`.
    assert!(
        s.lines().any(|l| l.starts_with('+')),
        "future date must announce itself:\n{s}"
    );
    assert!(
        s.contains("(none)"),
        "missing reason must render as (none):\n{s}"
    );
}

#[test]
fn waivers_check_filter_drops_other_checks_rows() {
    let root = waiver_edges_fixture();
    let out = ur_stdout(&[
        "--root",
        root.to_str().unwrap(),
        "waivers",
        "--check",
        "dead-code",
        "--today",
        TODAY,
    ]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("dead-code"), "{s}");
    assert!(
        !s.contains("error-swallows"),
        "other check's row leaked:\n{s}"
    );
}

#[test]
fn a_ledger_dated_in_one_session_gets_the_herd_note() {
    let root = std::env::temp_dir().join("unruster_waiver_herd");
    let _ = std::fs::remove_dir_all(&root);
    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    let body: String = (0..5)
        .map(|i| {
            format!(
                "// unruster: ok(dead-code) 2026-01-01 — case {i}\n\
                 fn unused_{i}() {{}}\n"
            )
        })
        .collect();
    std::fs::write(src.join("lib.rs"), body).unwrap();
    let err = ur_all(&[
        "--root",
        root.to_str().unwrap(),
        "waivers",
        "--today",
        TODAY,
    ]);
    assert!(err.contains("dated waiver(s) carry"), "{err}");
}

#[test]
fn waivers_note_the_pair_a_group_key_would_retire() {
    let root = std::env::temp_dir().join("unruster_waiver_groupable");
    let _ = std::fs::remove_dir_all(&root);
    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("lib.rs"),
        "pub enum Node { A, B, C }\n\
         pub fn strip_rich(n: &Node) -> u8 {\n\
             match n { Node::A => 1, Node::B => 2, Node::C => 3 }\n\
         }\n\
         // unruster: ok(divergence/Node::C) 2026-01-01 — deliberate omission\n\
         // unruster: ok(enum-coverage/Node::C) 2026-01-01 — same.\n\
         pub fn strip_lean(n: &Node) -> u8 {\n\
             match n { Node::A => 1, Node::B => 2, _ => 0 }\n\
         }\n",
    )
    .unwrap();
    let err = ur_all(&[
        "--root",
        root.to_str().unwrap(),
        "waivers",
        "--today",
        TODAY,
    ]);
    assert!(
        err.contains("single group key") && err.contains("ok(partial-enumeration/Node::C)"),
        "{err}"
    );
}

#[test]
fn upgrade_leaves_an_unhit_legacy_waiver_alone_and_says_why() {
    let root = std::env::temp_dir().join("unruster_upgrade_ambig");
    let _ = std::fs::remove_dir_all(&root);
    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    // `helper` is called, so no check fires on its line: the legacy waiver
    // suppresses nothing and no check name can be inferred for it.
    std::fs::write(
        src.join("lib.rs"),
        "pub fn caller() -> u8 { helper() }\n\
         fn helper() -> u8 { 7 } // unruster: ok — stale note from an old sweep\n",
    )
    .unwrap();
    let before = std::fs::read_to_string(src.join("lib.rs")).unwrap();
    let out = ur()
        .args([
            "--root",
            root.to_str().unwrap(),
            "waivers",
            "--upgrade",
            "--write",
            "--today",
            TODAY,
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let err = all_output(&out);
    // Zero hits means no check can be named — the waiver must survive, and
    // the run must say so rather than silently skipping it.
    assert!(err.contains("not upgraded"), "{err}");
    assert!(err.contains("left alone as ambiguous"), "{err}");
    let after = std::fs::read_to_string(src.join("lib.rs")).unwrap();
    assert_eq!(before, after, "an ambiguous waiver must not be rewritten");
}

#[test]
fn upgrade_of_a_reasonless_waiver_stamps_check_and_date_only() {
    let root = std::env::temp_dir().join("unruster_upgrade_bare");
    let _ = std::fs::remove_dir_all(&root);
    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("lib.rs"),
        "pub fn keep(p: &std::path::Path) {\n\
             let _ = std::fs::remove_file(p); // unruster: ok\n\
         }\n",
    )
    .unwrap();
    ur_stdout(&[
        "--root",
        root.to_str().unwrap(),
        "waivers",
        "--upgrade",
        "--write",
        "--today",
        TODAY,
    ]);
    let after = std::fs::read_to_string(src.join("lib.rs")).unwrap();
    assert!(
        after.contains(&format!("// unruster: ok(error-swallows) {TODAY}")),
        "expected an upgraded, reasonless waiver:\n{after}"
    );
    assert!(
        !after.contains(" — \n"),
        "no dangling reason separator:\n{after}"
    );
}

// ─── coverage: local bindings must not masquerade as item callers ──────────

/// A tree where the item `grow` is shadowed at some call sites by local
/// bindings — the false-attribution shape from a real analysis session.
fn shadow_fixture() -> std::path::PathBuf {
    let root = std::env::temp_dir().join("unruster_local_shadow");
    let _ = std::fs::remove_dir_all(&root);
    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("lib.rs"),
        "pub fn grow(v: &[f64], m: f64) -> Vec<f64> { v.iter().map(|x| x * m).collect() }\n\
         pub fn real_caller(h: &[f64]) -> Vec<f64> {\n\
             grow(h, 1.1)\n\
         }\n\
         pub fn closure_shadow(w: f64) -> f64 {\n\
             let grow = |lo: f64| lo + w;\n\
             grow(1.0) + grow(2.0)\n\
         }\n\
         pub fn call_before_let(h: &[f64]) -> Vec<f64> {\n\
             let out = grow(h, 2.0);\n\
             let grow = |x: f64| x;\n\
             let _ = grow(3.0);\n\
             out\n\
         }\n\
         pub fn param_shadow(grow: impl Fn(f64) -> f64) -> f64 {\n\
             grow(4.0)\n\
         }\n\
         pub fn recursive_init(h: &[f64]) -> Vec<f64> {\n\
             let grow = |v: &[f64]| grow(v, 9.0);\n\
             grow(h)\n\
         }\n",
    )
    .unwrap();
    root
}

#[test]
fn callers_demotes_calls_to_a_shadowing_local_binding() {
    let root = shadow_fixture();
    let out = ur()
        .args(["--root", root.to_str().unwrap(), "callers", "grow"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let rows = rows_of(&out.stdout);
    let confidence_of = |caller: &str| -> Vec<String> {
        rows.iter()
            .filter(|r| r.starts_with(caller))
            .map(|r| r.split('\t').nth(2).unwrap().to_string())
            .collect()
    };
    // Calls through a local closure or fn param can never be the item.
    for caller in ["closure_shadow", "param_shadow"] {
        for c in confidence_of(caller) {
            assert_eq!(c, "heuristic", "{caller} must be demoted:\n{rows:?}");
        }
    }
    // A call *before* the shadowing `let` resolves to the item, and so does
    // the call inside the closure's own initializer (`let grow = |v| grow(v)`).
    for caller in ["real_caller", "call_before_let", "recursive_init"] {
        assert!(
            confidence_of(caller).contains(&"resolved".to_string()),
            "{caller} must keep a resolved site:\n{rows:?}"
        );
    }
    // The demotion announces itself rather than silently reshuffling a column,
    // and it does so beside the rows: a reader who wrote `2>/dev/null` is the
    // reader who most needs to hear it.
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        said.contains("*local* binding"),
        "expected the local-binding note, got: {said}"
    );
}

#[test]
fn min_confidence_resolved_drops_shadowed_sites() {
    let root = shadow_fixture();
    let out = ur_stdout(&[
        "--root",
        root.to_str().unwrap(),
        "callers",
        "grow",
        "--min-confidence",
        "resolved",
    ]);
    let s = String::from_utf8_lossy(&out);
    assert!(!s.contains("closure_shadow"), "{s}");
    assert!(!s.contains("param_shadow"), "{s}");
    assert!(s.contains("real_caller"), "{s}");
}

// ── JSON shape: one key, one meaning ──────────────────────────────────────
//
// Every row in this section exists because a 200-defect evaluation of this
// tool parsed its `--json` with Python and silently got the wrong answer. Two
// separate collisions produced duplicate keys in one object; `json.loads`
// keeps the last, so findings were attributed to the wrong file and line.

const ARITH_FIXTURE: &str = "tests/fixtures/arith";
const TEST_CRATE_FIXTURE: &str = "tests/fixtures/testcrate";

/// The keys of one JSON row object, in order, including repeats.
///
/// Hand-scanned rather than parsed: the point of the assertion is to catch a
/// *duplicate* key, and every JSON library in the world would have already
/// dropped one by the time a test could look. Rows are emitted one per line.
fn json_row_keys(line: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if in_str {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
                // A string at depth 1 followed by `:` is a key.
                let mut rest = chars.clone();
                let next = rest.find(|c: &char| !c.is_whitespace());
                if depth == 1 && next == Some(':') {
                    keys.push(std::mem::take(&mut cur));
                } else {
                    cur.clear();
                }
            } else {
                cur.push(c);
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' | '[' => depth += 1,
            '}' | ']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    keys
}

/// Every row object in a `--json` document, as its key list.
fn all_json_row_keys(out: &[u8]) -> Vec<Vec<String>> {
    String::from_utf8_lossy(out)
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with('{'))
        .map(json_row_keys)
        .collect()
}

fn assert_no_duplicate_keys(out: &[u8], what: &str) {
    for keys in all_json_row_keys(out) {
        let mut seen = std::collections::HashSet::new();
        for k in &keys {
            assert!(
                seen.insert(k.clone()),
                "{what}: duplicate key `{k}` in one row object — a standard parser \
                 keeps only the last: {keys:?}"
            );
        }
    }
}

#[test]
fn a_row_naming_two_sites_does_not_emit_file_twice() {
    // `divergence`, `--handling`, `conversion-pairs`, `config-drift` and
    // `builder-drift` all name two locations per row, and all five hardcoded
    // `file`/`line` for both — so the *primary* (lean) site was the one a
    // parser dropped. These are the checks the evaluation found real defects
    // with, so the corruption landed exactly on the good rows.
    let out = ur_stdout_allow_findings(&["--root", DIVGROUP, "--json", "audit"]);
    assert_no_duplicate_keys(&out, "audit --json");
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains("\"vs_file\": ") && s.contains("\"vs_line\": "),
        "the second site must be namespaced by its own column:\n{s}"
    );
    assert!(
        s.contains("\"file\": ") && s.contains("\"line\": "),
        "the first site keeps the bare names every consumer is written against:\n{s}"
    );
}

#[test]
fn conversion_pairs_names_both_of_its_sites() {
    // The worst of the five: both sites were anonymous, so even a consumer
    // that kept duplicates could only tell them apart by position.
    let out = ur_stdout(&["--root", FIXTURE, "--json", "conversion-pairs"]);
    assert_no_duplicate_keys(&out, "conversion-pairs --json");
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains("\"reverse_file\": "),
        "the reverse direction needs a name of its own:\n{s}"
    );
}

#[test]
fn a_context_column_does_not_collide_with_context_snippets() {
    // Nine checks emit a column for the enclosing item and `--context N` adds
    // an array of source lines. They used to share the key `context`, and the
    // two values are different types, so a consumer reading the column as a
    // string got a list of source lines. The column is `in_fn` now — the same
    // collision one layer up, in the *name*, cost a reader's first grouping
    // script a `KeyError` while the enclosing fn sat under a key that reads as
    // "surrounding text".
    for cmd in ["error-swallows", "stringly", "casts", "catch-all-arms"] {
        let out = ur_stdout(&["--root", FIXTURE, "--json", "--context", "1", cmd]);
        assert_no_duplicate_keys(&out, cmd);
        let s = String::from_utf8_lossy(&out);
        assert!(
            s.contains("\"context_lines\": ["),
            "{cmd}: snippets need a key of their own:\n{s}"
        );
        assert!(
            s.contains("\"in_fn\": \""),
            "{cmd}: the enclosing-item column must survive:\n{s}"
        );
        assert!(
            !s.contains("\"context\": "),
            "{cmd}: `context` names the snippet flag and nothing else now:\n{s}"
        );
    }
}

#[test]
fn audit_json_defaults_have_no_duplicate_keys_anywhere() {
    // `audit` raises `--context` for two of its sections by itself, so the
    // collision fired on a plain `audit --json` with no flags at all.
    let out = ur_stdout_allow_findings(&["--root", FIXTURE, "--json", "audit"]);
    assert_no_duplicate_keys(&out, "audit --json (defaults)");
}

#[test]
fn json_sections_name_their_check_and_its_finding_kind() {
    // The title is prose with a severity tag and an `explain:` topic in it. A
    // consumer had to regex it — which is how a `metrics` row, a whole
    // 1200-line function, gets scored as if it pointed at a line.
    let out = ur_stdout_allow_findings(&["--root", FIXTURE, "--json", "audit"]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("\"check\": \"metrics\""), "{s}");
    assert!(s.contains("\"check\": \"error-swallows\""), "{s}");
    // `item` says the row spans a whole function; `site` says it points at a
    // line; `pair` says the finding is the disagreement between two places.
    assert!(s.contains("\"kind\": \"item\""), "{s}");
    assert!(s.contains("\"kind\": \"site\""), "{s}");
    assert!(s.contains("\"kind\": \"pair\""), "{s}");
}

// ── audit: choosing what runs ─────────────────────────────────────────────

#[test]
fn audit_can_skip_a_check_and_says_which() {
    let out = String::from_utf8_lossy(&ur_stdout_allow_findings(&[
        "--root",
        FIXTURE,
        "audit",
        "--skip",
        "error-swallows,dead-code",
    ]))
    .into_owned();
    assert!(
        out.contains("--only/--skip left out: dead-code, error-swallows"),
        "a shortened battery must name what it left out:\n{out}"
    );
    assert!(
        out.contains("check(s) of "),
        "and how many of the full battery ran:\n{out}"
    );
}

#[test]
fn audit_only_runs_exactly_what_was_named() {
    let out = ur_stdout_allow_findings(&["--root", FIXTURE, "audit", "--only", "stringly"]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("## [medium] stringly"), "{s}");
    assert!(!s.contains("## [high] divergence"), "{s}");
    assert!(!s.contains("## [high] error-swallows"), "{s}");
}

#[test]
fn an_unknown_check_name_is_an_error_not_a_silent_no_op() {
    // `--skip error_swallows` that quietly skips nothing reads as a check that
    // found nothing.
    let out = ur()
        .args(["--root", FIXTURE, "audit", "--skip", "error_swallows"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("unknown check"), "{err}");
    assert!(err.contains("Known checks:"), "{err}");
}

#[test]
fn selecting_nothing_at_all_is_an_error() {
    let out = ur()
        .args([
            "--root", FIXTURE, "audit", "--only", "stringly", "--skip", "stringly",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("selected no checks"),
        "{:?}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn the_highest_volume_check_is_capped_like_every_other_long_section() {
    // It was the one section that could run long with no default cap: 665 of
    // ~800 rows on a twelve-crate workspace, and the reader who gave up on it
    // gave up on the battery.
    let out = ur_stdout_allow_findings(&["--root", FIXTURE, "audit", "--only", "error-swallows"]);
    let s = String::from_utf8_lossy(&out);
    let rows = s
        .lines()
        .filter(|l| l.starts_with(".") || l.starts_with("let-_"))
        .count();
    assert!(
        rows <= 40,
        "expected the section capped at 40, got {rows} rows"
    );
}

// ── the tier a ranked check gates on, askable ─────────────────────────────

#[test]
fn error_swallows_takes_a_min_score_like_its_ranked_siblings() {
    let all = ur_stdout(&["--root", FIXTURE, "error-swallows"]);
    let gating = ur_stdout(&["--root", FIXTURE, "error-swallows", "--min-score", "0.55"]);
    assert!(
        rows_of(&gating).len() < rows_of(&all).len(),
        "a floor must actually drop rows"
    );
    for line in rows_of(&gating) {
        let score: f64 = line.split('\t').nth(1).unwrap().parse().unwrap();
        assert!(score >= 0.55, "row below the floor survived: {line}");
    }
}

#[test]
fn a_score_floor_is_reported_not_silently_applied() {
    let err = ur_stderr(&["--root", FIXTURE, "error-swallows", "--min-score", "0.55"]);
    assert!(err.contains("below --min-score 0.55"), "{err}");
}

#[test]
fn clones_takes_a_min_score_too() {
    let out = ur()
        .args(["--root", FIXTURE, "clones", "--min-score", "0.99"])
        .output()
        .unwrap();
    assert!(out.status.success() || out.status.code() == Some(1));
    for line in rows_of(&out.stdout) {
        let score: f64 = line.split('\t').nth(1).unwrap().parse().unwrap();
        assert!(score >= 0.99, "row below the floor survived: {line}");
    }
}

// ── error-swallows: the substitution term ─────────────────────────────────

#[test]
fn a_fallback_that_substitutes_another_value_outranks_one_that_defaults() {
    // uv PR #18176 replaced `.unwrap_or_else(|_| dist.install_path.clone())`,
    // which quietly turned an absolute lockfile path into a relative one. It
    // scored 0.35 — below the gate — so the ranking buried its own true
    // positive. The fixture's `unwrap_or_else(|_| "/tmp".to_string())` is the
    // control: a constant, however many calls it is spelled with.
    let out = ur_stdout(&[
        "--root",
        TEST_CRATE_FIXTURE,
        "--scope",
        "all",
        "error-swallows",
    ]);
    let s = String::from_utf8_lossy(&out);
    let row = s
        .lines()
        .find(|l| l.starts_with(".unwrap_or_else"))
        .expect("fixture has one");
    let score: f64 = row.split('\t').nth(1).unwrap().parse().unwrap();
    assert!(
        score < 0.55,
        "a constant fallback is a default, not a substitution: {row}"
    );
}

// ── panics: the mirror of error-swallows ──────────────────────────────────

#[test]
fn unwrapping_a_parse_of_external_input_outranks_an_in_process_expect() {
    let out = ur_stdout(&["--root", ARITH_FIXTURE, "panics"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains("port_of"),
        "the parse unwrap must be reported:\n{s}"
    );
    let row = s.lines().find(|l| l.contains("port_of")).unwrap();
    let score: f64 = row.split('\t').nth(1).unwrap().parse().unwrap();
    assert!(score >= 0.55, "unwrapping a parse must gate: {row}");
    assert!(
        row.contains("decode"),
        "and be classified by what it asserted: {row}"
    );
}

#[test]
fn a_shipped_todo_gates_on_its_own() {
    let out = ur_stdout(&["--root", ARITH_FIXTURE, "panics"]);
    let s = String::from_utf8_lossy(&out);
    let row = s
        .lines()
        .find(|l| l.starts_with("todo!") && l.contains("route"))
        .expect("fixture has a reachable one");
    let score: f64 = row.split('\t').nth(1).unwrap().parse().unwrap();
    assert!(
        score >= 0.55,
        "a shipped todo! is a crash on a reachable path: {row}"
    );
}

/// A `todo!()` that *is* the whole body is unwritten work, not a shipped
/// crash — there is no path through a function with no code in it.
///
/// Scaffolding a 23-crate workspace otherwise put 22 such rows in one audit's
/// 77-row gating tier, every one of them describing the task the author was in
/// the middle of. The row still prints; it just does not hold the loop open.
#[test]
fn a_stub_body_is_listed_but_does_not_gate() {
    let out = ur_stdout(&["--root", ARITH_FIXTURE, "panics", "--min-score", "0"]);
    let s = String::from_utf8_lossy(&out);
    let row = s
        .lines()
        .find(|l| l.starts_with("todo!") && l.contains("unfinished"))
        .expect("the stub must still be listed");
    let score: f64 = row.split('\t').nth(1).unwrap().parse().unwrap();
    assert!(score < 0.55, "a stub body must not gate: {row}");
    // And the distinction is the body, not the macro: the reachable arm in the
    // same fixture keeps its score.
    assert!(
        s.lines()
            .any(|l| l.starts_with("todo!") && l.contains("route")),
        "the reachable todo! must survive the same run:\n{s}"
    );
}

#[test]
fn poisoned_lock_unwraps_are_idiomatic_and_hideable() {
    let shown = ur_stdout(&["--root", ARITH_FIXTURE, "panics"]);
    let hidden = ur_stdout(&["--root", ARITH_FIXTURE, "panics", "--hide-idiomatic"]);
    assert!(rows_of(&hidden).len() < rows_of(&shown).len());
    let err = ur_stderr(&["--root", ARITH_FIXTURE, "panics", "--hide-idiomatic"]);
    assert!(err.contains("idiomatic site(s) hidden"), "{err}");
}

#[test]
fn panics_rows_have_a_stable_column_shape() {
    let out = ur_stdout(&["--root", ARITH_FIXTURE, "panics"]);
    assert_tsv_cols(&out, 5);
}

// ── arith-drift: sibling expression divergence ────────────────────────────

#[test]
fn one_raw_operator_among_saturating_siblings_is_reported() {
    // The shape no check in the tool could see: a fix changed `+` to
    // `saturating_add` in a function whose neighbouring terms already
    // saturated. Conceptually `divergence`'s thesis, but `divergence` pairs
    // enum dispatch sites and nothing looked at expressions.
    let out = ur_stdout(&["--root", ARITH_FIXTURE, "arith-drift"]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("corrected_age"), "{s}");
    assert!(
        s.starts_with("add\t0.75"),
        "three checked, one raw = 0.75:\n{s}"
    );
    assert!(
        s.contains("saturating_add"),
        "the row names the sibling to compare against:\n{s}"
    );
}

#[test]
fn a_lone_checked_call_is_not_a_convention() {
    let out = ur_stdout(&["--root", ARITH_FIXTURE, "arith-drift", "--min-score", "0.0"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        !s.contains("lone_checked"),
        "one call is not a majority to differ from:\n{s}"
    );
}

#[test]
fn string_concatenation_is_not_arithmetic_drift() {
    let out = ur_stdout(&["--root", ARITH_FIXTURE, "arith-drift", "--min-score", "0.0"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        !s.contains("\tlabel\t"),
        "`String + &str` has no checked sibling:\n{s}"
    );
}

#[test]
fn an_even_split_is_below_the_audit_floor() {
    let loose = ur_stdout(&["--root", ARITH_FIXTURE, "arith-drift", "--min-score", "0.0"]);
    assert!(String::from_utf8_lossy(&loose).contains("split"));
    let tight = ur_stdout(&["--root", ARITH_FIXTURE, "arith-drift", "--min-score", "0.6"]);
    assert!(
        !String::from_utf8_lossy(&tight).contains("\tsplit\t"),
        "two different jobs in one scope must not reach the battery"
    );
}

// ── shutdown: a process that will not stop when asked ─────────────────────

const SHUTDOWN_FIXTURE: &str = "tests/fixtures/shutdown";

/// The rows of `shutdown` on its fixture, every score.
fn shutdown_rows() -> String {
    String::from_utf8_lossy(&ur_stdout(&["--root", SHUTDOWN_FIXTURE, "shutdown"])).to_string()
}

/// The row for `kind` in `in` (the enclosing fn), if any.
fn shutdown_row<'a>(s: &'a str, kind: &str, in_fn: &str) -> Option<&'a str> {
    s.lines().find(|l| {
        let c: Vec<&str> = l.split('\t').collect();
        c.len() == 5 && c[0] == kind && c[3] == in_fn
    })
}

/// The defect the check was written for: a server-streaming RPC that never
/// watches the stop signal, under `serve_with_shutdown` with no deadline. The
/// service caught SIGTERM and then waited ninety seconds for SIGKILL.
#[test]
fn a_stream_that_never_watches_stop_holds_a_graceful_shutdown_open() {
    let s = shutdown_rows();
    let row = shutdown_row(&s, "stream-holds-shutdown", "Revocations::watch")
        .unwrap_or_else(|| panic!("the revocation stream must be reported:\n{s}"));
    assert!(
        row.contains("\t0.90\t"),
        "no deadline is the gating tier:\n{row}"
    );
    assert!(
        row.contains("grpc.rs:8"),
        "the row names the shutdown that waits:\n{row}"
    );
    assert!(
        shutdown_row(&s, "stream-holds-shutdown", "events").is_some(),
        "SSE too:\n{s}"
    );
}

/// The repair, and the shapes that hold nothing open, must stay quiet: a
/// stream with `take_until(stop…)`, a unary RPC, and a WebSocket whose pump
/// (one call away) selects on the shutdown token.
#[test]
fn a_stream_that_ends_on_stop_is_not_reported() {
    let s = shutdown_rows();
    for quiet in ["Revocations::follow", "Revocations::status", "ws"] {
        assert!(
            !s.lines().any(|l| l.split('\t').nth(3) == Some(quiet)),
            "`{quiet}` ends on the stop signal or holds nothing open:\n{s}"
        );
    }
}

/// Ctrl-C works on a laptop; `systemctl stop` sends SIGTERM. A server that
/// drains on the one and not the other is killed mid-request in production.
#[test]
fn a_server_that_handles_ctrl_c_and_not_sigterm_is_reported() {
    let s = shutdown_rows();
    let row = shutdown_row(&s, "sigint-only", "bin::laptop::main")
        .unwrap_or_else(|| panic!("laptop.rs handles ctrl_c only:\n{s}"));
    assert!(row.contains("\t0.90\t"), "{row}");
    // The gRPC binary handles both, through a helper `main` calls.
    assert!(
        !s.contains("bin::grpc::main"),
        "on_terminate handles SIGTERM:\n{s}"
    );
    // actix-web's HttpServer installs its own SIGTERM handling.
    assert!(!s.contains("bin::actix"), "{s}");
    assert!(
        shutdown_row(&s, "no-signal", "bin::bare::main").is_some(),
        "{s}"
    );
}

/// A fn's own signature is not a call. `fn main(` read as a call to `main`
/// joined every binary's graph to every other's, so one binary's SIGTERM
/// handler silenced the rule for all of them.
#[test]
fn one_binarys_signal_handler_does_not_cover_another() {
    let s = shutdown_rows();
    assert!(
        shutdown_row(&s, "sigint-only", "bin::laptop::main").is_some(),
        "{s}"
    );
    assert!(
        shutdown_row(&s, "no-signal", "bin::bare::main").is_some(),
        "{s}"
    );
}

#[test]
fn loops_that_outlive_the_stop_signal_are_reported() {
    let s = shutdown_rows();
    let blind = shutdown_row(&s, "stop-blind-loop", "bin::worker::rounds")
        .unwrap_or_else(|| panic!("`rounds` holds `stop` and never reads it:\n{s}"));
    assert!(blind.contains("\t0.50\t"), "{blind}");
    let retry = shutdown_row(&s, "stop-blind-loop", "bin::worker::connect_until_up")
        .unwrap_or_else(|| panic!("{s}"));
    assert!(
        retry.contains("\t0.30\t"),
        "a loop with an exit of its own ranks lower:\n{retry}"
    );
    assert!(
        !s.contains("careful_rounds"),
        "a select! arm on `stop` reads it:\n{s}"
    );
    // One `spawn_blocking` loop has no exit; the other breaks.
    let blocking: Vec<&str> = s
        .lines()
        .filter(|l| l.starts_with("blocking-forever\t"))
        .collect();
    assert_eq!(blocking.len(), 1, "{s}");
    assert!(blocking[0].contains("worker.rs:11"), "{s}");
}

/// Moothall's own shape, which the first version of this check missed on the
/// real tree: the stream type is an alias (`Response<EventStream>`), not
/// tonic's associated `…Stream`, and the loop feeding it is in a spawned helper.
#[test]
fn a_stream_behind_a_type_alias_fed_by_a_spawned_helper_is_reported() {
    let s = shutdown_rows();
    assert!(
        shutdown_row(&s, "stream-holds-shutdown", "Feed::subscribe").is_some(),
        "{s}"
    );
}

/// A stream that yields one reply and ends holds a shutdown no longer than a
/// unary call. On a real tree this was the only false positive of its rule.
#[test]
fn a_one_shot_stream_is_not_reported() {
    let s = shutdown_rows();
    assert!(!s.contains("Feed::reply"), "{s}");
}

/// Calls resolve by shape. `stopping::Shutdown::on_signal()` must reach the
/// SIGTERM handler in `impl Shutdown` — dropping `Type::f(…)` calls to keep
/// `ReceiverStream::new` out of the graph lost exactly this on a real server.
#[test]
fn a_handler_behind_an_associated_fn_counts() {
    let s = shutdown_rows();
    assert!(
        !s.contains("bin::chassis"),
        "Shutdown::on_signal handles SIGTERM:\n{s}"
    );
}

/// `Some("serve") => serve_http()`: a call after `=>` is a call. Treating a
/// lone `>` as the end of a path cut `main` off from its server.
#[test]
fn a_server_reached_through_a_match_arm_is_followed() {
    let s = shutdown_rows();
    assert!(
        shutdown_row(&s, "no-signal", "bin::dispatch::serve_http").is_some(),
        "{s}"
    );
}

/// A spawned task is cancelled when `main` returns, so its loop cannot make a
/// stop wait; and a fn whose *name* is a stop word (`drain`) holds no signal.
/// Both were false positives on real trees.
#[test]
fn a_spawned_loop_and_a_batch_drain_are_not_reported() {
    let s = shutdown_rows();
    assert!(!s.contains("accept_in_background"), "{s}");
    assert!(!s.contains("bin::worker::drain"), "{s}");
}

/// `audit` hides the loops that have an exit of their own and gates on the two
/// rules that leave a stop hanging with nothing to bound it.
#[test]
fn audit_gates_shutdown_on_its_top_tier() {
    let out = ur()
        .args([
            "--root",
            SHUTDOWN_FIXTURE,
            "--all-stdout",
            "audit",
            "--only",
            "shutdown",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "four rows gate");
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("audit: 4 gating"), "{s}");
    assert!(
        !s.contains("connect_until_up"),
        "0.30 is below the audit floor:\n{s}"
    );
}

#[test]
fn shutdown_rows_can_be_waived_per_rule() {
    let out = ur_stdout(&["--root", SHUTDOWN_FIXTURE, "shutdown", "--suggest-waivers"]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("// unruster: ok(shutdown/sigint-only)"), "{s}");
}

/// Without a graceful shutdown nothing waits for a stream: SIGTERM either
/// kills the process or the handler drops the server. No row either way.
#[test]
fn a_stream_without_a_graceful_shutdown_is_not_reported() {
    let dir = scratch("shutdown-no-graceful");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub async fn events(State(s): State<AppState>) -> Sse<impl Stream> {
    Sse::new(BroadcastStream::new(s.tx.listen()))
}
"#,
    )
    .unwrap();
    let out = ur_stdout(&["--root", dir.to_str().unwrap(), "shutdown"]);
    assert!(
        rows_of(&out).is_empty(),
        "{}",
        String::from_utf8_lossy(&out)
    );
}

// ── scope: test-support crates ────────────────────────────────────────────

/// Every package in `tests/fixtures/testcrate`, as `unruster inventory` sees it.
///
/// The fixture is a four-member workspace built to pin all four verdicts:
///
/// | member | package | edge in | verdict |
/// |:--|:--|:--|:--|
/// | `prod` | `sample-prod` | none (a root) | production |
/// | `golden` | `sample-tests` | normal, from `prod` | production |
/// | `harness` | `sample-test-utils` | dev, from `prod` | test support |
/// | `fixtures` | `sample-fixtures` | normal, from `harness` | production (#50) |
fn testcrate_modules(extra: &[&str]) -> String {
    let mut args = vec!["--root", TEST_CRATE_FIXTURE];
    args.extend_from_slice(extra);
    args.push("inventory");
    String::from_utf8_lossy(&ur_stdout(&args)).into_owned()
}

#[test]
fn a_dev_only_dependency_is_not_production_code() {
    // `crates/foo-test/src/lib.rs` is ordinary library code by every syntactic
    // measure — not under `tests/`, not named `tests.rs`, not `#[cfg(test)]`,
    // because a crate pulled in from `[dev-dependencies]` compiles normally.
    // A battery run over a real workspace reported its swallowed `env::var`s
    // as production defects.
    let prod = testcrate_modules(&[]);
    assert!(!prod.contains("Harness::new"), "{prod}");
    // …and it is still there under `--scope all`, which is the whole point of
    // classifying it rather than ignoring it.
    assert!(testcrate_modules(&["--scope", "all"]).contains("Harness::new"));
}

#[test]
fn what_only_the_harness_reaches_stays_production_unless_named_so() {
    // `sample-fixtures` is reached only by the harness, over an ordinary
    // `[dependencies]` edge, and its name says nothing. That used to demote
    // it with the harness; but a simulation's store is reached the same way,
    // and dropping it took production code out of the gate (FIELD_REPORTS
    // 2026-12-07 #50). Only a dev edge, or the crate's own name, is evidence.
    let prod = testcrate_modules(&[]);
    assert!(prod.contains("sample_json"), "{prod}");
}

/// FIELD_REPORTS 2026-12-07 #50: a test crate dev-depends on a simulation,
/// which depends normally on a store. The simulation is test support; the
/// store, which only the simulation reaches so far, is production, and audit's
/// digest names what it left out.
#[test]
fn what_a_dev_dependency_depends_on_stays_in_the_production_scope() {
    let root = "tests/fixtures/devchain";
    let inv = String::from_utf8_lossy(&ur_stdout(&["--root", root, "inventory"])).into_owned();
    assert!(inv.contains("store_fn"), "the store is production:\n{inv}");
    assert!(inv.contains("other_fn"), "{inv}");
    assert!(
        !inv.contains("sim_fn"),
        "the simulation is test support:\n{inv}"
    );
    let out = ur_all(&["--root", root, "audit"]);
    assert!(
        out.contains("not scanned, as test-support crate(s): sim (`--scope all` scans them)"),
        "{out}"
    );
}

#[test]
fn a_normal_dependency_stays_production_however_it_is_named() {
    // `sample-tests` reads exactly like scaffolding and is listed under
    // `[dependencies]` by production code. That is hard evidence, and it beats
    // the name — this is the case the naming rule got wrong in the other
    // direction, silently dropping real production code from the scan.
    let prod = testcrate_modules(&[]);
    assert!(
        prod.contains("threshold"),
        "a normal dependency of production code must stay in scope:\n{prod}"
    );
}

#[test]
fn the_scope_note_names_the_crates_it_removed_and_why() {
    // "it was a test file" is not an explanation a reader can check by opening
    // `crates/foo-test/src/lib.rs`. Naming the crates also makes the verdict
    // falsifiable: a crate listed here that the reader knows is production is
    // a bug report, where a bare count is not.
    let err = ur_all(&[
        "--root",
        TEST_CRATE_FIXTURE,
        "--scope",
        "production",
        "callers",
        "load",
    ]);
    assert!(err.contains("sample-test-utils"), "{err}");
    assert!(err.contains("test-support crates"), "{err}");
    // The one it kept must not be named as removed.
    assert!(!err.contains("sample-tests"), "{err}");
}

#[test]
fn a_reader_that_closes_the_pipe_does_not_crash_the_run() {
    // Rust ignores SIGPIPE, so a `println!` into a closed pipe panics rather
    // than ending the process: `unruster show <big fn> | head -45` exited 101
    // with `failed printing to stdout: Broken pipe` on stderr, and had since
    // the tool existed. It went unseen because a pipeline reports the last
    // command's status and agents redirect stderr — in one seven-hour session
    // 57 of 66 invocations were piped into `head`, every one of them ending in
    // a panic nobody could see.
    //
    // Driven through a real pipe, because the pipe is the whole condition: the
    // harness captures stdout into a buffer that never closes early. The
    // output is far larger than a pipe buffer, so the child is still writing
    // when the reader goes away.
    use std::io::Read;
    use std::process::Stdio;
    let mut child = std::process::Command::new(assert_cmd::cargo::cargo_bin("unruster"))
        .args(["--scope", "all", "inventory"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut head = [0u8; 1024];
    let read = child.stdout.as_mut().unwrap().read(&mut head).unwrap();
    assert!(read > 0, "expected rows before closing the pipe");
    // The reader goes away, as `head -n` does once it has its lines.
    drop(child.stdout.take());
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !err.contains("panicked"),
        "panicked on a closed pipe:\n{err}"
    );
    assert!(
        !err.contains("Broken pipe"),
        "leaked the pipe error:\n{err}"
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "a reader taking the first lines is not a failure; stderr:\n{err}"
    );
}

#[test]
fn a_root_inside_a_workspace_names_the_crates_it_leaves_out() {
    // A narrow root shrinks every answer, silently and in the direction that
    // reads as good news: fewer callers, no such item, a clean audit. After a
    // crate split moved half a project into `core/`, its justfile kept running
    // `unruster -r src audit`, which from then on covered one of two crates
    // and said so nowhere. The session that found it spent a call comparing
    // `inventory --kind struct | wc -l` under two roots.
    let root = format!("{TEST_CRATE_FIXTURE}/prod");
    let out = ur_all(&["--root", &root, "--scope", "all", "inventory"]);
    assert!(out.contains("inside the Cargo workspace"), "{out}");
    for missed in ["sample-fixtures", "sample-test-utils", "sample-tests"] {
        assert!(
            out.contains(missed),
            "expected {missed} named as left out:\n{out}"
        );
    }
    // The line exists to hand over the `-r` the reader should have typed, so
    // it has to be a path they could paste.
    assert!(out.contains("covers the whole workspace"), "{out}");
}

#[test]
fn a_root_that_leaves_nothing_out_says_nothing() {
    // The ordinary case is silence. A note that fires on every run in every
    // workspace is the preamble this tool already removed once.
    let whole = ur_all(&["--root", TEST_CRATE_FIXTURE, "--scope", "all", "inventory"]);
    assert!(!whole.contains("inside the Cargo workspace"), "{whole}");
    // Nor does a crate that is in no workspace at all.
    let plain = ur_all(&["--root", FIXTURE, "inventory"]);
    assert!(!plain.contains("inside the Cargo workspace"), "{plain}");
}

#[test]
fn a_lone_harness_crate_falls_back_to_its_name() {
    // Rooted straight at the harness: one manifest, nothing in the tree can
    // depend on it, so it is a root. A root is production only by *absence* of
    // a dependent, which is not evidence — so the graph declines and the name
    // rule is what removes it. Answering "production" here would silently
    // un-classify a crate the same run catches from one directory up.
    let root = format!("{TEST_CRATE_FIXTURE}/harness");
    let out = ur().args(["--root", &root, "inventory"]).output().unwrap();
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!combined.contains("Harness::new"), "{combined}");
}

#[test]
fn the_note_does_not_claim_a_dependency_edge_it_never_saw() {
    // Two unrelated crates, no dependency between them, so both are roots and
    // the graph has no evidence about either. The harness is removed by its
    // *name*, and the note has to say that rather than describing a
    // `[dev-dependencies]` edge that does not exist.
    let dir = scratch("name-fallback-note");
    for (name, sub) in [("app", "app"), ("app-test-utils", "harness")] {
        std::fs::create_dir_all(dir.join(sub).join("src")).unwrap();
        std::fs::write(
            dir.join(sub).join("Cargo.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2021\"\n"),
        )
        .unwrap();
    }
    std::fs::write(dir.join("app/src/lib.rs"), "pub fn ship() {}\n").unwrap();
    std::fs::write(dir.join("harness/src/lib.rs"), "pub fn rig() {}\n").unwrap();

    let out = ur()
        .args([
            "--root",
            dir.to_str().unwrap(),
            "--scope",
            "production",
            "callers",
            "ship",
        ])
        .output()
        .unwrap();
    let err = all_output(&out);
    assert!(
        err.contains("named as test support"),
        "expected the name-rule wording:\n{err}"
    );
    assert!(
        !err.contains("[dev-dependencies]"),
        "the graph saw no edge; the note must not claim one:\n{err}"
    );
}

// ── macro bodies: fewer blind spots ───────────────────────────────────────

#[test]
fn a_statement_shaped_macro_body_is_no_longer_a_blind_spot() {
    // `tokio::select! { … }` and friends fail every expression parse — a `let`
    // is not an expression, and splitting on `;` leaves half-statements — so
    // they were recorded as bodies no check could read.
    let dir = scratch("macro-block-body");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn f(v: &Vec<u8>) {\n    \
         some_macro! {\n        let n = v.len();\n        drop(n);\n    }\n}\n",
    )
    .unwrap();
    let err = ur_stderr(&["--root", dir.to_str().unwrap(), "blind-spots"]);
    assert!(
        err.contains("0 blind spot(s)") || !err.contains("blind spot(s) —"),
        "a statement-shaped body should parse now:\n{err}"
    );
}

// ── contract-drift: the implementation vs. what its callers assume ─────────

/// The fixture the blindfold tests read: one target whose body carries a
/// sentinel token that appears nowhere else, and callers that exercise the
/// disposition vocabulary.
fn contract_fixture(name: &str) -> std::path::PathBuf {
    let dir = scratch(name);
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod core {
    /// Resolve a scope. DOC_SENTINEL_ZQX.
    pub fn resolve_scope(root: &str, depth: usize) -> Result<Vec<String>, String> {
        let marker = BODY_SENTINEL_ZQX;
        if root.is_empty() {
            return Err(marker.to_string());
        }
        Ok(vec![root.to_string(); depth])
    }
    pub const BODY_SENTINEL_ZQX: &str = "x";
}

pub mod alpha {
    use crate::core::resolve_scope;
    pub fn propagates(root: &str) -> Result<usize, String> {
        let v = resolve_scope(root, 1)?;
        Ok(v.len())
    }
    pub fn asserts(root: &str) -> usize {
        resolve_scope(root, 1).unwrap().len()
    }
}

pub mod beta {
    use crate::core::resolve_scope;
    pub fn discards(root: &str) {
        let _ = resolve_scope(root, 0);
    }
    pub fn guarded(root: &str) -> usize {
        if root.is_empty() {
            return 0;
        }
        resolve_scope(root, 2).map(|v| v.len()).unwrap_or(0)
    }
    pub fn looped(roots: &[String]) {
        for r in roots {
            let _ = resolve_scope(r, 1);
        }
    }
}
"#,
    )
    .unwrap();
    dir
}

/// The load-bearing test. Everything else in this command is convenience; if
/// phase 1 can leak the body, the exercise it exists to support is worthless
/// and nothing in the output would say so.
#[test]
fn contract_drift_phase_one_never_emits_the_body() {
    let dir = contract_fixture("contract-blindfold");
    let out = ur()
        .args([
            "--root",
            dir.to_str().unwrap(),
            "contract-drift",
            "resolve_scope",
        ])
        .output()
        .unwrap();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !all.contains("BODY_SENTINEL_ZQX"),
        "phase 1 leaked the implementation:\n{all}"
    );
    assert!(
        !all.contains("DOC_SENTINEL_ZQX"),
        "phase 1 leaked the doc comment, which is the *stated* contract and \
         must not contaminate the caller-derived one:\n{all}"
    );
    // The signature is contract, not implementation: withholding it would only
    // make the reader invent expectations the compiler already rules out.
    assert!(
        all.contains("Result<Vec<String>, String>"),
        "the signature must still be shown:\n{all}"
    );
}

/// A blindfold instruction on stderr is a blindfold that `2>/dev/null` removes.
#[test]
fn contract_drift_withheld_note_survives_a_stderr_redirect() {
    let dir = contract_fixture("contract-stdout-note");
    let out = String::from_utf8_lossy(&ur_stdout(&[
        "--root",
        dir.to_str().unwrap(),
        "contract-drift",
        "resolve_scope",
        "--no-bodies",
    ]))
    .into_owned();
    assert!(
        out.contains("withheld on purpose") && out.contains("--reveal"),
        "the instruction must be on stdout:\n{out}"
    );
}

#[test]
fn contract_drift_reveal_prints_body_and_doc_but_no_callers() {
    let dir = contract_fixture("contract-reveal");
    let out = String::from_utf8_lossy(&ur_stdout(&[
        "--root",
        dir.to_str().unwrap(),
        "contract-drift",
        "resolve_scope",
        "--reveal",
    ]))
    .into_owned();
    assert!(out.contains("BODY_SENTINEL_ZQX"), "no body:\n{out}");
    assert!(out.contains("DOC_SENTINEL_ZQX"), "no doc comment:\n{out}");
    assert!(
        !out.contains("## callers"),
        "phase 2 must not reprint the caller material:\n{out}"
    );
}

#[test]
fn contract_drift_classifies_return_dispositions() {
    let dir = contract_fixture("contract-ret");
    let out = String::from_utf8_lossy(&ur_stdout(&[
        "--root",
        dir.to_str().unwrap(),
        "contract-drift",
        "resolve_scope",
        "--no-bodies",
        "--top",
        "20",
    ]))
    .into_owned();
    for expected in ["ret:?", "ret:unwrap", "ret:discarded", "ret:chained:map"] {
        assert!(out.contains(expected), "missing {expected}:\n{out}");
    }
}

/// A precondition the caller believes it must establish, written down nowhere
/// else — not in the signature, and not anywhere a compiler checks.
#[test]
fn contract_drift_detects_a_preceding_guard() {
    let dir = contract_fixture("contract-guard");
    let out = String::from_utf8_lossy(&ur_stdout(&[
        "--root",
        dir.to_str().unwrap(),
        "contract-drift",
        "resolve_scope",
        "--no-bodies",
        "--top",
        "20",
    ]))
    .into_owned();
    assert!(out.contains("env:guarded"), "no guard detected:\n{out}");
    assert!(out.contains("env:loop"), "no loop detected:\n{out}");
}

#[test]
fn contract_drift_json_marks_the_body_withheld() {
    let dir = contract_fixture("contract-json");
    let out = String::from_utf8_lossy(&ur_stdout(&[
        "--root",
        dir.to_str().unwrap(),
        "contract-drift",
        "resolve_scope",
        "--no-bodies",
        "--json",
    ]))
    .into_owned();
    assert!(
        out.contains("\"body\": \"withheld\""),
        "a JSON consumer must be able to assert which phase this is:\n{out}"
    );
    assert!(
        !out.contains("BODY_SENTINEL_ZQX"),
        "JSON leaked the body:\n{out}"
    );
}

/// The `--top` cut here is not the global one — these rows were chosen to be
/// unalike. A reader who thinks they are "the first N" reads the sample as the
/// population.
#[test]
fn contract_drift_top_cut_announces_itself_and_spreads_across_modules() {
    let dir = contract_fixture("contract-top");
    let out = String::from_utf8_lossy(&ur_stdout(&[
        "--root",
        dir.to_str().unwrap(),
        "contract-drift",
        "resolve_scope",
        "--no-bodies",
        "--top",
        "2",
    ]))
    .into_owned();
    assert!(
        out.contains("spread across modules rather than taken in file order"),
        "the cut must say what kind of cut it is:\n{out}"
    );
    assert!(
        out.contains("alpha::") && out.contains("beta::"),
        "two rows should come from two modules:\n{out}"
    );
}

/// A fn calling itself is the implementation, and phase 1 undertook not to show
/// that. Left in, the target's own argument shapes appear as caller evidence.
#[test]
fn contract_drift_excludes_recursive_call_sites() {
    let dir = scratch("contract-recursive");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub fn walk(n: usize) -> usize {
    if n == 0 {
        return RECUR_SENTINEL_ZQX;
    }
    walk(n - 1) + walk(n - 2)
}
pub const RECUR_SENTINEL_ZQX: usize = 1;
pub fn a() -> usize { walk(3) }
pub fn b() -> usize { walk(4) }
pub fn c() -> usize { walk(5) }
"#,
    )
    .unwrap();
    let out = ur()
        .args([
            "--root",
            dir.to_str().unwrap(),
            "contract-drift",
            "walk",
            "--no-bodies",
        ])
        .output()
        .unwrap();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        all.contains("recursive call site(s) excluded"),
        "the exclusion must be disclosed, not silent:\n{all}"
    );
    assert!(
        all.contains("3 caller(s)"),
        "only the three real callers should count:\n{all}"
    );
}

#[test]
fn contract_drift_candidates_skips_names_it_cannot_attribute() {
    let dir = scratch("contract-candidates");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod a { pub fn run() {} }
pub mod b { pub fn run() {} }
pub fn unique_target(x: usize) -> Option<usize> { Some(x) }
pub fn c1() { a::run(); b::run(); unique_target(1); }
pub fn c2() { a::run(); unique_target(2); }
pub fn c3() { b::run(); unique_target(3); }
"#,
    )
    .unwrap();
    let out = ur()
        .args([
            "--root",
            dir.to_str().unwrap(),
            "contract-drift",
            "--candidates",
        ])
        .output()
        .unwrap();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        all.contains("unique_target"),
        "the attributable fn should rank:\n{all}"
    );
    assert!(
        all.contains("more than one definition here"),
        "skipping same-named fns must be disclosed:\n{all}"
    );
}

/// It emits material, not findings: there is no judgment here to fail a build
/// on, and no per-site verdict to waive.
#[test]
fn contract_drift_is_not_a_gating_check() {
    let dir = contract_fixture("contract-not-gating");
    ur().args([
        "--root",
        dir.to_str().unwrap(),
        "--fail-on-findings",
        "contract-drift",
        "resolve_scope",
        "--no-bodies",
    ])
    .assert()
    .success();
    // The battery must not *run* it — checked against the sections it emits,
    // not against `--help`, whose global-flag prose legitimately names the
    // command.
    let raw = ur_stdout_allow_findings(&["--root", dir.to_str().unwrap(), "audit"]);
    let audit = String::from_utf8_lossy(&raw);
    assert!(
        !audit.contains("## contract-drift"),
        "the battery must not run an unbounded material dump:\n{audit}"
    );
}

/// The rendered type string is an IDENTITY — `index` builds an impl block's
/// `qpath` from it and `fields` stores it as `FieldDef.ty` — so two different
/// types must never render alike.
///
/// Found by `contract-drift type_to_string`: the callers imply an identity,
/// the implementation collapsed whole classes onto one spelling. `[u8; 4]` and
/// `[u8; 32]` both wrote `[u8; _]`, so two impls got the *same* qpath; every
/// `impl Trait` wrote `impl _`, every `dyn Trait` wrote `dyn _`, every fn
/// pointer wrote `fn(_)`, and `Matrix<4>`/`Matrix<32>` both wrote `Matrix<_>`.
#[test]
fn rendered_types_do_not_collide_across_distinct_types() {
    let dir = scratch("type-identity");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub trait T { fn go(&self); }
impl T for [u8; 4]  { fn go(&self) {} }
impl T for [u8; 32] { fn go(&self) {} }
pub struct Matrix<const N: usize>;
impl T for Matrix<4>  { fn go(&self) {} }
impl T for Matrix<32> { fn go(&self) {} }
pub const MAX: usize = 8;
pub struct S {
    pub small: [u8; 4],
    pub big: [u8; 32],
    pub named: [u8; MAX],
    pub shown: Box<dyn std::fmt::Display>,
    pub other: Box<dyn std::fmt::Debug + Send>,
    pub f1: fn(u8) -> u16,
    pub f2: fn(u8, u8),
    pub cb: Box<dyn Fn(u32) -> bool>,
}
"#,
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    // Impl headers: four impls, four distinct qpaths.
    let impls = rows_of(&ur_stdout(&["--root", root, "impls"]));
    let headers: std::collections::BTreeSet<&str> = impls
        .iter()
        .map(|l| l.split('\t').nth(2).unwrap())
        .collect();
    assert_eq!(headers.len(), 4, "impl headers collided: {:?}", headers);

    // Field types: eight fields, eight distinct renderings.
    let fields = rows_of(&ur_stdout(&["--root", root, "fields", "S"]));
    let tys: std::collections::BTreeSet<&str> = fields
        .iter()
        .map(|l| l.split('\t').nth(2).unwrap())
        .collect();
    assert_eq!(tys.len(), 8, "field types collided: {:?}", tys);

    // And the renderings are informative, not merely distinct.
    let all = tys.iter().copied().collect::<Vec<_>>().join(" | ");
    for expected in [
        "[u8; 4]",
        "[u8; 32]",
        "[u8; MAX]",
        "fn(u8) -> u16",
        "fn(u8, u8)",
    ] {
        assert!(all.contains(expected), "missing {expected} in {all}");
    }
    assert!(all.contains("Display"), "dyn bound elided: {all}");
    assert!(all.contains("Fn(u32) -> bool"), "Fn sugar elided: {all}");
}

// ── contract-drift: qualified names must name the item, not a spelling ─────

/// A call site records the callee **as written**, so a qualified query used to
/// match only the sites that spell the path out. On one real run `svg::n`
/// reported 2 callers out of 164 and said nothing about it, and eight other
/// qualified targets reported a confident zero — after which the session
/// stopped using qualified names at all.
fn qualified_fixture(name: &str) -> std::path::PathBuf {
    let dir = scratch(name);
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod svg {
    pub fn n(v: f64) -> String { format!("{}", v) }
    pub struct Svg;
    impl Svg { pub fn leaf(&self, t: &str) -> usize { t.len() } }
}
pub mod a {
    use crate::svg::n;
    pub fn one() -> String { n(1.0) }
    pub fn two() -> String { n(2.0) }
    pub fn three() -> String { n(3.0) }
}
pub mod b {
    pub fn qualified() -> String { crate::svg::n(4.0) }
    pub fn m(s: &crate::svg::Svg) -> usize { s.leaf("x") }
}
"#,
    )
    .unwrap();
    dir
}

fn caller_count(root: &str, target: &str) -> usize {
    let out = ur()
        .args(["--root", root, "contract-drift", target, "--no-bodies"])
        .output()
        .unwrap();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    all.lines()
        .find_map(|l| {
            let n = l.strip_prefix('(')?;
            let n = n.split(" caller(s)").next()?;
            n.parse::<usize>().ok()
        })
        .unwrap_or_else(|| panic!("no caller count for {target}:\n{all}"))
}

#[test]
fn a_qualified_target_finds_the_same_callers_as_its_bare_form() {
    let dir = qualified_fixture("cd-qualified");
    let root = dir.to_str().unwrap();
    // Free fn: three bare `n(…)` calls plus one written `crate::svg::n(…)`.
    // The qualified form used to see only the last of the four.
    assert_eq!(caller_count(root, "svg::n"), 4);
    assert_eq!(caller_count(root, "::n"), 4);
    assert_eq!(caller_count(root, "n"), 4);
    // Method: `Type::method` used to return a confident zero.
    assert_eq!(caller_count(root, "Svg::leaf"), 1);
    assert_eq!(caller_count(root, ".leaf"), 1);
}

#[test]
fn widening_a_qualified_target_says_that_it_did() {
    let dir = qualified_fixture("cd-widen-note");
    let out = String::from_utf8_lossy(&ur_stdout(&[
        "--root",
        dir.to_str().unwrap(),
        "contract-drift",
        "svg::n",
        "--no-bodies",
    ]))
    .into_owned();
    assert!(
        out.contains("was matched as an item, in its own call form `::n`"),
        "a widened match must be visible, on stdout, and must name the form it \
         actually searched for:\n{out}"
    );
}

/// The fixture the qualified form genuinely cannot resolve: two fns share a
/// bare name, so widening would mix them. Then the answer must be a disclosed
/// subset, never a quiet one.
fn ambiguous_fixture(name: &str) -> std::path::PathBuf {
    let dir = scratch(name);
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod a { pub fn check(x: u32) -> bool { x > 0 } }
pub mod b { pub fn check(x: u32) -> bool { x < 9 } }
pub mod u {
    pub fn q1() -> bool { crate::a::check(1) }
    pub fn q2() -> bool { crate::a::check(2) }
}
pub mod v {
    use crate::a::check;
    pub fn w1() -> bool { check(3) }
    pub fn w2() -> bool { check(4) }
    pub fn w3() -> bool { check(5) }
}
"#,
    )
    .unwrap();
    dir
}

#[test]
fn an_ambiguous_qualified_target_discloses_the_sites_it_could_not_attribute() {
    let dir = ambiguous_fixture("cd-ambiguous");
    let out = String::from_utf8_lossy(&ur_stdout(&[
        "--root",
        dir.to_str().unwrap(),
        "contract-drift",
        "a::check",
        "--no-bodies",
    ]))
    .into_owned();
    // Two sites spell `a::check` out; three more call a bare `check`.
    assert!(out.contains("3 further site(s)"), "{out}");
    assert!(
        out.contains("SUBSET"),
        "a sampled caller set is the one failure this command cannot survive \
         quietly — it must say so, and on stdout:\n{out}"
    );
}

/// A bare zero reads as "nobody calls this" when it means "nothing spells the
/// path out". One session took that zero at face value and went to `grep`.
#[test]
fn a_qualified_target_with_no_literal_call_sites_says_why_it_is_zero() {
    let dir = ambiguous_fixture("cd-zero-why");
    let out = String::from_utf8_lossy(&ur_stdout(&[
        "--root",
        dir.to_str().unwrap(),
        "contract-drift",
        "b::check",
        "--no-bodies",
    ]))
    .into_owned();
    assert!(
        out.contains("no call site spells out") && out.contains("5 site(s)"),
        "the zero must explain itself:\n{out}"
    );
}

/// Step 1's output has to be valid input to step 2. The `name` column is a
/// qpath; feeding the top candidate straight back in is the first thing anyone
/// does, and it used to return zero.
#[test]
fn candidate_names_round_trip_back_into_the_command() {
    let dir = qualified_fixture("cd-roundtrip");
    let root = dir.to_str().unwrap();
    let listing = ur_stdout(&[
        "--root",
        root,
        "contract-drift",
        "--candidates",
        "--min-callers",
        "1",
    ]);
    let names: Vec<String> = rows_of(&listing)
        .iter()
        .filter(|l| l.starts_with('0') || l.starts_with('1'))
        .filter_map(|l| l.split('\t').nth(2).map(str::to_string))
        .collect();
    assert!(
        !names.is_empty(),
        "no candidates: {}",
        String::from_utf8_lossy(&listing)
    );
    for n in &names {
        assert!(
            caller_count(root, n) > 0,
            "`--candidates` offered `{n}`, which the command then cannot find callers for"
        );
    }
}

/// `callers` warned only at *zero*, so a qualified query that matched 2 of 164
/// sites looked like a complete answer. It now warns on any shortfall — but
/// only when the bare name belongs to one fn, or the note would fire on every
/// `new`, `len` and `push` in the tree and be read as wallpaper.
#[test]
fn callers_reports_a_partial_qualified_match_only_when_the_name_is_unambiguous() {
    let dir = qualified_fixture("callers-partial");
    // `svg::n` now resolves to the item, so all four sites are found and there
    // is no shortfall left to warn about — parity with `contract-drift` is the
    // point, and a warning here would mean the resolution had failed.
    let out = ur()
        .args(["--root", dir.to_str().unwrap(), "callers", "svg::n"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stderr);
    assert!(
        s.contains("4 call site(s)"),
        "the qualified form must find every call to the item:\n{s}"
    );

    // `new` is defined on several types in the sample fixture, so the sites the
    // qualified form skipped belong to the others — the narrow answer is right.
    let noisy = ur()
        .args(["--root", FIXTURE, "callers", "Document::new"])
        .output()
        .unwrap();
    let n = String::from_utf8_lossy(&noisy.stdout);
    assert!(
        !n.contains("call site records the callee as written"),
        "a shared name must not produce a shortfall warning:\n{n}"
    );
}

/// Widening a qualified target must keep its **call form**. Matching the bare
/// name threw it away: `trace::round` is one private free fn and no other
/// `round` is indexed — but `f64::round` is not indexed either, so a bare scan
/// claimed 65 callers across 13 modules, nearly all `.round()` on a float, and
/// marked every one `resolved`.
#[test]
fn widening_does_not_collect_same_named_methods() {
    let dir = scratch("cd-round");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod trace {
    fn round(v: f64) -> String { format!("{:.1}", v) }
    pub fn emit(a: f64, b: f64) -> String { format!("{} {}", round(a), round(b)) }
}
pub mod colour {
    pub fn straight(x: f64) -> f64 { x.round() }
    pub fn mean(v: &[f64]) -> f64 { (v[0] + v[1]).round() }
}
pub mod raster {
    pub fn overlay(x: f64) -> f64 { (x * 2.0).round() }
}
"#,
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    // Two real call sites, both in `trace::emit`. The three `.round()` calls
    // are a method on `f64` and must not appear.
    assert_eq!(caller_count(root, "trace::round"), 2);
    let out = String::from_utf8_lossy(&ur_stdout(&[
        "--root",
        root,
        "contract-drift",
        "trace::round",
        "--no-bodies",
    ]))
    .into_owned();
    assert!(
        !out.contains("colour::") && !out.contains("raster::"),
        "a `.round()` method call was collected as a caller:\n{out}"
    );
    // And the note must not promise more than the index can know.
    assert!(
        out.contains("would not be visible here"),
        "the widening note must not claim every same-named site is this item:\n{out}"
    );
}

/// A private fn cannot be called from another module, so a widened match that
/// lands outside its subtree is a homonym — dropped, and said out loud.
#[test]
fn widening_drops_sites_a_private_target_cannot_reach() {
    let dir = scratch("cd-vis");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod inner {
    fn helper(x: u32) -> u32 { x + 1 }
    pub fn a() -> u32 { helper(1) }
    pub fn b() -> u32 { helper(2) }
    pub mod deeper { pub fn c() -> u32 { super::helper(3) } }
}
pub mod other {
    pub fn helper(x: u32) -> u32 { x * 2 }
    pub fn d() -> u32 { helper(9) }
}
"#,
    )
    .unwrap();
    let out = String::from_utf8_lossy(&ur_stdout(&[
        "--root",
        dir.to_str().unwrap(),
        "contract-drift",
        "inner::helper",
        "--no-bodies",
    ]))
    .into_owned();
    assert!(
        !out.contains("other::d"),
        "a call in a module the private target cannot reach was kept:\n{out}"
    );
}

/// Withholding the body here does not make it unreadable elsewhere. A session
/// ran phase 1 and `unruster show` as two halves of one shell command, labelled
/// the second "=== REVEAL ===", and never had a moment in which an expectation
/// could exist. The instruction has to name the bypass.
#[test]
fn the_withheld_note_names_the_ways_around_it() {
    let dir = contract_fixture("cd-bypass");
    let out = String::from_utf8_lossy(&ur_stdout(&[
        "--root",
        dir.to_str().unwrap(),
        "contract-drift",
        "resolve_scope",
        "--no-bodies",
    ]))
    .into_owned();
    for bypass in ["show", "sed", "cat"] {
        assert!(
            out.contains(bypass),
            "the note must name `{bypass}`:\n{out}"
        );
    }
}

/// `row!(out, "at" => at(d, range))` parsed to `out` alone and dropped the arm,
/// so a fn called only from inside a `=>` arm was invisible to every usage
/// command — and `row!` is how every command in this tool emits. `dead-code`
/// documented the hole rather than closing it, because over-collecting is safe
/// there; `callers` had no such escape.
#[test]
fn a_call_inside_a_fat_arrow_macro_arm_is_a_call() {
    let raw = ur_stdout(&["--root", FIXTURE, "callers", "age_label"]);
    let out = String::from_utf8_lossy(&raw);
    assert!(
        out.contains("render_row"),
        "the `kv_row!(\"age\" => age_label())` site must be found:\n{out}"
    );
}

/// A bare call inside the module that defines the fn is unambiguous by Rust's
/// own scoping. Four modules here define a `score`, so `arith_drift::score`
/// reported zero callers while its own module called it four times — twenty-five
/// of this tree's fns answered zero for that reason alone.
#[test]
fn a_bare_call_in_the_defining_module_resolves_to_that_module() {
    let dir = scratch("cd-local-scope");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod a {
    fn score(x: u32) -> u32 { x + 1 }
    pub fn run() -> u32 { score(1) + score(2) }
}
pub mod b {
    fn score(x: u32) -> u32 { x * 2 }
    pub fn run() -> u32 { score(3) }
}
"#,
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    // Two bare calls in `a`, and `b`'s single call must not be attributed here.
    assert_eq!(caller_count(root, "a::score"), 2);
    assert_eq!(caller_count(root, "b::score"), 1);
}

/// `arg_shape` has two `.map(arg_shape)` uses and no call expression anywhere,
/// so every usage command reported a confident zero.
#[test]
fn a_fn_passed_as_a_value_is_a_use() {
    let dir = scratch("cd-fn-ref");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub fn widen(x: &u32) -> u64 { *x as u64 }
pub fn go(v: &[u32]) -> Vec<u64> { v.iter().map(widen).collect() }
pub fn wrapped(v: &[u32]) -> Vec<Option<u64>> {
    v.iter().map(widen).map(Some).collect()
}
"#,
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    assert_eq!(caller_count(root, "widen"), 2, "both `.map(widen)` uses");
    let out = String::from_utf8_lossy(&ur_stdout(&[
        "--root",
        root,
        "contract-drift",
        "widen",
        "--no-bodies",
    ]))
    .into_owned();
    assert!(
        out.contains("fn-ref:.map"),
        "the consumer names what it expects of the fn:\n{out}"
    );
    // `.map(Some)` is a constructor, not a use of anything this tree defines.
    // (The "no such fn" note is itself stdout, so assert on the count.)
    let some = ur()
        .args(["--root", root, "callers", "Some"])
        .output()
        .unwrap();
    // The count is the summary line, which lives on stderr.
    let s = String::from_utf8_lossy(&some.stderr);
    assert!(
        s.contains("0 call site(s)"),
        "constructors must not be recorded as fn references:\n{s}"
    );
}

/// `co-call` never got the item resolution `callers` and `contract-drift` have.
/// A paired-action check that silently sees no pairs is worse than one that
/// errors: `co-call emit::push_str emit::push_val` answered 0/0/0 while the
/// bare pair scored 1 both and 11 A-only.
#[test]
fn co_call_resolves_qualified_names_to_their_items() {
    let dir = scratch("cc-qualified");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod g {
    pub fn lock() {}
    pub fn unlock() {}
}
pub mod u {
    use crate::g::{lock, unlock};
    pub fn both() { lock(); unlock(); }
    pub fn only_a() { lock(); }
}
"#,
    )
    .unwrap();
    let out = ur()
        .args([
            "--root",
            dir.to_str().unwrap(),
            "co-call",
            "g::lock",
            "g::unlock",
        ])
        .output()
        .unwrap();
    let s = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        s.contains("1 call both"),
        "the qualified pair must resolve:\n{s}"
    );
    assert!(
        s.contains("1 call A-not-B"),
        "the asymmetry must be found:\n{s}"
    );
}

/// `--top 0` capped at zero here and meant "all of it" in `contract-drift`, so
/// one flag emptied one command's output and filled another's. `--max-lines 0`
/// has always meant "all"; nothing ever wanted the literal reading, because
/// `--summary` is how you ask for no rows.
#[test]
fn top_zero_lifts_the_cap_rather_than_emptying_the_output() {
    let uncapped = rows_of(&ur_stdout(&["--root", FIXTURE, "inventory"])).len();
    let zero = rows_of(&ur_stdout(&["--root", FIXTURE, "inventory", "--top", "0"])).len();
    assert!(uncapped > 5, "fixture should have plenty of items");
    assert_eq!(zero, uncapped, "`--top 0` must lift the cap, not apply it");
}

/// The harness calls a `#[test]` fn, and the harness is in no call site. Under
/// `--scope all` — the scope every command's own note recommends — `dead-code`
/// answered with 600 rows of which every single one was a test fn.
#[test]
fn dead_code_does_not_call_the_test_suite_dead() {
    let dir = scratch("dc-tests");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub fn used() -> u32 { 1 }
pub fn go() -> u32 { used() }
fn genuinely_dead() -> u32 { 9 }
#[cfg(test)]
mod tests {
    #[test]
    fn a_test() { assert_eq!(super::go(), 1); }
    #[test]
    fn another_test() { assert_eq!(super::go(), 1); }
}
"#,
    )
    .unwrap();
    let out = String::from_utf8_lossy(&ur_stdout(&[
        "--root",
        dir.to_str().unwrap(),
        "dead-code",
        "--scope",
        "all",
    ]))
    .into_owned();
    assert!(
        out.contains("genuinely_dead"),
        "real dead code must survive:\n{out}"
    );
    assert!(
        !out.contains("a_test"),
        "a #[test] fn is called by the harness:\n{out}"
    );
    assert!(!out.contains("another_test"), "{out}");
}

/// The command whose premise is "everything that calls this" was the one usage
/// command not registered for the scope-gap warning, and had grown a private
/// note of its own that could never fire — `--scope` drops those files before
/// the scan, so nothing downstream can count what was never read.
#[test]
fn contract_drift_reports_the_scope_gap() {
    let dir = scratch("cd-scope-gap");
    std::fs::create_dir_all(dir.join("tests")).unwrap();
    std::fs::write(dir.join("src/lib.rs"), "pub fn target(x: u32) -> u32 { x }\npub fn a() -> u32 { target(1) }\npub fn b() -> u32 { target(2) }\n").unwrap();
    std::fs::write(
        dir.join("tests/it.rs"),
        "#[test]\nfn t() { assert_eq!(demo::target(3), 3); }\n",
    )
    .unwrap();
    let out = ur()
        .args([
            "--root",
            dir.to_str().unwrap(),
            "contract-drift",
            "target",
            "--no-bodies",
        ])
        .output()
        .unwrap();
    let err = all_output(&out);
    assert!(
        err.contains("`--scope all` adds") && err.contains("test file(s)"),
        "the scope gap must be reported here of all places:\n{err}"
    );
}

// ── self-consistency: the tool's own registries ───────────────────────────

/// `WAIVER_AWARE_NAMES` only renders a message; `traits_of` decides behaviour.
/// This ties them together through what a user can observe, so the list cannot
/// drift from the match the way `USAGE_COMMANDS` drifted from reality — that
/// drift is why `contract-drift` never reported a scope gap.
#[test]
fn the_waiver_aware_list_matches_what_the_commands_actually_do() {
    let named = [
        "audit",
        "builder-drift",
        "casts",
        "clones",
        "config-drift",
        "conversion-pairs",
        "dead-code",
        "divergence",
        "enum-coverage",
        "error-swallows",
        "stringly",
        "waivers",
    ];
    for cmd in named {
        let out = ur()
            .args(["--root", FIXTURE, "--suggest-waivers", cmd])
            .output()
            .unwrap();
        let all = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !all.contains("does not support waivers"),
            "`{cmd}` is listed as waiver-aware but disclaims it:\n{all}"
        );
    }
    // And the other direction: a command off the list must say so rather than
    // silently offering nothing.
    let out = ur()
        .args(["--root", FIXTURE, "--suggest-waivers", "inventory"])
        .output()
        .unwrap();
    let all = all_output(&out);
    assert!(
        all.contains("does not support waivers"),
        "a non-waiver command must disclaim, not go quiet:\n{all}"
    );
}

// ── ground truth: fixtures whose answer is known by construction ──────────
//
// The invariant suite and the token oracle both compare the tool to itself or
// to an approximation. Neither can say what the *right* number is. These can:
// each fixture is written so the caller count is a fact about the text, and the
// assertion is that exact number.
//
// This is what stops the "fixed one half of a symmetry" pattern that produced
// two of the ten defects — a corpus finds a shape only if it happens to contain
// it, and a generated fixture contains it because it was asked to.

/// One target, one fixture, one number that is true by construction.
struct GroundTruth {
    what: &'static str,
    query: &'static str,
    src: &'static str,
    /// Call sites that genuinely belong to the queried item.
    expect: usize,
}

const GROUND_TRUTH: &[GroundTruth] = &[
    GroundTruth {
        what: "a free fn reached every way there is",
        query: "m::target",
        // bare, use-imported bare, fully qualified, fn-reference, macro arm.
        src: r#"
macro_rules! kv { ($($k:literal => $v:expr),+) => { vec![$(format!("{}{}", $k, $v)),+] }; }
pub mod m {
    pub fn target(x: u32) -> u32 { x }
    pub fn near() -> u32 { target(1) }
}
pub mod n {
    use crate::m::target;
    pub fn bare() -> u32 { target(2) }
    pub fn qualified() -> u32 { crate::m::target(3) }
    pub fn as_value(v: &[u32]) -> Vec<u32> { v.iter().copied().map(target).collect() }
    pub fn in_macro() -> Vec<String> { kv!("a" => target(4)) }
}
"#,
        expect: 5,
    },
    GroundTruth {
        what: "a name four modules share resolves per module",
        query: "a::score",
        src: r#"
pub mod a {
    pub fn score(x: u32) -> u32 { x + 1 }
    pub fn run() -> u32 { score(1) + score(2) }
}
pub mod b {
    pub fn score(x: u32) -> u32 { x * 2 }
    pub fn run() -> u32 { score(3) + score(4) + score(5) }
}
pub mod c { pub fn run() -> u32 { crate::a::score(6) } }
"#,
        expect: 3,
    },
    GroundTruth {
        what: "a fn whose name std also defines",
        query: "s::write",
        src: r#"
pub mod s {
    pub fn write(x: u32) -> u32 { x }
    pub fn near() -> u32 { write(1) }
}
pub mod t {
    pub fn spill(p: &std::path::Path) { std::fs::write(p, b"x").unwrap(); }
    pub fn more(p: &std::path::Path) { std::fs::write(p, b"y").unwrap(); }
    pub fn ours() -> u32 { crate::s::write(2) }
}
"#,
        expect: 2,
    },
    GroundTruth {
        what: "a method reached by self, by Self, and by path",
        query: "V::push",
        src: r#"
pub struct V { pub items: Vec<u32> }
impl V {
    pub fn push(&mut self, x: u32) { self.items.push(x); }
    pub fn two(&mut self) { self.push(1); self.push(2); }
    pub fn indirect(v: &mut V) { V::push(v, 3); }
}
pub fn outside(v: &mut V) { v.items.push(9); }
"#,
        // `self.push(1)`, `self.push(2)`, `V::push(v, 3)`. The three
        // `self.items.push(…)` / `v.items.push(…)` are `Vec::push`.
        expect: 3,
    },
    GroundTruth {
        what: "a private fn cannot be called from another module",
        query: "p::helper",
        src: r#"
pub mod p {
    fn helper(x: u32) -> u32 { x + 1 }
    pub fn a() -> u32 { helper(1) }
    pub mod deeper { pub fn c() -> u32 { super::helper(3) } }
}
pub mod q {
    pub fn helper(x: u32) -> u32 { x * 2 }
    pub fn d() -> u32 { helper(9) }
}
"#,
        expect: 2,
    },
    GroundTruth {
        what: "recursion is the implementation, not a caller",
        query: "r::walk",
        src: r#"
pub mod r {
    pub fn walk(n: u32) -> u32 { if n == 0 { 0 } else { walk(n - 1) + walk(n - 2) } }
}
pub mod u {
    pub fn a() -> u32 { crate::r::walk(3) }
    pub fn b() -> u32 { crate::r::walk(4) }
}
"#,
        // `callers` counts the two recursive sites; `contract-drift` excludes
        // them, and says so. Both numbers are in the assertions below.
        expect: 4,
    },
];

fn ground_truth_root(idx: usize, g: &GroundTruth) -> std::path::PathBuf {
    let dir = scratch(&format!("ground-{idx}"));
    std::fs::write(dir.join("src/lib.rs"), g.src).unwrap();
    dir
}

#[test]
fn callers_matches_ground_truth_on_every_call_shape() {
    for (i, g) in GROUND_TRUTH.iter().enumerate() {
        let dir = ground_truth_root(i, g);
        // At `resolved`, which is the tier the tool claims to be sure about.
        // A method widened by name alone is explicitly a lead list — every
        // `.push()` in the tree arrives looking like a caller — so ground truth
        // is the set the tool asserts, not the set it offers for review.
        let out = ur()
            .args([
                "--root",
                dir.to_str().unwrap(),
                "callers",
                g.query,
                "--scope",
                "all",
                "--min-confidence",
                "resolved",
            ])
            .output()
            .unwrap();
        let all = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let got: usize = all
            .lines()
            .find_map(|l| {
                l.strip_prefix('(')?
                    .split(" call site")
                    .next()?
                    .parse()
                    .ok()
            })
            .unwrap_or_else(|| panic!("no count for {}:\n{all}", g.query));
        assert_eq!(
            got, g.expect,
            "{} — `{}` should have {} caller(s), got {}:\n{all}",
            g.what, g.query, g.expect, got
        );
    }
}

/// `contract-drift` must agree with `callers` up to the one exclusion it
/// documents: a fn calling itself is the implementation, not evidence about it.
#[test]
fn contract_drift_matches_ground_truth_less_its_stated_exclusion() {
    for (i, g) in GROUND_TRUTH.iter().enumerate() {
        let dir = ground_truth_root(i, g);
        let root = dir.to_str().unwrap();
        let out = ur()
            .args([
                "--root",
                root,
                "contract-drift",
                g.query,
                "--no-bodies",
                "--scope",
                "all",
                "--min-confidence",
                "resolved",
            ])
            .output()
            .unwrap();
        let all = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let got: usize = all
            .lines()
            .find_map(|l| {
                l.strip_prefix('(')?
                    .split(" caller(s)")
                    .next()?
                    .parse()
                    .ok()
            })
            .unwrap_or(0);
        let recursive: usize = all
            .split("recursive call site(s) excluded")
            .next()
            .and_then(|s| s.rsplit("(note: ").next().map(str::to_string))
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        assert_eq!(
            got + recursive,
            g.expect,
            "{} — contract-drift saw {} + {} recursive, ground truth is {}:\n{all}",
            g.what,
            got,
            recursive,
            g.expect
        );
    }
}

/// The suite must be able to fail. A fixture with a deliberately wrong
/// expectation has to be caught, or the green ticks above mean nothing.
#[test]
fn the_ground_truth_harness_would_notice_a_wrong_answer() {
    let g = &GROUND_TRUTH[0];
    let dir = ground_truth_root(99, g);
    let out = ur()
        .args([
            "--root",
            dir.to_str().unwrap(),
            "callers",
            g.query,
            "--scope",
            "all",
            "--min-confidence",
            "resolved",
        ])
        .output()
        .unwrap();
    let all = String::from_utf8_lossy(&out.stderr);
    let got: usize = all
        .lines()
        .find_map(|l| {
            l.strip_prefix('(')?
                .split(" call site")
                .next()?
                .parse()
                .ok()
        })
        .unwrap();
    assert_ne!(
        got,
        g.expect + 1,
        "the harness must read a real count, not a constant"
    );
    assert_eq!(got, g.expect);
}

// ── self-check: the checker has to be checkable ───────────────────────────

/// `--probes 0` capped the probe set at zero and the run printed five green
/// ticks over nothing — the exact result this command exists to make
/// impossible, produced by the command. `0` lifts the cap, as it does for
/// `--top` and `--max-lines`.
#[test]
fn self_check_probes_zero_widens_rather_than_empties() {
    let capped = ur_stdout(&["--root", FIXTURE, "self-check", "--probes", "2"]);
    let all = ur_stdout(&["--root", FIXTURE, "self-check", "--probes", "0"]);
    let count = |o: &[u8]| -> usize {
        rows_of(o)
            .iter()
            .filter_map(|l| l.split('\t').nth(2)?.parse::<usize>().ok())
            .max()
            .unwrap_or(0)
    };
    assert!(
        count(&all) > count(&capped),
        "`--probes 0` must widen: capped={} all={}",
        count(&capped),
        count(&all)
    );
}

/// The qualified-name class has to be watched on the type side too.
///
/// Six commands — `type-refs`, `takes-mut`, `enum-coverage`, `catch-all-arms`,
/// `parallel-matches`, `divergence` — rejected module-qualified names for six
/// releases while `self-check` reported `ok query-form-invariance 120 0 0`
/// throughout: that invariant opens with `if d.kind != "fn"` and resolves
/// through `QueryMatcher`, which none of the six touch.
#[test]
fn self_check_watches_the_type_and_enum_query_forms_too() {
    let text = String::from_utf8(ur_stdout(&["--root", FIXTURE, "self-check"])).unwrap();
    let row = text
        .lines()
        .find(|l| l.contains("type-query-form-invariance"))
        .unwrap_or_else(|| panic!("the invariant is not registered:\n{text}"));
    let cols: Vec<&str> = row.split('\t').collect();
    assert_eq!(cols[0], "ok", "expected the invariant to hold: {row}");
    let probes: usize = cols[2].parse().unwrap();
    assert!(
        probes > 0,
        "a green tick over an empty probe set is the result this command exists \
         to make impossible: {row}"
    );
}

/// An invariant that examined nothing has not passed. `ok` over an empty probe
/// set is the most expensive output here, because it is indistinguishable from
/// a real result.
#[test]
fn an_invariant_with_no_probes_reports_none_not_ok() {
    let dir = scratch("sc-empty");
    // No fns at all, so every probe-driven invariant has nothing to look at.
    std::fs::write(dir.join("src/lib.rs"), "pub struct Empty;\n").unwrap();
    let out = ur()
        .args(["--root", dir.to_str().unwrap(), "self-check"])
        .output()
        .unwrap();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        all.contains("none"),
        "an empty probe set must not read `ok`:\n{all}"
    );
    assert!(
        all.contains("examined nothing"),
        "and it must say so out loud:\n{all}"
    );
}

/// A local `let far = …` in one file made a never-called `far()` in another
/// look called: `dead-code`'s sink records every path expression, and the
/// oracle counts `far,` as a use. Both over-approximate the same way, so their
/// agreement is not evidence — the gating comparison needs a definite `name(`.
#[test]
fn a_variable_sharing_a_fns_name_is_not_evidence_it_was_called() {
    let dir = scratch("sc-variable");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod a { pub fn far() -> u32 { 1 } }
pub mod b {
    pub fn go(near: u32) -> u32 {
        let far = 2;
        assert!(near > far, "{far}");
        far
    }
}
"#,
    )
    .unwrap();
    let out = ur()
        .args([
            "--root",
            dir.to_str().unwrap(),
            "self-check",
            "--probes",
            "0",
        ])
        .output()
        .unwrap();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !all.contains("dead-code-agrees-with-callers\ta::far"),
        "a variable must not be read as a call:\n{all}"
    );
    assert!(all.contains("0 violation(s)"), "{all}");
}

/// A lead is the oracle's over-approximation asking a question; a violation is
/// an invariant that does not hold. Counting the first as the second made
/// `--leads` exit 1 with 162 "failures" — a flag nobody can put in CI, and a
/// word ("FAIL") that stops meaning anything once it covers both.
#[test]
fn leads_are_reported_without_failing_the_run() {
    let dir = scratch("sc-leads");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub mod a { pub fn solo() -> u32 { 1 } }\npub fn go() -> u32 { a::solo() }\n",
    )
    .unwrap();
    let out = ur()
        .args([
            "--root",
            dir.to_str().unwrap(),
            "self-check",
            "--probes",
            "0",
            "--leads",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "`--leads` must not gate: exit {:?}",
        out.status.code()
    );
    let all = String::from_utf8_lossy(&out.stderr);
    assert!(all.contains("leads do not fail the run"), "{all}");
}

// ── shadowed bindings are not call sites ─────────────────────────────────

/// A bare name in **argument position** is how a callback is written
/// (`.map(parse)`) and how every ordinary variable is written. The walk applied
/// its shadow check to direct calls and to nothing else, so `fn_ref` arguments
/// were recorded with `shadowed: false` hard-coded: one project's `out::path()`
/// came back with 30 callers across 7 modules at `resolved`, every row a
/// parameter, a `let` or a `match` binding, and `--candidates` ranked the fn
/// 4th of 286 on the strength of it. No confidence tier separated the fakes
/// from the one real site.
#[test]
fn a_local_binding_in_argument_position_is_not_a_call_site() {
    let out = ur()
        .args(["--root", FIXTURE, "callers", "helpers::logfile"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    let notes = String::from_utf8_lossy(&out.stderr);

    // Every binding form, and each must be demoted rather than dropped: the
    // reader still learns the name occurs there.
    for shape in [
        "by_parameter",
        "by_let",
        "by_match_arm",
        "by_for_pattern",
        "by_if_let",
        "by_closure_head",
    ] {
        let row = s
            .lines()
            .find(|l| l.contains(shape))
            .unwrap_or_else(|| panic!("no row for {shape} in:\n{s}"));
        assert!(
            row.contains("heuristic"),
            "`{shape}` binds the name locally, so its row must not be `resolved`:\n{row}"
        );
    }
    assert!(
        notes.contains("name a *local* binding of `logfile`")
            || s.contains("name a *local* binding of `logfile`"),
        "the demotion must say why it happened:\n{notes}{s}"
    );
}

/// The other direction, which matters just as much: the fn-reference feature
/// exists because `.map(f)` is a real use, and narrowing the shadow check must
/// not cost it. A qualified path can never be captured by a local, however many
/// bindings share its last segment.
#[test]
fn a_genuine_fn_reference_survives_the_shadow_check() {
    for (target, caller) in [
        ("keep_it", "hands_over_a_fn"),
        ("helpers::spell", "hands_over_a_qualified_fn"),
        ("helpers::logfile", "calls_the_item"),
        // The iterated expression sits outside the binding the loop opens.
        ("helpers::logfile", "the_head_of_a_for_loop_is_not_shadowed"),
    ] {
        let out = ur()
            .args([
                "--root",
                FIXTURE,
                "callers",
                target,
                "--min-confidence",
                "resolved",
            ])
            .output()
            .unwrap();
        let s = String::from_utf8_lossy(&out.stdout);
        assert!(
            s.contains(caller),
            "`{caller}` really does reference `{target}` and must survive at resolved:\n{s}"
        );
    }
}

/// `--min-confidence resolved` is the filter the docs point at, so it must be
/// the one that separates the fakes from the real site.
#[test]
fn min_confidence_resolved_drops_the_shadowed_rows() {
    let out = ur()
        .args([
            "--root",
            FIXTURE,
            "callers",
            "helpers::logfile",
            "--min-confidence",
            "resolved",
        ])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    for shape in [
        "by_parameter",
        "by_let",
        "by_match_arm",
        "by_for_pattern",
        "by_if_let",
    ] {
        assert!(!s.contains(shape), "`{shape}` must be filtered out:\n{s}");
    }
    assert!(
        s.contains("calls_the_item"),
        "the real caller must remain:\n{s}"
    );
}

/// `contract-drift` is where a fake caller set does the most damage — the whole
/// exercise is deriving a contract from the callers — so it must apply the same
/// predicate and say so in words a reader cannot miss.
#[test]
fn contract_drift_applies_the_same_shadow_check_and_names_it() {
    let out = ur()
        .args([
            "--root",
            FIXTURE,
            "contract-drift",
            "helpers::logfile",
            "--no-bodies",
        ])
        .output()
        .unwrap();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        all.contains("name a *local* binding of `logfile`"),
        "contract-drift must name the reason its rows were demoted:\n{all}"
    );
    let rows: Vec<&str> = all
        .lines()
        .filter(|l| l.contains("by_parameter\t"))
        .collect();
    assert!(
        rows.iter().all(|r| r.starts_with("heuristic")),
        "a shadowed caller row must not be `resolved`:\n{rows:?}"
    );
}

/// The invariant must be able to *fail*, which means computing the binder set a
/// different way from the walk it audits — a re-derivation would pass by
/// construction. Here it only needs to hold on a tree that exercises every
/// shape; `no-site-is-a-shadowed-binding` reporting `ok` over a non-empty probe
/// set is the assertion.
#[test]
fn self_check_audits_the_walk_against_an_independent_binder_scan() {
    let out = ur()
        .args(["--root", FIXTURE, "self-check", "--probes", "0"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    let row = s
        .lines()
        .find(|l| l.contains("no-site-is-a-shadowed-binding"))
        .unwrap_or_else(|| panic!("the invariant must appear in the report:\n{s}"));
    let cols: Vec<&str> = row.split('\t').collect();
    assert_eq!(
        cols[0], "ok",
        "the invariant must hold on the fixture:\n{row}"
    );
    assert_ne!(
        cols[2], "0",
        "an invariant that examined nothing has not passed:\n{row}"
    );
}

// ── `--candidates` guards the axis that matters ──────────────────────────

/// The ranker skipped names with more than one definition *in this tree*,
/// which is the wrong axis: one project's private `geom::boolean::collect` has
/// exactly one definition there and was ranked 7th of 286 on "475 callers
/// across 40 modules" — every one of them an `Iterator::collect`. The evidence
/// is in how the sites are written, and a free fn is never called `.name()`.
#[test]
fn candidates_do_not_credit_a_free_fn_with_method_calls() {
    let out = ur()
        .args([
            "--root",
            FIXTURE,
            "contract-drift",
            "--candidates",
            "--min-callers",
            "3",
        ])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        !s.contains("homonyms::collect"),
        "a free `collect` evidenced only by `.collect()` must not be ranked:\n{s}"
    );
    let all = format!("{}{}", s, String::from_utf8_lossy(&out.stderr));
    assert!(
        all.contains("only on `.name()` sites"),
        "the drop must announce itself — a silent skip reads as 'no such candidate':\n{all}"
    );
}

/// The other fabricated target from the same session: `out::path()` scored 0.73
/// and ranked 4th of 286 on 30 "callers" that were all locals named `path`.
#[test]
fn candidates_do_not_credit_a_fn_with_its_own_shadowing_locals() {
    let out = ur()
        .args([
            "--root",
            FIXTURE,
            "contract-drift",
            "--candidates",
            "--min-callers",
            "3",
        ])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        !s.contains("helpers::logfile"),
        "a fn whose caller set is entirely local bindings must not be ranked:\n{s}"
    );
    let all = format!("{}{}", s, String::from_utf8_lossy(&out.stderr));
    assert!(
        all.contains("the name is a local binding"),
        "the drop must announce itself:\n{all}"
    );
}

/// Both guards are exclusions, so the cheapest way for them to be wrong is to
/// exclude everything. A fn with real free-call sites must still rank.
#[test]
fn candidates_still_rank_a_genuine_target() {
    let out = ur()
        .args([
            "--root",
            FIXTURE,
            "contract-drift",
            "--candidates",
            "--min-callers",
            "3",
        ])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("shadowing::consume"),
        "`consume` has seven ordinary call sites and must survive both guards:\n{s}"
    );
}

// ── a qualified name reaches an item its module glob-imports ─────────────

/// The name a reader writes from a call site. Inside `geom/boolean.rs`, `dist`
/// is spelled bare because `use super::*` brought it in, so the honest guess is
/// `geom::boolean::dist` — and the answer was "no item named", followed by six
/// near-misses in other modules with the right one not among them. Two defects
/// at once: globs were stored as the literal string `"super"`, and the
/// suggestion list keeps one row per name and picked the wrong copy.
#[test]
fn a_qualified_name_resolves_through_a_glob_import() {
    let s = ur_output_allow_2(&[
        "--root",
        FIXTURE,
        "show",
        "glob_parent::globbed::reaches_the_parent",
    ]);
    assert!(
        s.contains("glob_parent::reaches_the_parent"),
        "the resolution must name the item, not guess near it:\n{s}"
    );
}

/// One row per distinct name is right — four impls of `new` must not fill the
/// list — but choosing the row by index order threw away the only evidence
/// about which copy was meant, and said nothing about the ones it dropped.
#[test]
fn a_suggestion_prefers_the_candidate_under_the_querys_own_module() {
    let s = ur_output_allow_2(&["--root", FIXTURE, "show", "glob_parent::nested::twinned"]);
    let lines: Vec<&str> = s.lines().filter(|l| l.contains("twinned")).collect();
    let first = lines
        .iter()
        .find(|l| l.trim_start().starts_with("fn "))
        .unwrap_or_else(|| panic!("expected a suggestion row in:\n{s}"));
    assert!(
        first.contains("glob_parent::twinned"),
        "the copy sharing the query's `glob_parent` prefix must lead:\n{s}"
    );
    assert!(
        s.contains("share a name listed above and are not shown"),
        "dropping the other copy must be said out loud:\n{s}"
    );
}

// ── output-shape fixes ───────────────────────────────────────────────────

/// The sixth TSV cell of the `## target` row carried the caller count when the
/// body was withheld and the body's *line* count under `--reveal`, so a
/// consumer reading position 6 got a different quantity depending on a flag it
/// never saw. `--json` named them apart all along; the default format did not.
#[test]
fn the_target_row_keeps_one_column_set_in_both_modes() {
    let withheld = String::from_utf8(ur_stdout(&[
        "--root",
        FIXTURE,
        "contract-drift",
        "shadowing::consume",
        "--no-bodies",
    ]))
    .unwrap();
    let revealed = String::from_utf8(ur_stdout(&[
        "--root",
        FIXTURE,
        "contract-drift",
        "shadowing::consume",
        "--no-bodies",
        "--reveal",
    ]))
    .unwrap();
    let row_of = |s: &str| -> Vec<String> {
        s.lines()
            .find(|l| l.contains("shadowing::consume") && l.starts_with("fn\t"))
            .unwrap_or_else(|| panic!("no target row in:\n{s}"))
            .split('\t')
            .map(str::to_string)
            .collect()
    };
    let (w, r) = (row_of(&withheld), row_of(&revealed));
    assert_eq!(
        w.len(),
        r.len(),
        "the two modes must agree on the shape:\n{w:?}\n{r:?}"
    );
    // Whichever quantity this mode cannot answer is `—`, never a number in the
    // other one's slot and never a `0` claiming there are none.
    assert_eq!(w[6], "—", "withheld gathers no body line count:\n{w:?}");
    assert_eq!(r[5], "—", "--reveal gathers no callers:\n{r:?}");
    assert_ne!(w[5], "—", "withheld does report callers:\n{w:?}");
    assert_ne!(r[6], "—", "--reveal does report body lines:\n{r:?}");
}

/// The withheld span starts at the signature and the revealed one at the doc
/// comment, which is correct — the doc is the stated contract and is withheld
/// with the body, so a `sed` over the printed range cannot spend the exercise.
/// Correct and, until now, unsaid: the same item reported two locations with no
/// hint that the difference was deliberate.
#[test]
fn the_withheld_span_says_why_it_differs_from_show() {
    let out = ur()
        .args([
            "--root",
            FIXTURE,
            "contract-drift",
            "shadowing::consume",
            "--no-bodies",
        ])
        .output()
        .unwrap();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        all.contains("starts at its **signature**"),
        "the span difference must be stated, not left to be discovered:\n{all}"
    );
}

/// A caller with two call sites had its body printed twice, byte for byte,
/// differing only in which line carried the `>` — and under a `--max-lines` cut
/// above both, not even in that. It also spent two `--top` slots on one caller.
#[test]
fn a_caller_body_is_printed_once_however_many_sites_it_has() {
    let s = String::from_utf8(ur_stdout(&[
        "--root",
        FIXTURE,
        "contract-drift",
        "shadowing::consume",
    ]))
    .unwrap();
    let bodies = s.matches("pub fn by_closure_head").count();
    assert!(
        bodies <= 1,
        "expected one copy of each caller body, got {bodies}:\n{s}"
    );
    // `the_only_real_caller` is not a caller of `consume`; `by_*` all are, and
    // each must appear exactly once in the header rows.
    let headers = s
        .lines()
        .filter(|l| l.starts_with("shadowing::by_parameter\t"))
        .count();
    assert_eq!(headers, 1, "one header row per caller:\n{s}");
}

/// The truncation hint read `--max-lines 480` whether three lines were left or
/// three hundred: it was `max(shown × 2, 480)`, and the floor always won. The
/// suggested value must be the one that shows the rest.
#[test]
fn the_truncation_hint_names_the_value_that_shows_the_rest() {
    let s = String::from_utf8(ur_stdout(&[
        "--root",
        FIXTURE,
        "show",
        "control_flow::loopy",
        "--max-lines",
        "3",
    ]))
    .unwrap();
    let hint = s
        .lines()
        .find(|l| l.contains("more line(s) to"))
        .unwrap_or_else(|| panic!("expected a truncation hint in:\n{s}"));
    // "… N more line(s) to END — `--max-lines K` for the rest"
    let end: usize = hint
        .split(" to ")
        .nth(1)
        .and_then(|t| t.split_whitespace().next())
        .and_then(|t| t.parse().ok())
        .unwrap_or_else(|| panic!("could not read the end line from: {hint}"));
    let dropped: usize = hint
        .split_whitespace()
        .nth(1)
        .and_then(|t| t.parse().ok())
        .unwrap_or_else(|| panic!("could not read the dropped count from: {hint}"));
    let suggested: usize = hint
        .split("--max-lines ")
        .nth(1)
        .and_then(|t| t.split('`').next())
        .and_then(|t| t.parse().ok())
        .unwrap_or_else(|| panic!("could not read the suggestion from: {hint}"));
    assert!(
        suggested >= dropped + 3 && suggested <= end,
        "the hint must name a value that shows the rest and no more \
         (dropped {dropped}, ends at {end}, suggested {suggested}): {hint}"
    );
}

/// The explanation was printed before anything had been looked for, so
/// `callers Paint::Raw` said "no fn, method, or macro ... and nothing close to
/// it" and then listed the construction site it had just found. A note that
/// contradicts the rows under it teaches the reader to skip the notes.
#[test]
fn an_unknown_target_note_does_not_contradict_the_rows_below_it() {
    // A tuple variant is not an indexed fn, so `query_known` is false — and
    // the scan finds its construction site anyway. That is the exact shape
    // (`Paint::Raw`) that produced "nothing close to it" above a listed hit.
    let out = ur()
        .args(["--root", FIXTURE, "callers", "Token::Word"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    let summary = String::from_utf8_lossy(&out.stderr);
    assert!(
        s.contains("Token::Word") && !summary.contains("(0 call site(s)"),
        "this target must have a hit for the test to mean anything:\n{s}{summary}"
    );
    assert!(
        !s.contains("nothing close to it") && !s.contains("Did you mean"),
        "sites were found, so the not-found explanation must not appear:\n{s}"
    );

    // The note must still fire where it is true.
    let miss = ur_output_allow_2(&["--root", FIXTURE, "callers", "no_such_name_at_all"]);
    assert!(
        miss.contains("no fn, method, or macro"),
        "a genuine miss must still be explained:\n{miss}"
    );
}

// ───────────────────────────────────────────────────────────────────────────
// concepts / near-clones / gate / cache
//
// Every one of these sets `UNRUSTER_CACHE_DIR`. The cache is keyed by content
// hash and so cannot change an answer, but a test suite that writes into the
// developer's real `~/.unruster_cache` is rude, and one that shares a cache
// directory across parallel tests is a flake waiting to be blamed on the
// feature rather than on the test.

/// A scratch tree plus a cache directory of its own.
fn scratch_cached(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = scratch(name);
    let cache = std::env::temp_dir().join(format!("unruster-cache-{name}"));
    let _ = std::fs::remove_dir_all(&cache);
    (dir, cache)
}

fn run_in(dir: &std::path::Path, cache: &std::path::Path, args: &[&str]) -> String {
    let out = ur()
        .env("UNRUSTER_CACHE_DIR", cache)
        .args(["--root", dir.to_str().unwrap(), "--all-stdout"])
        .args(args)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// A `concepts` cluster is its members, so a waiver above *any* of them
/// retires it. Keying on whichever member sorted first meant the same waiver,
/// written above the other one, parsed correctly and suppressed nothing — a
/// silent failure that cost a real session three edits to diagnose.
#[test]
fn a_concepts_waiver_counts_from_any_member_of_the_cluster() {
    // The cluster's lead is whichever member sorts first; waive the *other*
    // one, which is the case that used to do nothing.
    let (dir, cache) = scratch_cached("concepts-waiver-any-member");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod user { pub struct UserId(u64); }
pub mod order { pub struct OrderId(u64); }
pub mod owner {
    // unruster: ok(concepts/newtype:id:u64) 2026-08-24 — deliberate, one per crate.
    pub struct OwnerId(u64);
}
"#,
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["concepts", "--kind", "newtype"]);
    assert!(
        !text.lines().any(|l| l.starts_with("newtype\t")),
        "the waiver on a non-lead member should have retired the cluster:\n{text}"
    );
    assert!(
        text.contains("1 waived"),
        "and be counted as waived:\n{text}"
    );
}

/// The suggestion has to name the site it must be attached to. Without it a
/// reader greps the `ok(...)` lines out of a run and has nothing saying which
/// of a cluster's members is the one the key was computed from.
#[test]
fn suggest_waivers_names_the_site_to_attach_the_waiver_to() {
    let (dir, cache) = scratch_cached("concepts-suggest-site");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod user { pub struct UserId(u64); }
pub mod order { pub struct OrderId(u64); }
pub mod owner { pub struct OwnerId(u64); }
"#,
    )
    .unwrap();
    let text = run_in(
        &dir,
        &cache,
        &["concepts", "--kind", "newtype", "--suggest-waivers"],
    );
    assert!(
        text.contains("// unruster: ok(concepts/newtype:id:u64)"),
        "still prints the pasteable comment:\n{text}"
    );
    assert!(
        text.contains("attach above") && text.contains("src/lib.rs:2 —"),
        "and now says where it goes:\n{text}"
    );
    // The pasteable line stays exactly pasteable: the location must not have
    // been appended into the comment, where the parser reads it as the reason.
    let comment = text
        .lines()
        .find(|l| l.contains("// unruster: ok("))
        .unwrap_or_else(|| panic!("no suggestion:\n{text}"));
    assert!(
        comment.trim_end().ends_with("— WHY?"),
        "location leaked into the reason field: {comment}"
    );
}

/// The finding the whole noun axis exists for: one concept, three names.
#[test]
fn concepts_clusters_cognate_newtypes_over_one_primitive() {
    let (dir, cache) = scratch_cached("concepts-newtype");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod user { pub struct UserId(u64); }
pub mod order { pub struct OrderId(u64); }
pub mod owner { pub struct OwnerId(u64); }
"#,
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["concepts", "--kind", "newtype"]);
    let row = text
        .lines()
        .find(|l| l.starts_with("newtype\t"))
        .unwrap_or_else(|| panic!("expected a newtype cluster:\n{text}"));
    let cols: Vec<&str> = row.split('\t').collect();
    assert_eq!(cols[2], "3", "n column: {row}");
    assert_eq!(cols[3], "id", "the shared concept word: {row}");
    assert!(row.contains("(u64)"), "the shape cell: {row}");
    assert!(row.contains("UserId") && row.contains("OwnerId"), "{row}");
}

/// The false positive the shared-word rule exists to prevent. Grouping by
/// inner type alone reports every wrapper in the tree.
#[test]
fn concepts_does_not_cluster_unrelated_newtypes() {
    let (dir, cache) = scratch_cached("concepts-unrelated");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub struct Meters(f64);\npub struct Celsius(f64);\npub struct Volts(f64);\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["concepts", "--kind", "newtype"]);
    assert!(
        !text.lines().any(|l| l.starts_with("newtype\t")),
        "three unrelated wrappers are a fact about Rust, not a finding:\n{text}"
    );
}

/// A method inside a trait impl did not choose its own signature, so two of
/// them agreeing is evidence of nothing. This was the largest false-positive
/// class the first cut produced.
#[test]
fn concepts_ignores_signatures_a_trait_dictated() {
    let (dir, cache) = scratch_cached("concepts-traitimpl");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub trait Render { fn render_frame(&self, w: &mut W) -> Res; }
pub struct A; pub struct B;
impl Render for A { fn render_frame(&self, w: &mut W) -> Res { w.a() } }
impl Render for B { fn render_frame(&self, w: &mut W) -> Res { w.b() } }
"#,
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["concepts", "--kind", "signature"]);
    assert!(
        !text.contains("render_frame"),
        "a trait's signature is not a duplicated decision:\n{text}"
    );
}

/// Two cohorts identical on every scoring term except how many functions in
/// the tree wear the signature. Only the rare one gates.
///
/// The `hit` cohort is three public fns over `(&Handle, u8) -> bool`, a shape
/// nothing else uses. The `active` cohort is three public fns over
/// `(&Panel, u8) -> bool`, a shape nine fns share. Both are three members
/// across two modules with the shared word last, so `count`, `public`,
/// `spread` and `positional` are equal and only rarity separates them. Before
/// the rarity weight both scored 0.76/0.74 and both gated.
#[test]
fn concepts_gates_a_rare_signature_and_not_a_common_one() {
    let (dir, cache) = scratch_cached("concepts-sig-rarity");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub struct Handle(pub u32);
pub struct Panel(pub u32);
pub mod rare_a {
    use crate::Handle;
    pub fn shape_hit(h: &Handle, x: u8) -> bool { (h.0 as u8) > x }
    pub fn label_hit(h: &Handle, x: u8) -> bool { (h.0 as u8) >= x }
}
pub mod rare_b {
    use crate::Handle;
    pub fn guide_hit(h: &Handle, x: u8) -> bool { (h.0 as u8) == x }
}
pub mod common_a {
    use crate::Panel;
    pub fn panel_active(p: &Panel, x: u8) -> bool { (p.0 as u8) < x }
    pub fn tool_active(p: &Panel, x: u8) -> bool { (p.0 as u8) <= x }
    // Filler: same signature, no shared name word, so they cluster with
    // nothing. They exist only to make the signature common. Every body here
    // is distinct so `clones` owns none of them.
    pub fn alpha_ready(p: &Panel, x: u8) -> bool { p.0 > x as u32 }
    pub fn beta_visible(p: &Panel, x: u8) -> bool { p.0 >= x as u32 }
    pub fn gamma_locked(p: &Panel, x: u8) -> bool { p.0 == x as u32 }
}
pub mod common_b {
    use crate::Panel;
    pub fn wizard_active(p: &Panel, x: u8) -> bool { (p.0 as u8) != x }
    pub fn delta_hidden(p: &Panel, x: u8) -> bool { p.0 < x as u32 }
    pub fn epsilon_frozen(p: &Panel, x: u8) -> bool { p.0 <= x as u32 }
    pub fn zeta_pinned(p: &Panel, x: u8) -> bool { p.0 != x as u32 }
}
"#,
    )
    .unwrap();
    let text = run_in(
        &dir,
        &cache,
        &[
            "concepts",
            "--kind",
            "signature",
            "--top",
            "0",
            "--min-score",
            "0",
        ],
    );
    let score = |word: &str| -> f64 {
        text.lines()
            .find(|l| l.split('\t').nth(3) == Some(word))
            .unwrap_or_else(|| panic!("no `{word}` cluster:\n{text}"))
            .split('\t')
            .nth(1)
            .unwrap()
            .parse()
            .unwrap()
    };
    assert!(
        score("hit") >= 0.70,
        "the rare signature must gate:\n{text}"
    );
    assert!(
        score("active") < 0.70,
        "a signature nine fns share must not gate:\n{text}"
    );
}

/// The summary must say which view produced the volume.
///
/// A session that gated 66 clusters here left a log from which the views behind
/// ~50 of them could not be recovered: the listing was capped by `--top` and
/// the summary reported only a total. A number nobody can attribute is not an
/// answer.
#[test]
fn concepts_summary_breaks_the_count_down_by_view() {
    let (dir, cache) = scratch_cached("concepts-breakdown");
    std::fs::write(
        dir.join("src/lib.rs"),
        // One name declared three times: a duplicate, so the cluster gates
        // (differently named ids are `via generic`, FIELD_REPORTS 2026-12-07 #57).
        "pub mod a { pub struct UserId(u64); }\n\
         pub mod b { pub struct UserId(u64); }\n\
         pub mod c { pub struct UserId(u64); }\n",
    )
    .unwrap();
    let out = ur()
        .env("UNRUSTER_CACHE_DIR", &cache)
        .args([
            "--root",
            dir.to_str().unwrap(),
            "--all-stdout",
            "--summary",
            "concepts",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        text.contains("newtype=1"),
        "expected a per-view breakdown:\n{text}"
    );
    assert!(text.contains("gating"), "…with the gating split:\n{text}");
}

#[test]
fn concepts_row_shape_is_stable() {
    let (dir, cache) = scratch_cached("concepts-shape");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub mod a { pub struct UserId(u64); }\npub mod b { pub struct OrderId(u64); }\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["concepts"]);
    for line in text.lines().filter(|l| l.contains('\t')) {
        assert_eq!(line.split('\t').count(), 9, "concepts row shape: {line}");
    }
}

/// The gap `clones` leaves. Two copies, one of which got a fix — `clones`
/// reports nothing, because they are no longer identical.
#[test]
fn near_clones_reports_the_pair_clones_goes_quiet_on() {
    let (dir, cache) = scratch_cached("near-clone-fix");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod a {
    pub fn purge(d: &D, n: usize) -> Result<usize, E> {
        let rows = d.query("DELETE FROM users WHERE age > ?", n)?;
        let logged = d.audit("purge", rows)?;
        Ok(rows + logged)
    }
}
pub mod b {
    pub fn purge(d: &D, n: usize) -> Result<usize, E> {
        let rows = d.query("DELETE FROM users WHERE age >= ?", n)?;
        let logged = d.audit("purge", rows)?;
        Ok(rows + logged)
    }
}
"#,
    )
    .unwrap();
    let clones = run_in(&dir, &cache, &["clones"]);
    assert!(
        !clones.contains("purge"),
        "clones is EXACT and must stay quiet here — that is the point:\n{clones}"
    );
    let text = run_in(&dir, &cache, &["near-clones"]);
    let row = text
        .lines()
        .find(|l| l.starts_with("purge\t"))
        .unwrap_or_else(|| panic!("expected the near-clone pair:\n{text}"));
    let cols: Vec<&str> = row.split('\t').collect();
    assert_eq!(cols[2], "1", "diffs column: {row}");
    // The delta names the drift itself, so the row is checkable without
    // opening either file. (A predicate on one table: two tables would be two
    // operations, FIELD_REPORTS 2026-12-17 #111.)
    assert!(
        row.contains("age > ?") && row.contains("age >= ?"),
        "delta: {row}"
    );
}

/// Six siblings that differ in one literal are one family. All-pairs would be
/// fifteen rows and would crowd every other check out of an `audit`.
#[test]
fn near_clones_collapses_a_family_into_a_chain() {
    let (dir, cache) = scratch_cached("near-clone-family");
    let mut src = String::new();
    for k in ["alpha", "beta", "gamma", "delta", "epsilon", "zeta"] {
        src.push_str(&format!(
            r#"
pub fn emit_{k}(o: &mut O, v: &V) -> usize {{
    let head = o.begin("{k}");
    let body = o.write(v.payload(), head);
    o.end(head, body);
    head + body
}}
"#
        ));
    }
    std::fs::write(dir.join("src/lib.rs"), src).unwrap();
    let text = run_in(&dir, &cache, &["near-clones"]);
    let rows: Vec<&str> = text.lines().filter(|l| l.contains("emit_")).collect();
    assert_eq!(
        rows.len(),
        5,
        "a family of six is five chained rows, not fifteen pairs:\n{text}"
    );
    for r in &rows {
        let cols: Vec<&str> = r.split('\t').collect();
        assert_eq!(cols[3], "6", "family column: {r}");
    }
}

#[test]
fn near_clones_row_shape_is_stable() {
    let (dir, cache) = scratch_cached("near-clone-shape");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub fn a(d: &D) -> R { let x = d.q("one", 1); let y = d.p(x); d.fin(x, y) }
pub fn b(d: &D) -> R { let x = d.q("two", 1); let y = d.p(x); d.fin(x, y) }
"#,
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["near-clones", "--min-tokens", "8"]);
    for line in text.lines().filter(|l| l.contains('\t')) {
        assert_eq!(
            line.split('\t').count(),
            11,
            "near-clones row shape: {line}"
        );
    }
}

/// The strongest answer the gate has, and the one an agent most often lacks:
/// the name lives in a file it never opened.
#[test]
fn gate_reports_a_taken_name_as_a_collision() {
    let (dir, cache) = scratch_cached("gate-name");
    std::fs::write(dir.join("src/lib.rs"), "pub struct UserId(u64);\n").unwrap();
    let text = run_in(&dir, &cache, &["gate", "UserId", "--kind", "struct"]);
    assert!(text.starts_with("collide\tname\t"), "{text}");
    assert!(text.contains("src/lib.rs"), "must say where: {text}");
}

/// The failure the gate exists for: a second name for a concept that is
/// already declared elsewhere.
#[test]
fn gate_finds_a_second_name_for_an_existing_concept() {
    let (dir, cache) = scratch_cached("gate-concept");
    std::fs::write(dir.join("src/lib.rs"), "pub struct UserId(u64);\n").unwrap();
    let text = run_in(
        &dir,
        &cache,
        &["gate", "--snippet", "pub struct AccountId(u64);"],
    );
    assert!(
        text.contains("\tshape\t"),
        "expected a shape match:\n{text}"
    );
    assert!(text.contains("UserId"), "{text}");
}

/// A genuinely new item must come back clean, or the gate is a speed bump.
#[test]
fn gate_passes_a_genuinely_new_item() {
    let (dir, cache) = scratch_cached("gate-clear");
    std::fs::write(dir.join("src/lib.rs"), "pub struct UserId(u64);\n").unwrap();
    let out = ur()
        .env("UNRUSTER_CACHE_DIR", &cache)
        .args(["--root", dir.to_str().unwrap()])
        .args([
            "gate",
            "--snippet",
            "pub struct RetryPolicy { pub attempts: u8, pub backoff: u64 }",
        ])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).trim().is_empty(),
        "expected no rows: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(out.status.success(), "a clean gate exits 0");
}

/// A bodyless signature is what a person types when asking "does this exist
/// yet?", and it is not a valid Rust file.
#[test]
fn gate_accepts_a_bare_signature() {
    let (dir, cache) = scratch_cached("gate-sig");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn parse_user(s: &str) -> Result<u64, E> { s.parse().map_err(E::from) }\n",
    )
    .unwrap();
    let text = run_in(
        &dir,
        &cache,
        &[
            "gate",
            "--snippet",
            "pub fn parse_owner(s: &str) -> Result<u64, E>",
        ],
    );
    assert!(text.contains("\tsignature\t"), "{text}");
}

/// The pre-hoc escape hatch. There is nowhere to write a waiver for code that
/// does not exist, so the retry is the acknowledgment.
#[test]
fn gate_hook_blocks_once_then_allows_the_retry() {
    let (dir, cache) = scratch_cached("gate-hook");
    std::fs::write(dir.join("src/lib.rs"), "pub struct UserId(u64);\n").unwrap();
    let event = format!(
        r#"{{"tool_name":"Write","tool_input":{{"file_path":"{}/src/new.rs",
           "content":"pub struct UserId(u32);"}}}}"#,
        dir.display()
    );
    let call = || {
        ur().env("UNRUSTER_CACHE_DIR", &cache)
            .args(["--root", dir.to_str().unwrap(), "gate", "--hook"])
            .write_stdin(event.clone())
            .output()
            .unwrap()
    };
    let first = call();
    assert_eq!(first.status.code(), Some(2), "the first collision blocks");
    let err = String::from_utf8_lossy(&first.stderr);
    assert!(err.contains("UserId"), "the model must be told what: {err}");

    let second = call();
    assert!(second.status.success(), "an identical retry goes through");
    assert!(
        String::from_utf8_lossy(&second.stdout).contains("systemMessage"),
        "…and still says why"
    );
}

/// A `warn`-tier match must never stop an edit: a gate with no waiver to offer
/// that argues with judgment calls is one an agent routes around.
#[test]
fn gate_hook_does_not_block_on_a_soft_match() {
    let (dir, cache) = scratch_cached("gate-hook-soft");
    std::fs::write(dir.join("src/lib.rs"), "pub struct UserId(u64);\n").unwrap();
    let event = format!(
        r#"{{"tool_name":"Write","tool_input":{{"file_path":"{}/src/new.rs",
           "content":"pub struct AccountId(u64);"}}}}"#,
        dir.display()
    );
    let out = ur()
        .env("UNRUSTER_CACHE_DIR", &cache)
        .args(["--root", dir.to_str().unwrap(), "gate", "--hook"])
        .write_stdin(event)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "a shape match warns, it does not block"
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("AccountId"));
}

/// An event this hook has no business gating must pass through untouched.
#[test]
fn gate_hook_ignores_events_it_is_not_for() {
    let (dir, cache) = scratch_cached("gate-hook-other");
    std::fs::write(dir.join("src/lib.rs"), "pub struct UserId(u64);\n").unwrap();
    for event in [
        r#"{"tool_name":"Bash","tool_input":{"file_path":"x.rs","content":"pub struct UserId(u8);"}}"#,
        r#"{"tool_name":"Write","tool_input":{"file_path":"notes.md","content":"pub struct UserId(u8);"}}"#,
        "not json at all",
        "",
    ] {
        let out = ur()
            .env("UNRUSTER_CACHE_DIR", &cache)
            .args(["--root", dir.to_str().unwrap(), "gate", "--hook"])
            .write_stdin(event)
            .output()
            .unwrap();
        assert!(out.status.success(), "must not block on: {event}");
    }
}

/// The cache is keyed by content hash, so it cannot change an answer. That
/// claim is worth a test rather than a paragraph.
#[test]
fn the_cache_changes_no_answer() {
    let (dir, cache) = scratch_cached("cache-agrees");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub mod a { pub struct UserId(u64); }\npub mod b { pub struct OrderId(u64); }\n",
    )
    .unwrap();
    // Rows only. The *summary* is allowed to differ, and must: it says how many
    // files came from the cache, which is the one honest place for a run to
    // admit where its facts came from.
    let rows = |s: String| -> Vec<String> {
        s.lines()
            .filter(|l| l.contains('\t'))
            .map(str::to_string)
            .collect()
    };
    let cold = rows(run_in(
        &dir,
        &cache,
        &["gate", "--snippet", "pub struct OwnerId(u64);"],
    ));
    let warm = rows(run_in(
        &dir,
        &cache,
        &["gate", "--snippet", "pub struct OwnerId(u64);"],
    ));
    assert!(!cold.is_empty(), "the fixture must produce rows");
    assert_eq!(cold, warm, "a warm cache must answer identically");

    let uncached = ur()
        .env("UNRUSTER_CACHE_DIR", &cache)
        .args([
            "--root",
            dir.to_str().unwrap(),
            "--all-stdout",
            "--no-cache",
        ])
        .args(["gate", "--snippet", "pub struct OwnerId(u64);"])
        .output()
        .unwrap();
    assert_eq!(
        rows(String::from_utf8_lossy(&uncached.stdout).to_string()),
        cold,
        "--no-cache must answer identically too"
    );
}

/// An edit invalidates nothing — it simply has no entry. Worth asserting,
/// because "keyed by content" is the reason there is no invalidation rule to
/// get wrong.
#[test]
fn an_edited_file_is_not_answered_from_the_cache() {
    let (dir, cache) = scratch_cached("cache-edit");
    std::fs::write(dir.join("src/lib.rs"), "pub struct UserId(u64);\n").unwrap();
    let before = run_in(&dir, &cache, &["gate", "UserId", "--kind", "struct"]);
    assert!(before.contains("collide"), "{before}");

    std::fs::write(dir.join("src/lib.rs"), "pub struct Renamed(u64);\n").unwrap();
    let after = run_in(&dir, &cache, &["gate", "UserId", "--kind", "struct"]);
    assert!(
        !after.contains("collide"),
        "the cache must not answer for bytes that are gone:\n{after}"
    );
}

/// A cache is per `--root`, and a zero for the root you did not scan looks
/// exactly like a cache that is not working.
///
/// A real session ran every check with `-r <project>/src` and then
/// `unruster cache` with no `-r`, read "0 cached file(s)", and wrote up the
/// cache as empty — in the same session where `gate` reported 289 files served
/// from it.
#[test]
fn an_empty_cache_names_the_caches_that_are_not_empty() {
    let (dir, cache) = scratch_cached("cache-elsewhere");
    std::fs::write(dir.join("src/lib.rs"), "pub struct A(u8);\n").unwrap();
    // Warm the cache for `src/`, then ask about the parent — the mistake.
    run_in(&dir.join("src"), &cache, &["gate", "A", "--kind", "struct"]);
    let text = run_in(&dir, &cache, &["cache"]);
    assert!(text.contains("0 cached file(s)"), "{text}");
    assert!(
        text.contains("per `--root`") && text.contains("did you mean"),
        "an empty cache must name the ones that are not:\n{text}"
    );
}

#[test]
fn cache_reports_its_contents_and_clears_them() {
    let (dir, cache) = scratch_cached("cache-cmd");
    std::fs::write(dir.join("src/lib.rs"), "pub struct UserId(u64);\n").unwrap();
    run_in(&dir, &cache, &["gate", "UserId", "--kind", "struct"]);
    let listed = run_in(&dir, &cache, &["cache"]);
    assert!(listed.contains('\t'), "expected a TSV row: {listed}");
    assert!(
        listed.split('\t').nth(1).unwrap_or("0").trim() != "0",
        "expected a non-empty cache: {listed}"
    );
    let cleared = run_in(&dir, &cache, &["cache", "--clear"]);
    assert!(cleared.contains("cleared"), "{cleared}");
}

/// Both new checks have to be in the battery, or `audit` is quietly narrower
/// than its own summary line claims.
#[test]
fn audit_runs_the_noun_axis_checks() {
    let (dir, cache) = scratch_cached("audit-noun");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod a { pub struct UserId(u64); }
pub mod b { pub struct OrderId(u64); }
pub mod c { pub struct OwnerId(u64); }
"#,
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["audit", "--full"]);
    assert!(text.contains("## [high] concepts"), "{text}");
    assert!(text.contains("## [high] near-clones"), "{text}");
    assert!(
        text.contains("UserId"),
        "the cluster must be reported: {text}"
    );
}

// ───────────────────────────────────────────────────────────────────────────
// vocabulary / doc-drift / asserts / validation-drift

/// The registry `--only` and `--skip` validate against must list every section
/// the battery actually emits.
///
/// This caught a real defect: `near-clones` and `concepts` ran in the default
/// battery while `audit --only near-clones` answered "unknown check", because
/// `CHECKS` is hand-maintained and the two newest sections were never added.
/// Derived from `--json`, so it cannot drift again — a new section that forgets
/// the registry fails here rather than at a user's prompt.
#[test]
fn every_audit_section_is_a_name_only_and_skip_accept() {
    let (dir, cache) = scratch_cached("audit-registry");
    std::fs::write(dir.join("src/lib.rs"), "pub struct A(u8);\n").unwrap();
    let json = run_in(&dir, &cache, &["audit", "--json"]);
    let emitted: Vec<String> = json
        .lines()
        .filter_map(|l| l.trim().strip_prefix("\"check\": "))
        .map(|v| v.trim().trim_matches(|c| c == '"' || c == ',').to_string())
        .collect();
    assert!(
        emitted.len() > 10,
        "expected a full battery, got {emitted:?}"
    );
    for check in &emitted {
        let out = ur()
            .env("UNRUSTER_CACHE_DIR", &cache)
            .args(["--root", dir.to_str().unwrap(), "audit", "--only", check])
            .output()
            .unwrap();
        assert_ne!(
            out.status.code(),
            Some(2),
            "`audit --only {check}` is rejected, but `{check}` is a section the battery emits: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// The falsifier the whole `concept(…)` design turns on: a second claimant is
/// a compile-clean, test-clean, review-clean way to split a concept in half.
#[test]
fn vocabulary_reports_two_claimants_of_one_concept() {
    let (dir, cache) = scratch_cached("vocab-dup");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub mod a {\n/// unruster: concept(user.id)\npub struct UserId(u64);\n}\n\
         pub mod b {\n/// unruster: concept(user.id)\npub struct Principal(u64);\n}\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["vocabulary"]);
    let dups: Vec<&str> = text
        .lines()
        .filter(|l| l.starts_with("duplicate\t"))
        .collect();
    assert_eq!(dups.len(), 2, "both claimants are named:\n{text}");
    assert!(text.contains("user.id"), "{text}");
}

/// The other half: `concepts` found the cluster, and the marker turns "these
/// resemble each other" into "this one is the home and that one drifted".
#[test]
fn vocabulary_reports_a_look_alike_of_a_declared_home() {
    let (dir, cache) = scratch_cached("vocab-undeclared");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub mod a {\n/// unruster: concept(user.id)\npub struct UserId(u64);\n}\n\
         pub mod b {\npub struct OwnerId(u64);\n}\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["vocabulary"]);
    assert!(text.contains("undeclared\tuser.id"), "{text}");
    assert!(text.contains("OwnerId"), "{text}");
}

/// A marker the tool quietly skips is one the author believes is working.
#[test]
fn vocabulary_reports_a_nameless_marker() {
    let (dir, cache) = scratch_cached("vocab-malformed");
    std::fs::write(
        dir.join("src/lib.rs"),
        "/// unruster: concept()\npub struct Mystery(u64);\n",
    )
    .unwrap();
    assert!(run_in(&dir, &cache, &["vocabulary"]).contains("malformed"));
}

/// A codebase that has not adopted the vocabulary must report nothing, or the
/// feature is a wall of findings on first run and nobody keeps it on.
#[test]
fn vocabulary_is_silent_on_a_codebase_with_no_markers() {
    let (dir, cache) = scratch_cached("vocab-none");
    // Three cognate declarations across modules — the shape `concepts` gates
    // on, and therefore the shape `--coverage` reports. A *pair* in one module
    // is deliberately below the floor; see the next test. One name three
    // times: differently named ids do not gate (FIELD_REPORTS 2026-12-07 #57).
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub mod a { pub struct UserId(u64); }\n\
         pub mod b { pub struct UserId(u64); }\n\
         pub mod c { pub struct UserId(u64); }\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["vocabulary"]);
    assert!(
        !text.lines().any(|l| l.contains('\t')),
        "expected no rows without --coverage:\n{text}"
    );
    // …and `--coverage` is how you ask the opposite question.
    assert!(run_in(&dir, &cache, &["vocabulary", "--coverage"]).contains("unclaimed"));
}

/// A declared home makes its cluster interesting at *any* score.
///
/// The `--coverage` floor was briefly applied to this path too, which would
/// have silently dropped the one row a real codebase's vocabulary produced —
/// its `PlacementTool` / `ParametricDef` cluster scores 0.63 — and orphaned the
/// waiver written against it. The two statuses ask different questions:
/// `undeclared` already has a human's marker as evidence, `unclaimed` has only
/// the score.
#[test]
fn an_undeclared_look_alike_is_reported_below_the_coverage_floor() {
    let (dir, cache) = scratch_cached("vocab-below-floor");
    // A cognate pair in one module: ~0.55, comfortably under the 0.70 gate.
    std::fs::write(
        dir.join("src/lib.rs"),
        "/// unruster: concept(user.id)\npub struct UserId(u64);\npub struct OwnerId(u64);\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["vocabulary"]);
    assert!(
        text.contains("undeclared\tuser.id"),
        "a marked home must report its look-alike whatever the cluster scores:\n{text}"
    );
    assert!(text.contains("OwnerId"), "{text}");
}

/// `--coverage` reports only what `concepts` would gate on.
///
/// At the reporting floor it listed 270 clusters on a real codebase — "mostly
/// `label()` methods and action newtypes where one concept, many declarations
/// is just Rust". Advice that long is advice nobody reads.
#[test]
fn vocabulary_coverage_reports_only_the_gating_tier() {
    let (dir, cache) = scratch_cached("vocab-floor");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub struct UserId(u64);\npub struct OrderId(u64);\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["vocabulary", "--coverage"]);
    assert!(
        !text.contains("unclaimed"),
        "a cognate pair in one module is below the gate and must not be advised on:\n{text}"
    );
}

/// The sentence that survives the refactor which removed the panic.
#[test]
fn doc_drift_reports_an_unbacked_panics_section() {
    let (dir, cache) = scratch_cached("doc-panics");
    std::fs::write(
        dir.join("src/lib.rs"),
        "/// Adds one.\n///\n/// # Panics\n///\n/// On overflow.\n\
         pub fn inc(x: u32) -> u32 { x.wrapping_add(1) }\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["doc-drift"]);
    assert!(text.starts_with("panics-doc-unbacked\t"), "{text}");
}

#[test]
fn doc_drift_reports_an_errors_section_on_an_infallible_fn() {
    let (dir, cache) = scratch_cached("doc-errors");
    std::fs::write(
        dir.join("src/lib.rs"),
        "/// Adds one.\n///\n/// # Errors\n///\n/// Never.\npub fn inc(x: u32) -> u32 { x + 1 }\n",
    )
    .unwrap();
    assert!(run_in(&dir, &cache, &["doc-drift"]).contains("errors-doc-unbacked"));
}

/// What a rename leaves behind.
#[test]
fn doc_drift_reports_a_doc_naming_a_vanished_parameter() {
    let (dir, cache) = scratch_cached("doc-stale");
    std::fs::write(
        dir.join("src/lib.rs"),
        "/// Splits `text` on `sep`, keeping at most `limit` pieces.\n\
         pub fn split(text: &str, sep: char) -> usize { 0 }\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["doc-drift", "--names"]);
    assert!(text.contains("stale-name"), "{text}");
    assert!(text.contains("`limit`"), "{text}");
    // Off unless asked for: the class produced 205 rows on this repo before it
    // was tightened, essentially all of them wrong, so it does not run by
    // default and `audit` does not run it at all.
    assert!(!run_in(&dir, &cache, &["doc-drift"]).contains("stale-name"));
}

#[test]
fn doc_drift_row_shape_is_stable() {
    let (dir, cache) = scratch_cached("doc-shape");
    std::fs::write(
        dir.join("src/lib.rs"),
        "/// Adds one.\n///\n/// # Errors\n///\n/// Never.\npub fn inc(x: u32) -> u32 { x + 1 }\n",
    )
    .unwrap();
    for line in run_in(&dir, &cache, &["doc-drift"])
        .lines()
        .filter(|l| l.contains('\t'))
    {
        assert_eq!(line.split('\t').count(), 5, "doc-drift row shape: {line}");
    }
}

/// Most Rust validates with a guard, not an assert, and nothing here could see
/// one before.
#[test]
fn asserts_counts_guards_as_well_as_assertion_macros() {
    let (dir, cache) = scratch_cached("asserts-inv");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn a(n: usize) { assert!(n > 0); }\n\
         pub fn b(n: usize) -> Result<(), E> { if n == 0 { return Err(E); } Ok(()) }\n\
         pub fn c(s: &str) -> Result<u8, E> { Ok(s.parse()?) }\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["asserts"]);
    assert!(text.contains("assert\t"), "{text}");
    assert!(text.contains("guard-return-err\t"), "{text}");
    // Propagation is not validation.
    assert!(!text.contains("::c"), "`?` must not count:\n{text}");
}

/// `arith-drift`'s shape, pointed at validation: one sibling that checks
/// nothing among three that do.
#[test]
fn validation_drift_finds_the_sibling_that_checks_nothing() {
    let (dir, cache) = scratch_cached("valid-drift");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub struct P;\n\
         impl P {\n\
           pub fn parse_head(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(1) }\n\
           pub fn parse_body(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(2) }\n\
           pub fn parse_tail(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(3) }\n\
           pub fn parse_trailer(s: &str) -> Result<u8, E> { Ok(4) }\n\
         }\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["validation-drift"]);
    let row = text
        .lines()
        .find(|l| l.contains("parse_trailer"))
        .unwrap_or_else(|| panic!("expected the unchecked sibling:\n{text}"));
    assert!(row.contains("parse_head"), "the checked siblings: {row}");
    assert!(
        !text.contains("parse_head\t") || text.lines().filter(|l| l.contains('\t')).count() == 1,
        "only the unchecked one is a finding:\n{text}"
    );
}

/// Past `CONVENTION_SIZE` a shared word is a naming convention, not a shared
/// contract, and must not hold the gate open.
///
/// `edit::*parse*` (9 members) and `Document::*transform*` (10) produced 20
/// gating findings across two sessions and zero defects. Both cohorts here
/// have one unchecked sibling among careful ones; only the small one gates.
#[test]
fn validation_drift_demotes_a_cohort_large_enough_to_be_a_convention() {
    let (dir, cache) = scratch_cached("valid-convention");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub struct P;\n\
         impl P {\n\
           pub fn parse_head(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(1) }\n\
           pub fn parse_body(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(2) }\n\
           pub fn parse_tail(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(3) }\n\
           pub fn parse_addr(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(4) }\n\
           pub fn parse_span(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(5) }\n\
           pub fn parse_pair(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(6) }\n\
           pub fn parse_trailer(s: &str) -> Result<u8, E> { Ok(7) }\n\
         }\n\
         pub struct Q;\n\
         impl Q {\n\
           pub fn decode_head(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(1) }\n\
           pub fn decode_body(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(2) }\n\
           pub fn decode_tail(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(3) }\n\
           pub fn decode_addr(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(4) }\n\
           pub fn decode_trailer(s: &str) -> Result<u8, E> { Ok(5) }\n\
         }\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["validation-drift", "--min-score", "0"]);
    let score = |needle: &str| -> f64 {
        text.lines()
            .find(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("no row for {needle}:\n{text}"))
            .split('\t')
            .next()
            .unwrap()
            .parse()
            .unwrap()
    };
    assert!(
        score("decode_trailer") >= 0.70,
        "a five-member cohort is a contract:\n{text}"
    );
    assert!(
        score("parse_trailer") < 0.70,
        "a seven-member cohort is a naming convention:\n{text}"
    );
}

/// A scope where nobody validates is a design, not a divergence.
#[test]
fn validation_drift_is_silent_when_no_sibling_validates() {
    let (dir, cache) = scratch_cached("valid-none");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub struct P;\n\
         impl P {\n\
           pub fn parse_head(s: &str) -> u8 { 1 }\n\
           pub fn parse_body(s: &str) -> u8 { 2 }\n\
         }\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["validation-drift"]);
    assert!(
        !text.lines().any(|l| l.contains('\t')),
        "expected no rows:\n{text}"
    );
}

/// Every check that honours a waiver must be a check the tool *says* honours
/// waivers.
///
/// The doc on `WAIVER_AWARE_NAMES` claimed a `waiver_names_match_traits` test
/// kept it in step with `traits_of`. That test was never written, and the two
/// drifted: `panics`, `arith-drift` and `pass-through` all consult the ledger
/// and print suggestions, while `traits_of` marked them unsupported — so
/// `unruster panics --suggest-waivers` printed "does not support waivers, so
/// --suggest-waivers has nothing to offer here" and then printed the
/// suggestion. Found by a run over a real codebase, whose notes had by then
/// concluded that two checks "don't support waivers" and told readers to write
/// a parallel `// NOTE (unruster … false positive)` comment instead.
///
/// Driven through the binary rather than over the two lists, so it fails on the
/// behaviour a reader sees rather than on a copy of it.
#[test]
fn no_check_denies_the_waiver_support_it_has() {
    let (dir, cache) = scratch_cached("waiver-support");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn f(s: &str) -> u8 { s.parse().unwrap() }\n\
         pub fn g(a: u8, b: u8) -> u8 { a.saturating_add(b) + a + b }\n\
         pub fn h(x: u8) -> u8 { f(\"1\") + x }\n",
    )
    .unwrap();
    for check in [
        "panics",
        "arith-drift",
        "pass-through",
        "dead-code",
        "conversion-pairs",
    ] {
        let out = ur()
            .env("UNRUSTER_CACHE_DIR", &cache)
            .args([
                "--root",
                dir.to_str().unwrap(),
                "--all-stdout",
                "--suggest-waivers",
                check,
            ])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(
            !text.contains("does not support waivers"),
            "`{check}` denies waiver support, but it is in WAIVABLE_CHECKS:\n{text}"
        );
    }
}

/// …and the note, when it does fire, must list every check that qualifies —
/// a reader who takes an incomplete list at face value concludes the missing
/// ones cannot be waived.
#[test]
fn the_unsupported_note_lists_every_waivable_check() {
    let (dir, cache) = scratch_cached("waiver-list");
    std::fs::write(dir.join("src/lib.rs"), "pub struct A(u8);\n").unwrap();
    let out = ur()
        .env("UNRUSTER_CACHE_DIR", &cache)
        .args([
            "--root",
            dir.to_str().unwrap(),
            "--all-stdout",
            "--suggest-waivers",
            "inventory",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        text.contains("does not support waivers"),
        "expected the note: {text}"
    );
    // `divergence-handling` is an axis of `divergence`, not a command of its
    // own; every other waivable check name is also a command name.
    for check in [
        "panics",
        "arith-drift",
        "pass-through",
        "dead-code",
        "concepts",
        "doc-drift",
    ] {
        assert!(text.contains(check), "note omits `{check}`:\n{text}");
    }
}

// ── module-uses, at, and the navigation additions ─────────────────────────
//
// Every test below covers a hole one refactoring session fell into
// while unruster was on its PATH. The session's own workarounds are quoted at
// the command that now answers the question.

/// The removal-planning fixture: one module, reached three ways from outside.
fn coupling_fixture(name: &str) -> std::path::PathBuf {
    let dir = scratch(name);
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod trace {
    pub const RESOLUTION: u32 = 512;
    pub enum Body { Circle, Free }
    pub fn labelled() -> u32 { RESOLUTION }
    pub fn round(v: f64) -> f64 { v }
    /// Internal traffic: names a sibling from inside the module, so it must
    /// not be reported as an outside use.
    pub fn inner() -> u32 { labelled() }
}
pub mod report {
    /// The floor comes from [`crate::trace::labelled`], which is prose about
    /// the module and not a call into it.
    pub fn floor() -> u32 { crate::trace::RESOLUTION }
}
pub mod measure {
    use crate::trace::labelled;
    pub fn go() -> u32 { labelled() }
}
pub mod render {
    use crate::trace::Body;
    pub fn draw(b: &Body) -> u8 {
        match b { Body::Circle => 1, Body::Free => 2 }
    }
}
"#,
    )
    .unwrap();
    dir
}

#[test]
fn module_uses_separates_code_linkage_from_doc_comment_prose() {
    // The session that motivated the command ran, in order:
    //
    //   grep -rhoE '\btrace::[a-z_A-Z]+' src/ --include=*.rs | sort | uniq -c
    //   grep -rlE '\btrace::' src --include='*.rs'
    //   for f in report edit json measure; do grep -noE 'trace::[a-zA-Z_]+' src/$f.rs; done
    //   grep -rnE 'trace::[a-zA-Z_]+' src --include='*.rs' | grep -v '^src/trace.rs'
    //
    // — and then had to work out by hand which hits were `///` links. Four of
    // the eight were.
    let dir = coupling_fixture("mu-tiers");
    let root = dir.to_str().unwrap();
    let rows = rows_of(&ur_stdout(&[
        "--root",
        root,
        "--scope",
        "all",
        "module-uses",
        "trace",
    ]));
    let via = |k: &str| {
        rows.iter()
            .filter(|r| r.starts_with(&format!("{k}\t")))
            .count()
    };

    // `crate::trace::RESOLUTION` — written through the module.
    assert!(via("path") >= 1, "no `path` row: {rows:#?}");
    // `use crate::trace::labelled;` plus the bare call it enables, and the
    // same for `Body` — which is also matched mid-path in `Body::Circle`.
    assert!(via("use") >= 4, "expected the use sites: {rows:#?}");
    // The `[`crate::trace::labelled`]` in report's doc comment, and only it.
    assert_eq!(via("doc"), 1, "doc references miscounted: {rows:#?}");

    // Internal traffic stays internal: `trace::inner` calls `labelled` from
    // inside the module, and reporting it would drown the rows that matter.
    assert!(
        !rows.iter().any(|r| r.contains("trace::inner")),
        "a use from inside the module leaked into the answer: {rows:#?}"
    );
    // Rows name the *definition*, so two spellings of one item group together.
    assert!(
        rows.iter().any(|r| r.contains("trace::labelled")),
        "rows do not carry the resolved item: {rows:#?}"
    );
}

#[test]
fn module_uses_has_no_bare_name_tier() {
    // A first cut matched a bare spelling against the module's item names and
    // reported 5,869 uses of this crate's own `index`, of which 5,794 were
    // local bindings called `doc` colliding with a private `index::Spot::doc`.
    // Reaching another module's item in Rust takes a path or a `use`, so a
    // bare-name tier could only ever add false positives.
    let dir = scratch("mu-no-bare");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod inner {
    pub struct Holder;
    impl Holder { pub fn doc(&self) -> u32 { 1 } }
}
pub mod other {
    /// A local binding sharing a method's name is not a use of that method.
    /// (Deliberately no qualified path in this doc: a `///` that names one is a
    /// `doc` row, which the doc-tier test covers.)
    pub fn go() -> usize { let doc = "x"; doc.len() }
}
"#,
    )
    .unwrap();
    let rows = rows_of(&ur_stdout(&[
        "--root",
        dir.to_str().unwrap(),
        "--scope",
        "all",
        "module-uses",
        "inner",
    ]));
    assert!(
        rows.is_empty(),
        "a local binding was reported as a module use: {rows:#?}"
    );
}

#[test]
fn module_uses_aggregates_on_both_axes() {
    // `--by file` is `sort | uniq -c | sort -rn` over the items; `--by module`
    // the same over the consumers. The session ran both as separate greps.
    let dir = coupling_fixture("mu-by");
    let root = dir.to_str().unwrap();
    let sites = rows_of(&ur_stdout(&[
        "--root",
        root,
        "--scope",
        "all",
        "module-uses",
        "trace",
    ]));
    for axis in ["file", "module"] {
        let grouped = rows_of(&ur_stdout(&[
            "--root",
            root,
            "--scope",
            "all",
            "module-uses",
            "trace",
            "--by",
            axis,
        ]));
        assert!(!grouped.is_empty(), "--by {axis} returned nothing");
        // Every site lands in exactly one bucket, so the counts must total.
        let total: usize = grouped
            .iter()
            .map(|r| r.split('\t').next().unwrap().parse::<usize>().unwrap())
            .sum();
        assert_eq!(
            total,
            sites.len(),
            "--by {axis} lost or duplicated sites: {grouped:#?}"
        );
    }
}

#[test]
fn module_uses_can_drop_the_doc_rows() {
    let dir = coupling_fixture("mu-nodocs");
    let root = dir.to_str().unwrap();
    let rows = rows_of(&ur_stdout(&[
        "--root",
        root,
        "--scope",
        "all",
        "module-uses",
        "trace",
        "--no-docs",
    ]));
    assert!(
        !rows.iter().any(|r| r.starts_with("doc\t")),
        "--no-docs kept a doc row: {rows:#?}"
    );
    // `--min-confidence resolved` is the other spelling of the same request.
    let strict = rows_of(&ur_stdout(&[
        "--root",
        root,
        "--scope",
        "all",
        "module-uses",
        "trace",
        "--min-confidence",
        "resolved",
    ]));
    assert_eq!(rows.len(), strict.len(), "the two filters disagree");
}

#[test]
fn module_uses_names_the_modules_when_the_target_is_not_one() {
    // A module derived from a file path is not in the name index, so the usual
    // near-name list has nothing to rank. The module paths are the candidates.
    let dir = coupling_fixture("mu-unknown");
    let out = ur_output_allow_2(&["--root", dir.to_str().unwrap(), "module-uses", "tracer"]);
    assert!(out.contains("no module `tracer`"), "{out}");
    assert!(out.contains("trace"), "no candidate offered: {out}");
}

#[test]
fn at_reports_the_whole_containing_chain() {
    // Replaces this, verbatim from the session:
    //
    //   awk 'NR<=5728 && /^(pub )?fn |^    pub fn /{l=NR": "$0} END{}' src/cmd/mod.rs \
    //     >/dev/null; grep -n '^pub fn \|^fn ' src/cmd/mod.rs | awk -F: '$1<5728' | tail -3
    //
    // A bare method name is half an answer when four types have one, so the
    // enclosing `impl` is part of the answer rather than a second lookup.
    let dir = scratch("at-chain");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub struct S;\nimpl S {\n    /// doc\n    pub fn deep(&self) -> u32 {\n        1\n    }\n}\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let rows = rows_of(&ur_stdout(&["--root", root, "at", "src/lib.rs:5"]));
    assert_eq!(rows.len(), 2, "expected impl + method: {rows:#?}");
    assert!(rows[0].contains("impl S"), "outermost first: {rows:#?}");
    assert!(rows[1].contains("deep"), "innermost last: {rows:#?}");

    // An attribute or doc line belongs to the item it decorates — an extent
    // starting at the declaration would answer "nothing owns this".
    let on_doc = rows_of(&ur_stdout(&["--root", root, "at", "src/lib.rs:3"]));
    assert!(
        on_doc.iter().any(|r| r.contains("deep")),
        "a doc line disowned its item: {on_doc:#?}"
    );
}

#[test]
fn at_says_which_items_a_between_line_sits_between() {
    // "Nothing owns line 1" is true and useless. Exits 0: this is a real
    // answer about a real line, not a lookup that failed.
    let dir = scratch("at-between");
    std::fs::write(dir.join("src/lib.rs"), "\n\npub fn only() -> u32 { 1 }\n").unwrap();
    let out = ur()
        .args(["--root", dir.to_str().unwrap(), "at", "src/lib.rs:1"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "between-item lines must not be an error"
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("inside no item"), "{err}");
    assert!(err.contains("only"), "the neighbour was not named: {err}");
}

#[test]
fn at_rejects_a_target_with_no_line_number() {
    // Defaulting to line 1 would answer confidently about the top of the file.
    let out = ur_output_allow_2(&["--root", FIXTURE, "at", "src/main.rs"]);
    assert!(out.contains("<file>:<line>"), "{out}");
}

#[test]
fn show_prints_an_enum_variant() {
    // The escape this closes, verbatim — the module header's own idiom, `+70`
    // guess and all, for the one target `show` could not resolve:
    //
    //   sed -n "$(grep -n 'Outline {' src/cli.rs | head -1 | cut -d: -f1),+70p" src/cli.rs
    let dir = scratch("show-variant");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub enum Command {\n    /// Outline a region.\n    Outline {\n        input: String,\n    },\n    Tint,\n}\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let out = String::from_utf8_lossy(&ur_stdout(&["--root", root, "show", "Command::Outline"]))
        .to_string();
    assert!(out.contains("variant\t"), "kind column: {out}");
    // Doc comment through the closing brace — lines 2..5, not a guess.
    assert!(out.contains("Outline a region"), "docs dropped: {out}");
    assert!(out.contains("input: String"), "body dropped: {out}");
    assert!(!out.contains("Tint"), "ran past the variant: {out}");

    // An item still wins over a variant of the same spelling — variants are
    // resolved only after the index comes up empty.
    let miss = ur_output_allow_2(&["--root", root, "show", "Command::Nope"]);
    assert!(miss.contains("no item named"), "{miss}");
}

#[test]
fn show_announces_a_long_print_before_printing_it() {
    // A note *under* the body is cut by the very pipe it warns about. One
    // session read a 161-line enum under `head -120`, analysed a truncated
    // variant list, and was never told. This lands on line two.
    let dir = scratch("show-size");
    let body: String = (0..60).map(|i| format!("    V{i},\n")).collect();
    std::fs::write(
        dir.join("src/lib.rs"),
        format!("pub enum Big {{\n{body}}}\n"),
    )
    .unwrap();
    let out = ur()
        .args(["--root", dir.to_str().unwrap(), "show", "Big"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stdout);
    assert!(err.contains("line(s) of source follow"), "{err}");
    // And for an enum, the compact command that cannot be truncated at all.
    assert!(err.contains("variants Big"), "no route offered: {err}");
}

#[test]
fn tests_mentions_finds_the_blast_radius_of_a_name() {
    // Replaces a hand-tuned regex loop over an 18k-line test file:
    //
    //   for s in circle ellipse rect …; do
    //     grep -cE "(^|[^a-z-])$s( |=|\")" tests/render.rs; done
    //
    // — one number per word, no test names, and no way to tell a `Kind::Circle`
    // in code from the word inside a fixture string.
    let dir = scratch("tests-mentions");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub struct Rect;
#[cfg(test)]
mod t {
    use super::*;
    #[test]
    fn in_code() { let _r = Rect; }
    #[test]
    fn in_a_literal() { assert!("a Rect here".len() > 0); }
    #[test]
    fn in_both() { let _r = Rect; assert!("Rect".len() > 0); }
    #[test]
    fn only_a_longer_word() { assert!("rectangle".len() > 0); }
}
"#,
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let rows = rows_of(&ur_stdout(&[
        "--root",
        root,
        "--scope",
        "all",
        "tests",
        "--mentions",
        "Rect",
    ]));
    let by = |k: &str| {
        rows.iter()
            .filter(|r| r.starts_with(&format!("{k}\t")))
            .count()
    };
    assert_eq!(by("ident"), 1, "{rows:#?}");
    assert_eq!(by("string"), 1, "{rows:#?}");
    assert_eq!(by("both"), 1, "{rows:#?}");
    // Whole-word only: `rectangle` is not `Rect`, and the case differs anyway.
    assert!(
        !rows.iter().any(|r| r.contains("only_a_longer_word")),
        "substring match: {rows:#?}"
    );

    // Nothing naming it is a real answer before a removal, not a failed lookup.
    let out = ur()
        .args([
            "--root",
            root,
            "--scope",
            "all",
            "tests",
            "--mentions",
            "Absent",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("name `Absent`"));

    // The default listing keeps its shape: no `via` column unless asked.
    let plain = rows_of(&ur_stdout(&["--root", root, "--scope", "all", "tests"]));
    assert!(
        plain.iter().all(|r| r.starts_with("test\t")),
        "an unasked-for column appeared: {plain:#?}"
    );
}

#[test]
fn metrics_by_file_and_module_size_what_wc_did() {
    // Replaces `wc -l src/*.rs src/geom/*.rs | sort -rn | head -25`, run to
    // decide which module was big enough to be worth splitting.
    let dir = scratch("metrics-by");
    std::fs::write(dir.join("src/lib.rs"), "pub mod big;\npub fn tiny() {}\n").unwrap();
    let long: String = (0..40).map(|i| format!("pub fn f{i}() {{}}\n")).collect();
    std::fs::write(dir.join("src/big.rs"), long).unwrap();
    let root = dir.to_str().unwrap();

    let files = rows_of(&ur_stdout(&["--root", root, "metrics", "--by", "file"]));
    assert_eq!(files.len(), 2, "{files:#?}");
    // Biggest first — the `sort -rn` the idiom always ended with.
    assert!(
        files[0].contains("big.rs"),
        "not sorted by size: {files:#?}"
    );
    assert!(
        files[0].contains("lines:40"),
        "line count wrong: {files:#?}"
    );
    assert!(files[0].contains("fns:40"), "fn count wrong: {files:#?}");

    let mods = rows_of(&ur_stdout(&["--root", root, "metrics", "--by", "module"]));
    assert!(mods[0].contains("big"), "{mods:#?}");
    assert!(mods.iter().any(|m| m.contains("<crate root>")), "{mods:#?}");

    // `--threshold` filters on lines here rather than on the fn metric.
    let big_only = rows_of(&ur_stdout(&[
        "--root",
        root,
        "metrics",
        "--by",
        "file",
        "--threshold",
        "10",
    ]));
    assert_eq!(big_only.len(), 1, "{big_only:#?}");

    // The default view is untouched.
    let fns = rows_of(&ur_stdout(&["--root", root, "metrics"]));
    assert!(fns
        .iter()
        .all(|r| r.starts_with("fn\t") || r.starts_with("struct\t") || r.starts_with("enum\t")));
}

#[test]
fn a_field_that_is_built_and_never_read_says_so() {
    // `field-uses render::Built radius` answered `(0 reads, 0 writes, 3 inits)`
    // in a session whose whole purpose was finding removable machinery, and the
    // reader moved on. A number someone has to interpret is a finding the tool
    // declined to make.
    let dir = scratch("write-only");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub struct Built { pub radius: Option<f64>, pub used: u32 }\n\
         pub fn make(r: f64) -> Built { Built { radius: Some(r), used: 1 } }\n\
         pub fn read_it(b: &Built) -> u32 { b.used }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let err = |args: &[&str]| {
        let mut full = vec!["--root", root];
        full.extend(args);
        all_output(&ur().args(&full).output().unwrap())
    };
    let one = err(&["field-uses", "Built", "radius"]);
    assert!(one.contains("never used"), "{one}");
    assert!(
        one.contains("--scope all"),
        "the caveat must travel with it: {one}"
    );
    // A field that *is* read stays quiet.
    assert!(!err(&["field-uses", "Built", "used"]).contains("never used"));
    // And the listing command names them together.
    let all = err(&["fields", "Built"]);
    assert!(all.contains("written and never read: radius"), "{all}");
}

/// #109: a field read through a binding of an enum variant's tuple pattern
/// (`Occ::Surface(s) => s.role`), an `if let`, a guard, `let … else`, a
/// tuple struct and `Self::` is a read, typed from the declaration; and a
/// field read only on a receiver of unknown type (a closure's parameter over
/// a chain) is not "never read".
#[test]
fn a_read_through_a_variant_patterns_binding_is_a_read() {
    let dir = scratch("variant-binding");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub struct Surface { pub role: u8, pub decal: Option<u8>, pub slant: u8, \
         pub flow: u8, pub tint: u8, pub author: Option<usize>, pub kept: u8 }\n\
         pub struct Wrap(pub Box<Surface>);\n\
         pub enum Occ { Surface(Surface), Pair(u8, Surface), Empty }\n\
         pub fn role_of(o: &Occ) -> u8 {\n\
             match o {\n\
                 Occ::Surface(s) if s.decal.is_none() => s.role,\n\
                 Occ::Pair(_, t) => t.role,\n\
                 _ => 0,\n\
             }\n\
         }\n\
         pub fn slant_of(o: &Occ) -> u8 { if let Occ::Surface(s) = o { s.slant } else { 0 } }\n\
         pub fn flow_of(o: &Occ) -> u8 { let Occ::Surface(s) = o else { return 0 }; s.flow }\n\
         pub fn tint_of(w: &Wrap) -> u8 { let Wrap(s) = w; s.tint }\n\
         impl Occ {\n\
             pub fn kept(&self) -> u8 { match self { Self::Surface(s) => s.kept, _ => 0 } }\n\
         }\n\
         pub fn authored(v: &[Surface]) -> usize { v.iter().filter(|f| f.author.is_some()).count() }\n\
         pub fn make() -> Occ {\n\
             Occ::Surface(Surface { role: 1, decal: None, slant: 0, flow: 0, tint: 0, author: None, kept: 0 })\n\
         }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let out = |args: &[&str]| {
        let mut full = vec!["--root", root];
        full.extend(args);
        all_output(&ur().args(&full).output().unwrap())
    };
    for (field, reads) in [
        ("role", 2),
        ("decal", 1),
        ("slant", 1),
        ("flow", 1),
        ("tint", 1),
        ("kept", 1),
    ] {
        let o = out(&["field-uses", "Surface", field]);
        assert!(o.contains(&format!("({reads} reads,")), "{field}: {o}");
        assert!(!o.contains("never used"), "{field}: {o}");
    }
    let author = out(&["field-uses", "Surface", "author"]);
    assert!(!author.contains("never used"), "{author}");
    assert!(author.contains("1 read(s) of `.author`"), "{author}");
    assert!(author.contains("--candidates"), "{author}");
    let fields = out(&["fields", "Surface"]);
    assert!(!fields.contains("written and never read"), "{fields}");
    assert!(fields.contains("author (1)"), "{fields}");
}

/// #110: a tree exported from git (a release build's `git archive`) has no
/// `.git`, and its `.gitignore` was not read, so `target/` — build scripts'
/// generated sources, a cloned workspace — was scanned whole.
#[test]
fn gitignore_is_read_without_a_git_directory() {
    let dir = scratch("gitignore-no-git");
    assert!(!dir.join(".git").exists());
    std::fs::write(dir.join(".gitignore"), "target/\n").unwrap();
    std::fs::write(dir.join("src/lib.rs"), "pub fn kept() {}\n").unwrap();
    std::fs::create_dir_all(dir.join("target/junk/src")).unwrap();
    std::fs::write(
        dir.join("target/junk/src/lib.rs"),
        "pub fn ignored_by_gitignore() {}\n",
    )
    .unwrap();
    let out = String::from_utf8_lossy(&ur_stdout(&["--root", dir.to_str().unwrap(), "inventory"]))
        .to_string();
    assert!(out.contains("kept"), "{out}");
    assert!(!out.contains("ignored_by_gitignore"), "{out}");
}

/// #113: `--scope tests` reads a production file's test code — an inline
/// `#[cfg(test)] mod tests { … }`, a `#[cfg(test)]` item, a file only a
/// `#[cfg(test)] mod x;` line reaches — and nothing else of it; production
/// leaves exactly those out.
#[test]
fn scope_tests_reads_the_inline_test_modules_of_production_files() {
    let dir = scratch("scope-tests-inline");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub mod other;\n\
         #[cfg(test)]\nmod helpers;\n\
         pub fn prod_only() -> u8 { 1 }\n\
         #[cfg(test)]\nfn test_helper_item() {}\n\
         pub mod nested {\n    pub fn nested_prod() {}\n    #[cfg(test)]\n    mod tests {\n        #[test]\n        fn nested_inline_test() {}\n    }\n}\n\
         #[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn inline_test_here() { assert_eq!(prod_only(), 1); }\n}\n",
    )
    .unwrap();
    std::fs::write(dir.join("src/other.rs"), "pub fn other_prod() {}\n").unwrap();
    std::fs::write(dir.join("src/helpers.rs"), "pub fn gated_helper() {}\n").unwrap();
    std::fs::create_dir_all(dir.join("tests")).unwrap();
    std::fs::write(dir.join("tests/it.rs"), "#[test]\nfn file_test_here() {}\n").unwrap();
    let inventory = |scope: &str| {
        String::from_utf8_lossy(&ur_stdout(&[
            "--root",
            dir.to_str().unwrap(),
            "inventory",
            "--scope",
            scope,
        ]))
        .to_string()
    };
    let tests = inventory("tests");
    for name in [
        "inline_test_here",
        "nested_inline_test",
        "test_helper_item",
        "gated_helper",
        "file_test_here",
    ] {
        assert!(tests.contains(name), "{name}: {tests}");
    }
    for name in ["prod_only", "nested_prod", "other_prod"] {
        assert!(!tests.contains(name), "{name}: {tests}");
    }
    let production = inventory("production");
    for name in ["prod_only", "nested_prod", "other_prod"] {
        assert!(production.contains(name), "{name}: {production}");
    }
    for name in [
        "inline_test_here",
        "nested_inline_test",
        "test_helper_item",
        "gated_helper",
        "file_test_here",
    ] {
        assert!(!production.contains(name), "{name}: {production}");
    }
    let shown = all_output(
        &ur()
            .args([
                "--root",
                dir.to_str().unwrap(),
                "show",
                "inline_test_here",
                "--scope",
                "tests",
            ])
            .output()
            .unwrap(),
    );
    assert!(shown.contains("fn inline_test_here()"), "{shown}");
}

#[test]
fn an_empty_declaration_is_not_reported_as_the_wrong_kind() {
    // `enum-coverage Never` used to answer "not as an enum — it is: enum",
    // which sends the reader looking for a spelling problem that is not there.
    // The declaration is empty; say that.
    let dir = scratch("empty-enum");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub enum Never {}\npub struct Doc { pub n: u32 }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let out = ur_output_allow_2(&["--root", root, "enum-coverage", "Never"]);
    assert!(out.contains("the declaration is empty"), "{out}");
    assert!(
        !out.contains("not as an enum"),
        "still contradicts itself: {out}"
    );
    // A genuinely wrong kind still names the kinds that exist.
    let wrong = ur_output_allow_2(&["--root", root, "enum-coverage", "Doc"]);
    assert!(wrong.contains("not as an enum — it is: struct"), "{wrong}");
}

#[test]
fn module_uses_keeps_its_summary_readable_when_the_name_is_ambiguous() {
    // `module-uses tests` on this crate matches 26 inline `mod tests` blocks,
    // and the summary spelled every one of them out — `arith_drift::tests`
    // through `workspace::tests`, inside a sentence about counts. The note
    // above the rows already lists them, which is where a list belongs.
    let dir = scratch("mu-ambiguous");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod a { pub mod helpers { pub fn one() -> u32 { 1 } } }
pub mod b { pub mod helpers { pub fn two() -> u32 { 2 } } }
pub fn go() -> u32 { crate::a::helpers::one() + crate::b::helpers::two() }
"#,
    )
    .unwrap();
    let out = ur()
        .args(["--root", dir.to_str().unwrap(), "module-uses", "helpers"])
        .output()
        .unwrap();
    let err = all_output(&out);
    let summary = err
        .lines()
        .find(|l| l.starts_with("(") && l.contains("site(s) outside"))
        .unwrap_or_else(|| panic!("no summary in:\n{err}"));
    assert!(
        summary.contains("(2 modules)"),
        "summary does not count them: {summary}"
    );
    assert!(
        !summary.contains("a::helpers"),
        "summary spelled the matches out instead of counting them: {summary}"
    );
    // The note still names every one — the list is not lost, only moved.
    assert!(
        err.contains("a::helpers") && err.contains("b::helpers"),
        "{err}"
    );
    // And a single match still prints its own path, not "(1 modules)".
    let one = ur_all(&["--root", dir.to_str().unwrap(), "module-uses", "a::helpers"]);
    assert!(one.contains("outside `a::helpers`"), "{one}");
}

// ── the two defects a full sweep of a 4,867-item codebase surfaced ─────────

#[test]
fn a_suggested_waiver_never_outlives_the_row_it_describes() {
    // A hint carries no location — it is a remark about the row above it. With
    // `--top` capping rows but not hints, `panics --top 3 --suggest-waivers`
    // printed three rows and thirty waiver comments, and `stringly --top 2`
    // printed two rows and two hundred. In JSON it was worse than noise:
    // `hint` appends to `rows.last_mut()`, so every dropped row's suggestion
    // piled onto the last surviving one — a `casts` row of class `other`
    // carrying `ok(casts/unknown)` and `ok(casts/usize-cross)`, keys that
    // waive nothing if pasted.
    let hints = |args: &[&str]| -> usize {
        let mut full = vec!["--root", FIXTURE];
        full.extend(args);
        String::from_utf8_lossy(&ur_stdout_allow_findings(&full))
            .lines()
            .filter(|l| l.contains("unruster: ok("))
            .count()
    };
    let rows = |args: &[&str]| -> usize {
        let mut full = vec!["--root", FIXTURE];
        full.extend(args);
        rows_of(&ur_stdout_allow_findings(&full))
            .iter()
            .filter(|l| !l.starts_with("(note:") && !l.contains("unruster: ok("))
            .count()
    };
    // Uncapped: every row still earns its suggestion.
    let all = rows(&["casts", "--top", "0"]);
    assert!(all > 3, "fixture too small to test a cap: {all}");
    assert_eq!(
        hints(&["casts", "--top", "0", "--suggest-waivers"]),
        all,
        "an uncapped run must suggest for every row"
    );
    // Capped: exactly as many suggestions as rows that survived.
    assert_eq!(
        hints(&["casts", "--top", "2", "--suggest-waivers"]),
        2,
        "hints outlived the rows they describe"
    );

    // And in JSON each surviving row carries its own single hint, keyed to its
    // own class rather than to a site the cap dropped.
    let out = ur_stdout_allow_findings(&[
        "--root",
        FIXTURE,
        "casts",
        "--top",
        "2",
        "--suggest-waivers",
        "--json",
    ]);
    let s = String::from_utf8_lossy(&out);
    for row in s.split("{\"class\"").skip(1) {
        let n = row.matches("unruster: ok(").count();
        assert!(n <= 1, "a row absorbed {n} hints:\n{row}");
    }
}

/// A ledger with one waiver of each orphan kind: one whose finding is gone, and
/// one whose finding merely scores under the audit gate.
fn orphan_fixture(name: &str) -> std::path::PathBuf {
    let dir = scratch(name);
    let mut src = std::fs::read_to_string("tests/fixtures/divergence/src/lib.rs").unwrap();
    // Break the shared name word so the pair drops from `name+scope` (0.50,
    // above the 0.45 gate) to `scope` alone (0.30, below it).
    src = src.replace("handle_anchor_delete_anim", "purge_timeline_entry");
    let mut lines: Vec<String> = src.lines().map(str::to_string).collect();
    let anchor = lines
        .iter()
        .position(|l| l.contains("fn purge_timeline_entry"))
        .expect("fixture shape changed");
    lines.insert(
        anchor,
        "// unruster: ok(divergence/Anchor::MiddleKnot) 2026-08-01 — the timeline \
         never carries a middle knot."
            .to_string(),
    );
    lines.insert(
        0,
        "// unruster: ok(dead-code/gone_helper) 2026-08-01 — the fn it named was deleted."
            .to_string(),
    );
    std::fs::write(dir.join("src/lib.rs"), lines.join("\n")).unwrap();
    dir
}

#[test]
fn remove_leaves_a_waiver_that_still_suppresses_something() {
    // `--orphaned` selects on the *audit* hit count, which is the right
    // question for a listing and the wrong one for a deletion. A waiver with no
    // audit hits but a live `below_audit` count is suppressing a real finding
    // that scores under the gate; its comment is still true, and deleting it
    // re-exposes the site the moment a threshold moves.
    //
    // A sweep of a 4,867-item codebase hit exactly this: `--orphaned --remove`
    // offered to strip a dated `divergence/NodeContent::Clip` waiver whose
    // finding scores 0.40 against the 0.45 gate, and only a manual
    // `--no-suppress` cross-check caught it. The summary one line above already
    // distinguished the two cases; `--remove` did not.
    let dir = orphan_fixture("waiver-orphan-kinds");
    let root = dir.to_str().unwrap();

    // The ledger sees both kinds, and says so.
    let ledger = ur_all(&["--root", root, "waivers"]);
    assert!(
        ledger.contains("(1 suppress nothing at all, 1 only below audit thresholds)"),
        "fixture did not produce one of each kind:\n{ledger}"
    );

    // The removal preview touches only the dead one.
    let out = ur()
        .args(["--root", root, "waivers", "--orphaned", "--remove"])
        .output()
        .unwrap();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        all.contains("gone_helper"),
        "the dead waiver was not offered for removal:\n{all}"
    );
    assert!(
        !all.lines()
            .any(|l| l.starts_with('-') && l.contains("Anchor::MiddleKnot")),
        "a waiver that still suppresses a finding was queued for deletion:\n{all}"
    );
    assert!(
        all.contains("1 waiver(s) would be removed"),
        "expected exactly one removal:\n{all}"
    );
    assert!(
        all.contains("still suppressing"),
        "the held-back waiver was not explained:\n{all}"
    );

    // And the listing's advice matches what `--remove` will actually do.
    assert!(
        ledger.contains("`--remove` will not touch them"),
        "the note still recommends removing them:\n{ledger}"
    );
}

// ─── setup traps: a wrong answer that reads as a clean one ─────────────────
//
// The doctrine at `src/main.rs`'s empty-scan branch: a scan that saw nothing is
// a setup error, and reporting it as a clean run is the worst possible answer
// because `until unruster audit; do fix; done` terminates immediately and a CI
// gate passes vacuously. These cover the two places it had not been applied.

/// A scratch *crate*: `Cargo.toml` at the root, one source file, and an empty
/// sibling directory to run from.
fn scratch_crate(name: &str, sub: &str) -> std::path::PathBuf {
    let dir = scratch(name);
    std::fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"walkup-fixture\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("src/lib.rs"), "pub fn only_item() -> u8 { 7 }\n").unwrap();
    std::fs::create_dir_all(dir.join(sub)).unwrap();
    dir
}

/// `show` took several names and `callers` one, so `callers a b` was a clap
/// error in five sessions. It is a batch now, with `show`'s rules: every row
/// names its target, a miss is reported and the rest still run, and only a
/// batch where every name missed exits 2.
#[test]
fn callers_and_callees_take_several_names() {
    let dir = scratch("callers-batch");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn open() {}\npub fn close() {}\npub fn run() { open(); close(); }\n",
    )
    .unwrap();
    let out = ur()
        .current_dir(&dir)
        .args(["callers", "open", "close"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains("open") && stdout.contains("close"),
        "{stdout}"
    );

    let out = ur()
        .current_dir(&dir)
        .args(["callers", "open", "no_such_fn"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "one miss in a batch must not fail the run"
    );
    let out = ur()
        .current_dir(&dir)
        .args(["callers", "nope_a", "nope_b"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "every name missed: exit 2");

    let out = ur()
        .current_dir(&dir)
        .args(["callees", "run", "open"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `outline` and `inventory` take `--name`, so `show --name x` is the natural
/// guess; it used to get clap's tip to use `--number` instead.
#[test]
fn show_accepts_the_name_as_a_flag() {
    let dir = scratch("show-name-flag");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn amend() -> u8 { 1 }\npub fn other() {}\n",
    )
    .unwrap();
    let out = ur()
        .current_dir(&dir)
        .args(["show", "--name", "amend", "--part", "span"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("src/lib.rs:1"), "{stdout}");
    let out = ur().current_dir(&dir).args(["show"]).output().unwrap();
    assert!(!out.status.success(), "a name is still required");
}

/// A workspace member in folder `my-crate` is `my_crate` in Rust source, and
/// a query spelled the Rust way must resolve rather than be "corrected" to a
/// hyphenated path no source can write.
#[test]
fn an_underscore_crate_path_resolves_a_hyphenated_folder() {
    let dir = scratch("dash-crate");
    std::fs::create_dir_all(dir.join("my-crate/src")).unwrap();
    std::fs::write(
        dir.join("my-crate/src/lines.rs"),
        "pub struct Card { pub n: u8 }\n",
    )
    .unwrap();
    for q in ["my_crate::lines::Card", "my-crate::lines::Card"] {
        let out = ur()
            .current_dir(&dir)
            .args(["show", q, "--part", "span"])
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "`show {q}` did not resolve:\n{stdout}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            stdout.contains("my-crate/src/lines.rs:1"),
            "`show {q}`:\n{stdout}"
        );
    }
    let out = ur()
        .current_dir(&dir)
        .args(["inventory", "--name", "my_crate::*"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("Card"),
        "`--name my_crate::*` missed the hyphenated folder"
    );
}

/// A cwd that drifted into a directory with no `.rs` in it is the same question
/// about the crate that directory sits in. Reproduces today from `impl_logs/`
/// inside this repo, and it killed a *batched* invocation twice in one session.
#[test]
fn a_directory_with_no_rs_files_scans_the_crate_above_it() {
    let dir = scratch_crate("walkup-found", "impl_logs");
    let out = ur()
        .current_dir(dir.join("impl_logs"))
        .args(["inventory"])
        .output()
        .unwrap();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.status.success(),
        "expected exit 0, got {:?}:\n{all}",
        out.status
    );
    assert!(
        all.contains("nearest Cargo.toml"),
        "the chosen root must announce itself:\n{all}"
    );
    assert!(
        all.contains("only_item"),
        "the crate was not scanned:\n{all}"
    );
}

/// An explicit `--root` that finds nothing stays an error — the user named a
/// place and it was wrong, and guessing a different one answers a question
/// nobody asked.
#[test]
fn an_explicit_root_with_no_rs_files_is_still_a_setup_error() {
    let dir = scratch_crate("walkup-explicit", "impl_logs");
    let out = ur()
        .current_dir(&dir)
        .args(["--root", "impl_logs", "inventory"])
        .output()
        .unwrap();
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(2), "expected exit 2:\n{all}");
    assert!(
        all.contains("no .rs files found"),
        "expected the setup error:\n{all}"
    );
    assert!(
        !all.contains("nearest Cargo.toml"),
        "a named root must not be second-guessed:\n{all}"
    );
}

/// An empty `--changed-since` scope is not a clean tree.
///
/// On a committed tree with real gating findings,
/// `audit --changed-since HEAD --findings-only` reports "0 gating + 0 advisory
/// … clean … exit 0". The agent that saw it wrote "It's odd that the second run
/// reports zero" and spent two further commands establishing that nothing had
/// changed.
#[test]
fn an_empty_changed_since_scope_says_so_rather_than_reading_as_clean() {
    let dir = scratch("changed-empty");
    // A tree with a finding, fully committed, so `HEAD` has an empty diff.
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn drop_it(p: &std::path::Path) {\n    \
         let _ = std::fs::remove_file(p);\n}\n",
    )
    .unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@t",
        "-c",
        "user.name=t",
        "commit",
        "-qm",
        "init",
    ]);
    let root = dir.to_str().unwrap();

    let clean = ur()
        .args([
            "--root",
            root,
            "--all-stdout",
            "--changed-since",
            "HEAD",
            "audit",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&clean.stdout).to_string();
    assert!(
        text.contains("empty scope, not a clean result"),
        "an empty diff must not read as a clean run:\n{text}"
    );

    // A tree with real changes gets no note, and the findings are reported as
    // they always were.
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn drop_it(p: &std::path::Path) {\n    \
         let _ = std::fs::remove_file(p);\n}\npub const EDIT: u8 = 1;\n",
    )
    .unwrap();
    let dirty = ur()
        .args([
            "--root",
            root,
            "--all-stdout",
            "--changed-since",
            "HEAD",
            "audit",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&dirty.stdout).to_string();
    assert!(
        !text.contains("empty scope"),
        "a scope with files in it is not empty:\n{text}"
    );
}

/// The summary counts undated waivers; `--undated` lists them.
///
/// Without it a reader re-implemented the tool's own grammar as
/// `grep -rn "unruster: ok(" src/ | grep -vE "ok\([^)]*\) [0-9]{4}-…"`, or used
/// `--stale 9999` as an obscure workaround.
#[test]
fn waivers_undated_lists_exactly_what_the_summary_counts() {
    let root = "tests/fixtures/waivers";
    let listing = String::from_utf8(ur_stdout(&[
        "--root",
        root,
        "waivers",
        "--undated",
        "--today",
        TODAY,
    ]))
    .unwrap();
    let rows: Vec<&str> = listing.lines().filter(|l| l.contains('\t')).collect();
    assert!(!rows.is_empty(), "expected the undated waiver:\n{listing}");
    for r in &rows {
        assert!(
            r.starts_with("—\t"),
            "every row must be undated (age `—`): {r}"
        );
    }
    // The count the summary has always reported.
    let all = String::from_utf8(ur_stdout(&[
        "--root",
        root,
        "--all-stdout",
        "waivers",
        "--today",
        TODAY,
    ]))
    .unwrap();
    let n = all
        .lines()
        .find_map(|l| {
            l.split("; ")
                .find(|p| p.ends_with(" undated"))
                .and_then(|p| p.split_whitespace().next())
                .and_then(|n| n.parse::<usize>().ok())
        })
        .unwrap_or_else(|| panic!("no undated count in the summary:\n{all}"));
    assert_eq!(rows.len(), n, "listing and summary disagree:\n{listing}");
}

/// `near-clones`' recommended fix trades duplication for parameter count, and
/// `audit`'s `metrics` section gated on `cyclo` alone — so the cost of the fix
/// was invisible in the loop that recommended it. Merging two 7-argument
/// drawing helpers produced an 8-argument one and tripped clippy's
/// `too_many_arguments`, which nothing in the battery could have predicted.
#[test]
fn audit_shows_the_parameter_count_a_near_clone_merge_would_buy() {
    let dir = scratch("audit-params");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn draw_two_point_symbol(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8) \
         -> u8 { a + b + c + d + e + f + g + h }\n\
         pub fn small(a: u8, b: u8) -> u8 { a + b }\n",
    )
    .unwrap();
    let out = ur()
        .args([
            "--root",
            dir.to_str().unwrap(),
            "--all-stdout",
            "audit",
            "--findings-only",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        text.contains("params >= 7"),
        "expected the params section:\n{text}"
    );
    let section: Vec<&str> = text
        .lines()
        .skip_while(|l| !l.contains("params >= 7"))
        .skip(1)
        .take_while(|l| !l.starts_with("##"))
        .collect();
    assert!(
        section.iter().any(|l| l.contains("draw_two_point_symbol")),
        "the merged fn is the row:\n{text}"
    );
    assert!(
        !section.iter().any(|l| l.contains("\tsmall\t")),
        "a 2-arg fn is not a finding:\n{text}"
    );
    // Advisory: it is the cost side of a trade the reader is making on purpose,
    // not a defect. Run alone, it must not hold the loop open.
    let alone = ur()
        .args([
            "--root",
            dir.to_str().unwrap(),
            "--all-stdout",
            "audit",
            "--only",
            "metrics-params",
        ])
        .output()
        .unwrap();
    assert_eq!(
        alone.status.code(),
        Some(0),
        "the section must not gate:\n{}",
        String::from_utf8_lossy(&alone.stdout)
    );
}

/// `hits` is documented as "findings suppressed that the audit battery would
/// have gated on", and it did not mean that.
///
/// Hit counting happens in `retain_unsuppressed`, which every check runs
/// *before* its own class filter and score gate — so a row the gating battery
/// produced and then discarded still counted as a hit, and a waiver that was
/// holding nothing open reported as load-bearing.
#[test]
fn a_waiver_below_the_audit_tier_is_counted_below_it() {
    let dir = scratch("waiver-tier");
    // `widen-int` is a cast class `audit` does not ask for, so the row exists
    // in the permissive pass and nowhere in the gating one.
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn widen(a: u8) -> u64 {\n    \
         a as u64 // unruster: ok(casts/widen-int) 2026-01-01 — lossless by construction\n\
         }\n",
    )
    .unwrap();
    let text = String::from_utf8(ur_stdout(&[
        "--root",
        dir.to_str().unwrap(),
        "--all-stdout",
        "waivers",
        "--today",
        TODAY,
    ]))
    .unwrap();
    let row = text
        .lines()
        .find(|l| l.contains("widen-int"))
        .unwrap_or_else(|| panic!("expected the waiver:\n{text}"));
    let cols: Vec<&str> = row.split('\t').collect();
    // …	suppresses	below_audit	…
    assert_eq!(
        cols[5], "0",
        "a widen cast never reaches audit's tier: {row}"
    );
    assert_eq!(cols[6], "1", "but it is a real row below it: {row}");
    assert!(
        text.contains("below audit"),
        "the ledger must say which kind of dead weight this is:\n{text}"
    );
}

/// A macro body you just added is a blind spot you just created, and the
/// tree-wide count does not say so. A session went 45 → 49 unwarned while its
/// own dedup edits introduced four.
#[test]
fn a_new_macro_body_in_the_diff_reports_as_a_new_blind_spot() {
    let dir = scratch("blindspot-delta");
    std::fs::write(dir.join("src/lib.rs"), "pub fn plain() -> u8 { 1 }\n").unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@t",
        "-c",
        "user.name=t",
        "commit",
        "-qm",
        "init",
    ]);
    let root = dir.to_str().unwrap();

    let run = || -> String {
        let out = ur()
            .args([
                "--root",
                root,
                "--all-stdout",
                "--changed-since",
                "HEAD",
                "inventory",
            ])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).to_string()
    };

    // A change that adds no macro: no delta clause.
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn plain() -> u8 { 1 }\npub fn also() -> u8 { 2 }\n",
    )
    .unwrap();
    let text = run();
    assert!(
        !text.contains("new in the changed files"),
        "no macro was added:\n{text}"
    );

    // Now one that does.
    std::fs::write(
        dir.join("src/lib.rs"),
        "macro_rules! opaque { ($($t:tt)*) => { $($t)* }; }\n\
         pub fn plain() -> u8 { 1 }\n",
    )
    .unwrap();
    let text = run();
    assert!(
        text.contains("1 of the tree's blind spots are new in the changed files"),
        "the blind spot this diff created went unreported:\n{text}"
    );

    // …and a blind spot that was *already there* is not new, however much else
    // in the file changed. The first cut rebuilt the snapshot's path into the
    // working tree's spelling, which does not survive `--root .`, so the
    // "before" count was always zero and every pre-existing macro in a touched
    // file read as freshly created. Running this tool on its own source is what
    // surfaced it, reporting two of its own `macro_rules!` as "0 there before".
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@t",
        "-c",
        "user.name=t",
        "commit",
        "-qm",
        "macro",
    ]);
    std::fs::write(
        dir.join("src/lib.rs"),
        "macro_rules! opaque { ($($t:tt)*) => { $($t)* }; }\n\
         pub fn plain() -> u8 { 1 }\n\
         pub fn added_later() -> u8 { 2 }\n",
    )
    .unwrap();
    let text = run();
    assert!(
        !text.contains("new in the changed files"),
        "an existing macro in a changed file is not a new blind spot:\n{text}"
    );
}

/// The same check with an absolute `--root`, which is the spelling the note's
/// first cut happened to work under. Both have to agree.
#[test]
fn the_blind_spot_delta_is_the_same_from_inside_the_tree() {
    let dir = scratch("blindspot-cwd");
    std::fs::write(
        dir.join("src/lib.rs"),
        "macro_rules! opaque { ($($t:tt)*) => { $($t)* }; }\npub fn plain() -> u8 { 1 }\n",
    )
    .unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@t",
        "-c",
        "user.name=t",
        "commit",
        "-qm",
        "init",
    ]);
    std::fs::write(
        dir.join("src/lib.rs"),
        "macro_rules! opaque { ($($t:tt)*) => { $($t)* }; }\n\
         pub fn plain() -> u8 { 1 }\n\
         pub fn added_later() -> u8 { 2 }\n",
    )
    .unwrap();
    // `--root .` from inside the tree: the spelling that broke the mapping.
    let out = ur()
        .current_dir(&dir)
        .args(["--all-stdout", "--changed-since", "HEAD", "inventory"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        !text.contains("new in the changed files"),
        "`--root .` must not invent a blind spot the tree already had:\n{text}"
    );
}

/// `callers` answers "who calls this"; a rename has to touch more than that.
/// A session handed 14 correct call sites went straight to
/// `grep -rn "<names>" src/ | grep -v "^src/<defining file>"` for the `use`
/// lines, which `callers` never reported.
#[test]
fn callers_with_imports_lists_the_use_lines_a_rename_must_touch() {
    let dir = scratch("callers-imports");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub mod helper { pub fn or_identity_logged(x: u8) -> u8 { x } }\n\
         pub mod a {\n  \
           use crate::helper::or_identity_logged;\n  \
           pub fn one() -> u8 { or_identity_logged(1) }\n  \
           pub fn two() -> u8 { or_identity_logged(2) }\n\
         }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    // Default shape is untouched: four columns, call sites only.
    let plain = ur_stdout(&["--root", root, "callers", "or_identity_logged"]);
    assert_tsv_cols(&plain, 4);
    let plain_text = String::from_utf8(plain).unwrap();
    assert!(
        !plain_text.contains("\tuse"),
        "no import rows by default:\n{plain_text}"
    );

    // …but it says the import sites exist, so nobody has to reach for grep.
    let noted = String::from_utf8(ur_stdout(&[
        "--root",
        root,
        "--all-stdout",
        "callers",
        "or_identity_logged",
    ]))
    .unwrap();
    assert!(
        noted.contains("--with-imports"),
        "the import sites went unmentioned:\n{noted}"
    );

    let with = ur_stdout(&[
        "--root",
        root,
        "callers",
        "or_identity_logged",
        "--with-imports",
    ]);
    assert_tsv_cols(&with, 5);
    let text = String::from_utf8(with).unwrap();
    let rows: Vec<&str> = text.lines().filter(|l| l.contains('\t')).collect();
    assert_eq!(rows.len(), 3, "two calls and one import:\n{text}");
    assert_eq!(
        rows.iter().filter(|r| r.ends_with("\tuse")).count(),
        1,
        "exactly one `use` row:\n{text}"
    );
    assert!(
        rows.iter()
            .any(|r| r.contains("crate::helper::or_identity_logged")),
        "the import row names the path as written:\n{text}"
    );
}

/// Deleting a dead `pub fn` exposes the private helpers only it called.
///
/// rustc's own `dead_code` lint reports zero for a dead `pub fn` in a lib crate
/// — it cannot, since `pub` is API surface — so the first round of the cascade
/// is only visible here, and the rest of it cost four build-delete-rebuild
/// cycles to find by hand.
#[test]
fn dead_code_transitive_reports_the_orphans_a_deletion_would_expose() {
    let dir = scratch("dead-transitive");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn a() -> u8 { b() }\nfn b() -> u8 { c() }\nfn c() -> u8 { 3 }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    // Default: only `a`, and the column shape is untouched.
    let plain = ur_stdout(&["--root", root, "dead-code"]);
    assert_tsv_cols(&plain, 4);
    let plain_text = String::from_utf8(plain).unwrap();
    assert_eq!(
        plain_text.lines().filter(|l| l.contains('\t')).count(),
        1,
        "only `a` is dead as the tree stands:\n{plain_text}"
    );

    let out = ur_stdout(&["--root", root, "dead-code", "--transitive"]);
    assert_tsv_cols(&out, 5);
    let text = String::from_utf8(out).unwrap();
    let via = |name: &str| -> String {
        text.lines()
            .find(|l| l.split('\t').nth(2) == Some(name))
            .unwrap_or_else(|| panic!("no row for {name}:\n{text}"))
            .split('\t')
            .nth(4)
            .unwrap()
            .to_string()
    };
    assert_eq!(via("a"), "direct");
    assert_eq!(
        via("b"),
        "transitive after a",
        "and it says what has to go first"
    );
    assert_eq!(via("c"), "transitive after b");
}

/// `dead-code` is the one check whose rows are an invitation to delete, and a
/// `pub use` re-export is the commonest reason the deletion does not compile.
/// It is a reference and not a call site, so it neither keeps the item off the
/// list nor survives it.
///
/// One session removed `stencil::engine::all_specs` on a row from this check,
/// broke the build on the `pub use` in the crate root, and paid a 2m43s
/// `cargo test --workspace` to find out. `callers` prints this note already;
/// the row that says "delete me" printed only `tests --mentions`, which found
/// nothing.
#[test]
fn dead_code_names_the_rows_a_use_line_still_points_at() {
    let dir = scratch("dead-code-reexport");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub mod engine;\npub use engine::all_specs;\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/engine.rs"),
        "pub fn all_specs() -> u32 { 42 }\npub fn untouched() -> u32 { 1 }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let text = String::from_utf8(ur_stdout(&["--root", root, "dead-code"])).unwrap();
    assert!(
        text.contains("1 of 2 row(s) also imported by name elsewhere"),
        "the fraction counts rows, not names:\n{text}"
    );
    assert!(
        text.contains("`all_specs` in 1 file(s)"),
        "and names the one that is:\n{text}"
    );
    assert!(
        !text.contains("`untouched`"),
        "a row nothing imports is not in the note:\n{text}"
    );
    assert!(
        text.contains("callers <name> --with-imports"),
        "and routes to the command that lists the sites:\n{text}"
    );

    // No `use` line anywhere: the note costs nothing and says nothing.
    std::fs::write(dir.join("src/lib.rs"), "pub mod engine;\n").unwrap();
    let quiet = String::from_utf8(ur_stdout(&["--root", root, "dead-code"])).unwrap();
    assert!(
        !quiet.contains("imported by name elsewhere"),
        "nothing imports either row:\n{quiet}"
    );
}

/// A mutually recursive pair keeps itself alive under "remove these, recount,
/// repeat": each round asks *does anything still name this*, and each half of
/// the cycle answers yes for the other, for ever. So the whole dead subgraph
/// under such a pair — and everything only it called — was invisible.
///
/// A session deleted a 1,098-line module on a `--transitive` run that predicted
/// no orphans at all, and watched a `pub fn` in another crate go dead the moment
/// the file left the tree: the ~40 private generators inside it referenced one
/// another, which is all it takes. The closure is reachability from the roots
/// now, which has no such blind spot.
#[test]
fn dead_code_transitive_sees_through_a_cycle_of_private_helpers() {
    let dir = scratch("dead-transitive-cycle");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub mod rng;
pub mod gen;
",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/rng.rs"),
        "pub struct Rng(u64);
         impl Rng {
         pub fn next_u64(&mut self) -> u64 { self.0 += 1; self.0 }
         pub fn chance(&mut self, one_in: u64) -> bool { self.next_u64() % one_in.max(1) == 0 }
         }
",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/gen.rs"),
        "use crate::rng::Rng;
         fn add(r: &mut Rng, d: u8) -> u32 { if d > 0 { sub(r, d - 1) } else if r.chance(3) { 1 } else { 2 } }
         fn sub(r: &mut Rng, d: u8) -> u32 { if d > 0 { add(r, d - 1) } else { 4 } }
         pub fn dispatch(r: &mut Rng, w: u8) -> u32 { if w == 0 { add(r, 2) } else { sub(r, 2) } }
",
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let text =
        String::from_utf8(ur_stdout(&["--root", root, "dead-code", "--transitive"])).unwrap();
    let via = |name: &str| -> String {
        text.lines()
            .find(|l| l.split('\t').nth(2).is_some_and(|q| q.ends_with(name)))
            .unwrap_or_else(|| panic!("no row for {name}:\n{text}"))
            .split('\t')
            .nth(4)
            .unwrap()
            .to_string()
    };
    assert_eq!(via("dispatch"), "direct");
    // The cycle itself, attributed to the live entry point that went — not to
    // the other half, which is equally conditional.
    assert_eq!(via("add"), "transitive after gen::dispatch");
    assert_eq!(via("sub"), "transitive after gen::dispatch");
    // And what only the cycle called. This is the row the old closure lost:
    // `chance` surfaced only once the file had actually been deleted.
    assert_eq!(via("Rng::chance"), "transitive after gen::add");
    assert_eq!(via("Rng::next_u64"), "transitive after rng::Rng::chance");

    // Nothing appears after the deletion that was not predicted before it.
    std::fs::remove_file(dir.join("src/gen.rs")).unwrap();
    std::fs::write(dir.join("src/lib.rs"), "pub mod rng;\n").unwrap();
    let after = String::from_utf8(ur_stdout(&["--root", root, "dead-code"])).unwrap();
    for row in after.lines().filter(|l| l.contains('\t')) {
        let q = row.split('\t').nth(2).unwrap();
        assert!(
            text.contains(q),
            "`{q}` went dead on the deletion and `--transitive` had not said so:\n{text}"
        );
    }
}

/// The other half of the same question: a cycle nobody reaches is dead, a cycle
/// something reaches is not. Reachability is only an improvement if it still
/// says no.
#[test]
fn dead_code_transitive_keeps_a_cycle_that_a_root_reaches() {
    let dir = scratch("dead-transitive-live-cycle");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn entry(n: u32) -> u32 { ping(n) }
         fn ping(n: u32) -> u32 { if n == 0 { deep() } else { pong(n - 1) } }
         fn pong(n: u32) -> u32 { if n == 0 { 0 } else { ping(n - 1) } }
         fn deep() -> u32 { 7 }
",
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let text =
        String::from_utf8(ur_stdout(&["--root", root, "dead-code", "--transitive"])).unwrap();
    let rows: Vec<&str> = text.lines().filter(|l| l.contains('\t')).collect();
    // `entry` is dead (nothing calls it), and everything under it follows —
    // but `ping`/`pong` must be listed as *conditional*, never as direct, and
    // the same tree with a caller for `entry` must list nothing at all.
    assert!(
        rows.iter().any(|r| r.ends_with("direct")) && rows.len() == 4,
        "one direct entry point, three conditional:\n{text}"
    );

    std::fs::write(
        dir.join("src/main.rs"),
        "fn main() { println!(\"{}\", lib_entry()); }
         fn lib_entry() -> u32 { 0 }
",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn entry(n: u32) -> u32 { ping(n) }
         fn ping(n: u32) -> u32 { if n == 0 { deep() } else { pong(n - 1) } }
         fn pong(n: u32) -> u32 { if n == 0 { 0 } else { ping(n - 1) } }
         fn deep() -> u32 { 7 }
         #[cfg(test)]
         mod tests {
         #[test]
         fn t() { assert_eq!(super::entry(2), 0); }
         }
",
    )
    .unwrap();
    let live = String::from_utf8(ur_stdout(&[
        "--root",
        root,
        "dead-code",
        "--transitive",
        "--scope",
        "all",
    ]))
    .unwrap();
    assert_eq!(
        live.lines().filter(|l| l.contains('\t')).count(),
        0,
        "a test reaches `entry`, so the whole cycle under it is live:\n{live}"
    );
}

/// The rerun hint used to be triggered by *volume*: `cap_note` returns `None`
/// when nothing was dropped, so a section that fit under its cap printed no
/// command at all. A short section is exactly the one a reader re-runs to look
/// wider, and twelve of the twenty-one checks run arguments the bare command
/// does not.
///
/// Two of Augrym's short sections were re-run bare in one session and silently
/// answered a different question — `arith-drift` at its own 0.50 against the
/// 0.60 audit gates at, and `casts` with every class against the data-loss
/// ones. Both reads went into a report.
/// The finding is the row that is *missing*. A `match` on string literals
/// ending in `_` emits nothing for the arm the wildcard swallowed, so on
/// Augrym's `ascend` the two `match-lit` rows were all `stringly` said and the
/// reader had to notice there was no third — under `for table in
/// ["plot_machines", "plot_blocks", "ore_balances"]`, on the path that wipes a
/// player's plot, where a fourth table added to the list compiles, passes, and
/// deletes from `ore_balances`.
#[test]
fn a_literal_list_the_match_does_not_cover_is_reported() {
    let dir = scratch("stringly-wild-list");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn ascend(user: u32) -> Vec<String> {\n\
         let mut out = Vec::new();\n\
         for table in [\"plot_machines\", \"plot_blocks\", \"ore_balances\"] {\n\
         let sql = match table {\n\
         \"plot_machines\" => \"DELETE FROM plot_machines WHERE owner_id = $1\",\n\
         \"plot_blocks\" => \"DELETE FROM plot_blocks WHERE owner_id = $1\",\n\
         _ => \"DELETE FROM ore_balances WHERE user_id = $1\",\n\
         };\n\
         out.push(format!(\"{sql} -- {user}\"));\n\
         }\n\
         out\n\
         }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let out = ur_stdout(&["--root", root, "--all-stdout", "stringly", "--top", "0"]);
    assert_tsv_cols(&out, 4);
    let text = String::from_utf8(out).unwrap();
    let rows: Vec<&str> = text.lines().filter(|l| l.contains('\t')).collect();
    assert!(
        rows[0].starts_with("match-wild-list\t"),
        "it leads the list — `audit` shows five rows of a section that runs to \
         hundreds:\n{text}"
    );
    // The `at` is the arm the list falls through to, which is where the repair
    // goes and where a waiver attaches.
    assert!(
        rows[0].ends_with(":7"),
        "the row points at the `_` arm:\n{text}"
    );
    assert!(
        text.contains("`match-wild-list` row(s) lead the list"),
        "and the note says why this row is a different question:\n{text}"
    );
}

/// Deliberately narrow, and both halves of that were measured. A list the match
/// covers completely hides nothing, and a plain `_` over an open vocabulary is
/// the correct arm — 22 of those on unruster itself, every one a classifier,
/// none of them a defect. Ranked first they would have filled `audit`'s
/// five-row window with rows nobody would ever fix.
#[test]
fn a_covered_list_and_an_open_vocabulary_are_not_reported() {
    let dir = scratch("stringly-wild-quiet");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn covered() -> Vec<&'static str> {\n\
         let mut out = Vec::new();\n\
         for table in [\"a\", \"b\"] {\n\
         out.push(match table { \"a\" => \"DELETE FROM a\", \"b\" => \"DELETE FROM b\", _ => \"\" });\n\
         }\n\
         out\n\
         }\n\
         pub fn width(ty: &str) -> u8 {\n\
         match ty { \"u8\" => 8, \"u16\" => 16, _ => 64 }\n\
         }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let text = String::from_utf8(ur_stdout(&[
        "--root",
        root,
        "--all-stdout",
        "stringly",
        "--top",
        "0",
    ]))
    .unwrap();
    assert!(
        text.contains("match-lit"),
        "the per-literal rows are unchanged:\n{text}"
    );
    assert!(
        !text.contains("match-wild-list"),
        "nothing is hidden in either fn:\n{text}"
    );
}

/// A spec-per-topic engine maximises every term the score has for "somebody
/// designed this interface twice" without duplicating anything: all `pub`
/// (1.0), one module each (1.0), named on a convention (1.0). On Augrym five
/// such clusters gated at 0.72–0.83 against a 0.70 gate, all five were false
/// positives, and all five cost a hand-written waiver.
///
/// Neither existing guard could reach it. `TAXONOMY_SIZE` counts the cluster,
/// and `cognate_partition` splits the family into word groups *first*, so the
/// clusters that reach the score are small however common the shape is.
/// `signature_rarity` measures the population correctly and then enters as
/// `0.15 * (0.4 * rarity)` — 0.0004 at a population of 139, against a 0.28
/// floor.
#[test]
fn a_cluster_carved_out_of_a_common_shape_does_not_gate() {
    let dir = scratch("concepts-shape-family");
    std::fs::create_dir_all(dir.join("src/specs")).unwrap();
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub mod specs;\n\
         #[derive(Default)]\n\
         pub struct Spec { pub topic: u32, pub label: String, pub axes: Vec<u32> }\n",
    )
    .unwrap();
    // Four modules, four shared name words, sixteen `pub fn …() -> Spec`.
    // Distinct bodies, so `clones` does not group them away first.
    let mods: [(&str, [&str; 4]); 4] = [
        (
            "angles",
            ["unit_circle", "add_arcs", "simple_bearing", "function_sine"],
        ),
        (
            "fractions",
            ["unit_fraction", "add_like", "simple_ratio", "function_of_x"],
        ),
        (
            "ratio",
            [
                "unit_rate",
                "add_parts",
                "simple_interest",
                "function_scale",
            ],
        ),
        (
            "data",
            ["unit_scale", "add_series", "simple_average", "function_fit"],
        ),
    ];
    let mut n = 0;
    for (m, fns) in mods {
        let mut body = String::from("use crate::Spec;\n");
        for f in fns {
            n += 1;
            body.push_str(&format!(
                "\npub fn {f}() -> Spec {{\n\
                 let mut s = Spec::default();\n\
                 s.topic = {n};\n\
                 s.label = \"{f}\".to_string();\n\
                 s.axes = vec![{n}, {}];\n\
                 s\n}}\n",
                n * 2
            ));
        }
        std::fs::write(dir.join(format!("src/specs/{m}.rs")), body).unwrap();
    }
    std::fs::write(
        dir.join("src/specs.rs"),
        mods.iter()
            .map(|(m, _)| format!("pub mod {m};\n"))
            .collect::<String>(),
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let text = String::from_utf8(ur_stdout(&["--root", root, "--all-stdout", "concepts"])).unwrap();
    let gating: Vec<&str> = text
        .lines()
        .filter(|l| l.starts_with("signature\t"))
        .filter(|l| {
            l.split('\t')
                .nth(1)
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0)
                >= 0.70
        })
        .collect();
    assert!(
        gating.is_empty(),
        "16 fns wearing one signature is a table, not sixteen duplications:\n{text}"
    );
    // Demoted, not dropped: a table is where a new member gets added and where
    // a drifted one would show.
    assert!(
        text.lines().any(|l| l.starts_with("signature\t")),
        "the clusters are still listed:\n{text}"
    );
    // And the run that fired the rule says which rule fired.
    assert!(
        text.contains("carved out of a shape 12+ declaration(s) wear (`via shape`)"),
        "the demotion route must be legible from the run:\n{text}"
    );
}

/// The other side: a distinctive signature on three functions is an interface
/// somebody designed twice, and must still gate. This is the true positive the
/// demotion is measured against — `signature_rarity`'s doc names it.
#[test]
fn a_distinctive_signature_on_three_fns_still_gates() {
    let dir = scratch("concepts-real-duplication");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub mod pick;\npub mod hit;\npub mod probe;\n\
         pub struct AabbHandle(pub u32);\n\
         pub struct Rect { pub x: f32, pub y: f32 }\n\
         pub struct Pos2 { pub x: f32, pub y: f32 }\n",
    )
    .unwrap();
    for (m, body) in [
        ("pick", "let _ = h;\n p.x >= r.x && p.y >= r.y"),
        ("hit", "let id = h.0 as f32;\n p.x + id >= r.x && p.y >= r.y - 1.0"),
        (
            "probe",
            "let slack = h.0 as f32 * 0.5;\n p.x >= r.x - slack && p.y >= r.y - slack && p.x < r.x + 100.0",
        ),
    ] {
        std::fs::write(
            dir.join(format!("src/{m}.rs")),
            format!(
                "use crate::{{AabbHandle, Pos2, Rect}};\n\
                 pub fn {m}_contains(h: AabbHandle, r: Rect, p: Pos2) -> bool {{\n{body}\n}}\n"
            ),
        )
        .unwrap();
    }
    let root = dir.to_str().unwrap();

    let text = String::from_utf8(ur_stdout(&["--root", root, "--all-stdout", "concepts"])).unwrap();
    assert!(
        text.lines().any(|l| {
            l.starts_with("signature\t")
                && l.split('\t')
                    .nth(1)
                    .and_then(|s| s.parse::<f64>().ok())
                    .unwrap_or(0.0)
                    >= 0.70
        }),
        "three fns sharing a designed interface is the finding this check is for:\n{text}"
    );
}

#[test]
fn a_section_names_its_own_arguments_even_when_nothing_was_capped() {
    let dir = scratch("audit-rerun-uncapped");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn narrow(n: i64) -> i32 { n as i32 }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let text = String::from_utf8(ur_stdout_allow_findings(&[
        "--root",
        root,
        "--all-stdout",
        "audit",
        "--full",
        "--only",
        "casts,dead-code",
    ]))
    .unwrap();
    assert!(
        text.contains("(note: this section is `unruster casts --class narrow-int"),
        "one row, no cap — and the section still names what it ran:\n{text}"
    );
    // The nine checks that run bare are exact as their own name. A note on
    // every section is what teaches a reader to skip notes.
    assert!(
        !text.contains("`unruster dead-code`"),
        "`dead-code` runs on its own defaults and needs no note:\n{text}"
    );
}

/// And when the section *was* capped, the cap note already carries the command
/// with `--top 0` on the end — so the two must not both fire.
#[test]
fn a_capped_section_names_its_command_once() {
    let dir = scratch("audit-rerun-capped");
    let body: String = (0..8)
        .map(|i| format!("pub fn narrow{i}(n: i64) -> i32 {{ n as i32 }}\n"))
        .collect();
    std::fs::write(dir.join("src/lib.rs"), body).unwrap();
    let root = dir.to_str().unwrap();

    let text = String::from_utf8(ur_stdout(&[
        "--root",
        root,
        "--all-stdout",
        "audit",
        "--only",
        "casts",
    ]))
    .unwrap();
    assert!(
        text.contains("showing 5 of 8 row(s)") && text.contains("--top 0`"),
        "the cap note carries the command:\n{text}"
    );
    assert!(
        !text.contains("(note: this section is"),
        "and the uncapped note must not repeat it:\n{text}"
    );
}

/// The standalone half of the same gap. `config-drift` has said "(audit gates
/// at 0.12)" all along; `arith-drift` said `min_score=0.50` and nothing else,
/// while `audit` ran it at 0.60.
#[test]
fn a_ranked_command_discloses_the_gate_audit_holds_it_to() {
    let dir = scratch("arith-threshold-note");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn f(a: u64, b: u64, c: u64) -> u64 {\n\
         let x = a.checked_mul(b).unwrap_or(0);\n\
         let y = b.checked_mul(c).unwrap_or(0);\n\
         x + y * c\n\
         }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let text =
        String::from_utf8(ur_stdout(&["--root", root, "--all-stdout", "arith-drift"])).unwrap();
    assert!(
        text.contains("(audit gates at 0.60)"),
        "the bare command runs at 0.50 and must say what audit holds it to:\n{text}"
    );
    // Inside `audit` the two agree, so the note stays off its own sections.
    let inside = String::from_utf8(ur_stdout(&[
        "--root",
        root,
        "--all-stdout",
        "audit",
        "--full",
        "--only",
        "arith-drift",
    ]))
    .unwrap();
    assert!(
        !inside.contains("audit gates at"),
        "audit does not need telling what audit gates at:\n{inside}"
    );
}

/// `casts`' divergence is the one that is invisible in its own footer: the
/// class breakdown names what was *found*, not what was *asked for*, so a clean
/// audit section next to a 46-row standalone list reads as a contradiction.
#[test]
fn bare_casts_says_which_classes_audit_actually_reports() {
    let dir = scratch("casts-class-note");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn widen(n: i32) -> i64 { n as i64 }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let bare = String::from_utf8(ur_stdout(&["--root", root, "--all-stdout", "casts"])).unwrap();
    assert!(
        bare.contains("every class (audit reports the data-loss ones — `casts --class narrow-int"),
        "the bare command reports every class and must say so:\n{bare}"
    );
    let filtered = String::from_utf8(ur_stdout(&[
        "--root",
        root,
        "--all-stdout",
        "casts",
        "--class",
        "narrow-int",
    ]))
    .unwrap();
    assert!(
        !filtered.contains("every class"),
        "a reader who passed --class already knows:\n{filtered}"
    );
    // The empty breakdown used to render as `(0 cast(s); ; hide_widen=…)`.
    assert!(
        !filtered.contains("; ;"),
        "no empty column where a breakdown would go:\n{filtered}"
    );
}

// ─── routing: naming the better command at the point of need ───────────────
//
// Zero pull-through on all five 0.1.82 additions across 5,997 lines of one
// session — `at`, `module-uses`, `metrics --by`, `tests --mentions`,
// `show <Variant>`, none used once. Meanwhile: 14 `sed -n 'N,Mp'` range reads,
// 7 `grep -n` against `src/`, and one grep that was `module-uses`' exact idiom
// down to the `grep -v` excluding the defining file. They are all in `--help`,
// which was read at line 20. Nothing pointed at them when the question arose.

/// Each note fires only in its intended condition — a note on every invocation
/// is noise of its own.
#[test]
fn navigation_notes_fire_only_where_the_question_arises() {
    let dir = scratch("routes");
    // `shared` is called from four other modules and from nowhere in its own;
    // `local` is called once, from its own module.
    let mut src = String::from(
        "pub mod core {\n  \
           pub fn shared() -> u8 { 1 }\n  \
           pub fn local() -> u8 { 2 }\n  \
           pub fn user() -> u8 { local() }\n\
         }\n",
    );
    for m in ["a", "b", "c", "d"] {
        src.push_str(&format!(
            "pub mod {m} {{ pub fn f() -> u8 {{ crate::core::shared() }} }}\n"
        ));
    }
    std::fs::write(dir.join("src/lib.rs"), &src).unwrap();
    let root = dir.to_str().unwrap();
    let run = |args: &[&str]| -> String {
        let mut full = vec!["--root", root, "--all-stdout"];
        full.extend(args);
        let out = ur().args(&full).output().unwrap();
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    };

    // callers → module-uses, only when the fn is its module's outward surface.
    assert!(
        run(&["callers", "shared"]).contains("module-uses core"),
        "a fn called only from four other modules is a boundary question"
    );
    assert!(
        !run(&["callers", "local"]).contains("module-uses"),
        "a helper with one in-module caller is not"
    );

    // outline → at, only for a file long enough to be navigated.
    assert!(
        !run(&["outline", "src/lib.rs"]).contains("reverse lookup"),
        "a nine-item file is read whole, not navigated"
    );

    // metrics → --by, only once the per-fn ranking is long.
    assert!(
        !run(&["metrics"]).contains("--by file"),
        "a nine-fn ranking does not need grouping"
    );

    // dead-code → tests --mentions, only when there is something to delete.
    assert!(
        run(&["dead-code"]).contains("tests --mentions"),
        "the moment before a deletion is when the blast radius matters"
    );
    assert!(
        !run(&["dead-code", "--vis", "priv"]).contains("tests --mentions"),
        "no rows, nothing to warn about"
    );
}

/// The two size-gated routes, on inputs big enough to trip them.
#[test]
fn the_size_gated_navigation_notes_fire_when_the_list_is_long() {
    let dir = scratch("routes-big");
    let mut src = String::new();
    for i in 0..25 {
        src.push_str(&format!("pub fn f{i}() -> u8 {{ {i} }}\n"));
    }
    std::fs::write(dir.join("src/lib.rs"), &src).unwrap();
    let root = dir.to_str().unwrap();
    let run = |args: &[&str]| -> String {
        let mut full = vec!["--root", root, "--all-stdout"];
        full.extend(args);
        String::from_utf8_lossy(&ur().args(&full).output().unwrap().stdout).into_owned()
    };
    // Advice, so stderr — the one channel a pipe over the rows does not eat.
    let outline = ur()
        .args(["--root", root, "outline", "src/lib.rs"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&outline.stderr).contains("reverse lookup"),
        "a 25-item file is one a reader navigates"
    );
    assert!(!String::from_utf8_lossy(&outline.stdout).contains("reverse lookup"));
    let m = run(&["metrics"]);
    assert!(
        m.contains("--by file"),
        "25 ranked fns is where `--by` helps:\n{m}"
    );
    // …and asking for the grouped view is not then told it exists.
    assert!(
        !run(&["metrics", "--by", "file"]).contains("--by file` or"),
        "a caller who already grouped is not nagged"
    );
}

/// `audit --findings-only` is sold as a digest of what gates. A row cap that
/// can hide a gating row breaks that silently — and every session's first
/// `audit` was piped to `head` and cut, one of them costing three recovery
/// commands.
#[test]
fn the_audit_row_cap_never_hides_a_gating_row() {
    let dir = scratch("audit-digest");
    // Six `let _ = remove_file(..)` sites: an external mutation dropped on the
    // floor, which is the top of `error-swallows`' gating tier.
    let mut src = String::new();
    for i in 0..6 {
        src.push_str(&format!(
            "pub fn gone{i}(p: &std::path::Path) {{ let _ = std::fs::remove_file(p); }}\n"
        ));
    }
    // …and some advisory noise for the cap to actually bite on.
    for i in 0..6 {
        src.push_str(&format!(
            "pub fn quiet{i}(s: &str) -> u8 {{ s.parse::<u8>().unwrap_or_default() }}\n"
        ));
    }
    std::fs::write(dir.join("src/lib.rs"), &src).unwrap();
    let root = dir.to_str().unwrap();

    let out = ur()
        .args([
            "--root",
            root,
            "--all-stdout",
            "audit",
            "--findings-only",
            "--only",
            "error-swallows",
            "--top",
            "2",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    // The marked rows in the section — the digest repeats them above.
    let gating = text
        .lines()
        .filter(|l| l.starts_with("!\t"))
        .filter(|l| {
            l.split('\t')
                .nth(2)
                .and_then(|s| s.parse::<f64>().ok())
                .is_some_and(|s| s >= 0.55)
        })
        .count();
    assert_eq!(gating, 6, "every gating row survives `--top 2`:\n{text}");
    assert!(
        text.contains("the cap never hides one"),
        "and the note says the cap did not apply to them:\n{text}"
    );
    // The pointer names the check, not the battery — and names it as `audit`
    // runs it: this section hides the infallible and already-logged families,
    // so the bare command would offer a longer list than the one it is the
    // tail of. `every_check_listed_by_audit_names_a_command_that_runs` holds
    // the general property; this pins the one section whose cap is under test.
    assert!(
        text.contains(
            "`unruster error-swallows --hide-infallible --hide-logged --top 0` for the rest"
        ),
        "the pointer names the check with the arguments audit ran it under:\n{text}"
    );
}

/// The shape of the report, said before the report. Same mechanism that fixed
/// `show`: a note placed after the body is cut by the very pipe it warns about.
#[test]
fn audit_says_how_it_is_bounded_before_the_first_section() {
    let out = ur()
        .args([
            "--root",
            FIXTURE,
            "--all-stdout",
            "audit",
            "--findings-only",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    // The gating digest is line one; the first *section* is the first
    // `## [severity]` header, and the note has to come before that.
    let first_section = text
        .lines()
        .position(|l| l.starts_with("## ["))
        .unwrap_or(usize::MAX);
    let budget_note = text
        .lines()
        .position(|l| l.contains("gating rows lead under"))
        .unwrap_or_else(|| panic!("no budget note:\n{text}"));
    assert!(
        budget_note < first_section,
        "the note must survive `head`:\n{text}"
    );
    assert!(
        text.starts_with("## gating"),
        "the digest stays line one:\n{text}"
    );
}

/// The single largest time sink in one 6,000-line session: 95 sites → JSON
/// dump → grouping script → hand-built rationale taxonomy → patch script, a
/// pipeline written four separate times because `--suggest-waivers` output
/// carried no location.
#[test]
fn waivers_apply_writes_a_batch_of_verified_judgments() {
    let dir = scratch("waivers-apply");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn a(v: &Vec<u8>) -> u8 {\n    u8::try_from(v.len()).unwrap()\n}\n\
         pub fn b(s: &str) -> u8 {\n    s.parse::<u8>().unwrap()\n}\n",
    )
    .unwrap();
    let batch = dir.join("batch.tsv");
    std::fs::write(
        &batch,
        "file\tline\tcheck\tkey\tscope\treason\n\
         src/lib.rs\t2\tpanics\t.unwrap\tsite\tin-process length, cannot fail\n\
         src/lib.rs\t4\tpanics\t.unwrap\titem\tthe caller validated s already\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let run = |args: &[&str]| -> (String, Option<i32>) {
        let mut full = vec!["--root", root, "--all-stdout", "waivers"];
        full.extend(args);
        let out = ur().args(&full).current_dir(&dir).output().unwrap();
        (
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
            out.status.code(),
        )
    };

    // Dry run by default: it previews and changes nothing.
    let before = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
    let (text, code) = run(&["--apply", "batch.tsv", "--today", TODAY]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("dry run"), "{text}");
    assert!(text.contains("2 waiver(s) would be applied"), "{text}");
    assert_eq!(
        std::fs::read_to_string(dir.join("src/lib.rs")).unwrap(),
        before,
        "a dry run wrote to source"
    );

    // …and `--write` does exactly what it previewed.
    let (text, code) = run(&["--apply", "batch.tsv", "--write", "--today", TODAY]);
    assert_eq!(code, Some(0), "{text}");
    let after = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
    assert!(
        after.contains(
            "u8::try_from(v.len()).unwrap() // unruster: ok(panics/.unwrap) 2026-08-06 — \
             in-process length, cannot fail"
        ),
        "site scope trails its own line:\n{after}"
    );
    assert!(
        after.contains(
            "// unruster: ok(panics/.unwrap) 2026-08-06 — the caller validated s already\n\
             pub fn b"
        ),
        "item scope sits above the declaration:\n{after}"
    );

    // The ledger now holds them, dated.
    let (ledger, _) = run(&["--today", TODAY]);
    assert!(
        ledger.contains("0 undated"),
        "both carry today's date:\n{ledger}"
    );
    assert!(ledger.contains("2 of 2 waiver(s) shown"), "{ledger}");
}

/// It writes to a user's source, so it refuses rather than guesses. Every one
/// of these is a placement the tool could have invented and must not.
#[test]
fn waivers_apply_refuses_every_row_it_cannot_place() {
    let dir = scratch("waivers-apply-refuse");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn a(v: &Vec<u8>) -> u8 {\n    u8::try_from(v.len()).unwrap()\n}\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let try_row = |row: &str| -> String {
        let batch = dir.join("bad.tsv");
        std::fs::write(&batch, row).unwrap();
        let out = ur()
            .args([
                "--root",
                root,
                "--all-stdout",
                "waivers",
                "--apply",
                "bad.tsv",
                "--today",
                TODAY,
            ])
            .current_dir(&dir)
            .output()
            .unwrap();
        assert_ne!(out.status.code(), Some(0), "a refused row must not exit 0");
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    };
    assert!(
        try_row("src/lib.rs\t2\tpanics\t.unwrap\titem\tnope\n").contains("no item is declared"),
        "item scope above a statement is not item scope"
    );
    assert!(
        try_row("src/lib.rs\t2\tpanics\t.unwrap\t\tnope\n").contains("scope must be"),
        "there is no default scope"
    );
    assert!(
        try_row("src/lib.rs\t2\tpanics\t.unwrap\tsite\t\n").contains("empty reason"),
        "a waiver without a reason is a silenced finding"
    );
    assert!(
        try_row("src/lib.rs\t2\tno-such-check\t.unwrap\tsite\tnope\n")
            .contains("is not a check this tool has"),
        "a check name that waives nothing must not be written"
    );
    assert!(
        try_row("src/lib.rs\t99\tpanics\t.unwrap\tsite\tnope\n").contains("past the end"),
        "a line that does not exist"
    );
    // Nothing was written by any of them.
    assert!(
        !std::fs::read_to_string(dir.join("src/lib.rs"))
            .unwrap()
            .contains("unruster:"),
        "a refused batch still wrote to source"
    );
}

/// `--suggest-waivers --json` carries the location and the key as fields, so
/// the batch file is a `jq` away rather than a script.
#[test]
fn suggest_waivers_json_carries_what_apply_needs() {
    let dir = scratch("suggest-json");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn b(s: &str) -> u8 {\n    s.parse::<u8>().unwrap()\n}\n",
    )
    .unwrap();
    let text = String::from_utf8(ur_stdout(&[
        "--root",
        dir.to_str().unwrap(),
        "--json",
        "--suggest-waivers",
        "panics",
    ]))
    .unwrap();
    assert!(text.contains("\"waiver_check\": \"panics\""), "{text}");
    assert!(text.contains("\"waiver_key\": \".unwrap\""), "{text}");
    assert!(text.contains("\"line\": 2"), "beside the location:\n{text}");
}

/// "Under a `tests/` directory" is a claim about the tree you asked about, not
/// about the path that leads to it.
///
/// The rule walked the whole path, so `--root a/tests/fixtures/sample`
/// classified every file under it as test code and the run died with "no .rs
/// files found" — the tool refusing to answer a question whose subject the
/// caller had named explicitly. It is why this repo's own fixtures could not
/// live under `tests/` until now.
#[test]
fn the_test_dir_rule_is_relative_to_the_scan_root() {
    let dir = scratch("scope-relative");
    std::fs::create_dir_all(dir.join("tests/fixtures/demo/src")).unwrap();
    std::fs::write(
        dir.join("tests/fixtures/demo/Cargo.toml"),
        "[package]\nname = \"demo-fixture\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("tests/fixtures/demo/src/lib.rs"),
        "pub fn only_item() -> u8 { 7 }\n",
    )
    .unwrap();
    std::fs::write(dir.join("src/lib.rs"), "pub fn shipped() -> u8 { 1 }\n").unwrap();

    // Rooted at the fixture: its own `src/` is production, because nothing
    // below that root is under a `tests/` directory.
    let inner = dir.join("tests/fixtures/demo");
    let text =
        String::from_utf8(ur_stdout(&["--root", inner.to_str().unwrap(), "inventory"])).unwrap();
    assert!(
        text.contains("only_item"),
        "an explicitly named root must be scanned:\n{text}"
    );

    // Rooted above it: the same files are test code again, and the production
    // scan sees only the crate's own source.
    let text =
        String::from_utf8(ur_stdout(&["--root", dir.to_str().unwrap(), "inventory"])).unwrap();
    assert!(text.contains("shipped"), "{text}");
    assert!(
        !text.contains("only_item"),
        "a `tests/` directory below the root is still test code:\n{text}"
    );
}

/// The whole point of the move: the battery on its own repo reports only real
/// findings. Every gating row used to come from the deliberately-defective
/// fixtures, so `unruster audit` on this checkout exited 1 forever and the
/// advertised `until unruster audit; do fix; done` loop could never close here.
/// Every command `audit --list-checks` offers must be a command.
///
/// The cap note under a truncated section used to build its "for the rest" hint
/// out of the section's *check name*, which is a fingerprint identity and not a
/// command line. `unruster metrics-params --top 0` was printed on every audit
/// of a tree with more than five wide-signature fns, and answers `unrecognized
/// subcommand`. This runs all twenty-one against the fixture and fails on a
/// usage error, so a section whose thresholds move without its hint moving is
/// caught here rather than by whoever pastes it.
///
/// Row equality with the audit section is deliberately *not* asserted: the two
/// runs differ in row budget and in nothing else that matters, and pinning the
/// counts would make this test a copy of the battery's output. What it asserts
/// is the property the hint claims — that it parses and runs.
#[test]
fn every_check_listed_by_audit_names_a_command_that_runs() {
    let listed = ur().args(["audit", "--list-checks"]).output().unwrap();
    assert_eq!(listed.status.code(), Some(0), "--list-checks must succeed");
    let rows = rows_of(&listed.stdout);
    assert!(
        rows.len() >= 20,
        "expected the whole battery, got {} row(s)",
        rows.len()
    );
    for row in &rows {
        let (check, cmd) = row.split_once('\t').expect("check\tcommand");
        let args: Vec<&str> = cmd.split_whitespace().collect();
        assert_eq!(args.first(), Some(&"unruster"), "{check}: {cmd}");
        let out = ur()
            .args(&args[1..])
            .args(["--root", FIXTURE, "--summary"])
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !err.contains("unrecognized subcommand")
                && !err.contains("unexpected argument")
                && !err.contains("invalid value"),
            "`{cmd}` (for section `{check}`) is not a usable command:\n{err}"
        );
        assert!(
            out.status.code() != Some(2),
            "`{cmd}` (for section `{check}`) exited with a usage error:\n{err}"
        );
    }
}

#[test]
fn the_battery_on_this_repo_gates_on_nothing() {
    let out = ur().args(["audit", "--findings-only"]).output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        out.status.code(),
        Some(0),
        "unruster must be clean by its own gating tier:\n{text}"
    );
}

/// `--remove` holds back the waivers whose finding still exists below audit's
/// gating tier, and its advice was "remove it by hand". That is the one thing
/// this command is for.
///
/// Found by clearing this repo's own ledger to re-validate every judgment from
/// scratch: eleven of twenty-nine were unreachable by any flag combination. A
/// safety rail nobody can lower is a rail that gets stepped around, and
/// stepping around it means hand-editing source the tool could edit correctly.
#[test]
fn remove_can_be_told_to_take_the_below_audit_waivers_too() {
    let dir = scratch("remove-below-audit");
    // A `widen-int` cast: a real row, and one `audit` never gates on.
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn widen(a: u8) -> u64 {\n    \
         a as u64 // unruster: ok(casts/widen-int) 2026-01-01 — lossless by construction\n\
         }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let run = |args: &[&str]| -> String {
        let mut full = vec!["--root", root, "--all-stdout", "waivers"];
        full.extend(args);
        let out = ur().args(&full).output().unwrap();
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    };

    // Held back by default, and the note names the flag rather than sending the
    // reader off to do it by hand.
    let text = run(&["--remove", "--today", TODAY]);
    assert!(text.contains("0 waiver(s) would be removed"), "{text}");
    assert!(
        text.contains("`--include-below-audit` removes these too"),
        "the guard must name the way past it:\n{text}"
    );

    // With the opt-in, taken — and still a dry run until `--write`.
    let text = run(&["--remove", "--include-below-audit", "--today", TODAY]);
    assert!(text.contains("1 waiver(s) would be removed"), "{text}");
    assert!(
        std::fs::read_to_string(dir.join("src/lib.rs"))
            .unwrap()
            .contains("unruster: ok"),
        "the opt-in must not also imply --write"
    );

    run(&[
        "--remove",
        "--include-below-audit",
        "--write",
        "--today",
        TODAY,
    ]);
    let after = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
    assert!(
        !after.contains("unruster: ok"),
        "the waiver survived:\n{after}"
    );
    assert!(
        after.contains("a as u64"),
        "the code must survive:\n{after}"
    );
}

/// FIELD_REPORTS 2026-12-07 #39: a waiver added for a field report's false
/// positive outlives the fix — the row it waived now scores below the gate —
/// and was held back as "the reason still holds", so nothing told the
/// repository to take it out. A reason that cites a field report stops
/// holding once nothing at the gate is left under it.
#[test]
fn orphaned_lists_and_remove_takes_a_waiver_whose_field_report_is_fixed() {
    let dir = scratch("outlived-field-report");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn widen(a: u8) -> u64 {\n    \
         a as u64 // unruster: ok(casts/widen-int) 2026-01-01 — unruster FIELD_REPORTS 2026-01-01 #7\n\
         }\n\
         pub fn keep(a: u8) -> u64 {\n    \
         a as u64 // unruster: ok(casts/widen-int) 2026-01-01 — lossless by construction\n\
         }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let run = |args: &[&str]| -> String {
        let mut full = vec!["--root", root, "--all-stdout", "waivers"];
        full.extend(args);
        let out = ur().args(&full).output().unwrap();
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    };

    // Listed without `--include-below-audit`; its neighbour, whose reason is a
    // judgment about the code, is still held back.
    let text = run(&["--orphaned", "--today", TODAY]);
    assert!(
        text.contains("src/lib.rs:2"),
        "the outlived waiver must be listed:\n{text}"
    );
    assert!(
        !text.contains("src/lib.rs:5"),
        "the held waiver must not be listed:\n{text}"
    );
    assert!(text.contains("1 waiver(s) cite a field report"), "{text}");

    // `--remove` takes the outlived one and only it.
    let text = run(&["--orphaned", "--remove", "--write", "--today", TODAY]);
    assert!(text.contains("1 waiver(s)"), "{text}");
    let after = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
    assert!(
        !after.contains("FIELD_REPORTS"),
        "the outlived waiver survived:\n{after}"
    );
    assert!(
        after.contains("lossless by construction"),
        "the held waiver was removed:\n{after}"
    );

    // audit's digest no longer counts it among the below-threshold ones.
    let out = ur().args(["--root", root, "audit"]).output().unwrap();
    let audit = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        audit.contains("1 suppressing only below audit's thresholds"),
        "{audit}"
    );
}

/// FIELD_REPORTS 2026-12-07 #43: a waiver whose finding is gone was called
/// "mis-keyed" because another waiver's finding sat on its lines — one that
/// waiver already matches by its exact key. It is plain dead, and `--remove`
/// takes it.
#[test]
fn a_finding_another_waiver_claims_does_not_make_a_dead_waiver_mis_keyed() {
    let dir = scratch("claimed-near-key");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn tidy(p: &str) {\n    \
         // unruster: ok(error-swallows/let-_) 2026-01-01 — best-effort cleanup\n    \
         // unruster: ok(error-swallows/.ok) 2026-01-01 — an old key, its finding gone\n    \
         let _ = std::fs::remove_file(p);\n\
         }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let out = ur()
        .args([
            "--root",
            root,
            "--all-stdout",
            "waivers",
            "--orphaned",
            "--remove",
            "--write",
            "--today",
            TODAY,
        ])
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!text.contains("key matches nothing"), "{text}");
    let after = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
    assert!(
        !after.contains("error-swallows/.ok"),
        "the dead waiver survived:\n{after}"
    );
    assert!(
        after.contains("error-swallows/let-_"),
        "the live waiver was removed:\n{after}"
    );
}

// ── field findings, September 2026: the gate is the first thing on screen ──

/// One gating row in a 353-line digest cost eight reruns to locate. The rows
/// that gate now lead the report, are marked in their sections, and the
/// closing line names the checks holding the gate with one site each.
#[test]
fn audit_leads_with_the_gating_rows_and_names_them_in_the_summary() {
    let out = ur().args(["--root", WV, "audit"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1), "fixture should gate");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[0].starts_with("## gating — ") && lines[0].contains("hold the exit code open"),
        "the digest must be the first line:\n{text}"
    );
    // Each digest row leads with its check name; the same rows are marked `!`
    // in their own sections below, so `grep '^!'` finds them there.
    let digest_rows: Vec<&str> = lines
        .iter()
        .skip(1)
        .take_while(|l| !l.is_empty())
        .filter(|l| !l.starts_with("  ") && !l.starts_with('('))
        .copied()
        .collect();
    assert!(!digest_rows.is_empty(), "no digest rows:\n{text}");
    assert!(
        digest_rows.iter().all(|r| r.starts_with("dead-code\t")
            || r.starts_with("enum-coverage\t")
            || r.starts_with("error-swallows\t")),
        "digest rows must lead with their check:\n{text}"
    );
    let marked = lines.iter().filter(|l| l.starts_with("!\t")).count();
    assert_eq!(
        marked,
        digest_rows.len(),
        "every digest row is marked in its section:\n{text}"
    );
    // A waiver line rides under each digest row, without `--suggest-waivers`.
    assert!(
        lines[1..]
            .iter()
            .take(6)
            .any(|l| l.contains("// unruster: ok(")),
        "the digest should carry the waiver spelling:\n{text}"
    );
    // The summary names the holders and one site each.
    let err = String::from_utf8_lossy(&out.stdout).to_string();
    let summary = err
        .lines()
        .find(|l| l.starts_with("(audit:"))
        .expect("summary");
    assert!(
        summary.contains("exit 1: ") && summary.contains("dead-code ×") && summary.contains(".rs:"),
        "the summary must name the gate:\n{summary}"
    );
    // And a tree that gates on nothing says so in one line, first.
    let clean = ur_stdout(&["audit"]);
    assert!(
        String::from_utf8_lossy(&clean).starts_with("## gating — no rows hold the exit code open"),
        "a clean tree should open with the empty digest"
    );
}

/// The default digest caps advisory rows and drops clean sections; `--full`
/// is the old long form. Gating rows are never capped either way.
#[test]
fn audit_default_is_short_and_full_is_the_long_form() {
    let lean = ur_stdout_allow_findings(&["--root", FIXTURE, "audit"]);
    let full = ur_stdout_allow_findings(&["--root", FIXTURE, "audit", "--full"]);
    assert!(
        lean.len() < full.len(),
        "the default should be the shorter report"
    );
    let lean = String::from_utf8_lossy(&lean).to_string();
    assert!(
        lean.contains("showing 5 of"),
        "advisory sections cap at five by default and say so:\n{lean}"
    );
    // The digest counts every gating row, capped section or not.
    let n: usize = lean
        .lines()
        .next()
        .and_then(|l| l.strip_prefix("## gating — "))
        .and_then(|l| l.split(' ').next())
        .and_then(|n| n.parse().ok())
        .expect("digest count");
    let marked = lean.lines().filter(|l| l.starts_with("!\t")).count();
    assert_eq!(
        n, marked,
        "every gating row survives the default caps:\n{lean}"
    );
}

/// The digest's first line carries the verdict, the changed split, and the
/// `$?` caveat — because line 1 is what a truncating reader gets.
///
/// From a session that opened with `unruster audit 2>&1 | head -3; echo
/// "EXIT=$?"` and read `EXIT=0` off a run whose own line 1 said three rows held
/// the exit code open. The same session then wrote eight `grep -c` counts of a
/// number the closing line already reports, and ran a second full battery in
/// one call to list what the first had counted.
#[test]
fn the_gating_digest_states_the_verdict_on_its_first_line() {
    let dir = scratch("digest-verdict");
    let kept = "pub fn kept() -> u8 { 1 }\n";
    std::fs::write(dir.join("src/lib.rs"), kept).unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@t",
        "-c",
        "user.name=t",
        "commit",
        "-qm",
        "init",
    ]);
    // One gating row that predates the edit...
    std::fs::write(
        dir.join("src/lib.rs"),
        format!("pub fn old_dead() -> u8 {{ 2 }}\n{kept}"),
    )
    .unwrap();
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@t",
        "-c",
        "user.name=t",
        "commit",
        "-qm",
        "two",
    ]);
    // ...and one the edit introduces.
    std::fs::write(
        dir.join("src/lib.rs"),
        format!("pub fn old_dead() -> u8 {{ 2 }}\npub fn new_dead() -> u8 {{ 3 }}\n{kept}"),
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let line1 = |args: &[&str]| -> String {
        let out = ur().args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .unwrap_or_default()
            .to_string()
    };

    // Plain: the verdict, and the caveat that makes `EXIT=$?` after a pipe a lie.
    let plain = line1(&["--root", root, "audit"]);
    assert!(plain.starts_with("## gating —"), "{plain}");
    assert!(
        plain.contains("exit 1"),
        "line 1 must name the exit code:\n{plain}"
    );
    assert!(
        plain.contains("after a pipe `$?` is the pipe's"),
        "line 1 must warn that a pipe replaces the status:\n{plain}"
    );

    // Scoped: the changed/pre-existing split, which a `grep -c` was reinventing.
    let scoped = line1(&["--root", root, "--changed-since", "HEAD", "audit"]);
    assert!(
        // Three dead fns: `new_dead` sits in a changed line, `old_dead` and
        // `kept` predate the edit in the same changed file.
        scoped.contains("1 in changed lines and 2 pre-existing in a changed file"),
        "line 1 must carry the split:\n{scoped}"
    );

    // A clean tree says so on line 1 too, so `head -1` is a whole verdict either way.
    let clean = ur().args(["--root", FIXTURE, "audit"]).output().unwrap();
    let clean1 = String::from_utf8_lossy(&clean.stdout)
        .lines()
        .next()
        .unwrap_or_default()
        .to_string();
    if clean1.contains("no rows hold") {
        assert!(clean1.contains("exit 0"), "{clean1}");
    }

    // `--fail-on-new` decides the code after the digest prints, so the digest
    // must not claim one — a wrong verdict on line 1 is worse than none.
    let deferred = line1(&[
        "--root",
        root,
        "--changed-since",
        "HEAD",
        "audit",
        "--fail-on-new",
    ]);
    assert!(
        deferred.contains("--fail-on-new") && !deferred.contains("exit 1"),
        "under --fail-on-new the digest must defer, not guess:\n{deferred}"
    );
}

/// `metrics --since <ref>` answers "is it worse than it was" in one run.
///
/// The question a ranked metric is read for, and the one the tool had no answer
/// to: one session built the baseline by hand seven times with `git archive` /
/// `git show` into a scratch directory. The threshold case is the point — a fn
/// cut from above the bar to below it must stay on the page, or "did it
/// improve" comes back as an empty table, which reads the same as "it never
/// tripped the threshold at all".
#[test]
fn metrics_since_carries_the_previous_value_and_keeps_the_fn_that_improved() {
    let dir = scratch("metrics-since");
    let branchy = |n: usize| {
        let mut b = String::from("pub fn hot(x: u8) -> u8 {\n    let mut t = 0;\n");
        for i in 0..n {
            b.push_str(&format!("    if x == {i} {{ t += {i}; }}\n"));
        }
        b.push_str("    t\n}\n");
        b
    };
    let steady = "pub fn steady(x: u8) -> u8 { if x > 1 { 1 } else { 0 } }\n";
    std::fs::write(
        dir.join("src/lib.rs"),
        format!("mod other;\n{}{steady}", branchy(24)),
    )
    .unwrap();
    // A second file the edit never touches, so `--changed-since` has something
    // to hold out of frame.
    std::fs::write(dir.join("src/other.rs"), branchy(30).replace("hot", "cold")).unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@t",
        "-c",
        "user.name=t",
        "commit",
        "-qm",
        "init",
    ]);
    // Cut it to well under the threshold — the improvement under test.
    std::fs::write(
        dir.join("src/lib.rs"),
        format!("mod other;\n{}{steady}", branchy(2)),
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let out = ur()
        .args([
            "--root",
            root,
            "metrics",
            "--since",
            "HEAD",
            "--sort",
            "cyclo",
            "--threshold",
            "20",
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rows = rows_of(&out.stdout);
    let hot = rows
        .iter()
        .find(|l| l.contains("\thot\t"))
        .unwrap_or_else(|| panic!("the improved fn must stay on the page:\n{rows:?}"));
    assert!(
        hot.ends_with("\twas:25"),
        "the row must carry its previous value:\n{hot}"
    );
    assert!(hot.contains("cyclo:3\t"), "and its current one:\n{hot}");
    // `steady` trips the threshold at neither end, so the flag does not turn
    // the ranking into a whole-tree dump.
    assert!(!rows.iter().any(|l| l.contains("\tsteady\t")), "{rows:?}");

    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        // `hot` improved; `cold`, in the file the edit never touched, is
        // unchanged and still over the bar.
        err.contains("vs HEAD: 0 worse, 1 better, 1 unchanged, 0 new, 0 gone"),
        "the summary must say which way it moved:\n{err}"
    );

    // Scoped to the edit: the baseline is a whole tree while the rows are
    // filtered to the changed files, so the `gone` set has to be filtered the
    // same way. It counted every fn in every untouched file as gone.
    let scoped = ur_stderr(&[
        "--root",
        root,
        "--changed-since",
        "HEAD",
        "metrics",
        "--since",
        "HEAD",
        "--sort",
        "cyclo",
        "--threshold",
        "20",
    ]);
    assert!(
        scoped.contains("0 gone"),
        "a baseline fn in an unchanged file is out of frame, not gone:\n{scoped}"
    );

    // Without the flag, the same query keeps exactly the shape it always had.
    let plain = ur_stdout(&[
        "--root",
        root,
        "metrics",
        "--sort",
        "cyclo",
        "--threshold",
        "20",
    ]);
    let plain_rows = rows_of(&plain);
    assert!(
        !plain_rows.iter().any(|l| l.contains("\thot\t")),
        "no baseline, no reason to keep a row under the bar:\n{plain_rows:?}"
    );
    assert!(
        plain_rows.iter().all(|l| !l.contains("was:")),
        "the `was` cell appears only under --since:\n{plain_rows:?}"
    );
}

/// `-r <file>` names items as a directory scan would. Relative to itself a file
/// has no path, so `metrics -r core/src/model/solver/layout.rs` named
/// `ParameterLayout::build` while `audit` from the same directory named
/// `core::model::solver::layout::ParameterLayout::build`.
#[test]
fn a_single_file_root_names_items_as_a_directory_scan_would() {
    let ws = scratch("single-file-root");
    let krate = ws.join("core");
    std::fs::create_dir_all(krate.join("src/model")).unwrap();
    std::fs::write(krate.join("Cargo.toml"), "[package]\nname = \"core\"\n").unwrap();
    let body = "pub struct Layout;\nimpl Layout {\n    pub fn build(&self) -> u8 { 1 }\n}\n";
    std::fs::write(krate.join("src/model/layout.rs"), body).unwrap();
    let names = |cwd: &std::path::Path, root: &str| -> Vec<String> {
        let out = ur()
            .current_dir(cwd)
            .args(["--root", root, "metrics"])
            .output()
            .unwrap();
        rows_of(&out.stdout)
            .iter()
            .filter(|r| r.starts_with("fn\t"))
            .map(|r| r.split('\t').nth(5).unwrap().to_string())
            .collect()
    };
    // Inside the working directory: exactly what `-r .` from there says.
    assert_eq!(names(&ws, "core/src/model/layout.rs"), names(&ws, "."));
    assert_eq!(names(&ws, "."), ["core::model::layout::Layout::build"]);
    // Outside it, but in a crate: what `-r <crate>` says.
    let elsewhere = scratch("single-file-root-elsewhere");
    let file = krate.join("src/model/layout.rs");
    assert_eq!(
        names(&elsewhere, file.to_str().unwrap()),
        names(&elsewhere, krate.to_str().unwrap())
    );
    assert_eq!(
        names(&elsewhere, file.to_str().unwrap()),
        ["model::layout::Layout::build"]
    );

    // In neither — a `git show` copy in a scratch directory: no module to
    // recover, and a line pointing at the comparison that needs no copy.
    let copy = scratch("single-file-root-copy").join("layout_head.rs");
    std::fs::write(&copy, body).unwrap();
    let out = ur()
        .current_dir(&elsewhere)
        .args(["--root", copy.to_str().unwrap(), "metrics"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("sits outside the working directory and any crate"),
        "{err}"
    );
    assert!(err.contains("metrics --since <ref>"), "{err}");
    let inside = ur()
        .current_dir(&ws)
        .args(["--root", "core/src/model/layout.rs", "metrics"])
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&inside.stderr).contains("outside the working directory"));
}

/// A tiered `[high]` section says how many of its rows reach the gate. The tag
/// is the check's tier, and `[high] near-clones` listing one pair at 0.74
/// under a 0.75 gate read as a high-severity finding; only a `!` against an
/// empty first column told the two apart.
#[test]
fn a_tiered_section_says_which_of_its_rows_reach_the_gate() {
    let dir = scratch("audit-tier-note");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn gone(p: &std::path::Path) { let _ = std::fs::remove_file(p); }\n\
         pub fn num(s: &str) -> u8 { s.parse::<u8>().unwrap_or_default() }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let mixed = String::from_utf8_lossy(
        &ur()
            .args(["--root", root, "audit", "--only", "error-swallows"])
            .output()
            .unwrap()
            .stdout,
    )
    .into_owned();
    assert!(
        mixed.contains("1 of 2 row(s) reach this check's gate (score >= 0.55), marked `!`"),
        "{mixed}"
    );

    // Nothing gating: the section says its tag is not its rows'.
    let none = ur_stdout(&["--root", FIXTURE, "audit", "--only", "near-clones"]);
    let none = String::from_utf8_lossy(&none);
    assert!(
        none.contains("none of these 1 row(s) reach this check's gate (score >= 0.75)"),
        "{none}"
    );

    // `--strict` gates every row, so tag and rows agree and nothing is said.
    let strict = ur()
        .args([
            "--root",
            root,
            "audit",
            "--strict",
            "--only",
            "error-swallows",
        ])
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&strict.stdout).contains("reach this check's gate"));
}

/// `audit --changed-since <ref>` prints each metrics row's value at the ref.
///
/// The question a scoped audit is run to answer is "did my edit do that".
/// Its metrics section said `cyclo:38` and nothing else, and one session built
/// the comparison by hand: `git show HEAD:<file> > scratch.rs`, then
/// `metrics -r scratch.rs`, to learn the fn had been 27.
#[test]
fn a_scoped_audit_says_what_each_metrics_row_was_at_the_ref() {
    let branchy = |name: &str, n: usize| {
        let mut b = format!("pub fn {name}(x: u32) -> u32 {{\n");
        for i in 0..n {
            b.push_str(&format!("    if x == {i} {{ return {i}; }}\n"));
        }
        b.push_str("    0\n}\n");
        b
    };
    let dir = git_fixture(
        "audit-metrics-since",
        &format!("{}{}", branchy("grows", 16), branchy("shrinks", 20)),
    );
    // One fn made worse, one cut under the bar, one new.
    std::fs::write(
        dir.join("src/lib.rs"),
        format!(
            "{}{}{}",
            branchy("grows", 22),
            branchy("shrinks", 5),
            branchy("fresh", 18)
        ),
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let out = ur()
        .args([
            "--root",
            root,
            "audit",
            "--changed-since",
            "HEAD",
            "--only",
            "metrics",
        ])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    let rows = rows_of(&out.stdout);
    let row = |name: &str| {
        rows.iter()
            .find(|l| l.contains(&format!("\t{name}\t")))
            .cloned()
            .unwrap_or_else(|| panic!("no `{name}` row:\n{s}"))
    };
    assert!(row("grows").ends_with("\twas:17"), "{}", row("grows"));
    assert!(row("fresh").ends_with("\twas:new"), "{}", row("fresh"));
    // A fix is not a finding: counted in the summary, never a row.
    assert!(!rows.iter().any(|l| l.contains("\tshrinks\t")), "{s}");
    assert!(
        s.contains("1 worse, 0 better, 0 unchanged, 1 new, 0 gone, 1 now under the threshold"),
        "{s}"
    );
    // …and the command that reproduces the section carries the ref.
    assert!(
        s.contains("metrics --sort cyclo --threshold 15 --since HEAD"),
        "{s}"
    );

    // Unscoped, nothing to compare against: the rows keep their old shape.
    let plain = ur()
        .args(["--root", root, "audit", "--only", "metrics"])
        .output()
        .unwrap();
    assert!(rows_of(&plain.stdout).iter().all(|l| !l.contains("was:")));
}

/// A waiver for a check `--only` did not run has not "suppressed nothing".
#[test]
fn audit_only_does_not_accuse_waivers_for_checks_it_did_not_run() {
    let err = String::from_utf8_lossy(&ur_stdout_allow_findings(&[
        "--root",
        WV,
        "audit",
        "--only",
        "casts",
        "--summary",
    ]))
    .into_owned();
    let summary = err
        .lines()
        .find(|l| l.starts_with("(audit:"))
        .expect("summary");
    assert!(
        summary.contains("waiver(s) for checks not run this pass"),
        "the unasked waivers must be accounted for, not accused:\n{summary}"
    );
    assert!(
        !summary.contains("9 of them suppressing nothing"),
        "waivers for unrun checks were called dead:\n{summary}"
    );
}

/// `ok(metrics)` is the name the audit's own section header teaches.
#[test]
fn a_metrics_waiver_is_honoured_and_not_reported_as_unknown() {
    let dir = scratch("metrics-waiver");
    let mut src = String::from(
        "// unruster: ok(metrics) 2026-09-02 — one problem statement, unpacked immediately\n\
         pub fn wide(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8) -> u8 { a + b + c + d + e + f + g + h }\n",
    );
    src.push_str("pub fn also_wide(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8) -> u8 { a * b * c * d * e * f * g * h }\n");
    std::fs::write(dir.join("src/lib.rs"), src).unwrap();
    let root = dir.to_str().unwrap();
    let out = ur()
        .args([
            "--root",
            root,
            "metrics",
            "--sort",
            "params",
            "--threshold",
            "7",
        ])
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains("also_wide"),
        "the unwaived fn must still list:\n{text}"
    );
    assert!(
        !text.contains("\twide\t") && !text.contains("::wide\t"),
        "the waived fn listed anyway:\n{text}"
    );
    assert!(
        text.contains("1 waived"),
        "the summary must count the waiver:\n{text}"
    );
    assert!(
        !text.contains("does not have"),
        "metrics is a known check now:\n{text}"
    );
}

/// Under `--changed-since`, a gating row in a touched file but outside every
/// changed hunk is pre-existing — it prints, it is counted, and it does **not**
/// hold the exit code open. `--fail-on-new` needs no second flag.
///
/// The default flipped because `--changed-since HEAD` is asked as "did I make
/// it worse", and a finding that was already there is not an answer to it. One
/// session's loop was held open by a dead `pub fn` in a file it had opened for
/// an unrelated reason; the reader's own note was "pre-existing dead code,
/// gating only because I touched the file". `--gate-pre-existing` restores the
/// old verdict, and is asserted here too.
#[test]
fn changed_since_tells_pre_existing_rows_from_the_edit_and_fail_on_new_reuses_the_ref() {
    let dir = scratch("changed-lines");
    // A dead fn that has always been there, plus a line the edit will touch far
    // below it.
    let before = "pub fn old_dead() -> u8 { 1 }\n\n\n\n\n\n\n\n\n\npub const TAIL: u8 = 1;\n";
    std::fs::write(dir.join("src/lib.rs"), before).unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@t",
        "-c",
        "user.name=t",
        "commit",
        "-qm",
        "init",
    ]);
    std::fs::write(
        dir.join("src/lib.rs"),
        before.replace("TAIL: u8 = 1", "TAIL: u8 = 2"),
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let out = ur()
        .args(["--root", root, "--changed-since", "HEAD", "audit"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "a finding the edit merely touched must not gate:\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let digest_row = text
        .lines()
        .find(|l| l.starts_with("dead-code\t") && l.contains("old_dead"))
        .unwrap_or_else(|| panic!("no digest row for old_dead:\n{text}"));
    assert!(
        digest_row.ends_with("\tpre-existing"),
        "the row must say it predates the edit:\n{digest_row}"
    );
    // Counted and printed, not hidden: only the *verdict* changed.
    assert!(
        text.contains("0 in changed lines, 1 pre-existing in changed files"),
        "the summary must still split and still count the gate:\n{text}"
    );
    assert!(
        text.contains("pre-existing rows do not hold the exit code"),
        "the summary must say why the exit is 0:\n{text}"
    );

    // The old verdict is one flag away.
    let out_gated = ur()
        .args([
            "--root",
            root,
            "--changed-since",
            "HEAD",
            "audit",
            "--gate-pre-existing",
        ])
        .output()
        .unwrap();
    assert_eq!(
        out_gated.status.code(),
        Some(1),
        "--gate-pre-existing must restore the file-granular gate:\n{}",
        String::from_utf8_lossy(&out_gated.stdout)
    );

    // `--fail-on-new` with only `--changed-since`: the ref is the baseline.
    let out = ur()
        .args([
            "--root",
            root,
            "--changed-since",
            "HEAD",
            "audit",
            "--fail-on-new",
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "nothing new was introduced:\n{}",
        String::from_utf8_lossy(&out.stdout)
    );

    // A dead fn added inside the edit flips both verdicts.
    std::fs::write(
        dir.join("src/lib.rs"),
        before.replace(
            "TAIL: u8 = 1",
            "TAIL: u8 = 2;\npub fn new_dead() -> u8 { 3 }\npub const T2: u8 = 1",
        ),
    )
    .unwrap();
    let out = ur()
        .args([
            "--root",
            root,
            "--changed-since",
            "HEAD",
            "audit",
            "--fail-on-new",
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "a new dead fn must fail --fail-on-new"
    );
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        text.lines()
            .any(|l| l.contains("new_dead") && l.ends_with("\tchanged")),
        "the new row must be tagged changed:\n{text}"
    );
}

/// A type and its own `impl` blocks are one name, not an ambiguity.
#[test]
fn show_of_a_type_prints_the_type_and_points_at_its_impl_blocks() {
    let out = ur()
        .args(["--root", FIXTURE, "show", "Document"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("pub struct Document {"),
        "the struct should print:\n{s}"
    );
    assert!(
        !s.contains("names 4 items"),
        "listed instead of printing:\n{s}"
    );
    assert!(
        s.contains("3 impl block(s) for `Document`")
            && s.contains("impl Document")
            && s.contains("--kind impl"),
        "the impls must be named under the type:\n{s}"
    );
    // A genuine collision still lists.
    let out = ur()
        .args(["--root", FIXTURE, "show", "render"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("names 2 items"));
    // And a single item prints no `(1 item(s) from 1 name(s))` trailer.
    let e = ur_all(&["--root", FIXTURE, "show", "Document::new"]);
    assert!(!e.contains("item(s) from"), "needless trailer:\n{e}");
}

/// The size note fires only when a cut is coming — never under `--max-lines 0`
/// — and the cut is followed by a sketch of what was dropped.
#[test]
fn show_announces_a_cut_only_when_it_will_cut_and_sketches_the_tail() {
    let dir = scratch("show-sketch");
    let mut body = String::new();
    for i in 0..300 {
        if i % 50 == 0 {
            body.push_str(&format!("    // ---- stage {}\n", i / 50));
            body.push_str(&format!("    if x > {} {{\n        x -= 1;\n    }}\n", i));
        }
        body.push_str(&format!("    let _v{} = x + {};\n", i, i));
    }
    std::fs::write(
        dir.join("src/lib.rs"),
        format!("pub fn big(mut x: u32) -> u32 {{\n{}    x\n}}\n", body),
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let out = ur().args(["--root", root, "show", "big"]).output().unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("printing the first 240"),
        "no honest pre-announcement:\n{s}"
    );
    assert!(
        !s.contains("bounds itself"),
        "the old wording is back:\n{s}"
    );
    assert!(
        s.contains("(sketch of lines"),
        "no sketch after the cut:\n{s}"
    );
    assert!(
        s.contains("// ---- stage 5"),
        "the sketch should carry the dropped landmarks:\n{s}"
    );

    let out = ur()
        .args(["--root", root, "show", "big", "--max-lines", "0"])
        .output()
        .unwrap();
    let e = all_output(&out);
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        !e.contains("line(s) —") && !e.contains("bounds itself"),
        "warned about a cut that will not happen:\n{e}"
    );
    assert!(
        !s.contains("(sketch of lines"),
        "sketched an uncut body:\n{s}"
    );
}

/// `outline --sig` answers "what is in this file and what do these take" in
/// one call.
#[test]
fn outline_sig_prints_each_items_signature_under_its_row() {
    let out = ur_stdout(&["--root", FIXTURE, "outline", "src/main.rs", "--sig"]);
    let s = String::from_utf8_lossy(&out);
    assert!(
        s.contains("pub fn new(name: String) -> Self {"),
        "fn signatures missing:\n{s}"
    );
    assert!(
        s.contains("pub struct Document {"),
        "declaration lines missing:\n{s}"
    );
    // The rows keep their shape: signature lines are indented past any column.
    for l in s.lines().filter(|l| !l.starts_with(' ') && !is_note(l)) {
        assert_eq!(l.split('\t').count(), 5, "row shape changed: {l:?}");
    }
    let json = ur_stdout(&[
        "--root",
        FIXTURE,
        "outline",
        "src/main.rs",
        "--sig",
        "--json",
    ]);
    assert!(
        String::from_utf8_lossy(&json).contains("\"sig\": ["),
        "JSON should carry it on the row"
    );
}

/// The usage queries default to `--scope all` and say so once.
#[test]
fn usage_queries_default_to_the_whole_tree() {
    let dir = scratch("usage-scope-default");
    std::fs::create_dir_all(dir.join("tests")).unwrap();
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn target() -> u8 { 1 }\npub fn a() -> u8 { target() }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("tests/it.rs"),
        "#[test]\nfn t() { assert_eq!(demo::target(), 1); }\n",
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let out = ur()
        .args(["--root", root, "callers", "target"])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("tests/it.rs"),
        "the test caller must be in the default answer:\n{s}"
    );
    // Said, but as advice: nothing was left out, so it stays out of the pipe.
    assert!(
        !s.contains("tests included by default"),
        "not on stdout:\n{s}"
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("tests included by default"),
        "the default should be said once"
    );
    // A check keeps the production default.
    let out = ur().args(["--root", root, "dead-code"]).output().unwrap();
    assert!(!all_output(&out).contains("by default"));
}

// ── field findings: the 2026-09-12 sweep ──────────────────────────────────
//
// Each test below pins one behaviour that a 23-crate CAD workspace's sessions
// showed to be wrong or unreachable. The comment on each says what it cost.

/// `--kind impl` on a *qualified* type name prints that type's impl blocks.
///
/// An impl header is indexed under its rendered `impl Trait for Type` line,
/// not under a module path, so the index could never reach one from
/// `module::Type` and the kind filter emptied a perfectly good hit. Every
/// other note in `show` tells the reader to re-run with the qualified name,
/// and `note_impl_blocks` tells them `--kind impl` prints the blocks —
/// following both at once printed nothing, and the session that hit it fell
/// back to `grep -n "fn order" | sed -n`.
#[test]
fn kind_impl_on_a_qualified_type_prints_its_impl_blocks() {
    let dir = scratch("kind-impl-qualified");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod dag {
    pub struct Dag { pub n: usize }
    impl Dag {
        pub fn order(&self) -> usize { self.n }
    }
    impl std::fmt::Debug for Dag {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "Dag") }
    }
}
"#,
    )
    .unwrap();
    let root = dir.to_str().unwrap();
    let out = ur_all(&["--root", root, "show", "dag::Dag", "--kind", "impl"]);
    assert!(
        out.contains("impl Dag") && out.contains("impl std::fmt::Debug for Dag"),
        "both impl blocks must be reached by a qualified query:\n{out}"
    );
    assert!(
        !out.contains("exists but not as"),
        "the kind filter must not empty a real hit:\n{out}"
    );
    // The bare name has always worked and must keep working.
    let bare = ur_all(&["--root", root, "show", "Dag", "--kind", "impl"]);
    assert!(
        bare.contains("impl Dag"),
        "the bare form regressed:\n{bare}"
    );
}

/// A miss whose last segment names a real item is a *module* mistake, and the
/// answer is that item — not a list of near-spellings.
///
/// `crates::fab-vcs::diff::Index` used to be answered with the right
/// `tree::Index` followed by `merge::insert`, `library::index`,
/// `document::INDENT` and `tessellate::inside`: four rows, none of them an
/// `Index`. A suggestion list padded with noise teaches the reader to stop
/// reading suggestion lists.
#[test]
fn an_exact_name_elsewhere_beats_every_near_spelling() {
    let dir = scratch("exact-name-wins");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub mod tree { pub struct Index { pub n: usize } }
pub mod diff { pub fn build() -> usize { 0 } }
pub mod merge { pub fn insert() {} }
pub mod doc { pub const INDENT: usize = 2; }
pub mod tess { pub fn inside() -> bool { true } }
"#,
    )
    .unwrap();
    let out = ur_all(&["--root", dir.to_str().unwrap(), "show", "diff::Index"]);
    assert!(
        out.contains("tree::Index"),
        "the real Index must be offered:\n{out}"
    );
    for noise in ["insert", "INDENT", "inside"] {
        assert!(
            !out.contains(noise),
            "a near-spelling crowded out the exact match ({noise}):\n{out}"
        );
    }
    // And the sentence names the repair rather than inviting a spell-check.
    assert!(
        out.contains("is not in that module"),
        "nothing was misspelled, so \"did you mean\" is the wrong sentence:\n{out}"
    );
    // A genuine typo still gets near-spellings: the rule only fires on an
    // exact leaf-name match.
    let typo = ur_all(&["--root", dir.to_str().unwrap(), "show", "insrt"]);
    assert!(
        typo.contains("Did you mean"),
        "a real typo lost its list:\n{typo}"
    );
}

/// An ABI export has no in-tree caller by construction, so `dead-code` must
/// not report one.
///
/// A macOS shell talking to its Rust core over a hand-written C API put 30
/// such rows in one audit's 77-row gating tier — on the check whose every row
/// gates — and no edit in the tree could ever have cleared them.
#[test]
fn dead_code_skips_abi_exports_and_counts_them() {
    let dir = scratch("dead-code-ffi");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
#[no_mangle]
pub extern "C" fn fab_session_open() -> u32 { 0 }

#[unsafe(no_mangle)]
pub extern "C" fn fab_session_close() {}

pub extern "C" fn fab_hit_test() {}

pub fn never_called_anywhere() {}
"#,
    )
    .unwrap();
    let out = ur_all(&["--root", dir.to_str().unwrap(), "dead-code"]);
    for exported in ["fab_session_open", "fab_session_close", "fab_hit_test"] {
        assert!(
            !out.contains(exported),
            "an ABI export was reported: {exported}\n{out}"
        );
    }
    assert!(
        out.contains("never_called_anywhere"),
        "ordinary dead code must still be reported:\n{out}"
    );
    assert!(
        out.contains("3 ABI export(s) skipped"),
        "a silent filter on a gating check reads as \"your FFI surface is reachable\":\n{out}"
    );
}

/// `concepts` must not cluster nullary accessors returning a scalar.
///
/// `() -> usize` named `*_count` on four unrelated types in four crates scored
/// 0.83 against a 0.70 gate, because *spread* — which idiomatic accessors
/// maximise by construction — adds more to the score than the rarity term that
/// was supposed to demote them could ever subtract. The reader's verdict was
/// "a correct observation and a wrong concern", and it cost three waivers.
#[test]
fn concepts_does_not_cluster_nullary_scalar_accessors() {
    let dir = scratch("concepts-accessors");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub struct Scene { n: usize }
pub struct Corpus { n: usize }
pub struct Perturbations { n: usize }
pub struct Constraint { n: usize }
impl Scene { pub fn triangle_count(&self) -> usize { self.n } }
impl Corpus { pub fn rebuild_count(&self) -> usize { self.n + 1 } }
impl Perturbations { pub fn rebuild_count(&self) -> usize { self.n + 2 } }
impl Constraint { pub fn residual_count(&self) -> usize { self.n + 3 } }

pub struct Aabb; pub struct Rect; pub struct Pos;
pub struct Picker; pub struct Hover; pub struct Drag;
impl Picker { pub fn hit_target(&self, a: Aabb, b: Rect, c: Pos) -> bool { let _ = (a, b, c); true } }
impl Hover { pub fn hit_target(&self, a: Aabb, b: Rect, c: Pos) -> bool { let _ = (a, b, c); false } }
impl Drag { pub fn hit_target(&self, a: Aabb, b: Rect, c: Pos) -> bool { let _ = (b, c); let _ = a; true } }
"#,
    )
    .unwrap();
    let out = ur_all(&[
        "--root",
        dir.to_str().unwrap(),
        "concepts",
        "--kind",
        "signature",
        "--min-score",
        "0",
    ]);
    assert!(
        !out.contains("() -> usize"),
        "an accessor shape was clustered:\n{out}"
    );
    // The designed three-parameter interface — the shape this check exists for
    // — must survive the same run.
    assert!(
        out.contains("(Aabb, Rect, Pos) -> bool"),
        "the real finding was thrown out with the noise:\n{out}"
    );
}

/// `--gating-only` prints the digest and the verdict, and nothing else.
///
/// Readers built it by hand: 8 of one project's 71 audit runs re-extracted the
/// gate column with `| grep -E "^!"`, and 7 more ran the whole battery twice in
/// one command to get the rows and the summary a pipe had eaten.
#[test]
fn audit_gating_only_prints_the_digest_and_the_verdict() {
    let out = ur_stdout_allow_findings(&["--root", FIXTURE, "audit", "--gating-only"]);
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("## gating"), "the digest must survive:\n{s}");
    assert!(s.contains("(audit:"), "the verdict must survive:\n{s}");
    assert!(!s.contains("## [high]"), "the sections must not:\n{s}");
    // The counts are the whole battery's — the flag narrows the rendering, not
    // the analysis.
    let full = String::from_utf8_lossy(&ur_stdout_allow_findings(&["--root", FIXTURE, "audit"]))
        .into_owned();
    let counts = |t: &str| {
        t.lines()
            .find(|l| l.starts_with("(audit:"))
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string()
    };
    assert_eq!(
        counts(&s),
        counts(&full),
        "--gating-only changed what was counted"
    );
}

/// The "use `--name` instead of `| grep`" advice goes to stderr, because on
/// stdout the reader's own `grep` is what deletes it.
///
/// It was emitted on 13 of one project's 14 `inventory` calls and reached the
/// reader on none of them: all 13 were the very pipe it was warning about.
#[test]
fn the_narrowing_advice_survives_the_pipe_it_warns_about() {
    let out = ur()
        .args(["--root", FIXTURE, "inventory"])
        .output()
        .unwrap();
    let e = String::from_utf8_lossy(&out.stderr);
    assert!(
        e.contains("`--name <glob>` narrows by name"),
        "the advice must be on the one channel a pipe cannot eat:\n{e}"
    );
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        !s.contains("narrows by name"),
        "coaching on stdout is coaching a grep will delete:\n{s}"
    );
    // And it names the form that answers "narrow this to one crate".
    assert!(e.contains("leading glob for a crate or module"), "{e}");
}

/// A leading glob narrows `inventory` by crate or module. This has always
/// worked and was never written down, so a 23-crate workspace's sessions wrote
/// `inventory | grep <crate-name>` 13 times out of 14.
#[test]
fn inventory_name_glob_narrows_by_module_prefix() {
    let rows = rows_of(&ur_stdout(&[
        "--root",
        FIXTURE,
        "inventory",
        "--name",
        "inference::*",
    ]));
    assert!(!rows.is_empty(), "the module prefix matched nothing");
    // Every row belongs to that module. Checked by file rather than by the
    // `qpath` cell, because an `impl` header renders as `impl Trait for Type`
    // and carries no path — which is exactly why it used to be dropped.
    assert!(
        rows.iter().all(|r| r.contains("/inference.rs:")),
        "the prefix let something else through:\n{rows:?}"
    );
    // It is a prefix, not a substring: a module that merely *contains* the
    // pattern later in its path is not selected by a leading glob.
    let all = rows_of(&ur_stdout(&["--root", FIXTURE, "inventory"]));
    assert!(
        all.len() > rows.len(),
        "the filter narrowed nothing:\n{rows:?}"
    );
    // And it reaches `impl` headers, whose qpath is the rendered
    // `impl Trait for Type` line rather than a path. Without that they were
    // dropped in silence: on a 23-crate workspace a crate-prefixed `--name`
    // returned 49 rows where `inventory | grep <crate>` returned 59, and all
    // ten of the difference were impl blocks — so the flag looked broken and
    // the reader went back to the grep it exists to replace.
    let mods = rows_of(&ur_stdout(&[
        "--root",
        FIXTURE,
        "inventory",
        "--name",
        "inference::*",
    ]));
    assert!(
        mods.iter().any(|r| r.starts_with("impl\t")),
        "a module-prefixed --name dropped every impl block:\n{mods:?}"
    );
}

/// The blind-spot caveat names the macros and files rather than a follow-up
/// command. It prints on every run that parses anything — 21 times across one
/// project's sessions — and `blind-spots` was run zero times.
#[test]
fn the_blind_spot_caveat_names_what_it_could_not_read() {
    let out = ur()
        .args(["--root", FIXTURE, "inventory"])
        .output()
        .unwrap();
    let s = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let line = s
        .lines()
        .find(|l| l.starts_with("(blind spots:"))
        .unwrap_or_else(|| panic!("no blind-spot line:\n{s}"));
    assert!(
        line.contains("state_machine!"),
        "the caveat must name the macro:\n{line}"
    );
    assert!(line.contains(".rs"), "and the file it sits in:\n{line}");
}

/// `--summary` must not change the verdict, only the rendering.
///
/// `Out` records a gating row before it declines to render one, but each check
/// guards its own row loop with `if !ctx.summary` — so under `--summary` no row
/// was ever offered, the changed/pre-existing split came back "(0, 0)" beside a
/// gating count of two, and the exit code derived from that split disagreed
/// with the full run's. The battery now runs dense under `--summary` and only
/// the rendering is suppressed.
#[test]
fn summary_mode_agrees_with_the_full_run_on_the_verdict() {
    let dir = scratch("summary-verdict");
    let before = "pub fn old_dead() -> u8 { 1 }\n\n\n\n\n\n\n\n\n\npub const TAIL: u8 = 1;\n";
    std::fs::write(dir.join("src/lib.rs"), before).unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@t",
        "-c",
        "user.name=t",
        "commit",
        "-qm",
        "init",
    ]);
    std::fs::write(
        dir.join("src/lib.rs"),
        before.replace("TAIL: u8 = 1", "TAIL: u8 = 2"),
    )
    .unwrap();
    let root = dir.to_str().unwrap();

    let run = |extra: &[&str]| {
        let mut args = vec!["--root", root];
        args.extend(extra);
        args.extend(["--changed-since", "HEAD", "audit"]);
        ur().args(&args).output().unwrap()
    };
    let plain = run(&[]);
    let summary = run(&["--summary"]);
    assert_eq!(
        plain.status.code(),
        summary.status.code(),
        "--summary changed the verdict:\nplain:\n{}\nsummary:\n{}",
        String::from_utf8_lossy(&plain.stdout),
        String::from_utf8_lossy(&summary.stdout)
    );
    let s = String::from_utf8_lossy(&summary.stdout);
    assert_eq!(
        s.lines().filter(|l| !l.trim().is_empty()).count(),
        1,
        "--summary must still render one line:\n{s}"
    );
    // And that line carries the split the rows would have shown.
    assert!(
        s.contains("0 in changed lines, 1 pre-existing in changed files"),
        "--summary lost the changed/pre-existing split:\n{s}"
    );
}

// ─── uuid-not-v7 ───────────────────────────────────────────────────────────

const UUID_FIXTURE: &str = "tests/fixtures/uuid";

/// The fixture marks every line that must be reported with `// FLAG`; the rest
/// are the exemptions (secret names, v7, v5, entropy use, tests). Comparing
/// line sets catches a miss and a false positive alike.
#[test]
fn uuid_not_v7_flags_exactly_the_marked_lines() {
    let src = std::fs::read_to_string(format!("{}/src/lib.rs", UUID_FIXTURE)).unwrap();
    let want: Vec<usize> = src
        .lines()
        .enumerate()
        .filter(|(_, l)| l.trim_end().ends_with("// FLAG"))
        .map(|(i, _)| i + 1)
        .collect();
    let out = ur_stdout(&["--root", UUID_FIXTURE, "uuid-not-v7"]);
    let mut got: Vec<usize> = rows_of(&out)
        .iter()
        .map(|r| {
            let at = r.rsplit('\t').next().unwrap();
            at.rsplit(':').next().unwrap().parse().unwrap()
        })
        .collect();
    got.sort();
    assert_eq!(got, want, "{}", String::from_utf8_lossy(&out));
}

#[test]
fn uuid_not_v7_names_the_destination_and_version() {
    let out = String::from_utf8(ur_stdout(&["--root", UUID_FIXTURE, "uuid-not-v7"])).unwrap();
    assert!(out.contains("v4\tUuid::new_v4\torder_id\t"), "{}", out);
    assert!(out.contains("v1\tuuid::Uuid::now_v1\tlegacy\t"), "{}", out);
    // A JSON key inside an unparsed macro body is read as the destination.
    assert!(out.contains("request ← json!"), "{}", out);
}

#[test]
fn uuid_not_v7_gates_the_audit() {
    let out = ur()
        .args(["--root", UUID_FIXTURE, "audit", "--only", "uuid-not-v7"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", all_output(&out));
    assert!(all_output(&out).contains("uuid-not-v7"));
}

#[test]
fn uuid_not_v7_explain_carries_the_fix_and_the_rationale() {
    let out = String::from_utf8(ur_stdout(&["explain", "uuid-not-v7"])).unwrap();
    assert!(out.contains("features = [\"v7\"]"), "{}", out);
    assert!(out.contains("leaf page"), "{}", out);
}

#[test]
fn uuid_not_v7_waiver_is_keyed_by_generator() {
    let root = std::env::temp_dir().join("unruster_uuid_waiver");
    std::fs::remove_dir_all(&root).ok();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"w\"\nversion = \"0.0.0\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/lib.rs"),
        "pub fn a() -> uuid::Uuid {\n    // unruster: ok(uuid-not-v7/new_v4) 2026-12-04 — a log correlation id, never stored\n    let id = uuid::Uuid::new_v4();\n    id\n}\n\
         pub fn b() -> uuid::Uuid {\n    // unruster: ok(uuid-not-v7/now_v1) 2026-12-04 — wrong key, must not match\n    let id = uuid::Uuid::new_v4();\n    id\n}\n",
    )
    .unwrap();
    let out = ur_stdout_allow_findings(&["--root", root.to_str().unwrap(), "uuid-not-v7"]);
    let rows = rows_of(&out);
    assert_eq!(rows.len(), 1, "{:?}", rows);
    assert!(
        rows[0].contains("\tb\t") || rows[0].contains("::b\t") || rows[0].contains(":8"),
        "{:?}",
        rows
    );
}

// ── markup macro bodies: Leptos `view!` and `json!` ────────────────────────
//
// FIELD_REPORTS 2026-12-06 #1: on KeelRoad 1276 `view!` and 177 `json!` bodies
// were blind spots, so every call inside a Leptos portal was invisible to
// `callers`, `field-uses` and the audit checks.

const LEPTOS_FIXTURE: &str = "tests/fixtures/leptos";

#[test]
fn view_and_json_bodies_are_no_longer_blind_spots() {
    let err = ur_stderr(&["--root", LEPTOS_FIXTURE, "blind-spots"]);
    assert!(err.contains("(0 blind spot(s)"), "{err}");
    // Read, but best-effort — and the listing says so rather than passing
    // them off as plain parsed code. 4 `view!` (one nested) and 1 `json!`.
    let out = ur_all(&["--root", LEPTOS_FIXTURE, "blind-spots"]);
    assert!(
        out.contains("5 `view!`/`json!` body(ies) read BEST-EFFORT"),
        "{out}"
    );
}

#[test]
fn calls_inside_view_and_json_reach_callers() {
    for (name, line) in [
        ("shown_label", 44), // a `{…}` child
        ("on_press", 51),    // a bare `on:click=` closure with a block body
        ("is_current", 51),  // a `class:here=` closure after it
        ("row_key", 52),     // `key=|r| …`, `=` joint with the `|`
        ("dollars", 56),     // `prop:value=` before a namespaced attribute
        ("RowCard", 53),     // a component tag, inside a nested `view!`
        ("Confirm", 57),     // a self-closing component with a punned prop
        ("json_only", 68),   // a `json!` value
        ("nested_json", 69), // a value in an object in an array
    ] {
        let out = String::from_utf8_lossy(&ur_stdout(&["--root", LEPTOS_FIXTURE, "callers", name]))
            .to_string();
        let want = format!("src/lib.rs:{line}");
        assert!(
            rows_of(out.as_bytes()).iter().any(|r| r.contains(&want)),
            "`callers {name}` should find the call at {want}:\n{out}"
        );
    }
}

#[test]
fn field_reads_inside_view_reach_field_uses() {
    // `{row.cents}` is written inside `RowCard`'s `view!`.
    let out = String::from_utf8_lossy(&ur_stdout(&[
        "--root",
        LEPTOS_FIXTURE,
        "field-uses",
        "Row",
        "cents",
    ]))
    .to_string();
    assert!(
        rows_of(out.as_bytes())
            .iter()
            .any(|r| r.contains("src/lib.rs:44")),
        "the read inside `view!` should be a field use:\n{out}"
    );
}

#[test]
fn callees_of_a_component_include_what_its_view_calls() {
    let out = String::from_utf8_lossy(&ur_stdout(&["--root", LEPTOS_FIXTURE, "callees", "Page"]))
        .to_string();
    for callee in [
        "on_press",
        "is_current",
        "row_key",
        "dollars",
        "RowCard",
        "Confirm",
    ] {
        assert!(
            out.contains(callee),
            "`callees Page` should list {callee}:\n{out}"
        );
    }
}

#[test]
fn a_fn_used_only_inside_view_or_json_is_not_dead_and_a_dead_one_still_is() {
    // The fixture has no `main`, so its two `pub` roots have no callers; what
    // matters is that each helper hangs off the root whose markup calls it.
    let out = String::from_utf8_lossy(&ur_stdout_allow_findings(&[
        "--root",
        LEPTOS_FIXTURE,
        "dead-code",
        "--transitive",
    ]))
    .to_string();
    let rows = rows_of(out.as_bytes());
    let reason = |name: &str| -> String {
        rows.iter()
            .find(|r| r.split('\t').nth(2) == Some(name))
            .and_then(|r| r.split('\t').nth(4))
            .unwrap_or("not listed")
            .to_string()
    };
    assert_eq!(reason("never_called"), "direct", "{out}");
    for (live, root) in [
        ("shown_label", "RowCard"),
        ("RowCard", "Page"),
        ("Confirm", "Page"),
        ("on_press", "Page"),
        ("is_current", "Page"),
        ("row_key", "Page"),
        ("dollars", "Page"),
        ("json_only", "payload"),
        ("nested_json", "payload"),
    ] {
        assert_eq!(
            reason(live),
            format!("transitive after {root}"),
            "{live} is called inside {root}'s markup, so it is dead only with it:\n{out}"
        );
    }
}

// ── error-swallows: field reports 2026-12-06 #2, #5, #6, #12, #13 ──────────

const SWALLOWS_FIXTURE: &str = "tests/fixtures/swallows";

#[test]
fn reported_option_defaults_and_propagations_do_not_gate_and_real_swallows_still_do() {
    let out = String::from_utf8_lossy(&ur_stdout_allow_findings(&[
        "--root",
        SWALLOWS_FIXTURE,
        "error-swallows",
        "--top",
        "0",
    ]))
    .to_string();
    let rows = rows_of(out.as_bytes());
    let gating: Vec<&str> = rows
        .iter()
        .filter(|r| {
            r.split('\t')
                .nth(1)
                .and_then(|s| s.parse::<f64>().ok())
                .is_some_and(|s| s >= 0.55)
        })
        .map(String::as_str)
        .collect();
    // Only the controls: `let _ = remove_file`, `Err(_) => {}` after a write,
    // a substituting fallback on a read, #34's let-else on `Ok`, and #36's
    // two workspace `read`s that do reach outside (through a helper; async),
    // and #51's let-else outside an extern fn; #67's removal that is the
    // work and #68's open in a fn whose name promises no file; #88's two
    // negatives, a fallback no doc states (its `.ok` and its substituting
    // `.unwrap_or_else`) and one a doc states of something else.
    assert_eq!(gating.len(), 12, "{out}");
    assert!(
        gating.iter().all(|r| r.contains("\tcontrols\t")
            || r.starts_with("let-_\t0.90\tmutation\tforget\t")
            || r.contains("\tlogin_uid_undocumented\t")
            || r.starts_with(".ok\t0.55\tio\tsync_matches\t")
            || [
                "gather",
                "shown",
                "fetched",
                "session_open_rust",
                "load_settings"
            ]
            .iter()
            .any(|f| r.starts_with(&format!("let-else-ok\t0.55\tio\t{f}\t")))),
        "{out}"
    );
    // #36: a pure workspace fn named `read` is a decode, below the gate.
    assert!(
        rows.iter()
            .any(|r| r.starts_with("let-else-ok\t0.25\tdecode\tchosen\t")),
        "{out}"
    );
    // #40: a map lookup among a sync call's arguments does not change the
    // class of the call whose `Result` is matched.
    let let_else = |f: &str| -> String {
        rows.iter()
            .find(|r| r.starts_with("let-else-ok\t") && r.contains(&format!("\t{f}\t")))
            .map(|r| r.split('\t').take(3).collect::<Vec<_>>().join("\t"))
            .unwrap_or_else(|| format!("no let-else-ok row for {f}"))
    };
    assert_eq!(
        let_else("bearer_with_map_get"),
        let_else("plain_bearer"),
        "{out}"
    );
    // #2 is still listed, as the propagating kind, below the gate.
    assert!(
        rows.iter()
            .any(|r| r.starts_with("match-err-return\t0.40\t") && r.contains("load_from")),
        "{out}"
    );
    // #5, #6, #12, #13 are benign: Option defaults and a propagated `?`;
    // #16's three fallbacks exit; #40's map lookup default, #41's two closures,
    // #42's two fallbacks built from the error, #46's local `get` closure,
    // #51's two extern fns returning their failure sentinel, #62's two
    // fallbacks that are an `Err`, #65's unlistable directory a glob skips,
    // #67's two removals on a path that returns the real error, #68's cache
    // a `try_` fn cannot open, #70's three other shapes of an unlistable
    // directory read as empty, #76's removal in `Drop` and two removals
    // clearing the way for a create, #77's curl callback returning 0, #78's
    // read handed on as absent, #79's terminal write, #81's two writes
    // through a bound terminal lock, #82's two removals before a retry and
    // its unlinked `mkstemp` file.
    let all = ur_all(&["--root", SWALLOWS_FIXTURE, "error-swallows", "--top", "0"]);
    // #88: a fallback the fn's doc states, as its tail (three rows of
    // `login_uid`), and three more Option and combinator rows in its two
    // negatives.
    assert!(all.contains("49 of these are benign"), "{all}");
    for f in ["login_uid_undocumented", "sync_matches"] {
        assert!(
            rows.iter()
                .any(|r| r.starts_with(&format!(".ok\t0.55\tio\t{f}\t"))),
            "{f}:\n{out}"
        );
    }
    for f in [
        "unlink",
        "write_cache",
        "try_to_use_cached_solvfile",
        "modules_in",
        "add_defaults_from_disk",
        "yaml_filenames",
        "TmpGuard::drop",
        "remove_any",
        "write_cb",
        "countme_flag",
        "message",
        "ucd_input",
        "clear_repodata",
        "key_file",
        "login_uid",
    ] {
        assert!(
            rows.iter()
                .filter(|r| r.contains(&format!("\t{f}\t")))
                .all(|r| r
                    .split('\t')
                    .nth(1)
                    .and_then(|s| s.parse::<f64>().ok())
                    .is_some_and(|s| s < 0.55)),
            "{f}:\n{out}"
        );
    }
    assert!(
        rows.iter()
            .any(|r| r.starts_with("let-else-ok\t0.20\tio\tglob_nosort\t")),
        "{out}"
    );
    // #29 lock recovery, #30 an accessor, #31 a field after `?`: benign.
    for f in ["\tFound::add\t", "\troute\t", "\tsaid\t"] {
        assert!(
            rows.iter()
                .filter(|r| r.contains(f))
                .all(|r| r.contains("\t0.25\t")),
            "{f}:\n{out}"
        );
    }
    // #17: `.get()` on a `use_params` memo is not I/O.
    assert!(
        rows.iter()
            .filter(|r| r.contains("\tinvite_token\t"))
            .all(|r| r.contains("\tunknown\t")),
        "{out}"
    );
}

#[test]
fn audit_hides_the_reported_benign_swallows() {
    let out = ur_all(&[
        "--root",
        SWALLOWS_FIXTURE,
        "error-swallows",
        "--hide-infallible",
        "--hide-logged",
    ]);
    // #41: `stepped_*` resolve their fallback closure in their own fn.
    for fn_name in [
        "\tparam\t",
        "\tstepper\t",
        "\tmint\t",
        "\tensure\t",
        "\tConfig::load\t",
        "\tstartup\t",
        "\tstepped_local\t",
        "\tstepped_shadowing\t",
        // #42: the error taken apart in the closure's parameter, or by field.
        "\tparsed_by_pattern\t",
        "\tparsed_by_field\t",
        // #46: a local closure is read by its body, a `find`.
        "\trels\t",
        // #51: an extern fn returns its failure sentinel.
        "\tsession_open\t",
        "\tsession_check\t",
        // #62: the fallback hands the failure on as an `Err`.
        "\tcancel\t",
        "\tnext_reply\t",
    ] {
        assert!(
            !out.contains(fn_name),
            "{fn_name} should be hidden as benign:\n{out}"
        );
    }
}

// ── dead-code: field reports 2026-12-06 #8 and #9 ──────────────────────────

const DEADCODE_FIXTURE: &str = "tests/fixtures/deadcode";

#[test]
fn server_fns_live_through_their_struct_and_orphaned_methods_are_dead() {
    let out = String::from_utf8_lossy(&ur_stdout_allow_findings(&[
        "--root",
        DEADCODE_FIXTURE,
        "dead-code",
    ]))
    .to_string();
    let dead: Vec<String> = rows_of(out.as_bytes())
        .iter()
        .filter_map(|r| r.split('\t').nth(2).map(str::to_string))
        .collect();
    // #8: used through `ServerAction::<OpenVisit>`, `SaveAll {}` (positional
    // name) and `Ping {}` (`name = Ping`).
    for live in ["open_visit", "save_everything", "ping_server"] {
        assert!(
            !dead.iter().any(|d| d == live),
            "{live} is used through its struct:\n{out}"
        );
    }
    // A local `check_in` inside a fully read `view!` is not a use of the fn.
    assert!(dead.iter().any(|d| d == "check_in"), "{out}");
    // Keyed by site: `OpenVisit` keeps the `#[server]` fn alive, not a plain
    // `other::open_visit`.
    assert!(dead.iter().any(|d| d == "other::open_visit"), "{out}");
    // #9: nothing names `UserDomain`, so `Repo::new().get_user()` does not keep
    // its `new` and `get_user` alive; `Repo`'s own stay alive.
    for gone in [
        "UserDomain::new",
        "UserDomain::get_user",
        "UserDomain::only_here",
    ] {
        assert!(
            dead.iter().any(|d| d == gone),
            "{gone} should be dead:\n{out}"
        );
    }
    assert!(!dead.iter().any(|d| d.starts_with("Repo::")), "{out}");
    let all = ur_all(&["--root", DEADCODE_FIXTURE, "dead-code"]);
    assert!(
        all.contains("2 a method of a type nothing in the tree names"),
        "{all}"
    );
}

// ── validation-drift: field reports 2026-12-06 #10 and #11 ─────────────────

const VALIDATION_FIXTURE: &str = "tests/fixtures/validation";

#[test]
fn only_a_write_that_skips_its_siblings_check_drifts() {
    let out = String::from_utf8_lossy(&ur_stdout_allow_findings(&[
        "--root",
        VALIDATION_FIXTURE,
        "validation-drift",
        "--top",
        "0",
    ]))
    .to_string();
    let flagged: Vec<String> = rows_of(out.as_bytes())
        .iter()
        .filter_map(|r| r.split('\t').nth(3).map(str::to_string))
        .collect();
    // #10 `handle_get_sponsor` (siblings only mapped "" to None), #11
    // `resume_session` (delegates), `session_shard` (private helper),
    // `list_my_rewards` (a read beside writes): none of them drift.
    assert_eq!(flagged, ["Rewards::redeem_reward"], "{out}");
}

#[test]
fn a_none_that_is_the_fns_answer_is_still_a_guard() {
    let out =
        String::from_utf8_lossy(&ur_stdout(&["--root", VALIDATION_FIXTURE, "asserts"])).to_string();
    let none: Vec<String> = rows_of(out.as_bytes())
        .into_iter()
        .filter(|r| r.starts_with("guard-return-none"))
        .collect();
    assert_eq!(none.len(), 1, "{out}");
    assert!(none[0].contains("Discovery::sponsor_at"), "{out}");
}

// ── concepts: field reports 2026-12-06 #3 and #4 ───────────────────────────

#[test]
fn a_type_name_two_crates_declare_is_two_types() {
    let out = String::from_utf8_lossy(&ur_stdout_allow_findings(&[
        "--root",
        "tests/fixtures/concepts",
        "concepts",
        "--top",
        "0",
    ]))
    .to_string();
    let rows = rows_of(out.as_bytes());
    // #4: each crate's `Result` aliases its own `Error`.
    assert!(!rows.iter().any(|r| r.starts_with("newtype\t")), "{out}");
    // #3: `grant::KeyId` is not `seal::KeyId`, so `PublicKey::id` leaves the
    // cluster; the two `seal` keys still share one, below the gate.
    let sig: Vec<&String> = rows
        .iter()
        .filter(|r| r.starts_with("signature\t") && r.contains("KeyId"))
        .collect();
    assert_eq!(sig.len(), 1, "{out}");
    assert!(
        sig[0].contains("\t2\t") && !sig[0].contains("grant/"),
        "{out}"
    );
    let score: f64 = sig[0].split('\t').nth(1).unwrap().parse().unwrap();
    assert!(score < 0.70, "{out}");
}

// ── near-clones: field report 2026-12-06 #7 ────────────────────────────────

#[test]
fn a_per_rpc_wrapper_pair_ranks_below_the_gate_and_drift_still_gates() {
    let out = ur_all(&["--root", "tests/fixtures/nearclones", "near-clones"]);
    let score = |label: &str| -> f64 {
        out.lines()
            .find(|l| l.starts_with(label))
            .and_then(|l| l.split('\t').nth(1))
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| panic!("no {label} row:\n{out}"))
    };
    assert!(score("move_job/close_job\t") < 0.75, "{out}");
    assert!(score("clamp_width/clamp_height\t") >= 0.75, "{out}");
    // FIELD_REPORTS 2026-12-07 #37 and #48: a short body whose one difference
    // is the type it builds, or the field it searches, is listed, not gated.
    assert!(score("new\t") < 0.75, "{out}");
    assert!(score("asks/contrasts\t") < 0.75, "{out}");
    assert!(out.contains("1 at score >= 0.75"), "{out}");
}

// ── concepts and near-clones: field reports 2026-12-06 #14, #18, #19 ───────

#[test]
fn getters_encoders_app_entries_and_integer_records_are_not_concepts() {
    let out = String::from_utf8_lossy(&ur_stdout_allow_findings(&[
        "--root",
        "tests/fixtures/concepts",
        "concepts",
        "--top",
        "0",
    ]))
    .to_string();
    let rows = rows_of(out.as_bytes());
    // #14 `channel` getters and `to_bytes` encoders, #18 `shell`/`App`, #19
    // `{i32, i32, i32, i64}`: none cluster. Left: #3's in-crate pair, and #24's
    // pair — two members, `internal_id_by_public_id` counted once.
    assert_eq!(rows.len(), 2, "{out}");
    assert!(
        rows.iter()
            .any(|r| r.contains("\tid\t") && r.contains("seal/")),
        "{out}"
    );
    let pair = rows
        .iter()
        .find(|r| r.contains("u128"))
        .unwrap_or_else(|| panic!("{out}"));
    assert!(
        pair.contains("\t2\t") && pair.matches("internal_id_by_public_id").count() == 1,
        "{out}"
    );
}

#[test]
fn portal_shells_differing_only_in_their_own_crate_name_rank_below_the_gate() {
    let out = ur_all(&[
        "--root",
        "tests/fixtures/concepts",
        "near-clones",
        "--min-tokens",
        "10",
    ]);
    let shell = out
        .lines()
        .find(|l| l.starts_with("shell\t"))
        .unwrap_or_else(|| panic!("{out}"));
    let score: f64 = shell.split('\t').nth(1).unwrap().parse().unwrap();
    assert!(score < 0.75, "{out}");
}

// ── orphan files: field report 2026-12-06 #15 ──────────────────────────────

#[test]
fn files_no_mod_reaches_are_reported_once_and_left_out_of_other_checks() {
    let out = ur_all(&["--root", "tests/fixtures/orphans", "dead-code"]);
    let files: Vec<&str> = out.lines().filter(|l| l.starts_with("file\t")).collect();
    assert_eq!(files.len(), 2, "{out}");
    assert!(files.iter().all(|l| l.contains("packs/old_")), "{out}");
    // Reached through `#[cfg(windows)] mod`, `cfg_if! { mod … }`, `#[path]`
    // and a bin's own `mod`: none of them is an orphan.
    for reached in [
        "platform/mod.rs",
        "unix_only.rs",
        "elsewhere_named.rs",
        "bin/gen/pack.rs",
        "packs/live.rs",
    ] {
        assert!(
            !files.iter().any(|l| l.contains(reached)),
            "{reached}:\n{out}"
        );
    }
    assert!(
        out.contains("2 a file no `mod` declaration reaches"),
        "{out}"
    );
    // The two orphans are copies of each other; `clones` no longer sees them.
    let clones = ur_all(&["--root", "tests/fixtures/orphans", "clones"]);
    assert!(!clones.contains("emit_quiz"), "{clones}");
}

#[test]
fn a_crate_whose_roots_are_out_of_scope_is_not_judged() {
    // Under `--scope tests` the library root is not scanned, so nothing can be
    // called unreachable from it.
    let out = ur_all(&[
        "--root",
        "tests/fixtures/orphans",
        "--scope",
        "tests",
        "dead-code",
    ]);
    assert!(!out.lines().any(|l| l.starts_with("file\t")), "{out}");
}

// ── messages and consistency: field reports 2026-12-06 #21, #24, #25 ───────

#[test]
fn validation_drift_names_both_audit_thresholds() {
    let out = ur_all(&[
        "--root",
        VALIDATION_FIXTURE,
        "validation-drift",
        "--min-score",
        "0.70",
    ]);
    assert!(
        out.contains("(audit lists from 0.55 and gates at 0.70)"),
        "{out}"
    );
    assert!(!out.contains("(audit gates at 0.55)"), "{out}");
}

// ── concepts: field reports 2026-12-06 #23, #28, #32, #33 ──────────────────

#[test]
fn chains_pipelines_per_trait_services_and_generic_id_pairs_do_not_gate() {
    let out = ur_all(&[
        "--root",
        "tests/fixtures/concepts2",
        "concepts",
        "--top",
        "0",
    ]);
    let rows: Vec<&str> = out
        .lines()
        .filter(|l| !l.starts_with('(') && !l.trim().is_empty())
        .collect();
    // #23 the three documented layers (doc and signature), #28 the three
    // dev-accounts steps, #32 the per-trait service structs: no cluster.
    assert!(!rows.iter().any(|r| r.starts_with("doc\t")), "{out}");
    assert!(
        !rows.iter().any(|r| r.starts_with("struct-shape\t")),
        "{out}"
    );
    assert!(!rows.iter().any(|r| r.starts_with("signature\t")), "{out}");
    // #33: `NodeId`/`RequestId` share only `Id` — listed, below the gate.
    let ids = rows
        .iter()
        .find(|r| r.starts_with("newtype\t"))
        .unwrap_or_else(|| panic!("{out}"));
    let score: f64 = ids.split('\t').nth(1).unwrap().parse().unwrap();
    assert!(score < 0.70, "{out}");
}

// ── uuid-not-v7: field report 2026-12-06 #27 ───────────────────────────────

#[test]
fn v4s_that_feed_a_secret_a_jti_or_a_short_prefix_are_left_alone() {
    let out = String::from_utf8_lossy(&ur_stdout_allow_findings(&[
        "--root",
        "tests/fixtures/uuid2",
        "uuid-not-v7",
    ]))
    .to_string();
    let rows = rows_of(out.as_bytes());
    assert_eq!(rows.len(), 1, "{out}");
    assert!(rows[0].contains("\tcreate_order\t"), "{out}");
}

/// FIELD_REPORTS 2026-12-07 #45: a guarded one-variant `matches!` asks a
/// question of that variant; it is not a dispatch a sibling's variant set can
/// show to be missing an arm.
#[test]
fn a_guarded_one_variant_matches_is_a_predicate_not_a_dispatch() {
    let out = ur_all(&["--root", DIV, "divergence", "Msg"]);
    assert!(!out.contains("deliver_votes"), "{out}");
    assert!(out.contains("0 divergent pair(s) on `Msg`"), "{out}");
}

/// FIELD_REPORTS 2026-12-07 #47 and #52: `strip` is API vocabulary, a family
/// the tool calls `taxonomy` never gates, and same-named per-module structs
/// with no field in common are a family (`via roles`). Two same-named structs
/// sharing their fields stay a duplicate.
#[test]
fn concept_families_never_gate_and_strip_is_api_vocabulary() {
    let out = ur_all(&[
        "--root",
        "tests/fixtures/concepts3",
        "concepts",
        "--top",
        "0",
        "--min-score",
        "0",
    ]);
    let rows = rows_of(out.as_bytes());
    assert!(!rows.iter().any(|r| r.starts_with("signature\t")), "{out}");
    let row = |concept: &str| {
        rows.iter()
            .find(|r| r.starts_with("doc\t") && r.split('\t').nth(3) == Some(concept))
            .cloned()
            .unwrap_or_else(|| panic!("no doc row for {concept}:\n{out}"))
    };
    assert!(row("rules").starts_with("doc\t0.65\t7\t"), "{out}");
    assert!(row("rules").contains("\ttaxonomy\t"), "{out}");
    assert!(row("seen").starts_with("doc\t0.65\t5\t"), "{out}");
    assert!(row("seen").contains("\troles\t"), "{out}");
    assert!(
        rows.iter().any(|r| r.starts_with("struct-shape\t0.75\t2\tpoint\t") && r.contains("\tduplicate\t")),
        "{out}"
    );
    assert!(out.contains("(`via roles`)"), "{out}");
}

/// FIELD_REPORTS 2026-12-07 #38: a fn nested in a method is named through the
/// method, and `show` resolves the path a row prints.
#[test]
fn a_nested_fn_is_named_through_its_fn_and_show_resolves_it() {
    let root = "tests/fixtures/nestedfn";
    let out = ur_all(&["--root", root, "error-swallows"]);
    assert!(
        out.contains("\tsecrets::DirStore::names_under::walk\t"),
        "{out}"
    );
    let shown = String::from_utf8_lossy(&ur_stdout(&[
        "--root",
        root,
        "show",
        "secrets::DirStore::names_under::walk",
    ]))
    .into_owned();
    assert!(shown.contains("fn walk(dir: &Path"), "{shown}");
    assert!(
        shown.contains("secrets::DirStore::names_under::walk\t"),
        "{shown}"
    );
}

/// FIELD_REPORTS 2026-12-07 #53: a one-variant `matches!` that is the whole
/// body of a `-> bool` fn is a predicate named for its variant, not a dispatch
/// a sibling's variant set can show to be missing an arm. The same `matches!`
/// inside a longer body still pairs.
#[test]
fn a_whole_body_one_variant_matches_is_a_predicate() {
    let (dir, cache) = scratch_cached("div-whole-body-predicate");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub enum Node { Str(String), Star, Int(i64) }

pub fn is_str(n: &Option<Node>) -> bool {
    matches!(n, Some(Node::Str(_)))
}

pub fn name_of(n: &Option<Node>) -> String {
    match n {
        Some(Node::Str(s)) => s.clone(),
        Some(Node::Star) => "*".into(),
        _ => String::new(),
    }
}

pub fn weight(n: &Option<Node>) -> usize {
    let named = matches!(n, Some(Node::Str(_)));
    if named { 2 } else { 1 }
}
"#,
    )
    .unwrap();
    let out = run_in(&dir, &cache, &["divergence", "Node", "--min-score", "0"]);
    assert!(!out.contains("\tis_str\t"), "{out}");
    assert!(
        out.contains("\tweight\t"),
        "the matches! in a longer body still pairs:\n{out}"
    );
}

/// FIELD_REPORTS 2026-12-07 #54: a match whose catch-all fails with an error
/// that names the value it caught turns the other variants away on purpose;
/// it is not the side of a divergence that forgot them. A catch-all whose
/// error names nothing it caught still is.
#[test]
fn a_catch_all_that_fails_naming_the_value_is_not_the_lean_side() {
    let (dir, cache) = scratch_cached("div-rejecting-catch-all");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub enum Ty { Node, Str, List, Embedded }

pub fn null_test(t: &Ty) -> Result<&'static str, String> {
    match t {
        Ty::List => Ok("is_empty"),
        Ty::Node | Ty::Str => Ok("is_none"),
        other => Err(format!("{} compared with NULL", other.name())),
    }
}

pub fn is_a(t: &Ty) -> Result<&'static str, String> {
    match t {
        Ty::Node => Ok("node"),
        Ty::List => Ok("list"),
        t => return Err(format!("IsA of {}", t.name())),
    }
}

pub fn cast(from: &Ty, to: &Ty) -> Result<&'static str, String> {
    match (from, to) {
        (Ty::Node, Ty::Embedded) => Ok("cast"),
        _ => unreachable!("cast to {}", to.name()),
    }
}

pub fn passed_as(t: &Ty) -> Result<&'static str, String> {
    match t {
        Ty::Node => Ok("&mut"),
        _ => Err("unsupported".to_string()),
    }
}
"#,
    )
    .unwrap();
    let out = run_in(&dir, &cache, &["divergence", "Ty", "--min-score", "0"]);
    let rows: Vec<&str> = out.lines().filter(|l| l.contains('\t')).collect();
    let lean = |f: &str| rows.iter().any(|r| r.split('\t').nth(3) == Some(f));
    assert!(!lean("is_a"), "{out}");
    assert!(!lean("cast"), "{out}");
    assert!(
        lean("passed_as"),
        "an error naming nothing it caught is still an omission:\n{out}"
    );
}

/// FIELD_REPORTS 2026-12-07 #55: a file whose leading comments say
/// `@generated` is never edited, so two of its bodies alike are no finding for
/// `clones` or `near-clones`. The same bodies in a hand-written file are, and
/// so is a hand-written copy of a generated body.
#[test]
fn bodies_alike_only_inside_generated_files_are_not_replication() {
    let body = |table: &str, name: &str| {
        format!(
            "pub fn {name}(d: &D, n: usize) -> Result<usize, E> {{\n    \
             let rows = d.query(\"DELETE FROM item WHERE kind = '{table}' AND age > ?\", n)?;\n    \
             let logged = d.audit(\"purge\", rows)?;\n    \
             Ok(rows + logged)\n}}\n"
        )
    };
    // One table, a different predicate each: two tables would be no pair at
    // all (FIELD_REPORTS 2026-12-17 #111).
    let (dir, cache) = scratch_cached("generated-replication");
    std::fs::write(dir.join("src/lib.rs"), "mod gen;\nmod hand;\n").unwrap();
    std::fs::write(
        dir.join("src/gen.rs"),
        format!(
            "// @generated by a test generator.\n// Do not edit.\n\n{}{}{}",
            body("users", "purge_users"),
            body("orders", "purge_orders"),
            body("carts", "drop_carts").replace("drop_carts", "drop_carts_a")
                + &body("carts", "drop_carts_b"),
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("src/hand.rs"),
        format!(
            "{}{}",
            body("people", "purge_people"),
            body("teams", "purge_teams")
        ),
    )
    .unwrap();
    let near = run_in(&dir, &cache, &["near-clones", "--min-score", "0"]);
    let rows: Vec<&str> = near.lines().filter(|l| l.contains('\t')).collect();
    assert!(
        !rows
            .iter()
            .any(|r| r.contains("src/gen.rs:") && !r.contains("src/hand.rs:")),
        "a pair inside the generated file:\n{near}"
    );
    for at in ["src/hand.rs:1\t", "src/hand.rs:6\t"] {
        assert!(
            rows.iter().any(|r| r.contains(at)),
            "the hand-written copy at {at} stays:\n{near}"
        );
    }
    let clones = run_in(&dir, &cache, &["clones", "--min-score", "0"]);
    assert!(
        !clones.contains("drop_carts"),
        "a group inside the generated file:\n{clones}"
    );
    // A marker further down is not a header.
    std::fs::write(
        dir.join("src/gen.rs"),
        format!(
            "{}// This file is not @generated.\n{}",
            body("users", "purge_users"),
            body("orders", "purge_orders")
        ),
    )
    .unwrap();
    let near = run_in(&dir, &cache, &["near-clones", "--min-score", "0"]);
    assert!(
        near.lines().any(|r| r.matches("src/gen.rs:").count() == 2),
        "a marker below the first line of code does not make a file generated:\n{near}"
    );
}

/// FIELD_REPORTS 2026-12-07 #56: the fns prost-build writes for every enum,
/// in a file that says `@generated`, are no edit anybody can make. Counted
/// in the summary, not listed.
#[test]
fn dead_fns_in_a_generated_file_are_counted_not_listed() {
    let out = ur_all(&["--root", DEADCODE_FIXTURE, "dead-code"]);
    assert!(!out.contains("str_name\ttests/"), "{out}");
    assert!(!out.contains("::as_str_name\t"), "{out}");
    assert!(out.contains("2 in generated file(s) not listed"), "{out}");
}

/// FIELD_REPORTS 2026-12-07 #57: numbers of different things that share only
/// `Id` are listed below the gate however many there are; one doc sentence
/// over two of them is evidence and keeps the cluster gating.
#[test]
fn differently_named_ids_need_evidence_to_gate() {
    let (dir, cache) = scratch_cached("concepts-generic-ids");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub mod world { pub struct RequestId(pub u64); pub struct ProposalId(pub u64); }\n\
         pub mod node { pub struct WriteId(u64); }\n\
         pub mod types { pub struct NodeId(u64); }\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["concepts", "--kind", "newtype"]);
    let row = text
        .lines()
        .find(|l| l.starts_with("newtype\t"))
        .unwrap_or_else(|| panic!("expected a newtype cluster:\n{text}"));
    let score: f64 = row.split('\t').nth(1).unwrap().parse().unwrap();
    assert!(score < 0.70, "{row}");
    assert!(row.contains("\tgeneric\t"), "{row}");

    std::fs::write(
        dir.join("src/lib.rs"),
        "pub mod a { /// The number a member is known by in the group.\n pub struct MemberId(pub u64); }\n\
         pub mod b { /// The number a member is known by in the group.\n pub struct PeerId(pub u64); }\n\
         pub mod c { pub struct NodeId(u64); }\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["concepts", "--kind", "newtype"]);
    let row = text
        .lines()
        .find(|l| l.starts_with("newtype\t"))
        .unwrap_or_else(|| panic!("expected a newtype cluster:\n{text}"));
    let score: f64 = row.split('\t').nth(1).unwrap().parse().unwrap();
    assert!(score >= 0.70, "{row}");
}

/// FIELD_REPORTS 2026-12-08 #59: (a) a catch-all that returns a call passing
/// its binding to a helper whose whole body is one `Err(…)` rejects on
/// purpose; (b) a word most fns of the scope carry (`create_`) is no kinship.
#[test]
fn a_rejecting_helper_and_a_scope_wide_word_are_no_divergence() {
    let out = ur_all(&["--root", DIV, "divergence", "Node"]);
    let rows = rows_of(out.as_bytes());
    assert!(!rows.iter().any(|r| r.contains("\tText\t")), "{out}");
    assert!(!rows.iter().any(|r| r.contains("name+scope")), "{out}");
    assert!(
        rows.iter().all(|r| r
            .split('\t')
            .next()
            .and_then(|s| s.parse::<f64>().ok())
            .is_some_and(|s| s < 0.45)),
        "{out}"
    );
}

/// FIELD_REPORTS 2026-12-08 #60: `T::read(c)` with `T: Item` runs the
/// workspace's impls of `Item::read`, which parse bytes in hand: `decode`,
/// not `io`. #61: `attrs.expect(b'r')` is `Attrs::expect`, no panic; and
/// `Err(_) => unreachable!(…)` is a panic, which `panics` reports, not a
/// swallow.
#[test]
fn a_trait_read_a_workspace_expect_and_a_panicking_err_arm() {
    let out = ur_all(&["--root", SWALLOWS_FIXTURE, "error-swallows"]);
    let next = out
        .lines()
        .find(|l| l.contains("\twire::Iter::next\t"))
        .unwrap_or_else(|| panic!("{out}"));
    assert!(next.contains("\tdecode\t"), "{next}");
    assert!(!out.contains("\twire::key_len\t"), "{out}");

    let out = ur_all(&["--root", SWALLOWS_FIXTURE, "panics"]);
    assert!(
        !out.lines()
            .any(|l| l.starts_with(".expect\t") && l.contains("wire::nonce")),
        "{out}"
    );
    assert!(
        out.lines()
            .any(|l| l.starts_with("unreachable!\t") && l.contains("wire::key_len")),
        "{out}"
    );
}

/// FIELD_REPORTS 2026-12-08 #63: `constant_flag` reads `Flag` and
/// `constant_text` reads `Text`; the text reader leaving `Flag` to its
/// catch-all is its specification, not a forgotten arm.
#[test]
fn readers_named_for_their_own_kinds_are_no_twins() {
    let out = ur_all(&["--root", DIV, "divergence", "Value"]);
    assert!(rows_of(out.as_bytes()).is_empty(), "{out}");
}

/// FIELD_REPORTS 2026-12-08 #64: `s.wants_client_input()` on `let s =
/// Session::new()` (or a `s: &Session` parameter) runs `Session`'s method
/// only, so `Pooled`'s same-named method with no caller is dead. A call on a
/// receiver of unknown type still keeps every method of the name alive.
#[test]
fn a_call_on_a_local_of_known_type_keeps_only_that_types_method() {
    let out = ur_all(&["--root", DEADCODE_FIXTURE, "dead-code"]);
    assert!(
        out.contains("machines::Pooled::wants_client_input\t"),
        "{out}"
    );
    assert!(
        !out.contains("machines::Session::wants_client_input\t"),
        "{out}"
    );
    assert!(!out.contains("::wants_server_input\t"), "{out}");
}

/// FIELD_REPORTS 2026-12-08 #66: a project that names every host-command
/// builder `<what>_cmd` splits that convention by signature; four unrelated
/// builders that happen to share one signature are its members, not a
/// duplicated concept, once the word's family across signatures is large.
#[test]
fn a_small_signature_of_a_large_name_word_family_does_not_gate() {
    let (dir, cache) = scratch_cached("concepts-cmd-family");
    let mut src = String::new();
    for m in ["apply", "probe", "collect"] {
        src.push_str(&format!("pub mod {m} {{\n"));
        for i in 0..9 {
            src.push_str(&format!(
                "    pub fn {m}_step{i}_cmd(unit: &str) -> String {{ format!(\"{m} {i} {{unit}}\") }}\n"
            ));
        }
        src.push_str("}\n");
    }
    src.push_str(
        "pub mod certs { pub fn issue_cmd(lineage: &str, domains: &[String]) -> String { format!(\"certbot {lineage} {}\", domains.join(\",\")) } }\n\
         pub mod repos { pub fn mirrors_cmd(repo: &str, urls: &[String]) -> String { format!(\"dnf {repo} {}\", urls.len()) } }\n\
         pub mod files { pub fn remove_cmd(root: &str, names: &[String]) -> String { format!(\"rm {root} {}\", names.concat()) } }\n\
         pub mod tools { pub fn check_cmd(tool: &str, sums: &[String]) -> String { format!(\"sha256sum {tool} {}\", sums.first().map_or(\"\", |s| s)) } }\n",
    );
    std::fs::write(dir.join("src/lib.rs"), src).unwrap();
    let text = run_in(&dir, &cache, &["concepts", "--kind", "signature"]);
    let row = text
        .lines()
        .find(|l| l.starts_with("signature\t") && l.contains("&[String]"))
        .unwrap_or_else(|| panic!("expected the four-member cluster, listed:\n{text}"));
    let score: f64 = row.split('\t').nth(1).unwrap().parse().unwrap();
    assert!(score < 0.70, "{row}");
    assert!(row.contains("\ttaxonomy\t"), "{row}");
}

/// FIELD_REPORTS 2026-12-09 #72: bindgen writes four accessors per C
/// bitfield, so a struct of five one-bit fields carries five `<field>_raw` of
/// one signature. In a file that says `@generated` nobody can make the one
/// declaration the row asks for: counted in the summary, not listed. The
/// same five in a hand-written file still cluster.
#[test]
fn a_concept_cluster_wholly_in_a_generated_file_is_counted_not_listed() {
    let accessors = (1..=5)
        .map(|n| {
            format!(
                "    pub unsafe fn dummy{n}_raw(this: *const Self) -> ::core::ffi::c_uint {{\n        \
                 unsafe {{ Self::get_bit(this, {n}) }}\n    }}\n"
            )
        })
        .collect::<String>();
    let body = format!(
        "pub struct DBusError {{ pub bits: u8 }}\n\
         impl DBusError {{\n    \
         unsafe fn get_bit(this: *const Self, i: u32) -> ::core::ffi::c_uint {{\n        \
         unsafe {{ ((*this).bits as u32 >> i) & 1 }}\n    }}\n{accessors}}}\n"
    );
    let (dir, cache) = scratch_cached("concepts-generated");
    std::fs::write(dir.join("src/lib.rs"), "pub mod bindings;\n").unwrap();
    std::fs::write(dir.join("src/bindings.rs"), &body).unwrap();
    let hand = run_in(&dir, &cache, &["concepts", "--kind", "signature"]);
    assert!(
        hand.contains("DBusError::dummy1_raw\t"),
        "hand-written, the five cluster:\n{hand}"
    );
    std::fs::write(
        dir.join("src/bindings.rs"),
        format!("// @generated by a test generator: do not edit.\n\n{body}"),
    )
    .unwrap();
    let generated = run_in(&dir, &cache, &["concepts", "--kind", "signature"]);
    assert!(
        !generated.contains("dummy1_raw"),
        "a cluster wholly in a generated file:\n{generated}"
    );
    assert!(
        generated.contains("1 cluster(s) wholly in generated file(s) not listed"),
        "{generated}"
    );
}

/// FIELD_REPORTS 2026-12-09 #71: two crates each define a `Value`. A match
/// naming only `Int` fits the smaller one best, but the file imports its own
/// crate's five-variant enum: it is 1/5, not 1/2 of a stranger's. A file that
/// imports the other crate's `Value` is scored against that one.
#[test]
fn a_match_is_scored_against_the_enum_its_file_imports() {
    let (dir, cache) = scratch_cached("coverage-imported-enum");
    let put = |p: &str, src: &str| {
        let path = dir.join(p);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, src).unwrap();
    };
    put("src/lib.rs", "");
    put(
        "crates/rdnf-conf/src/lib.rs",
        "pub mod option;\npub mod main_conf;\n",
    );
    put(
        "crates/rdnf-conf/src/option.rs",
        "pub enum Value { Bool(bool), Int(i64), Float(f64), Str(String), List(Vec<String>) }\n",
    );
    put(
        "crates/rdnf-conf/src/main_conf.rs",
        "use crate::option::{Value};\n\n\
         pub fn int(v: Option<&Value>) -> i64 {\n    \
         match v {\n        Some(Value::Int(i)) => *i,\n        _ => 0,\n    }\n}\n",
    );
    put("crates/rdnf-swdb/src/lib.rs", "pub mod sqlite;\n");
    put(
        "crates/rdnf-swdb/src/sqlite.rs",
        "pub enum Value { Text(String), Int(i64) }\n",
    );
    put(
        "crates/rdnf-hist/src/lib.rs",
        "use rdnf_swdb::sqlite::Value;\n\n\
         pub fn rowid(v: &Value) -> i64 {\n    \
         match v {\n        Value::Int(i) => *i,\n        _ => 0,\n    }\n}\n",
    );
    let out = run_in(&dir, &cache, &["enum-coverage", "Value"]);
    let row = |file: &str| {
        out.lines()
            .find(|l| l.contains(file))
            .unwrap_or_else(|| panic!("no row at {file}:\n{out}"))
            .to_string()
    };
    let own = row("rdnf-conf/src/main_conf.rs");
    assert!(
        own.contains("1/5") && !own.contains("Text"),
        "scored against its own crate's enum:\n{out}"
    );
    let ext = row("rdnf-hist/src/lib.rs");
    assert!(
        ext.contains("1/2") && ext.contains("Text"),
        "scored against the imported crate's enum:\n{out}"
    );
}

/// FIELD_REPORTS 2026-12-09 #73: `use fleetpicket_state::Level` names the
/// package `fleetpicket-state`, which lives in `crates/state`. Matched by
/// directory it resolved to nothing, and the fallback scored an exhaustive
/// match against prost's generated four-variant `Level`. The package name
/// decides; a site no `use` or crate settles makes no row.
#[test]
fn a_use_resolves_by_package_name_and_an_unsettled_site_makes_no_row() {
    let (dir, cache) = scratch_cached("coverage-package-name");
    let put = |p: &str, src: &str| {
        let path = dir.join(p);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, src).unwrap();
    };
    let manifest = |name: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n");
    put("src/lib.rs", "");
    put("crates/state/Cargo.toml", &manifest("fleetpicket-state"));
    put(
        "crates/state/src/lib.rs",
        "pub enum Level { Watch, Confirm, Auto }\n",
    );
    put("crates/wire/Cargo.toml", &manifest("fleetpicket-wire"));
    put(
        "crates/wire/src/lib.rs",
        "pub mod generated;\npub mod command;\n",
    );
    put(
        "crates/wire/src/generated.rs",
        "// @generated by prost-build.\n\npub enum Level { Unspecified, Watch, Confirm, Auto }\n",
    );
    put(
        "crates/wire/src/command.rs",
        "use crate::generated::Level;\n\n\
         pub fn code(l: &Level) -> u8 {\n    \
         match l {\n        Level::Watch => 1,\n        Level::Confirm => 2,\n        \
         Level::Auto => 3,\n        _ => 0,\n    }\n}\n",
    );
    put("crates/core/Cargo.toml", &manifest("fleetpicket-core"));
    put(
        "crates/core/src/lib.rs",
        "use fleetpicket_state::Level;\n\n\
         pub fn permits(l: &Level) -> bool {\n    \
         match l {\n        Level::Watch => false,\n        Level::Confirm => true,\n        \
         Level::Auto => true,\n    }\n}\n",
    );
    put("crates/net/Cargo.toml", &manifest("fleetpicket-net"));
    put(
        "crates/net/src/lib.rs",
        "pub fn watching(l: &fleetpicket_state::Level) -> bool {\n    \
         match l {\n        fleetpicket_state::Level::Watch => true,\n        \
         fleetpicket_state::Level::Confirm => false,\n        _ => false,\n    }\n}\n",
    );
    let out = run_in(&dir, &cache, &["enum-coverage", "Level"]);
    assert!(
        !out.contains("crates/core/src/lib.rs"),
        "exhaustive over the package it imports:\n{out}"
    );
    assert!(
        !out.contains("crates/net/src/lib.rs"),
        "no use and no Level of its own: unsettled, no row:\n{out}"
    );
    assert!(
        out.lines()
            .any(|l| l.contains("crates/wire/src/command.rs") && l.contains("3/4")),
        "the generated enum is still the one its own crate imports:\n{out}"
    );
}

/// FIELD_REPORTS 2026-12-09 #74: `libc::unlink(…)` reaches the `libc`
/// crate's fn, never the tree's own `unlink`, however unique that name is
/// here: a lead, not a resolution, and gone under `--min-confidence`.
#[test]
fn a_call_through_another_crates_path_is_no_resolved_caller() {
    let out = ur_all(&["--root", SWALLOWS_FIXTURE, "callers", "unlink"]);
    assert!(
        out.lines()
            .any(|l| l.starts_with("tmpfile\tlibc::unlink\theuristic\t")),
        "{out}"
    );
    assert!(
        out.lines().any(|l| l.contains("\tunlink\tresolved\t")),
        "the tree's own calls stay resolved:\n{out}"
    );
    let sure = ur_all(&[
        "--root",
        SWALLOWS_FIXTURE,
        "callers",
        "unlink",
        "--min-confidence",
        "resolved",
    ]);
    assert!(!sure.contains("libc::unlink"), "{sure}");
}

/// FIELD_REPORTS 2026-12-09 #80: a process rig nothing depends on, used only
/// by its own tests, declares itself test support in its manifest and is
/// left out of a production scan, named like a dev-dependency harness.
#[test]
fn a_crate_declared_test_support_is_out_of_the_production_scan() {
    let (dir, cache) = scratch_cached("declared-test-support");
    let put = |p: &str, src: &str| {
        let path = dir.join(p);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, src).unwrap();
    };
    std::fs::remove_file(dir.join("src/lib.rs")).ok();
    put(
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/app\", \"crates/rig\"]\n",
    );
    put(
        "crates/app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n",
    );
    put(
        "crates/app/src/main.rs",
        "fn main() {\n    let _ = std::fs::remove_file(\"/tmp/app.lock\");\n}\n",
    );
    let rig_manifest = |declared: bool| {
        format!(
            "[package]\nname = \"rig\"\nversion = \"0.1.0\"\n{}\
             [dependencies]\napp = {{ path = \"../app\" }}\n",
            if declared {
                "[package.metadata.unruster]\nrole = \"test-support\"\n"
            } else {
                ""
            }
        )
    };
    put("crates/rig/Cargo.toml", &rig_manifest(false));
    put(
        "crates/rig/src/lib.rs",
        "pub struct Daemon { pub child: std::process::Child }\n\
         impl Drop for Daemon {\n    fn drop(&mut self) {\n        self.child.kill().ok();\n    }\n}\n",
    );
    let before = run_in(&dir, &cache, &["error-swallows", "--top", "0"]);
    assert!(before.contains("crates/rig/src/lib.rs"), "{before}");
    put("crates/rig/Cargo.toml", &rig_manifest(true));
    let after = run_in(&dir, &cache, &["error-swallows", "--top", "0"]);
    assert!(!after.contains("crates/rig/src/lib.rs"), "{after}");
    assert!(after.contains("crates/app/src/main.rs"), "{after}");
    let all = run_in(
        &dir,
        &cache,
        &["error-swallows", "--top", "0", "--scope", "all"],
    );
    assert!(all.contains("crates/rig/src/lib.rs"), "{all}");
}

/// FIELD_REPORTS 2026-12-09 #83: `edit_request::Edit::A` names the module
/// its `Edit` lives in, another crate's generated code the tree cannot see;
/// the bare `Edit` the file imports is a different enum the arms only
/// construct. The site is not scored against it. A qualifier naming a
/// visible module is still scored against that module's enum.
#[test]
fn a_qualified_variant_path_is_scored_against_its_own_module() {
    let (dir, cache) = scratch_cached("coverage-qualified");
    let arms: String = ["A", "B", "C", "D", "E", "F", "G"]
        .iter()
        .map(|v| format!("            Some(edit_request::Edit::{v}(v)) => Edit::{v}(v),\n"))
        .collect();
    std::fs::write(
        dir.join("src/lib.rs"),
        format!(
            "mod model {{\n    pub enum Edit {{ A(u8), B(u8), C(u8), D(u8), E(u8), F(u8), G(u8), H(u8), Station(u8) }}\n}}\n\
             mod services {{\n    use crate::model::Edit;\n    use gen::edit_request;\n    \
             pub fn map(e: Option<edit_request::Edit>) -> Option<Edit> {{\n        let edit = match e {{\n{arms}\
                         Some(edit_request::Edit::H(v)) if v > 9 => Edit::Station(v),\n            \
             Some(edit_request::Edit::H(v)) => Edit::H(v),\n            None => return None,\n        }};\n        \
             Some(edit)\n    }}\n    \
             pub fn station(e: &crate::model::Edit) -> bool {{\n        match e {{\n            \
             crate::model::Edit::Station(_) => true,\n            model::Edit::A(_) => false,\n            \
             _ => false,\n        }}\n    }}\n}}\n"
        ),
    )
    .unwrap();
    let out = run_in(&dir, &cache, &["enum-coverage", "Edit"]);
    assert!(
        !out.contains("services::map"),
        "scored against an enum it only constructs:\n{out}"
    );
    assert!(
        out.lines()
            .any(|l| l.contains("services::station") && l.contains("2/9")),
        "a visible module's enum is still the measure:\n{out}"
    );
}

/// FIELD_REPORTS 2026-12-09 #84: once a crate declares itself test support,
/// the waivers written while it was production earn nothing in the gate.
/// `waivers --orphaned` lists them and `--remove --write` clears them,
/// rather than dropping them from the ledger unseen.
#[test]
fn waivers_left_in_a_crate_declared_test_support_are_orphaned() {
    let (dir, cache) = scratch_cached("declared-test-support-waivers");
    let put = |p: &str, src: &str| {
        let path = dir.join(p);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, src).unwrap();
    };
    std::fs::remove_file(dir.join("src/lib.rs")).ok();
    put(
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/app\", \"crates/rig\"]\n",
    );
    put(
        "crates/app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n",
    );
    put("crates/app/src/main.rs", "fn main() {}\n");
    put(
        "crates/rig/Cargo.toml",
        "[package]\nname = \"rig\"\nversion = \"0.1.0\"\n\
         [package.metadata.unruster]\nrole = \"test-support\"\n\
         [dependencies]\napp = { path = \"../app\" }\n",
    );
    put(
        "crates/rig/src/lib.rs",
        "pub struct Daemon { pub child: std::process::Child }\n\
         impl Drop for Daemon {\n    fn drop(&mut self) {\n        \
         // unruster: ok(error-swallows/.ok) 2026-12-09 — a harness ends what it started\n        \
         self.child.kill().ok();\n    }\n}\n",
    );
    let listed = run_in(&dir, &cache, &["waivers", "--orphaned"]);
    assert!(
        listed.contains("crates/rig/src/lib.rs:4"),
        "listed as orphaned:\n{listed}"
    );
    run_in(
        &dir,
        &cache,
        &["waivers", "--orphaned", "--remove", "--write"],
    );
    let src = std::fs::read_to_string(dir.join("crates/rig/src/lib.rs")).unwrap();
    assert!(!src.contains("unruster: ok"), "{src}");
}

/// FIELD_REPORTS 2026-12-09 #85: a build tool with `src/main.rs` stays in
/// the production scan when another crate's test dev-depends on its library;
/// a library harness dev-depended on the same way is still left out.
#[test]
fn a_crate_with_a_binary_stays_production_under_a_dev_edge() {
    let (dir, cache) = scratch_cached("binary-under-dev-edge");
    let put = |p: &str, src: &str| {
        let path = dir.join(p);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, src).unwrap();
    };
    std::fs::remove_file(dir.join("src/lib.rs")).ok();
    put("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n");
    put(
        "crates/server/Cargo.toml",
        "[package]\nname = \"server\"\nversion = \"0.1.0\"\n[dependencies]\ncatalog = { path = \"../catalog\" }\n",
    );
    put("crates/server/src/main.rs", "fn main() {}\n");
    put(
        "crates/catalog/Cargo.toml",
        "[package]\nname = \"catalog\"\nversion = \"0.1.0\"\n\
         [dev-dependencies]\nsql-gen = { path = \"../sql-gen\" }\nkit = { path = \"../kit\" }\n",
    );
    put("crates/catalog/src/lib.rs", "pub fn table() {}\n");
    put(
        "crates/sql-gen/Cargo.toml",
        "[package]\nname = \"sql-gen\"\nversion = \"0.1.0\"\n",
    );
    put("crates/sql-gen/src/lib.rs", "pub fn outputs() {}\n");
    put(
        "crates/sql-gen/src/main.rs",
        "fn main() {\n    let _ = std::fs::remove_file(\"out.rs\");\n}\n",
    );
    put(
        "crates/kit/Cargo.toml",
        "[package]\nname = \"kit\"\nversion = \"0.1.0\"\n",
    );
    put(
        "crates/kit/src/lib.rs",
        "pub fn clean() {\n    let _ = std::fs::remove_file(\"kit.tmp\");\n}\n",
    );
    let out = run_in(&dir, &cache, &["error-swallows", "--top", "0"]);
    assert!(out.contains("crates/sql-gen/src/main.rs"), "{out}");
    assert!(!out.contains("crates/kit/src/lib.rs"), "{out}");
}

/// FIELD_REPORTS 2026-12-09 #86 and #87: a qualified query through a hyphenated
/// package (`tq_auth::derived` for `crates/tq-auth`) keeps the production sites
/// that spell it out alongside the bare calls in the crate's own tests, and the
/// closing note names the module of the item asked about, not a private
/// homonym's.
#[test]
fn a_qualified_query_through_a_hyphenated_package_keeps_every_site() {
    let (dir, cache) = scratch_cached("hyphenated-package-callers");
    let put = |p: &str, src: &str| {
        let path = dir.join(p);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, src).unwrap();
    };
    std::fs::remove_file(dir.join("src/lib.rs")).ok();
    put("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n");
    put(
        "crates/tq-auth/Cargo.toml",
        "[package]\nname = \"tq-auth\"\nversion = \"0.1.0\"\n",
    );
    put(
        "crates/tq-auth/src/lib.rs",
        "pub fn mac(k: u8) -> u8 { k }\n\
         pub fn derived(k: u8) -> u8 { k + 1 }\n\
         #[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn same() {\n        \
         assert_eq!(derived(1), derived(1));\n        assert_eq!(derived(2), 3);\n    }\n}\n",
    );
    put(
        "crates/app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\ntq-auth = { path = \"../tq-auth\" }\n",
    );
    put(
        "crates/app/src/main.rs",
        "mod a;\nmod b;\nmod c;\nmod media;\nfn main() { a::go(); b::go(); c::go(); media::go(); }\n",
    );
    put(
        "crates/app/src/a.rs",
        "pub fn go() -> u8 { tq_auth::derived(1) + tq_auth::mac(1) }\n",
    );
    put(
        "crates/app/src/b.rs",
        "pub fn go() -> u8 { tq_auth::derived(2) + tq_auth::mac(2) }\n",
    );
    put(
        "crates/app/src/c.rs",
        "pub fn go() -> u8 { tq_auth::mac(3) }\n",
    );
    put(
        "crates/app/src/media.rs",
        "fn mac(x: u8) -> u8 { x }\npub fn go() -> u8 { mac(4) }\n",
    );
    let out = run_in(&dir, &cache, &["callers", "tq_auth::derived"]);
    assert!(out.contains("crates/app/src/a.rs:1"), "{out}");
    assert!(out.contains("crates/app/src/b.rs:1"), "{out}");
    assert!(out.contains("crates/tq-auth/src/lib.rs:8"), "{out}");
    let out = run_in(&dir, &cache, &["callers", "tq_auth::mac"]);
    assert!(!out.contains("media"), "{out}");
    assert!(out.contains("every caller is outside"), "{out}");
}

/// FIELD_REPORTS 2026-12-09 #90: a helper a dispatcher calls only from the
/// arm naming exactly the helper's variants is its delegate, not a sibling
/// that forgot the rest; a helper called from an arm naming a variant it does
/// not handle still pairs.
#[test]
fn a_delegate_called_only_for_its_own_variants_is_no_divergence() {
    let (dir, cache) = scratch_cached("delegate-divergence");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub enum Stmt { Select, Insert, Update, Delete, Merge, Other }\n\
         pub struct Planner;\n\
         impl Planner {\n\
         \x20   fn select(&mut self) -> u8 { 1 }\n\
         \x20   /// Writes: `INSERT`, `UPDATE`, `DELETE`.\n\
         \x20   fn write(&mut self, s: &Stmt) -> u8 {\n\
         \x20       match s {\n\
         \x20           Stmt::Insert => 2,\n\
         \x20           Stmt::Update => 3,\n\
         \x20           Stmt::Delete => 4,\n\
         \x20           _ => 0,\n\
         \x20       }\n\
         \x20   }\n\
         }\n\
         pub fn plan(s: &Stmt) -> u8 {\n\
         \x20   let mut p = Planner;\n\
         \x20   match s {\n\
         \x20       Stmt::Select => p.select(),\n\
         \x20       Stmt::Insert | Stmt::Update | Stmt::Delete => p.write(s),\n\
         \x20       _ => 0,\n\
         \x20   }\n\
         }\n\
         pub enum Op { Read, Add, Sub, Mul, Other }\n\
         /// Sums, differences and reads.\n\
         fn arith(op: &Op) -> u8 {\n\
         \x20   match op {\n\
         \x20       Op::Add => 1,\n\
         \x20       Op::Sub => 2,\n\
         \x20       Op::Read => 4,\n\
         \x20       _ => 0,\n\
         \x20   }\n\
         }\n\
         pub fn eval(op: &Op) -> u8 {\n\
         \x20   match op {\n\
         \x20       Op::Read => 3,\n\
         \x20       Op::Add | Op::Sub | Op::Mul => arith(op),\n\
         \x20       _ => 0,\n\
         \x20   }\n\
         }\n",
    )
    .unwrap();
    let out = run_in(&dir, &cache, &["divergence", "Stmt"]);
    assert!(
        !rows_of(out.as_bytes())
            .iter()
            .any(|r| r.contains("Planner::write")),
        "{out}"
    );
    // `Mul` reaches `arith`, which does not handle it.
    let out = run_in(&dir, &cache, &["divergence", "Op"]);
    assert!(
        rows_of(out.as_bytes())
            .iter()
            .any(|r| r.contains("\tarith\t") && r.contains("\teval")),
        "{out}"
    );
}

/// FIELD_REPORTS 2026-12-10 #92: a file reached only through a
/// `#[cfg(test)] mod compat;` line is test code, and so is what it reaches;
/// a file an ungated `mod` line reaches stays production.
#[test]
fn a_file_behind_a_cfg_test_mod_line_is_out_of_the_production_scan() {
    let (dir, cache) = scratch_cached("cfg-test-mod-file");
    let put = |p: &str, src: &str| {
        let path = dir.join(p);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, src).unwrap();
    };
    std::fs::remove_file(dir.join("src/lib.rs")).ok();
    put(
        "src/main.rs",
        "#[cfg(test)]\nmod compat;\nmod work;\nfn main() { work::run(); }\n",
    );
    put(
        "src/compat.rs",
        "mod inner;\nfn json(s: &str) -> u32 { s.parse().unwrap() }\n\
         #[test]\nfn parses() { assert_eq!(json(\"1\"), inner::one()); }\n",
    );
    put(
        "src/compat/inner.rs",
        "pub fn one() -> u32 { \"1\".parse().unwrap() }\n",
    );
    put(
        "src/work.rs",
        "pub fn run() -> u32 { \"2\".parse().unwrap() }\n",
    );
    let out = run_in(&dir, &cache, &["panics", "--top", "0"]);
    assert!(out.contains("src/work.rs"), "{out}");
    assert!(!out.contains("src/compat.rs"), "{out}");
    assert!(!out.contains("src/compat/inner.rs"), "{out}");
    let all = run_in(&dir, &cache, &["panics", "--top", "0", "--scope", "all"]);
    assert!(all.contains("src/compat.rs"), "{all}");
}

/// FIELD_REPORTS 2026-12-10 #93: the closing line of `--orphaned --remove`
/// counts the waivers left alone, not the notes about them: one note speaks
/// for every below-threshold waiver at once.
#[test]
fn the_remove_summary_counts_waivers_left_alone_not_notes() {
    let (dir, cache) = scratch_cached("remove-left-alone-count");
    std::fs::write(
        dir.join("src/lib.rs"),
        "// unruster: ok(panics/.expect) 2026-12-10 — set by the caller\n\
         pub fn a(x: Option<u8>) -> u8 {\n    x.expect(\"set\")\n}\n\
         // unruster: ok(panics/.expect) 2026-12-10 — set by the caller\n\
         pub fn b(x: Option<u8>) -> u8 {\n    x.expect(\"set\")\n}\n\
         // unruster: ok(panics/.unwrap) 2026-12-10 — nothing left to waive\n\
         pub fn c(x: u8) -> u8 {\n    x\n}\n",
    )
    .unwrap();
    let out = run_in(&dir, &cache, &["waivers", "--orphaned", "--remove"]);
    assert!(out.contains("2 waiver(s) still suppressing"), "{out}");
    assert!(
        out.contains("(1 waiver(s) would be removed; 2 left alone"),
        "{out}"
    );
}

/// FIELD_REPORTS 2026-12-10 #94: a call written by its full path credits the
/// one fn it names, however many other fns share its last name; a full path
/// to a fn that checks nothing credits nothing.
#[test]
fn validation_drift_credits_a_check_reached_through_a_full_path() {
    let (dir, cache) = scratch_cached("valid-full-path");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub mod check {\n\
           pub fn trailer(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(4) }\n\
           pub fn footer(_s: &str) -> Result<u8, E> { Ok(5) }\n\
         }\n\
         pub struct Other;\n\
         impl Other { pub fn trailer(&self) -> u8 { 1 } pub fn footer(&self) -> u8 { 2 } }\n\
         pub struct P;\n\
         impl P {\n\
           pub fn parse_head(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(1) }\n\
           pub fn parse_body(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(2) }\n\
           pub fn parse_tail(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(3) }\n\
           pub fn parse_trailer(s: &str) -> Result<u8, E> { crate::check::trailer(s) }\n\
           pub fn parse_footer(s: &str) -> Result<u8, E> { crate::check::footer(s) }\n\
         }\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["validation-drift", "--min-score", "0"]);
    let rows = rows_of(text.as_bytes());
    assert!(
        !rows.iter().any(|r| r.contains("\tP::parse_trailer\t")),
        "{text}"
    );
    assert!(
        rows.iter().any(|r| r.contains("\tP::parse_footer\t")),
        "{text}"
    );
}

/// A `match` arm that returns an error is a guard on the scrutinee, as an
/// `if` branch is; an `Err(e)` arm handing a failure on is not (found while
/// releasing the fix for FIELD_REPORTS 2026-12-10 #94, in KeyMoot).
#[test]
fn validation_drift_counts_a_match_arm_that_refuses_as_a_guard() {
    let (dir, cache) = scratch_cached("valid-match-arm");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub enum M { Unset, Set }\n\
         pub struct P;\n\
         impl P {\n\
           pub fn parse_head(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(1) }\n\
           pub fn parse_body(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(2) }\n\
           pub fn parse_tail(s: &str) -> Result<u8, E> { if s.is_empty() { return Err(E); } Ok(3) }\n\
           pub fn parse_mode(s: &str) -> Result<u8, E> { let v = match mode(s) { M::Unset => { return Err(E); } M::Set => 1 }; Ok(v) }\n\
           pub fn parse_rest(s: &str) -> Result<u8, E> { let v = match s.parse::<u8>() { Ok(v) => v, Err(e) => return Err(E::from(e)) }; Ok(v) }\n\
         }\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["validation-drift", "--min-score", "0"]);
    let rows = rows_of(text.as_bytes());
    assert!(
        !rows.iter().any(|r| r.contains("\tP::parse_mode\t")),
        "{text}"
    );
    assert!(
        rows.iter().any(|r| r.contains("\tP::parse_rest\t")),
        "{text}"
    );
}

/// FIELD_REPORTS 2026-12-11 #95: the step function of a recursive walker
/// handles exactly the variants the walker recurses on (here through a
/// helper) and does nothing for the rest; the walker's leaf is not missing
/// from it. A lean side whose catch-all does something stays a pair.
#[test]
fn divergence_skips_the_step_function_of_a_recursive_walker() {
    let (dir, cache) = scratch_cached("div-step-fn");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub enum Node { Call(u8), Op(Box<Node>), Not(Box<Node>), Test(Box<Node>), Lit, Star, Col }\n\
         pub struct W;\n\
         impl W {\n\
           fn walk(&mut self, n: &Node, at: usize) -> Option<u8> {\n\
             match n {\n\
               Node::Call(x) => Some(*x),\n\
               Node::Op(i) => self.op(i, at),\n\
               Node::Not(i) => self.walk(i, at + 1),\n\
               Node::Test(i) => self.walk(i, at + 2),\n\
               _ => None,\n\
             }\n\
           }\n\
           fn op(&mut self, n: &Node, at: usize) -> Option<u8> { self.walk(n, at + 3) }\n\
         }\n\
         fn child(n: &Node) -> Option<&Node> {\n\
           match n {\n\
             Node::Op(i) => Some(i),\n\
             Node::Not(i) => Some(i),\n\
             Node::Test(i) => Some(i),\n\
             _ => None,\n\
           }\n\
         }\n\
         fn show(n: &Node) -> String {\n\
           match n {\n\
             Node::Op(i) => show(i),\n\
             Node::Not(i) => show(i),\n\
             Node::Test(i) => show(i),\n\
             _ => String::from(\"?\"),\n\
           }\n\
         }\n\
         pub fn use_all(n: &Node) -> usize { child(n).map_or(0, |_| 1) + show(n).len() }\n",
    )
    .unwrap();
    let text = run_in(
        &dir,
        &cache,
        &["divergence", "--min-score", "0", "--top", "0"],
    );
    let rows = rows_of(text.as_bytes());
    assert!(!rows.iter().any(|r| r.contains("\tchild\t")), "{text}");
    assert!(rows.iter().any(|r| r.contains("\tshow\t")), "{text}");
}

/// FIELD_REPORTS 2026-12-11 #96: a `match (a, b)` whose explicit arms pair
/// two different variants and whose catch-all compares `a` and `b` is a
/// relation: it misses no variant a one-value predicate names. A tuple match
/// whose catch-all rejects (`_ => false`) is no relation and stays a pair.
#[test]
fn divergence_skips_a_relation_between_two_variants() {
    let (dir, cache) = scratch_cached("div-relation");
    std::fs::write(
        dir.join("src/lib.rs"),
        "#[derive(PartialEq)]\n\
         pub enum Act { Stop(u8), Kill(u8), Remove(u8), Drop(u8), RemoveRo(u8), Start(u8), Up(u8) }\n\
         fn takes_down(a: &Act) -> bool {\n\
           matches!(a, Act::Stop(_) | Act::Kill(_) | Act::Remove(_) | Act::Drop(_) | Act::RemoveRo(_))\n\
         }\n\
         fn stands_for(flying: &Act, wanted: &Act) -> bool {\n\
           match (flying, wanted) {\n\
             (Act::Kill(f), Act::Stop(w)) | (Act::Drop(f), Act::Remove(w)) => f == w,\n\
             _ => flying == wanted,\n\
           }\n\
         }\n\
         fn takes_down_pair(a: &Act, b: &Act) -> bool {\n\
           match (a, b) {\n\
             (Act::Kill(_), Act::Stop(_)) | (Act::Drop(_), Act::Remove(_)) => true,\n\
             _ => false,\n\
           }\n\
         }\n\
         pub fn use_all(a: &Act) -> bool { takes_down(a) && stands_for(a, a) && takes_down_pair(a, a) }\n",
    )
    .unwrap();
    let text = run_in(
        &dir,
        &cache,
        &["divergence", "--min-score", "0", "--top", "0"],
    );
    let rows = rows_of(text.as_bytes());
    assert!(!rows.iter().any(|r| r.contains("\tstands_for\t")), "{text}");
    assert!(
        rows.iter().any(|r| r.contains("\ttakes_down_pair\t")),
        "{text}"
    );
}

/// FIELD_REPORTS 2026-12-12 #97: `Self` in a signature is the impl's own
/// type, so two types' `from_pem` constructors are no shared interface; a
/// `self`-taking method returning `Self` does not join receiver-less
/// constructors. Two constructors of one type still cluster.
#[test]
fn concepts_reads_self_as_the_impls_own_type() {
    let (dir, cache) = scratch_cached("concepts-self-type");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub struct KeyFormat;\n\
         pub mod dkim { pub struct DkimKey(usize); impl DkimKey {\n\
           pub fn from_pem(pem: &str) -> Result<Self, super::KeyFormat> { Ok(Self(pem.len())) } } }\n\
         pub mod tls { pub struct Roots(usize); impl Roots {\n\
           pub fn from_pem(pem: &str) -> Result<Self, super::KeyFormat> { Ok(Self(pem.len() + 1)) }\n\
           pub fn webpki_plus_pem(pem: &str) -> Result<Self, super::KeyFormat> { Ok(Self(pem.len() + 2)) }\n\
           pub fn with_pem(self, pem: &str) -> Result<Self, super::KeyFormat> { Ok(Self(self.0 + pem.len())) }\n\
         } }\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["concepts", "--top", "0"]);
    let pem: Vec<String> = rows_of(text.as_bytes())
        .into_iter()
        .filter(|r| r.starts_with("signature") && r.contains("\tpem\t"))
        .collect();
    assert!(!pem.iter().any(|r| r.contains("dkim::DkimKey")), "{text}");
    assert!(!pem.iter().any(|r| r.contains("with_pem")), "{text}");
    assert!(
        pem.iter()
            .any(|r| r.contains("tls::Roots::from_pem") && r.contains("webpki_plus_pem")),
        "{text}"
    );
}

/// FIELD_REPORTS 2026-12-12 #98: the Result `.ok()` drops is the outermost
/// call's; a sync `parse()` decodes text in hand, whatever fetched the text
/// (`form.get("m")`) further up the chain.
#[test]
fn error_swallows_rates_a_parse_by_the_parse_not_its_receiver_chain() {
    let (dir, cache) = scratch_cached("swallow-parse-chain");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub struct Form(Vec<(String, String)>);\n\
         impl Form {\n\
           pub fn get(&self, name: &str) -> &str {\n\
             self.0.iter().find(|(n, _)| n == name).map_or(\"\", |(_, v)| v.as_str())\n\
           }\n\
         }\n\
         pub fn minutes_of(form: &Form) -> Result<i64, String> {\n\
           let m: i64 = form.get(\"m\").trim().parse().ok().filter(|m| *m > 0).ok_or(\"no\")?;\n\
           Ok(m)\n\
         }\n",
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["error-swallows"]);
    let row = rows_of(text.as_bytes())
        .into_iter()
        .find(|r| r.contains("minutes_of"))
        .unwrap_or_else(|| panic!("{text}"))
        .to_string();
    assert!(row.contains("\tdecode\t"), "{row}");
}

/// FIELD_REPORTS 2026-12-12 #99: a Result whose `Err` the fn read one
/// statement up (`r.as_ref().err().map(…)`) is not swallowed by a later
/// fallback unwrap of it; without the earlier look it still gates.
#[test]
fn error_swallows_spares_a_fallback_after_the_error_was_read() {
    let (dir, cache) = scratch_cached("swallow-inspected");
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub struct Roots;\n\
         impl Roots {\n\
           pub fn from_pem_file(p: &str) -> Result<Roots, std::io::Error> { std::fs::read(p).map(|_| Roots) }\n\
           pub fn webpki() -> Roots { Roots }\n\
         }\n\
         pub struct Client { pub roots: Roots, pub refused: Option<String> }\n\
         pub fn with_bundle(bundle: &str) -> Client {\n\
           let roots = Roots::from_pem_file(bundle);\n\
           let refused = roots.as_ref().err().map(|_| format!(\"bad {bundle}\"));\n\
           let roots = roots.unwrap_or_else(|_| Roots::webpki());\n\
           Client { roots, refused }\n\
         }\n\
         pub fn without_look(bundle: &str) -> Client {\n\
           let roots = Roots::from_pem_file(bundle);\n\
           let roots = roots.unwrap_or_else(|_| Roots::webpki());\n\
           Client { roots, refused: None }\n\
         }\n\
         pub fn counted(rs: Vec<Result<u8, std::io::Error>>) -> Vec<u8> {\n\
           let failed = rs.iter().filter(|r| r.is_err()).count();\n\
           let _ = failed;\n\
           rs.into_iter().map(|r| r.unwrap_or_default()).collect()\n\
         }\n",
    )
    .unwrap();
    // Two closures' `r` are two bindings: the second is not looked at.
    let rows = run_in(&dir, &cache, &["error-swallows"]);
    assert!(
        rows.lines()
            .any(|l| l.starts_with(".unwrap_or_default\t0.45\t") && l.contains("\tcounted\t")),
        "{rows}"
    );
    let out = run_in(&dir, &cache, &["audit", "--gating-only"]);
    let swallows: Vec<&str> = out
        .lines()
        .filter(|l| l.starts_with("error-swallows\t"))
        .collect();
    assert!(
        !swallows.iter().any(|l| l.contains("\twith_bundle\t")),
        "{out}"
    );
    assert!(
        swallows.iter().any(|l| l.contains("\twithout_look\t")),
        "{out}"
    );
}

/// FIELD_REPORTS 2026-12-12 #100: a `.map_err(|_| …)` whose Result goes back
/// to the caller (the fn's tail, or under `?`) replaces only the cause; a
/// write failing there does not gate. Kept instead of returned, it does.
#[test]
fn error_swallows_does_not_gate_a_returned_map_err_on_a_write() {
    let (dir, cache) = scratch_cached("swallow-returned-map-err");
    std::fs::write(
        dir.join("src/lib.rs"),
        "use std::io::Write;\n\
         pub struct CurlError(u32, &'static str);\n\
         pub struct Xfer { file: std::fs::File, last: Option<CurlError> }\n\
         impl Xfer {\n\
           pub fn write(&mut self, bytes: &[u8]) -> Result<(), CurlError> {\n\
             self.file.write_all(bytes).map_err(|_| CurlError(23, \"Failure writing output\"))\n\
           }\n\
           pub fn write_q(&mut self, bytes: &[u8]) -> Result<usize, CurlError> {\n\
             self.file.write_all(bytes).map_err(|_| CurlError(23, \"Failure\"))?;\n\
             Ok(bytes.len())\n\
           }\n\
           pub fn write_kept(&mut self, bytes: &[u8]) {\n\
             let r = self.file.write_all(bytes).map_err(|_| CurlError(23, \"Failure\"));\n\
             self.last = r.err();\n\
           }\n\
         }\n",
    )
    .unwrap();
    let out = run_in(&dir, &cache, &["audit", "--gating-only"]);
    let swallows: Vec<&str> = out
        .lines()
        .filter(|l| l.starts_with("error-swallows\t"))
        .collect();
    assert!(
        !swallows.iter().any(|l| l.contains("\tXfer::write\t")),
        "{out}"
    );
    assert!(
        !swallows.iter().any(|l| l.contains("\tXfer::write_q\t")),
        "{out}"
    );
    assert!(
        swallows.iter().any(|l| l.contains("\tXfer::write_kept\t")),
        "{out}"
    );
}

/// FIELD_REPORTS 2026-12-13 #101: two short constructors of different types,
/// each binding one shared helper to its own constants and building its own
/// `Self`, are listed but do not gate as near-clones.
#[test]
fn near_clones_ranks_down_constructors_of_different_types() {
    let (dir, cache) = scratch_cached("near-own-constructors");
    let put = |p: &str, src: &str| {
        let path = dir.join(p);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, src).unwrap();
    };
    put("src/lib.rs", "pub mod font;\n");
    put(
        "src/font/mod.rs",
        "pub mod kern;\npub mod liga;\npub mod otl;\n#[derive(Debug)]\npub struct FontError;\n",
    );
    put(
        "src/font/otl.rs",
        "use std::ops::Range;\npub const PAIR: u16 = 2;\npub const LIGATURE: u16 = 4;\npub const EXTENSION: u16 = 9;\n\
         pub fn feature_subtables(data: &[u8], at: Range<usize>, tag: &[u8; 4], kind: u16, ext: u16) -> Result<Vec<usize>, super::FontError> {\n\
           Ok(vec![data.len() + at.len() + tag.len() + usize::from(kind + ext)])\n}\n",
    );
    for (file, ty, arg, tag, kind) in [
        ("kern", "Kerning", "gpos", "kern", "PAIR"),
        ("liga", "Ligatures", "gsub", "ccmp", "LIGATURE"),
    ] {
        put(
            &format!("src/font/{file}.rs"),
            &format!(
                "use super::otl::{{self, EXTENSION, {kind}}};\nuse super::FontError;\nuse std::ops::Range;\n\
                 pub struct {ty} {{ pub lookups: Vec<usize> }}\n\
                 impl {ty} {{\n\
                   pub fn parse(data: &[u8], {arg}: Range<usize>) -> Result<Self, FontError> {{\n\
                     let lookups = otl::feature_subtables(data, {arg}, b\"{tag}\", {kind}, EXTENSION)?;\n\
                     Ok(Self {{ lookups }})\n\
                   }}\n\
                 }}\n"
            ),
        );
    }
    let listed = run_in(&dir, &cache, &["near-clones"]);
    assert!(listed.contains("Kerning::parse"), "{listed}");
    let gating = run_in(&dir, &cache, &["audit", "--gating-only"]);
    assert!(!gating.contains("near-clones\t"), "{gating}");
}

/// #115: two one-call methods of different types that each bind one shared
/// helper to their own algorithm (`sign_jwt(Algorithm::ES256, …)` and
/// `sign_jwt(Algorithm::RS256, …)`) are listed, not gated: the shared body is
/// already the helper. The same bodies as free fns of two modules still gate.
#[test]
fn near_clones_ranks_down_two_types_binding_one_shared_helper() {
    let (dir, cache) = scratch_cached("near-clones-own-binding");
    let helper = "pub enum Algorithm { ES256, RS256 }\npub struct Value;\n\
         pub fn sign_jwt(_a: Algorithm, _k: &u8, _kid: &str, _c: &Value, _e: &[(&str, Value)]) -> Option<String> { None }\n";
    let body = |alg: &str, text: &str| {
        format!(
            "sign_jwt(Algorithm::{alg}, &self.key, &self.kid, claims, extra_header)\n\
                 .unwrap_or_else(|| panic!(\"{text}\"))"
        )
    };
    std::fs::write(
        dir.join("src/lib.rs"),
        format!(
            "{helper}\
             pub struct Es256Key {{ key: u8, kid: String }}\n\
             pub struct Rs256Key {{ key: u8, kid: String }}\n\
             impl Es256Key {{\n  pub fn sign(&self, claims: &Value, extra_header: &[(&str, Value)]) -> String {{\n    {}\n  }}\n}}\n\
             impl Rs256Key {{\n  pub fn sign(&self, claims: &Value, extra_header: &[(&str, Value)]) -> String {{\n    {}\n  }}\n}}\n",
            body("ES256", "ES256 signing failed: the random number generator"),
            body("RS256", "RS256 signing failed in aws-lc-rs"),
        ),
    )
    .unwrap();
    let listed = run_in(&dir, &cache, &["near-clones"]);
    assert!(listed.contains("Es256Key::sign"), "{listed}");
    let gating = run_in(&dir, &cache, &["audit", "--gating-only"]);
    assert!(!gating.contains("near-clones\t"), "{gating}");

    // Free fns of two modules: not two types' bindings, still gated.
    let free = |alg: &str, text: &str| {
        format!(
            "use super::*;\npub struct Key {{ pub key: u8, pub kid: String }}\n\
             pub fn sign(key: &Key, claims: &Value, extra_header: &[(&str, Value)]) -> String {{\n\
               sign_jwt(Algorithm::{alg}, &key.key, &key.kid, claims, extra_header)\n\
                 .unwrap_or_else(|| panic!(\"{text}\"))\n}}\n"
        )
    };
    std::fs::write(
        dir.join("src/lib.rs"),
        format!("{helper}pub mod es;\npub mod rs;\n"),
    )
    .unwrap();
    std::fs::write(dir.join("src/es.rs"), free("ES256", "ES256 failed: rng")).unwrap();
    std::fs::write(
        dir.join("src/rs.rs"),
        free("RS256", "RS256 failed: aws-lc-rs"),
    )
    .unwrap();
    let gating = run_in(&dir, &cache, &["audit", "--gating-only"]);
    assert!(gating.contains("near-clones\tsign\t"), "{gating}");
}

// ── crate-versions: locked crates against the fleet's list (FIELD_REPORTS 2026-12-15 #102) ──

/// A lock file with one crate off the list (tokio), a git crate at the wrong
/// tag (fleetcrypt), an unlisted crate locked twice (hyper) and an unlisted
/// direct dependency (reqwest).
const CV_LOCK: &str = "version = 4\n\n\
[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\n \"fleetcrypt\",\n \"reqwest\",\n \"serde\",\n \"tokio\",\n]\n\n\
[[package]]\nname = \"fleetcrypt\"\nversion = \"0.8.0\"\nsource = \"git+https://git.example/fleetcrypt?tag=v0.8.0#0123456789abcdef0123456789abcdef01234567\"\n\n\
[[package]]\nname = \"hyper\"\nversion = \"0.14.32\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n\
[[package]]\nname = \"hyper\"\nversion = \"1.7.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n\
[[package]]\nname = \"reqwest\"\nversion = \"0.12.28\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\ndependencies = [\n \"hyper 0.14.32\",\n \"hyper 1.7.0\",\n]\n\n\
[[package]]\nname = \"serde\"\nversion = \"1.0.228\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n\
[[package]]\nname = \"tokio\"\nversion = \"1.47.1\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n";

const CV_LIST: &str =
    "crate \"tokio\" \"1.48.0\" {\n    features \"macros\" \"rt-multi-thread\"\n}\n\
crate \"serde\" \"1.0.228\"\ncrate \"fleetcrypt\" tag=\"v0.9.1\"\n";

/// `<tmp>/unruster-cv-<name>/{fleet/crates.kdl, app/…}`; `config` is the
/// app's `unruster.kdl`, if any. Returns the app's root.
fn cv_repo(name: &str, list: &str, config: Option<&str>) -> std::path::PathBuf {
    let base = std::env::temp_dir().join(format!("unruster-cv-{name}"));
    let _ = std::fs::remove_dir_all(&base);
    let app = base.join("app");
    std::fs::create_dir_all(app.join("src")).unwrap();
    std::fs::create_dir_all(base.join("fleet")).unwrap();
    std::fs::write(base.join("fleet/crates.kdl"), list).unwrap();
    std::fs::write(
        app.join("Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\n\
         tokio = { version = \"1\", features = [\"full\"] }\nserde = \"1\"\nreqwest = \"0.12\"\n",
    )
    .unwrap();
    std::fs::write(app.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(app.join("Cargo.lock"), CV_LOCK).unwrap();
    if let Some(c) = config {
        std::fs::write(app.join("unruster.kdl"), c).unwrap();
    }
    app
}

const CV_CONFIG: &str = "crates \"../fleet/crates.kdl\"\n";

/// The reported gap: nothing compared a lock file with the fleet's versions,
/// so `audit` passed a repository with every kind of drift in it.
#[test]
fn crate_versions_gates_a_crate_off_the_list_and_one_locked_twice() {
    let app = cv_repo("gates", CV_LIST, Some(CV_CONFIG));
    let root = app.to_str().unwrap();
    let out = ur_stdout_allow_findings(&["--root", root, "crate-versions"]);
    let rows = rows_of(&out);
    let problem = |p: &str, krate: &str| {
        rows.iter()
            .find(|r| r.contains(&format!("\t{p}\t{krate}\t")))
            .cloned()
            .unwrap_or_else(|| panic!("no {p} row for {krate}: {rows:?}"))
    };
    let tokio = problem("off-list", "tokio");
    assert!(tokio.starts_with("1.00\t"), "{tokio}");
    assert!(tokio.contains("\t1.47.1\t1.48.0\t"), "{tokio}");
    assert!(
        tokio.contains("cargo update -p tokio@1.47.1 --precise 1.48.0"),
        "{tokio}"
    );
    let fleetcrypt = problem("off-list", "fleetcrypt");
    assert!(
        fleetcrypt.contains("git tag v0.8.0\tgit tag v0.9.1"),
        "{fleetcrypt}"
    );
    let hyper = problem("twice", "hyper");
    assert!(hyper.contains("0.14.32, 1.7.0"), "{hyper}");
    // Advisory: a feature the list does not name.
    // Gates: a new crate is a list change, asked with `unruster crate`.
    let reqwest = problem("unlisted", "reqwest");
    assert!(reqwest.starts_with("1.00\t"), "{reqwest}");
    assert!(reqwest.contains("unruster crate reqwest"), "{reqwest}");
    let feature = problem("feature", "tokio");
    assert!(feature.contains("feature full"), "{feature}");
    assert!(feature.contains("Cargo.toml:"), "{feature}");
    assert!(!rows.iter().any(|r| r.contains("\tserde\t")), "{rows:?}");
    assert_eq!(rows.len(), 5, "{rows:?}");

    let audit = ur()
        .args(["--root", root, "audit", "--gating-only"])
        .output()
        .unwrap();
    assert_eq!(audit.status.code(), Some(1), "{}", all_output(&audit));
    let text = all_output(&audit);
    assert!(text.contains("4 gating + 1 advisory"), "{text}");
    assert!(
        text.contains("// unruster: ok(crate-versions/tokio@1.47.1)"),
        "{text}"
    );
}

/// No list, never a silent pass: a missing `unruster.kdl`, a config without
/// the key, and a list that does not read each gate with a row saying so.
#[test]
fn crate_versions_never_passes_without_a_list() {
    for (name, config, says) in [
        ("no-config", None, "no unruster.kdl names"),
        ("no-key", Some("// nothing\n"), "names no `crates` list"),
        (
            "no-list",
            Some("crates \"../fleet/missing.kdl\"\n"),
            "missing.kdl does not read",
        ),
        (
            "typo",
            Some("crate \"../fleet/crates.kdl\"\n"),
            "unknown setting `crate`",
        ),
    ] {
        let app = cv_repo(name, CV_LIST, config);
        let out = ur()
            .args([
                "--root",
                app.to_str().unwrap(),
                "audit",
                "--only",
                "crate-versions",
            ])
            .output()
            .unwrap();
        let text = all_output(&out);
        assert_eq!(out.status.code(), Some(1), "{name}: {text}");
        assert!(text.contains("\tconfig\t"), "{name}: {text}");
        assert!(text.contains(says), "{name}: {text}");
    }
    // A broken list entry is a row at the list's own line.
    let app = cv_repo(
        "bad-entry",
        "crate \"tokio\" \"1.47.1\"\ncrate \"serde\"\n",
        Some(CV_CONFIG),
    );
    let out = ur_stdout_allow_findings(&["--root", app.to_str().unwrap(), "crate-versions"]);
    let rows = rows_of(&out);
    assert!(
        rows.iter()
            .any(|r| r.contains("\tlist\t") && r.contains("crates.kdl:2")),
        "{rows:?}"
    );
}

/// The list allows a second version with `also`, and a git crate by rev.
#[test]
fn crate_versions_honours_an_also_pair_and_a_git_rev() {
    let list = "crate \"tokio\" \"1.48.0\" {\n    also \"1.47.1\" reason=\"sdk pins it\"\n}\n\
                crate \"serde\" \"1.0.228\"\ncrate \"fleetcrypt\" rev=\"0123456789\"\n\
                crate \"reqwest\" \"0.12.28\"\n\
                crate \"hyper\" \"1.7.0\" {\n    also \"0.14.32\" reason=\"reqwest 0.12\"\n}\n";
    let app = cv_repo("also", list, Some(CV_CONFIG));
    let out = ur_stdout_allow_findings(&["--root", app.to_str().unwrap(), "crate-versions"]);
    let rows = rows_of(&out);
    assert!(rows.is_empty(), "{rows:?}");
}

/// Waivers live in `unruster.kdl` (a `Cargo.lock` keeps no comments), cover
/// the whole repository by key, and go orphaned once the lock moves.
#[test]
fn crate_versions_waiver_lives_in_unruster_kdl() {
    let config = format!(
        "{CV_CONFIG}// unruster: ok(crate-versions/hyper@0.14.32+1.7.0) 2026-12-15 — reqwest 0.12 still pulls hyper 0.14\n\
         // unruster: ok(crate-versions/serde@1.0.100) 2026-12-15 — the lock moved since\n"
    );
    let app = cv_repo("waiver", CV_LIST, Some(&config));
    let root = app.to_str().unwrap();
    let out = ur_stdout_allow_findings(&["--root", root, "crate-versions"]);
    let rows = rows_of(&out);
    assert!(!rows.iter().any(|r| r.contains("\ttwice\t")), "{rows:?}");
    assert!(
        rows.iter().any(|r| r.contains("\toff-list\ttokio\t")),
        "{rows:?}"
    );

    let orphaned = ur_stdout(&["--root", root, "waivers", "--orphaned"]);
    let orphaned = String::from_utf8(orphaned).unwrap();
    assert!(orphaned.contains("serde@1.0.100"), "{orphaned}");
    assert!(!orphaned.contains("hyper@"), "{orphaned}");
    assert!(orphaned.contains("\tfile\t"), "{orphaned}");
}

/// A crate with no lock file is a library: its dependents choose the
/// versions, so there is nothing to hold to the list and no config needed.
#[test]
fn crate_versions_is_silent_without_a_lock_file() {
    let app = cv_repo("no-lock", CV_LIST, None);
    std::fs::remove_file(app.join("Cargo.lock")).unwrap();
    let out = ur()
        .args([
            "--root",
            app.to_str().unwrap(),
            "audit",
            "--only",
            "crate-versions",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", all_output(&out));
}

#[test]
fn crate_versions_explain_gives_the_list_format_and_the_repair() {
    let out = String::from_utf8(ur_stdout(&["explain", "crate-versions"])).unwrap();
    assert!(out.contains("crate \"fleetcrypt\" tag=\"v0.9.1\""), "{out}");
    assert!(out.contains("--precise"), "{out}");
    assert!(out.contains("unruster.kdl"), "{out}");
}

// ── crate: asked before a crate is added ─────────────────────────────────────

/// A fleet beside a list keeper: `<base>/FleetCptn/{.git, fleet/standard/
/// crates.kdl}`, offerings `alpha` (tokio 1.47.1) and `beta` (tokio 0.2.25,
/// a semver-incompatible step away) whose `unruster.kdl` names that list, and
/// a fake `CARGO_HOME` whose index knows tokio up to 1.50.0 and whose unpacked
/// sources describe `chrono`, `jiff` and `ring`. Returns `(base, cargo_home)`.
fn crate_fleet(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let base = std::env::temp_dir().join(format!("unruster-crate-{name}"));
    let _ = std::fs::remove_dir_all(&base);
    let put = |rel: &str, text: &str| {
        let p = base.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    std::fs::create_dir_all(base.join("FleetCptn/.git")).unwrap();
    put(
        "FleetCptn/fleet/standard/crates.kdl",
        "crate \"tokio\" \"1.48.0\"\ncrate \"chrono\" \"0.4.42\"\ncrate \"ring\" \"0.17.14\"\n",
    );
    for (repo, tokio) in [("alpha", "1.47.1"), ("beta", "0.2.25")] {
        put(
            &format!("{repo}/unruster.kdl"),
            "crates \"../FleetCptn/fleet/standard/crates.kdl\"\n",
        );
        put(
            &format!("{repo}/Cargo.toml"),
            &format!("[package]\nname = \"{repo}\"\nversion = \"0.1.0\"\n\n[dependencies]\ntokio = \"1\"\n"),
        );
        put(&format!("{repo}/src/main.rs"), "fn main() {}\n");
        put(
            &format!("{repo}/Cargo.lock"),
            &format!(
                "version = 4\n\n[[package]]\nname = \"{repo}\"\nversion = \"0.1.0\"\ndependencies = [\n \"tokio\",\n]\n\n\
                 [[package]]\nname = \"time\"\nversion = \"0.3.46\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n\
                 [[package]]\nname = \"tokio\"\nversion = \"{tokio}\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n"
            ),
        );
    }
    let home = base.join("cargo-home");
    let mut index = b"\x03\x02\x00\x00\x00etag: \"x\"\x00".to_vec();
    for (v, yanked) in [
        ("1.48.0", false),
        ("1.50.0", false),
        ("1.51.0", true),
        ("2.0.0-alpha.1", false),
    ] {
        index.extend_from_slice(
            format!(
                "{v}\0{{\"name\":\"tokio\",\"vers\":\"{v}\",\"deps\":[],\"yanked\":{yanked}}}\0"
            )
            .as_bytes(),
        );
    }
    let idx = home.join("registry/index/index.crates.io-test/.cache/to/ki/tokio");
    std::fs::create_dir_all(idx.parent().unwrap()).unwrap();
    std::fs::write(idx, index).unwrap();
    for (dir, desc, keywords, categories) in [
        (
            "chrono-0.4.42",
            "Date and time library for Rust",
            "[\"date\", \"time\", \"calendar\"]",
            "[\"date-and-time\"]",
        ),
        (
            "jiff-0.2.16",
            "A date-time library that encourages you to jump into the pit of success.",
            "[\"date\", \"time\", \"calendar\", \"zone\"]",
            "[\"date-and-time\"]",
        ),
        (
            "ring-0.17.14",
            "An experiment.",
            "[\"crypto\", \"cryptography\"]",
            "[\"cryptography\"]",
        ),
        (
            "serde_bytes-0.11.0",
            "Optimized handling of &[u8] for Serde",
            "[\"serde\"]",
            "[\"encoding\"]",
        ),
    ] {
        let name = dir.rsplit_once('-').unwrap().0;
        let p = home.join(format!(
            "registry/src/index.crates.io-test/{dir}/Cargo.toml"
        ));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(
            p,
            format!("[package]\nname = \"{name}\"\ndescription = \"{desc}\"\nkeywords = {keywords}\ncategories = {categories}\n"),
        )
        .unwrap();
    }
    (base, home)
}

fn crate_rows(base: &std::path::Path, home: &std::path::Path, args: &[&str]) -> Vec<String> {
    let alpha = base.join("alpha");
    let mut all = vec!["--root", alpha.to_str().unwrap(), "crate"];
    all.extend_from_slice(args);
    let out = ur().env("CARGO_HOME", home).args(&all).output().unwrap();
    assert!(out.status.success(), "{}", all_output(&out));
    rows_of(&out.stdout)
}

/// The answer for a listed crate: the fleet's version, the line that takes
/// it, and the newest release cargo's index knows — not the yanked one, not
/// the pre-release.
#[test]
fn crate_answers_with_the_fleets_version_and_the_newest_published() {
    let (base, home) = crate_fleet("listed");
    let rows = crate_rows(&base, &home, &["tokio"]);
    assert!(rows[0].starts_with("listed\ttokio\t1.48.0\t"), "{rows:?}");
    assert!(rows[0].contains("tokio = \"1.48\""), "{rows:?}");
    assert!(
        rows.iter()
            .any(|r| r.starts_with("newer\ttokio\t1.50.0\t") && r.contains("--need 1.50.0")),
        "{rows:?}"
    );
}

/// `--need` above the list: the list line first, then every repository on the
/// list locking older, with its command — the semver-incompatible one told to
/// raise its requirement.
#[test]
fn crate_need_prints_the_upgrade_path_for_every_repository_on_the_list() {
    let (base, home) = crate_fleet("need");
    let rows = crate_rows(&base, &home, &["tokio", "--need", "1.50.0"]);
    assert!(
        rows.iter()
            .any(|r| r.starts_with("list\ttokio\t1.50.0\t")
                && r.contains("crate \"tokio\" \"1.50.0\"")),
        "{rows:?}"
    );
    let alpha = rows
        .iter()
        .find(|r| r.contains("1.47.1 -> 1.50.0"))
        .expect("alpha");
    assert!(alpha.contains("alpha: cd "), "{alpha}");
    assert!(
        alpha.contains("cargo update -p tokio@1.47.1 --precise 1.50.0"),
        "{alpha}"
    );
    assert!(!alpha.contains("raise"), "{alpha}");
    let beta = rows
        .iter()
        .find(|r| r.contains("0.2.25 -> 1.50.0"))
        .expect("beta");
    assert!(beta.contains("raise `tokio = \"1.50\"`"), "{beta}");
    // At or below the list's version there is nothing to move.
    let rows = crate_rows(&base, &home, &["tokio", "--need", "1.48.0"]);
    assert!(
        rows.iter().any(|r| r.starts_with("satisfied\t")),
        "{rows:?}"
    );
    assert!(!rows.iter().any(|r| r.starts_with("upgrade\t")), "{rows:?}");
}

/// #116: a git crate's `also` is spelled like its line, `also tag="v0.9.1"`
/// (or `rev=`), as well as positionally; a lock on that tag passes; a broken
/// `also` names the form it takes.
#[test]
fn crate_versions_takes_a_git_crates_also_as_tag() {
    let git = |t: &str| {
        format!("git+https://git.example/fleetcrypt.git?tag={t}#0123456789abcdef0123456789abcdef01234567")
    };
    let lock = format!(
        "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\n \"fleetcrypt\",\n]\n\n\
         [[package]]\nname = \"fleetcrypt\"\nversion = \"0.9.1\"\nsource = \"{}\"\n",
        git("v0.9.1")
    );
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
             fleetcrypt = { git = \"https://git.example/fleetcrypt.git\", tag = \"v0.9.1\" }\n",
        ),
        ("Cargo.lock", lock.as_str()),
    ];
    for also in [
        "also tag=\"v0.9.1\" reason=\"moving to v0.10.0\"",
        "also \"v0.9.1\" reason=\"moving to v0.10.0\"",
    ] {
        let (app, home) = cv_tree(
            "git-also",
            &format!("crate \"fleetcrypt\" tag=\"v0.10.0\" {{\n    {also}\n}}\n"),
            &files,
            &[],
            &[],
        );
        let rows = cv_rows(&app, &home);
        assert!(rows.is_empty(), "{also}: {rows:?}");
    }
    // Broken: the row says how a git crate's `also` is written.
    let (app, home) = cv_tree(
        "git-also-bad",
        "crate \"fleetcrypt\" tag=\"v0.10.0\" {\n    also version=\"v0.9.1\" reason=\"x\"\n}\n",
        &files,
        &[],
        &[],
    );
    let rows = cv_rows(&app, &home);
    let row = rows
        .iter()
        .find(|r| r.contains("\tlist\t"))
        .expect("{rows:?}");
    assert!(row.contains("unknown property `version`"), "{row}");
    assert!(
        row.contains("also tag=\\\"<tag>\\\"") || row.contains("also tag=\"<tag>\""),
        "{row}"
    );
    // A registry crate's `also` takes no tag.
    let (app, home) = cv_tree(
        "registry-also-tag",
        "crate \"fleetcrypt\" \"0.10.0\" {\n    also tag=\"v0.9.1\" reason=\"x\"\n}\n",
        &files,
        &[],
        &[],
    );
    let rows = cv_rows(&app, &home);
    assert!(
        rows.iter()
            .any(|r| r.contains("takes one version: `also \"<version>\"")),
        "{rows:?}"
    );
}

/// #117: `--need` for a git crate takes its tag (with or without the `v` the
/// list writes) and prints the list line, each lock on an older tag with the
/// command that moves it, and the crates fetched from elsewhere that pin the
/// old tag themselves; with the list already moved, the locks still behind.
#[test]
fn crate_need_prints_a_git_crates_upgrade_path() {
    let base = std::env::temp_dir().join("unruster-crate-git-need");
    let _ = std::fs::remove_dir_all(&base);
    let put = |rel: &str, text: &str| {
        let p = base.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    std::fs::create_dir_all(base.join("FleetCptn/.git")).unwrap();
    put(
        "FleetCptn/fleet/standard/crates.kdl",
        "crate \"fleetcrypt\" tag=\"v0.9.1\"\n",
    );
    let git = |t: &str| {
        format!("git+https://git.example/fleetcrypt.git?tag={t}#0123456789abcdef0123456789abcdef01234567")
    };
    let sdk = "git+https://git.example/keymoot.git?tag=sdk-v0.3.0#89abcdef0123456789abcdef0123456789abcdef";
    for (repo, tag, through_sdk) in [
        ("alpha", "v0.9.1", false),
        ("beta", "v0.9.1", true),
        ("gamma", "v0.10.0", false),
    ] {
        put(
            &format!("{repo}/unruster.kdl"),
            "crates \"../FleetCptn/fleet/standard/crates.kdl\"\n",
        );
        put(
            &format!("{repo}/Cargo.toml"),
            &format!("[package]\nname = \"{repo}\"\nversion = \"0.1.0\"\n"),
        );
        put(&format!("{repo}/src/main.rs"), "fn main() {}\n");
        let sdk_pkg = if through_sdk {
            format!(
                "[[package]]\nname = \"keymoot-verify\"\nversion = \"0.3.0\"\nsource = \"{sdk}\"\ndependencies = [\n \"fleetcrypt\",\n]\n\n"
            )
        } else {
            String::new()
        };
        put(
            &format!("{repo}/Cargo.lock"),
            &format!(
                "version = 4\n\n[[package]]\nname = \"{repo}\"\nversion = \"0.1.0\"\ndependencies = [\n \"fleetcrypt\",\n]\n\n\
                 [[package]]\nname = \"fleetcrypt\"\nversion = \"0.9.1\"\nsource = \"{}\"\n\n{sdk_pkg}",
                git(tag)
            ),
        );
    }
    let home = base.join("cargo-home");
    std::fs::create_dir_all(&home).unwrap();
    let run = |need: &str| {
        let alpha = base.join("alpha");
        let out = ur()
            .env("CARGO_HOME", &home)
            .args([
                "--root",
                alpha.to_str().unwrap(),
                "crate",
                "fleetcrypt",
                "--need",
                need,
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", all_output(&out));
        rows_of(&out.stdout)
    };
    for need in ["v0.10.0", "0.10.0"] {
        let rows = run(need);
        assert!(
            rows.iter()
                .any(|r| r.starts_with("list\tfleetcrypt\tgit tag v0.10.0\t")
                    && r.contains("crate \"fleetcrypt\" tag=\"v0.10.0\"")
                    && r.contains("also tag=\"v0.9.1\"")),
            "{need}: {rows:?}"
        );
        let upgrades: Vec<&String> = rows.iter().filter(|r| r.starts_with("upgrade\t")).collect();
        assert_eq!(upgrades.len(), 2, "{need}: {rows:?}");
        assert!(
            upgrades.iter().all(|r| r.contains("v0.9.1 -> v0.10.0")
                && r.contains("set `tag = \"v0.10.0\"` on `fleetcrypt`")
                && r.contains("cargo update -p fleetcrypt")),
            "{need}: {upgrades:?}"
        );
        assert!(
            !upgrades.iter().any(|r| r.contains("gamma")),
            "{upgrades:?}"
        );
        let beta = upgrades.iter().find(|r| r.contains("beta:")).expect("beta");
        assert!(beta.contains("after keymoot-verify move"), "{beta}");
        assert!(
            rows.iter().any(
                |r| r.starts_with("pinned\tkeymoot-verify\tgit tag sdk-v0.3.0\t")
                    && r.ends_with("beta\t-")
            ),
            "{need}: {rows:?}"
        );
    }
    // The list already on v0.10.0: no list line, the locks still behind.
    put(
        "FleetCptn/fleet/standard/crates.kdl",
        "crate \"fleetcrypt\" tag=\"v0.10.0\" {\n    also tag=\"v0.9.1\" reason=\"moving\"\n}\n",
    );
    let rows = run("v0.10.0");
    assert!(
        rows.iter().any(|r| r.starts_with("satisfied\t")),
        "{rows:?}"
    );
    assert!(!rows.iter().any(|r| r.starts_with("list\t")), "{rows:?}");
    assert_eq!(
        rows.iter().filter(|r| r.starts_with("upgrade\t")).count(),
        2,
        "{rows:?}"
    );
}

/// Not listed: a listed crate that does the job comes first, and the fleet's
/// transitive copy; a crate nothing on the list resembles gets the line that
/// registers it.
#[test]
fn crate_offers_a_listed_alternative_before_registering_a_new_one() {
    let (base, home) = crate_fleet("unlisted");
    let rows = crate_rows(&base, &home, &["jiff"]);
    assert!(rows[0].starts_with("unlisted\tjiff\t"), "{rows:?}");
    let alt = rows
        .iter()
        .find(|r| r.starts_with("alternative\t"))
        .expect("an alternative");
    assert!(alt.starts_with("alternative\tchrono\t0.4.42\t"), "{alt}");
    assert!(alt.contains("date-and-time"), "{alt}");
    assert!(
        !rows.iter().any(|r| r.starts_with("alternative\tring")),
        "{rows:?}"
    );
    assert!(
        rows.iter().any(|r| r.starts_with("register\tjiff\t") && r.contains("if none of the alternatives")),
        "{rows:?}"
    );

    let rows = crate_rows(&base, &home, &["serde_bytes"]);
    assert!(
        !rows.iter().any(|r| r.starts_with("alternative\t")),
        "{rows:?}"
    );
    assert!(
        rows.iter().any(|r| r.starts_with("register\tserde_bytes\t")
            && r.contains("no listed crate does its job")),
        "{rows:?}"
    );

    // Already built in the fleet: taking that version costs no new build.
    let rows = crate_rows(&base, &home, &["time"]);
    let built = rows
        .iter()
        .find(|r| r.starts_with("built\t"))
        .expect("built");
    assert!(
        built.contains("0.3.46") && built.contains("alpha, beta"),
        "{built}"
    );
    assert!(
        rows.iter().any(|r| r.contains("crate \"time\" \"0.3.46\"")),
        "{rows:?}"
    );
}

/// The edit hook asks the list when a `Cargo.toml` edit adds a crate: it
/// stops the edit once with the answer, and stays out of a listed one.
#[test]
fn gate_hook_stops_a_manifest_edit_that_adds_an_unlisted_crate() {
    let (base, home) = crate_fleet("hook");
    let alpha = base.join("alpha");
    let cache = base.join("ack-cache");
    let manifest = alpha.join("Cargo.toml");
    let event = |text: &str| {
        format!(
            "{{\"tool_name\":\"Edit\",\"tool_input\":{{\"file_path\":\"{}\",\"old_string\":\"tokio = \\\"1\\\"\",\"new_string\":\"{}\"}}}}",
            manifest.display(),
            text
        )
    };
    let call = |ev: String| {
        ur().env("CARGO_HOME", &home)
            .env("UNRUSTER_CACHE_DIR", &cache)
            .args(["--root", alpha.to_str().unwrap(), "gate", "--hook"])
            .write_stdin(ev)
            .output()
            .unwrap()
    };
    let adds_jiff = event("tokio = \\\"1\\\"\\njiff = \\\"0.2\\\"");
    let first = call(adds_jiff.clone());
    assert_eq!(first.status.code(), Some(2), "{}", all_output(&first));
    let err = String::from_utf8_lossy(&first.stderr);
    assert!(err.contains("jiff — not on the fleet's list"), "{err}");
    assert!(err.contains("alternative chrono 0.4.42"), "{err}");
    assert!(
        call(adds_jiff).status.success(),
        "an identical retry goes through"
    );

    let listed = call(event("tokio = \\\"1\\\"\\nchrono = \\\"0.4\\\""));
    assert!(listed.status.success(), "{}", all_output(&listed));
    assert!(listed.stdout.is_empty(), "{}", all_output(&listed));
}

// ── crate-versions: field reports 2026-12-16 #103–#106 ───────────────────────

/// `<tmp>/unruster-cv2-<name>/{fleet/crates.kdl, app/<files>, cargo-home}`,
/// the app's `unruster.kdl` naming the list. A fake `CARGO_HOME`: `index`
/// holds each crate's index-cache lines, `sources` unpacked `Cargo.toml`s by
/// directory (`tokio-1.54.2`). Returns `(app, cargo_home)`.
fn cv_tree(
    name: &str,
    list: &str,
    files: &[(&str, &str)],
    index: &[(&str, &[&str])],
    sources: &[(&str, &str)],
) -> (std::path::PathBuf, std::path::PathBuf) {
    let base = std::env::temp_dir().join(format!("unruster-cv2-{name}"));
    let _ = std::fs::remove_dir_all(&base);
    let put = |rel: std::path::PathBuf, text: &[u8]| {
        std::fs::create_dir_all(rel.parent().unwrap()).unwrap();
        std::fs::write(rel, text).unwrap();
    };
    put(base.join("fleet/crates.kdl"), list.as_bytes());
    let app = base.join("app");
    put(
        app.join("unruster.kdl"),
        b"crates \"../fleet/crates.kdl\"\n",
    );
    put(app.join("src/main.rs"), b"fn main() {}\n");
    for (rel, text) in files {
        put(app.join(rel), text.as_bytes());
    }
    let home = base.join("cargo-home");
    std::fs::create_dir_all(home.join("registry/index/test/.cache")).unwrap();
    for (krate, lines) in index {
        let n = krate.to_lowercase();
        let rel = match n.len() {
            1 => format!("1/{n}"),
            2 => format!("2/{n}"),
            3 => format!("3/{}/{n}", &n[..1]),
            _ => format!("{}/{}/{n}", &n[..2], &n[2..4]),
        };
        let mut bytes = b"\x03\x02\x00\x00\x00etag: \"x\"\x00".to_vec();
        for l in *lines {
            let v = l
                .split("\"vers\":\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap();
            bytes.extend_from_slice(format!("{v}\0{l}\0").as_bytes());
        }
        put(home.join("registry/index/test/.cache").join(rel), &bytes);
    }
    for (dir, toml) in sources {
        put(
            home.join(format!("registry/src/test/{dir}/Cargo.toml")),
            toml.as_bytes(),
        );
    }
    (app, home)
}

fn cv_rows(app: &std::path::Path, home: &std::path::Path) -> Vec<String> {
    let out = ur()
        .env("CARGO_HOME", home)
        .args(["--root", app.to_str().unwrap(), "crate-versions"])
        .output()
        .unwrap();
    rows_of(&out.stdout)
}

const REG: &str = "source = \"registry+https://github.com/rust-lang/crates.io-index\"";

/// #103: a lock a third-party crate holds on the line of an `also` moves to
/// that `also`, which cargo can do — not to the list's main version, which it
/// cannot.
#[test]
fn crate_versions_sends_a_lock_on_an_also_line_to_the_also() {
    let lock = format!(
        "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\n \"crypto-common 0.2.2\",\n \"digest\",\n]\n\n\
         [[package]]\nname = \"crypto-common\"\nversion = \"0.1.6\"\n{REG}\n\n\
         [[package]]\nname = \"crypto-common\"\nversion = \"0.2.2\"\n{REG}\n\n\
         [[package]]\nname = \"digest\"\nversion = \"0.10.7\"\n{REG}\ndependencies = [\n \"crypto-common 0.1.6\",\n]\n"
    );
    let (app, home) = cv_tree(
        "also-line",
        "crate \"crypto-common\" \"0.2.2\" {\n    also \"0.1.7\" reason=\"held by cipher, digest\"\n}\n\
         crate \"digest\" \"0.10.7\"\n",
        &[
            ("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\ncrypto-common = \"0.2\"\ndigest = \"0.10\"\n"),
            ("Cargo.lock", &lock),
        ],
        &[],
        &[],
    );
    let rows = cv_rows(&app, &home);
    let row = rows
        .iter()
        .find(|r| r.contains("\toff-list\tcrypto-common\t"))
        .expect("{rows:?}");
    assert!(
        row.contains("\t0.1.6\t0.1.7 (the `also` on this line)\t"),
        "{row}"
    );
    assert!(
        row.contains("cargo update -p crypto-common@0.1.6 --precise 0.1.7"),
        "{row}"
    );
    assert!(!row.contains("0.2.2"), "{row}");
    assert_eq!(rows.len(), 1, "{rows:?}");
}

/// #103, the fix's other half: a lock on a line the list does not name at
/// all. A third-party holder gets `cargo tree -i`, a direct dependency the
/// requirement to raise — never a `--precise` cargo refuses.
#[test]
fn crate_versions_never_prints_a_precise_across_a_semver_line() {
    let lock = format!(
        "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\n \"syn 2.0.117\",\n \"thing\",\n]\n\n\
         [[package]]\nname = \"syn\"\nversion = \"1.0.109\"\n{REG}\n\n\
         [[package]]\nname = \"syn\"\nversion = \"2.0.117\"\n{REG}\n\n\
         [[package]]\nname = \"thing\"\nversion = \"1.0.0\"\n{REG}\ndependencies = [\n \"syn 1.0.109\",\n]\n"
    );
    let (app, home) = cv_tree(
        "semver-line",
        "crate \"syn\" \"3.0.10\"\ncrate \"thing\" \"1.0.0\"\n",
        &[
            ("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nsyn = \"2\"\nthing = \"1\"\n"),
            ("Cargo.lock", &lock),
        ],
        &[],
        &[],
    );
    let rows = cv_rows(&app, &home);
    let held = rows
        .iter()
        .find(|r| r.contains("\tsyn\t1.0.109\t"))
        .expect("{rows:?}");
    assert!(held.contains("cargo tree -i syn@1.0.109"), "{held}");
    assert!(!held.contains("--precise"), "{held}");
    let direct = rows
        .iter()
        .find(|r| r.contains("\tsyn\t2.0.117\t"))
        .expect("{rows:?}");
    assert!(direct.contains("raise `syn = \"3.0\"`"), "{direct}");
    assert!(!direct.contains("--precise"), "{direct}");
}

/// #105: the list's `full` turns on tokio's `rt` and `macros`; a library
/// asking for those builds the list's tokio. Only a feature outside the
/// closure is a row.
#[test]
fn crate_versions_expands_the_lists_features_through_the_crates_own() {
    let lock = format!(
        "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\n \"tokio\",\n]\n\n\
         [[package]]\nname = \"tokio\"\nversion = \"1.54.2\"\n{REG}\n"
    );
    let (app, home) = cv_tree(
        "features",
        "crate \"tokio\" \"1.54.2\" {\n    features \"full\"\n}\n",
        &[
            ("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\ntokio = { version = \"1\", features = [\"rt\", \"macros\", \"tokio-macros\", \"tracing\"] }\n"),
            ("Cargo.lock", &lock),
        ],
        &[],
        &[(
            "tokio-1.54.2",
            "[package]\nname = \"tokio\"\nversion = \"1.54.2\"\n\n[features]\ndefault = []\n\
             full = [\"macros\", \"rt\", \"net\"]\nmacros = [\"dep:tokio-macros\"]\nrt = []\nnet = []\n\
             tracing = [\"dep:tracing\"]\n",
        )],
    );
    let rows = cv_rows(&app, &home);
    let features: Vec<&String> = rows.iter().filter(|r| r.contains("\tfeature\t")).collect();
    assert_eq!(features.len(), 1, "{rows:?}");
    assert!(features[0].contains("feature tracing"), "{rows:?}");
    // Without tokio's own table the list is compared by name, and says so.
    let bare = home.parent().unwrap().join("bare-home");
    std::fs::create_dir_all(&bare).unwrap();
    let rows = cv_rows(&app, &bare);
    let rt = rows
        .iter()
        .find(|r| r.contains("feature rt"))
        .expect("{rows:?}");
    assert!(rt.contains("cargo fetch"), "{rt}");
}

/// #106: `js-sys 0.3.104` requires `wasm-bindgen = "=0.2.127"`, and
/// `wasm-bindgen 0.2.130` requires `wasm-bindgen-macro = "=0.2.130"`: no row's
/// own `--precise` can move, so each prints the one command for the family,
/// the unlisted macro crate included.
#[test]
fn crate_versions_moves_an_exactly_pinned_family_in_one_command() {
    let lock = format!(
        "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\n \"js-sys\",\n \"wasm-bindgen\",\n]\n\n\
         [[package]]\nname = \"js-sys\"\nversion = \"0.3.104\"\n{REG}\ndependencies = [\n \"wasm-bindgen\",\n]\n\n\
         [[package]]\nname = \"wasm-bindgen\"\nversion = \"0.2.127\"\n{REG}\ndependencies = [\n \"wasm-bindgen-macro\",\n]\n\n\
         [[package]]\nname = \"wasm-bindgen-macro\"\nversion = \"0.2.127\"\n{REG}\n"
    );
    let dep = |n: &str, req: &str| {
        format!("{{\"name\":\"{n}\",\"req\":\"{req}\",\"features\":[],\"optional\":false,\"default_features\":true,\"target\":null,\"kind\":\"normal\"}}")
    };
    let entry = |n: &str, v: &str, deps: &[String]| {
        format!("{{\"name\":\"{n}\",\"vers\":\"{v}\",\"deps\":[{}],\"cksum\":\"x\",\"features\":{{}},\"yanked\":false}}", deps.join(","))
    };
    let js = [
        entry("js-sys", "0.3.104", &[dep("wasm-bindgen", "=0.2.127")]),
        entry("js-sys", "0.3.107", &[dep("wasm-bindgen", "=0.2.130")]),
    ];
    let wb = [
        entry(
            "wasm-bindgen",
            "0.2.127",
            &[dep("wasm-bindgen-macro", "=0.2.127")],
        ),
        entry(
            "wasm-bindgen",
            "0.2.130",
            &[dep("wasm-bindgen-macro", "=0.2.130")],
        ),
    ];
    let js: Vec<&str> = js.iter().map(String::as_str).collect();
    let wb: Vec<&str> = wb.iter().map(String::as_str).collect();
    let (app, home) = cv_tree(
        "family",
        "crate \"js-sys\" \"0.3.107\"\ncrate \"wasm-bindgen\" \"0.2.130\"\n",
        &[
            ("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\njs-sys = \"0.3\"\nwasm-bindgen = \"0.2\"\n"),
            ("Cargo.lock", &lock),
        ],
        &[("js-sys", &js), ("wasm-bindgen", &wb)],
        &[],
    );
    let rows = cv_rows(&app, &home);
    let family =
        "cargo update -p js-sys@0.3.104 -p wasm-bindgen-macro@0.2.127 -p wasm-bindgen@0.2.127";
    for krate in ["js-sys", "wasm-bindgen"] {
        let row = rows
            .iter()
            .find(|r| r.contains(&format!("\toff-list\t{krate}\t")))
            .expect("{rows:?}");
        assert!(row.contains(family), "{row}");
        assert!(row.contains("wasm-bindgen-macro 0.2.130"), "{row}");
        assert!(!row.contains("--precise"), "{row}");
    }
}

/// #104: the list names the fleet's toolchain; a lock that builds with
/// another one gates — none pinned (it follows `stable`), or another channel —
/// and the waiver for a real exception is keyed by the lock's directory.
#[test]
fn crate_versions_holds_each_lock_to_the_fleets_toolchain() {
    let lock = "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\n";
    let (app, home) = cv_tree(
        "toolchain",
        "toolchain \"1.97.1\"\n",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\n",
            ),
            ("Cargo.lock", lock),
            (
                "firmware/Cargo.toml",
                "[package]\nname = \"fw\"\nversion = \"0.1.0\"\n",
            ),
            ("firmware/Cargo.lock", lock),
            (
                "firmware/rust-toolchain.toml",
                "[toolchain]\nchannel = \"esp\"\ncomponents = [\"rust-src\"]\n",
            ),
        ],
        &[],
        &[],
    );
    let rows = cv_rows(&app, &home);
    let root = rows
        .iter()
        .find(|r| r.contains("follows stable"))
        .expect("{rows:?}");
    assert!(root.starts_with("1.00\ttoolchain\t"), "{root}");
    assert!(root.contains("channel = \"1.97.1\""), "{root}");
    let fw = rows
        .iter()
        .find(|r| r.contains("channel esp"))
        .expect("{rows:?}");
    assert!(fw.contains("firmware/rust-toolchain.toml:2"), "{fw}");
    assert_eq!(rows.len(), 2, "{rows:?}");

    let waivers = ur()
        .env("CARGO_HOME", &home)
        .args([
            "--root",
            app.to_str().unwrap(),
            "crate-versions",
            "--suggest-waivers",
        ])
        .output()
        .unwrap();
    let text = all_output(&waivers);
    assert!(
        text.contains("ok(crate-versions/toolchain@firmware)"),
        "{text}"
    );
    assert!(text.contains("ok(crate-versions/toolchain@.)"), "{text}");

    // Pinned to the fleet's channel: nothing to say.
    std::fs::write(
        app.join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"1.97.1\"\n",
    )
    .unwrap();
    std::fs::write(
        app.join("firmware/rust-toolchain.toml"),
        "[toolchain]\nchannel = \"1.97.1\"\ntargets = [\"riscv32imc-unknown-none-elf\"]\n",
    )
    .unwrap();
    assert!(cv_rows(&app, &home).is_empty());
}

/// #108: the old tag is held only by path packages of another repository's
/// workspace (taken by path, `fleetcrypt.workspace = true` there). Setting the
/// tag in this repository's Cargo.toml, which already has it, moves nothing:
/// the row names the holders and the workspace that sets the tag, and no
/// `cargo update -p fleetcrypt`, ambiguous with two locked.
#[test]
fn crate_versions_names_the_outside_workspace_that_holds_an_old_tag() {
    let git = |t: &str| {
        format!(
            "git+https://git.example/fleetcrypt.git?tag={t}#0123456789abcdef0123456789abcdef0123456{}",
            &t[3..4]
        )
    };
    let (old, new) = (git("v0.4.1"), git("v0.9.1"));
    let lock = format!(
        "version = 4\n\n\
         [[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\n \"fleetcrypt 0.9.1 ({new})\",\n \"other-kit\",\n \"store-client\",\n \"tool\",\n]\n\n\
         [[package]]\nname = \"other-kit\"\nversion = \"0.1.0\"\n\n\
         [[package]]\nname = \"fleetcrypt\"\nversion = \"0.4.1\"\nsource = \"{old}\"\n\n\
         [[package]]\nname = \"fleetcrypt\"\nversion = \"0.9.1\"\nsource = \"{new}\"\n\n\
         [[package]]\nname = \"store-client\"\nversion = \"0.1.0\"\ndependencies = [\n \"fleetcrypt 0.4.1 ({old})\",\n \"store-grant\",\n]\n\n\
         [[package]]\nname = \"store-grant\"\nversion = \"0.1.0\"\ndependencies = [\n \"fleetcrypt 0.4.1 ({old})\",\n]\n\n\
         [[package]]\nname = \"tool\"\nversion = \"0.1.0\"\ndependencies = [\n \"fleetcrypt 0.9.1 ({new})\",\n]\n"
    );
    let (app, home) = cv_tree(
        "outside-holder",
        "crate \"fleetcrypt\" tag=\"v0.9.1\"\n",
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[workspace]\nmembers = [\"tool\"]\n\n\
                 [dependencies]\nfleetcrypt = { git = \"https://git.example/fleetcrypt.git\", tag = \"v0.9.1\" }\n\
                 store-client = { path = \"../store/Toolbox/store-client\" }\ntool = { path = \"tool\" }\n\
                 other-kit = { path = \"../other/kit\" }\n",
            ),
            (
                "tool/Cargo.toml",
                "[package]\nname = \"tool\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
                 fleetcrypt = { git = \"https://git.example/fleetcrypt.git\", tag = \"v0.9.1\" }\n",
            ),
            ("Cargo.lock", &lock),
            (
                "../store/Cargo.toml",
                "[workspace]\nmembers = [\"Toolbox/*\"]\n\n[workspace.dependencies]\n\
                 fleetcrypt = { git = \"https://git.example/fleetcrypt.git\", tag = \"v0.4.1\" }\n",
            ),
            (
                "../store/Toolbox/store-client/Cargo.toml",
                "[package]\nname = \"store-client\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
                 fleetcrypt.workspace = true\nstore-grant = { path = \"../store-grant\" }\n",
            ),
            (
                "../other/Cargo.toml",
                "[workspace]\nmembers = [\"kit\"]\n",
            ),
            (
                "../other/kit/Cargo.toml",
                "[package]\nname = \"other-kit\"\nversion = \"0.1.0\"\n",
            ),
            (
                "../store/Toolbox/store-grant/Cargo.toml",
                "[package]\nname = \"store-grant\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
                 fleetcrypt.workspace = true\n",
            ),
        ],
        &[],
        &[],
    );
    let rows = cv_rows(&app, &home);
    let row = rows
        .iter()
        .find(|r| r.contains("\toff-list\tfleetcrypt\t"))
        .expect("{rows:?}");
    assert!(row.contains("\tgit tag v0.4.1\tgit tag v0.9.1\t"), "{row}");
    assert!(row.contains("store-client, store-grant"), "{row}");
    assert!(row.contains("the tag is set in /"), "{row}");
    assert!(
        row.contains("/store/Cargo.toml; set `tag = \"v0.9.1\"` there"),
        "{row}"
    );
    assert!(!row.contains("app/.."), "{row}");
    assert!(!row.contains("other/"), "{row}");
    assert!(!row.contains("cargo update -p fleetcrypt"), "{row}");
    assert_eq!(rows.len(), 1, "{rows:?}");

    // From the repository itself, as a gate runs: the other workspace is
    // spelled from there, and the walk never climbs into this one's.
    let out = ur()
        .current_dir(&app)
        .env("CARGO_HOME", &home)
        .args(["crate-versions"])
        .output()
        .unwrap();
    let rows = rows_of(&out.stdout);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(
        rows[0].contains("the tag is set in ../store/Cargo.toml;"),
        "{rows:?}"
    );

    // Held by a member of this workspace instead: the tag is set here, and
    // the update names the version, the lock holding two.
    let lock = format!(
        "version = 4\n\n\
         [[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\n \"fleetcrypt 0.9.1 ({new})\",\n \"tool\",\n]\n\n\
         [[package]]\nname = \"fleetcrypt\"\nversion = \"0.4.1\"\nsource = \"{old}\"\n\n\
         [[package]]\nname = \"fleetcrypt\"\nversion = \"0.9.1\"\nsource = \"{new}\"\n\n\
         [[package]]\nname = \"tool\"\nversion = \"0.1.0\"\ndependencies = [\n \"fleetcrypt 0.4.1 ({old})\",\n]\n"
    );
    std::fs::write(app.join("Cargo.lock"), lock).unwrap();
    let rows = cv_rows(&app, &home);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(
        rows[0].contains("set `tag = \"v0.9.1\"` on `fleetcrypt` in Cargo.toml"),
        "{rows:?}"
    );
    assert!(
        rows[0].contains("cargo update -p fleetcrypt@0.4.1\t"),
        "{rows:?}"
    );
}

/// #114: run from a crate folder inside a repository, the repository root's
/// `unruster.kdl` governs (the nearest up to the git top level), and a
/// `toolchain@<dir>` waiver there holds from either place. Outside a
/// repository the walk does not climb.
#[test]
fn crate_versions_reads_the_repositorys_config_from_a_crate_folder() {
    let base = std::env::temp_dir().join("unruster-cv-config-up");
    let _ = std::fs::remove_dir_all(&base);
    let put = |rel: &str, text: &str| {
        let p = base.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    put("fleet/crates.kdl", "toolchain \"1.97.1\"\n");
    std::fs::create_dir_all(base.join("repo/.git")).unwrap();
    put(
        "repo/unruster.kdl",
        "crates \"../fleet/crates.kdl\"\n\
         // unruster: ok(crate-versions/toolchain@tool) 2026-12-18 — firmware pins its own\n",
    );
    put(
        "repo/tool/Cargo.toml",
        "[package]\nname = \"tool\"\nversion = \"0.1.0\"\n",
    );
    put(
        "repo/tool/Cargo.lock",
        "version = 4\n\n[[package]]\nname = \"tool\"\nversion = \"0.1.0\"\n",
    );
    put("repo/tool/src/main.rs", "fn main() {}\n");
    let run = |root: &std::path::Path| {
        let out = ur()
            .args(["--root", root.to_str().unwrap(), "crate-versions"])
            .output()
            .unwrap();
        (out.status.code(), all_output(&out))
    };
    // From the repository's top and from the crate folder: the same config,
    // the same waiver, nothing gates.
    for root in [base.join("repo"), base.join("repo/tool")] {
        let (code, text) = run(&root);
        assert!(!text.contains("no unruster.kdl"), "{root:?}: {text}");
        assert!(!text.contains("\ttoolchain\t"), "{root:?}: {text}");
        assert_eq!(code, Some(0), "{root:?}: {text}");
    }
    // Without the waiver, the row's key is the same from both places.
    put("repo/unruster.kdl", "crates \"../fleet/crates.kdl\"\n");
    for root in [base.join("repo"), base.join("repo/tool")] {
        let out = ur()
            .args([
                "--root",
                root.to_str().unwrap(),
                "crate-versions",
                "--suggest-waivers",
            ])
            .output()
            .unwrap();
        let text = all_output(&out);
        assert!(
            text.contains("ok(crate-versions/toolchain@tool)"),
            "{root:?}: {text}"
        );
    }
    // No repository: the crate folder's own config only, as before.
    std::fs::remove_dir_all(base.join("repo/.git")).unwrap();
    let (_, text) = run(&base.join("repo/tool"));
    assert!(text.contains("no unruster.kdl names"), "{text}");
}

/// syn 3 keeps a match arm's guard inside its pattern (`Pat::Guard`). An
/// analysis reading `arm.pat` directly would stop seeing the variant of every
/// guarded arm: `variants` still lists a variant matched only under a guard.
#[test]
fn a_variant_matched_under_a_guard_is_still_a_match_site() {
    let dir = std::env::temp_dir().join("unruster-guarded-arm");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"g\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub enum Mode { Fast, Slow }\n\npub fn pick(m: Mode, n: u8) -> u8 {\n    match m {\n        Mode::Fast if n > 3 => 1,\n        Mode::Fast => 2,\n        Mode::Slow => 3,\n    }\n}\n",
    )
    .unwrap();
    let out = ur_stdout_allow_findings(&["--root", dir.to_str().unwrap(), "variants", "Mode"]);
    let text = String::from_utf8_lossy(&out).to_string();
    assert!(text.contains("src/lib.rs:5"), "{text}");
}

/// FIELD_REPORTS 2026-12-17 #111: repository functions that are each one
/// `sqlx::query("<static SQL>").bind(…).execute(db).await?` on different
/// tables share only the driver's call shape: no near-clone row, and no
/// family that grows with every soft-deleted table. Two statements on one
/// table are still a candidate.
#[test]
fn near_clones_compares_static_sql_on_its_tables() {
    let (dir, cache) = scratch_cached("near-clones-sql-tables");
    let delete = |table: &str| {
        format!(
            "pub async fn delete(db: &Db, scope: &Scope, id: Uuid) -> Result<bool> {{\n\
             let done = sqlx::query(\"UPDATE {table} SET deleted_at = now() \
             WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL\")\n\
             .bind(scope.workspace_id()).bind(id).execute(db).await?;\n\
             Ok(done.rows_affected() == 1)\n}}\n"
        )
    };
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub mod lists;\npub mod notes;\npub mod saved_searches;\npub mod archive;\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("src/lists.rs"),
        format!(
            "{}\npub async fn update(db: &Db, scope: &Scope, id: Uuid, name: Option<&str>, threshold: Option<i32>) -> Result<bool> {{\n\
             let done = sqlx::query(\"UPDATE list SET name = coalesce($3, name), threshold = coalesce($4, threshold) \
             WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL\")\n\
             .bind(scope.workspace_id()).bind(id).bind(name).bind(threshold).execute(db).await?;\n\
             Ok(done.rows_affected() == 1)\n}}\n",
            delete("list")
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("src/notes.rs"),
        format!(
            "{}\npub async fn update(db: &Db, scope: &Scope, id: Uuid, body: Option<&str>, text: Option<i32>) -> Result<bool> {{\n\
             let done = sqlx::query(\"UPDATE note SET body = $3, body_text = $4, updated_at = now() \
             WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL\")\n\
             .bind(scope.workspace_id()).bind(id).bind(body).bind(text).execute(db).await?;\n\
             Ok(done.rows_affected() == 1)\n}}\n",
            delete("note")
        ),
    )
    .unwrap();
    std::fs::write(dir.join("src/saved_searches.rs"), delete("saved_search")).unwrap();
    // One table, two statements: the drift this check is for stays visible.
    std::fs::write(
        dir.join("src/archive.rs"),
        delete("list")
            .replace("delete(", "purge(")
            .replace("AND deleted_at IS NULL", "AND deleted_at IS NOT NULL"),
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["near-clones", "--min-score", "0"]);
    let rows = rows_of(text.as_bytes());
    assert!(
        !rows.iter().any(|r| r.contains("notes.rs")
            || r.contains("saved_searches.rs")
            || r.starts_with("update")),
        "{text}"
    );
    assert!(
        rows.iter()
            .any(|r| r.contains("archive.rs") && r.contains("lists.rs")),
        "{text}"
    );
}

/// FIELD_REPORTS 2026-12-17 #112: argument-less fns that each build a value
/// of one config type (a struct literal holding `json!`, which cannot be
/// `const`) are named values, not one interface declared several times. A
/// nullary fn that computes still clusters.
#[test]
fn concepts_treats_a_nullary_value_builder_as_a_constant() {
    let (dir, cache) = scratch_cached("concepts-value-fns");
    let ask = |system: &str| {
        format!(
            "pub fn ask() -> super::Ask {{\n    super::Ask {{\n        system: \"{system}\",\n\
             tools: json!([{{\"type\": \"web_search\", \"max_uses\": 3}}]),\n\
             schema: schema(),\n    }}\n}}\nfn schema() -> Value {{ json!({{\"type\": \"{system}\"}}) }}\n"
        )
    };
    std::fs::write(
        dir.join("src/lib.rs"),
        format!(
            "pub struct Ask {{ pub system: &'static str, pub tools: Value, pub schema: Value }}\n\
             pub mod lookup {{\n\
             pub fn us_entity_ask() -> super::Ask {{\n    super::Ask {{ system: \"us\", tools: json!([]), schema: json!({{}}) }}\n}}\n\
             pub fn website_ask() -> super::Ask {{\n    let text = json!({{\"type\": \"string\"}});\n\
                 let schema = json!({{\"properties\": {{\"url\": text}}}});\n\
                 super::Ask {{ system: \"web\", tools: json!([1]), schema }}\n}}\n}}\n\
             pub mod people {{ {} }}\npub mod parent {{ {} }}\npub mod enrich {{ {} }}\n\
             pub mod pick {{\n\
             pub fn fast_mode() -> super::Mode {{ if std::env::var(\"FAST\").is_ok() {{ super::Mode(1) }} else {{ super::Mode(2) }} }}\n\
             pub fn slow_mode() -> super::Mode {{ match std::env::var(\"SLOW\") {{ Ok(_) => super::Mode(3), Err(_) => super::Mode(4) }} }}\n}}\n\
             pub struct Mode(u8);\n",
            ask("people"),
            ask("parent"),
            ask("enrich")
        ),
    )
    .unwrap();
    let text = run_in(&dir, &cache, &["concepts", "--top", "0"]);
    let rows = rows_of(text.as_bytes());
    assert!(
        !rows
            .iter()
            .any(|r| r.starts_with("signature") && r.contains("-> super::Ask")),
        "{text}"
    );
    assert!(
        rows.iter().any(|r| r.starts_with("signature")
            && r.contains("fast_mode")
            && r.contains("slow_mode")),
        "{text}"
    );
}

/// A crate under the temp dir, from `(path, text)` pairs; the manifest is
/// written for it.
fn crate_from(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
    let dir = scratch(name);
    std::fs::write(
        dir.join("Cargo.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
    )
    .unwrap();
    for (rel, text) in files {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    dir
}

/// FIELD_REPORTS 2026-12-18 #118: `allow(dead_code)` / `expect(dead_code)`
/// on an enclosing module — inline, or on a `mod x;` line, reaching the
/// file and what it declares in turn — is honoured as rustc honours it, as
/// is one on an `impl` block or a trait. A module without one still reports.
#[test]
fn dead_code_honours_an_allow_on_the_enclosing_module() {
    let dir = crate_from(
        "dead-allow-mod",
        &[
            (
                "src/main.rs",
                "#[allow(dead_code, reason = \"wired up later\")]\n\
                 mod later {\n    pub struct L;\n    impl L { pub fn step(&self) {} }\n    pub fn free() {}\n}\n\
                 mod item {\n    pub struct I;\n    impl I { #[allow(dead_code, reason = \"wired up later\")] pub fn step2(&self) {} }\n}\n\
                 #[expect(dead_code, reason = \"called from the ISR once it exists\")]\n\
                 mod control;\n\
                 mod blocky {\n    pub struct B;\n    #[allow(dead_code)]\n    impl B { pub fn in_impl(&self) {} }\n}\n\
                 mod open;\n\
                 fn main() { let _ = later::L; let _ = item::I; let _ = blocky::B; }\n",
            ),
            ("src/control.rs", "pub fn in_control() {}\npub mod deeper;\n"),
            ("src/control/deeper.rs", "pub fn in_deeper() {}\n"),
            ("src/open.rs", "pub fn in_open() {}\n"),
        ],
    );
    let out = ur_stdout_allow_findings(&["--root", dir.to_str().unwrap(), "dead-code"]);
    let text = String::from_utf8_lossy(&out).to_string();
    for allowed in [
        "step",
        "free",
        "step2",
        "in_control",
        "in_deeper",
        "in_impl",
    ] {
        assert!(
            !text.contains(&format!("::{allowed}\t")),
            "{allowed} is allowed: {text}"
        );
    }
    assert!(text.contains("open::in_open\t"), "{text}");
}

/// FIELD_REPORTS 2026-12-18 #119: modules a same-file `macro_rules!`
/// declares one per identifier (`vendored!(block, brake)` expanding to
/// `$( #[allow(dead_code)] mod $m; )*`) are reached, and inherit the
/// `allow` on that `mod` line. A file no `mod` reaches still reports, and
/// its `file` row gets a waiver, written at the top of the file, that
/// retires it.
#[test]
fn dead_code_reaches_modules_a_local_macro_declares_and_waives_file_rows() {
    let dir = crate_from(
        "dead-macro-mods",
        &[
            (
                "src/lib.rs",
                "macro_rules! vendored {\n    ($($m:ident),*) => {\n        $(\n            \
                 #[allow(clippy::all, dead_code, unused_imports, reason = \"vendored\")]\n            \
                 mod $m;\n        )*\n    };\n}\nvendored!(block, brake);\n\
                 use block::Block;\npub fn make() -> Block { Block }\n\
                 #[test]\nfn t() { let _ = make(); }\n",
            ),
            ("src/block.rs", "pub struct Block;\npub fn unused_in_block() {}\n"),
            ("src/brake.rs", "pub fn unused_in_brake() {}\n"),
            ("src/stray.rs", "//! Left behind.\n\npub fn stray() {}\n"),
        ],
    );
    let root = dir.to_str().unwrap();
    let out = ur()
        .args([
            "--root",
            root,
            "--scope",
            "all",
            "dead-code",
            "--suggest-waivers",
        ])
        .output()
        .unwrap();
    let text = all_output(&out);
    assert!(!text.contains("\tblock\t"), "{text}");
    assert!(!text.contains("\tbrake\t"), "{text}");
    assert!(!text.contains("unused_in_"), "{text}");
    assert!(text.contains("file\t-\tstray\t"), "{text}");
    assert!(text.contains("/src/stray.rs:3 —"), "{text}");
    assert!(text.contains("ok(dead-code/stray)"), "{text}");
    // The waiver it printed, pasted where it said, retires the row.
    std::fs::write(
        dir.join("src/stray.rs"),
        "//! Left behind.\n\n// unruster: ok(dead-code/stray) 2026-12-18 — kept for the port\npub fn stray() {}\n",
    )
    .unwrap();
    let out = ur()
        .args(["--root", root, "--scope", "all", "dead-code"])
        .output()
        .unwrap();
    let text = all_output(&out);
    assert!(!text.contains("stray"), "{text}");
    assert!(text.contains("1 waived"), "{text}");
}

/// FIELD_REPORTS 2026-12-18 #120: a `crates` path relative to
/// `unruster.kdl` names a file beside the repository; from a linked git
/// worktree (`.claude/worktrees/<name>/`) it is read from the main
/// worktree's place, and when it is not there either the row says the root
/// is a linked worktree.
#[test]
fn crate_versions_reads_a_relative_list_from_a_linked_worktree() {
    let base = std::env::temp_dir().join("unruster-cv-worktree");
    let _ = std::fs::remove_dir_all(&base);
    let put = |rel: &str, text: &str| {
        let p = base.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    put("Fleet/crates.kdl", "toolchain \"1.97.1\"\n");
    put("A/unruster.kdl", "crates \"../Fleet/crates.kdl\"\n");
    put(
        "A/rust-toolchain.toml",
        "[toolchain]\nchannel = \"1.97.1\"\n",
    );
    put(
        "A/Cargo.toml",
        "[package]\nname = \"a\"\nversion = \"0.1.0\"\n",
    );
    put(
        "A/Cargo.lock",
        "version = 4\n\n[[package]]\nname = \"a\"\nversion = \"0.1.0\"\n",
    );
    put("A/src/lib.rs", "pub fn f() {}\n");
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(base.join("A"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", all_output(&out));
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.email=t@t",
        "-c",
        "user.name=t",
        "commit",
        "-qm",
        "init",
    ]);
    git(&["worktree", "add", "-q", ".claude/worktrees/w"]);
    let run = |root: &std::path::Path| {
        let out = ur()
            .args(["--root", root.to_str().unwrap(), "crate-versions"])
            .output()
            .unwrap();
        (out.status.code(), all_output(&out))
    };
    for root in [base.join("A"), base.join("A/.claude/worktrees/w")] {
        let (code, text) = run(&root);
        assert!(!text.contains("does not read"), "{root:?}: {text}");
        assert_eq!(code, Some(0), "{root:?}: {text}");
    }
    std::fs::rename(base.join("Fleet/crates.kdl"), base.join("Fleet/moved.kdl")).unwrap();
    let (_, text) = run(&base.join("A/.claude/worktrees/w"));
    assert!(text.contains("\tconfig\t"), "{text}");
    assert!(text.contains("this is a linked git worktree"), "{text}");
    let (_, text) = run(&base.join("A"));
    assert!(text.contains("does not read"), "{text}");
    assert!(!text.contains("linked git worktree"), "{text}");
}

/// FIELD_REPORTS 2026-12-18 #121: `use a::Effect as Step` makes `Step::…`
/// in that file `Effect`'s variants: an exhaustive match there is no row
/// against another crate's `enum Step`, and a partial one is scored against
/// `Effect`.
#[test]
fn enum_coverage_resolves_a_use_as_alias_to_the_enum_it_names() {
    let base = scratch("enum-alias");
    let put = |rel: &str, text: &str| {
        let p = base.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    put(
        "Cargo.toml",
        "[workspace]\nmembers = [\"a\", \"b\", \"c\"]\nresolver = \"2\"\n",
    );
    for c in ["a", "b"] {
        put(
            &format!("{c}/Cargo.toml"),
            &format!("[package]\nname = \"{c}\"\nversion = \"0.1.0\"\n"),
        );
    }
    put(
        "c/Cargo.toml",
        "[package]\nname = \"c\"\nversion = \"0.1.0\"\n[dependencies]\na = { path = \"../a\" }\n",
    );
    put("a/src/lib.rs", "pub enum Effect { Send, Discard, Done }\n");
    put(
        "b/src/lib.rs",
        "pub enum Step { Done, NeedToken }\n\
         pub fn g(s: Step) -> u8 { match s { Step::Done => 1, Step::NeedToken => 2 } }\n",
    );
    put(
        "c/src/lib.rs",
        "use a::Effect as Step;\n\
         pub fn f(s: Step) -> u8 { match s { Step::Send => 1, Step::Discard => 2, Step::Done => 3 } }\n\
         pub fn h(s: Step) -> u8 { match s { Step::Send => 1, _ => 0 } }\n",
    );
    let out = ur_stdout_allow_findings(&[
        "--root",
        base.to_str().unwrap(),
        "enum-coverage",
        "--all",
        "--min-variants",
        "0",
    ]);
    let text = String::from_utf8_lossy(&out).to_string();
    assert!(!text.contains("NeedToken"), "{text}");
    assert!(!text.contains("c/src/lib.rs:2"), "{text}");
    assert!(
        text.contains("Effect\t0.33\t1/3\tSend\tDiscard,Done\t") && text.contains("c/src/lib.rs:3"),
        "{text}"
    );
}

/// FIELD_REPORTS 2026-12-23 #123: an alias of a generated enum in another
/// crate (`use kr_proto::…::subject::Key as S`) is no name of a local `enum
/// Key`. The import's path rules the local enum out, and so does a variant it
/// does not have, for every command that reads the enum-site collector. An
/// alias whose path does lead to an enum of the tree is still scored.
#[test]
fn an_alias_of_an_enum_outside_the_tree_is_not_the_local_enum_of_its_name() {
    let base = scratch("enum-alias-foreign");
    let put = |rel: &str, text: &str| {
        let p = base.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    put(
        "Cargo.toml",
        "[workspace]\nmembers = [\"proto\", \"app\"]\nresolver = \"2\"\n",
    );
    for (dir, name) in [("proto", "kr-proto"), ("app", "app")] {
        put(
            &format!("{dir}/Cargo.toml"),
            &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n"),
        );
    }
    put(
        "proto/src/lib.rs",
        "pub mod privacy {\n    pub mod v1 {\n        tonic::include_proto!(\"privacy.v1\");\n    }\n}\n",
    );
    put(
        "app/src/lib.rs",
        "pub mod privacy;\npub mod order;\npub mod landing;\npub mod filter;\npub mod real;\npub mod facade;\npub mod grades;\n",
    );
    // The report's first shape: as many variants as the local enum.
    put(
        "app/src/privacy.rs",
        r#"pub enum Key { Email(String), Phone(String), Party(u64) }
pub fn from_proto(k: Option<kr_proto::privacy::v1::subject::Key>) -> Option<Key> {
    use kr_proto::privacy::v1::subject::Key as S;
    match k {
        Some(S::Email(e)) => Some(Key::Email(e)),
        Some(S::Phone(p)) => Some(Key::Phone(p)),
        Some(S::PartyId(id)) => Some(Key::Party(id)),
        None => None,
    }
}
pub fn mailed(k: &kr_proto::privacy::v1::subject::Key) -> u8 {
    use kr_proto::privacy::v1::subject::Key as S;
    match k {
        S::Email(_) => 1,
        S::Phone(_) => 2,
        _ => 0,
    }
}
pub fn own(k: &Key) -> u8 {
    match k {
        Key::Email(_) => 1,
        Key::Phone(_) => 2,
        _ => 0,
    }
}
"#,
    );
    // Its second: more variants, against an unrelated enum elsewhere. No
    // import says so in `glob`: there the variants do.
    put("app/src/order.rs", "pub enum Kind { Order, Quote }\n");
    put(
        "app/src/landing.rs",
        r#"use kr_proto::mkt::v1::page_block::Kind as PageKind;
pub fn body(k: PageKind) -> u8 {
    match k {
        PageKind::Block(_) => 1,
        PageKind::Hero(_) => 2,
        PageKind::Quote(_) => 3,
        PageKind::Form(_) => 4,
    }
}
pub fn quoted(k: &PageKind) -> bool {
    matches!(k, PageKind::Quote(_))
}
pub mod glob {
    use kr_proto::mkt::v1::page_block::*;
    pub fn chain(k: Kind) -> u8 {
        if k == Kind::Hero { 1 } else if k == Kind::Quote { 2 } else if k == Kind::Order { 3 } else { 0 }
    }
}
"#,
    );
    // The path's root is an import itself.
    put(
        "app/src/filter.rs",
        r#"use kr_proto::privacy::v1::subject;
pub fn row(k: &subject::Key) -> u8 {
    use subject::Key as V;
    match k { V::Email(_) => 1, _ => 0 }
}
"#,
    );
    // Aliases that do lead to the local enums, straight and by a re-export.
    put("app/src/facade.rs", "pub use crate::order::Kind;\n");
    put(
        "app/src/real.rs",
        r#"use crate::privacy::Key as K;
use crate::facade::Kind as F;
pub fn straight(k: &K) -> u8 {
    match k { K::Email(_) => 1, K::Phone(_) => 2, _ => 0 }
}
pub fn passed_on(k: &F) -> bool {
    matches!(k, F::Quote)
}
"#,
    );
    // A facade crate passes another crate's enum on, renamed in a fn body.
    put(
        "level/Cargo.toml",
        "[package]\nname = \"level\"\nversion = \"0.1.0\"\n",
    );
    put("level/src/lib.rs", "pub enum Grade { One, Two, Three }\n");
    put(
        "problems/Cargo.toml",
        "[package]\nname = \"problems\"\nversion = \"0.1.0\"\n",
    );
    put("problems/src/lib.rs", "pub use level::{Grade};\n");
    put(
        "app/src/grades.rs",
        "use problems::Grade;\npub fn next(g: Grade) -> u8 {\n    use Grade as G;\n    \
         match g { G::One => 2, G::Two => 3, _ => 0 }\n}\n",
    );
    let run = |args: &[&str]| {
        let mut a = vec!["--root", base.to_str().unwrap()];
        a.extend_from_slice(args);
        String::from_utf8_lossy(&ur_stdout_allow_findings(&a)).to_string()
    };
    let coverage = run(&["enum-coverage", "--all", "--min-variants", "0"]);
    let rows: Vec<&str> = coverage.lines().filter(|l| l.contains(".rs:")).collect();
    let has = |cover: &str, at: &str| rows.iter().any(|r| r.contains(cover) && r.contains(at));
    assert!(
        has("Key\t0.67\t2/3\t", "app/src/privacy.rs:20"),
        "{coverage}"
    );
    assert!(has("Key\t0.67\t2/3\t", "app/src/real.rs:4"), "{coverage}");
    assert!(has("Kind\t0.50\t1/2\t", "app/src/real.rs:7"), "{coverage}");
    assert!(
        has("Grade\t0.67\t2/3\t", "app/src/grades.rs:4"),
        "{coverage}"
    );
    assert_eq!(rows.len(), 4, "{coverage}");
    for cmd in ["parallel-matches", "catch-all-arms", "divergence"] {
        for name in ["Key", "Kind"] {
            let out = run(&[cmd, name]);
            for foreign in ["privacy.rs:4", "privacy.rs:13", "landing.rs", "filter.rs"] {
                assert!(!out.contains(foreign), "{cmd} {name}: {out}");
            }
        }
    }
    assert!(run(&["catch-all-arms", "Key"]).contains("real.rs:4"));
    assert!(run(&["parallel-matches", "Key"]).contains("privacy.rs:20"));
}

// ── pool-in-transaction: a second connection while one is held ────────────

const POOL_FIXTURE: &str = "tests/fixtures/pooltx";

/// FIELD_REPORTS 2026-12-22 #122. The fixture marks each line that must be a
/// row with the row's kind; every other line, after a commit, a `drop(tx)` in
/// a branch, a move, the end of a block, on another pool or in another task,
/// must be silent.
#[test]
fn a_second_connection_is_reported_only_while_one_is_held() {
    let source = std::fs::read_to_string(format!("{POOL_FIXTURE}/src/lib.rs")).unwrap();
    let mut marked: Vec<String> = Vec::new();
    for (i, line) in source.lines().enumerate() {
        for kind in ["given", "helper"] {
            if line.ends_with(&format!("; // {}", kind.to_uppercase())) {
                marked.push(format!("{kind} {}", i + 1));
            }
        }
    }
    let out = ur_stdout(&["--root", POOL_FIXTURE, "pool-in-transaction"]);
    let text = String::from_utf8_lossy(&out).to_string();
    let mut rows: Vec<String> = rows_of(&out)
        .iter()
        .map(|r| {
            let cells: Vec<&str> = r.split('\t').collect();
            format!("{} {}", cells[0], cells[2].rsplit(':').next().unwrap())
        })
        .collect();
    marked.sort();
    rows.sort();
    assert_eq!(rows, marked, "{text}");
    assert!(
        text.contains("`newest_change(…)` is given `self.pool`")
            && text.contains("while `tx` (line 21) holds one"),
        "the row names the call, the pool and the holder:\n{text}"
    );
}

/// The calls given the pool gate `audit`; the ones that reach it through a
/// helper are leads.
#[test]
fn audit_gates_the_calls_given_the_pool() {
    let dir = scratch("pool-helper-only");
    let run = |root: &str| {
        let out = ur()
            .args(["--root", root, "--all-stdout", "audit", "--only"])
            .arg("pool-in-transaction")
            .output()
            .unwrap();
        let s = String::from_utf8_lossy(&out.stdout).to_string();
        (out.status.code(), s)
    };
    let (code, s) = run(POOL_FIXTURE);
    assert_eq!(code, Some(1), "{s}");
    assert!(s.contains("audit: 10 gating"), "{s}");
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"
pub struct App { pool: PgPool }
impl App {
    pub async fn run(&self) -> Result<(), Error> {
        let tx = self.pool.begin().await?;
        self.count().await?;
        tx.commit().await
    }
    async fn count(&self) -> Result<i64, Error> {
        sqlx::query_scalar("SELECT 1").fetch_one(&self.pool).await
    }
}
"#,
    )
    .unwrap();
    let (code, s) = run(dir.to_str().unwrap());
    assert_eq!(code, Some(0), "{s}");
    assert!(s.contains("helper\t0.50"), "{s}");
}

#[test]
fn a_second_connection_can_be_waived_and_explained() {
    let dir = scratch("pool-waived");
    let source = |waiver: &str| {
        format!(
            "pub async fn f(pool: &PgPool) -> R {{\n    let tx = pool.begin().await?;\n    \
             {waiver}\n    count(pool).await?;\n    tx.commit().await\n}}\n"
        )
    };
    let root = dir.to_str().unwrap();
    std::fs::write(dir.join("src/lib.rs"), source("")).unwrap();
    let out = ur_all(&["--root", root, "pool-in-transaction", "--suggest-waivers"]);
    let line = "// unruster: ok(pool-in-transaction/given) ";
    assert!(out.contains(line), "{out}");
    let waiver = format!("{line}2026-12-23 — one task, a pool of ten");
    std::fs::write(dir.join("src/lib.rs"), source(&waiver)).unwrap();
    let out = ur_stdout(&["--root", root, "pool-in-transaction"]);
    assert!(rows_of(&out).is_empty(), "{waiver}");
    let explained = ur_all(&["explain", "pool-in-transaction"]);
    assert!(
        explained.contains("unruster pool-in-transaction"),
        "{explained}"
    );
}
