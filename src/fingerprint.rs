//! Stable identity for a finding, so two runs can be compared.
//!
//! Findings are naturally keyed `file:line`, and that key is worthless across
//! an edit: inserting three lines at the top of a file "moves" every finding
//! below it, and a naive diff of two runs reports each one as a deletion plus
//! an addition. Measured on this codebase, five of six apparently-new findings
//! after a round of fixes were pure line shift. An agent cannot honestly say
//! "fixed 3, introduced 0" from that.
//!
//! The fingerprint therefore contains **no line number**. It is a hash of:
//!
//! * the check that produced the row,
//! * every identifying cell of the row (the enclosing fn, the variant, the
//!   cast class, …) — but not measurements or scores,
//! * the normalized source text of the flagged line.
//!
//! # What changes it, and why that is right
//!
//! | edit                      | fingerprint |
//! |---------------------------|-------------|
//! | insert lines above        | unchanged   |
//! | edit the flagged line     | changes — a fix, or a different finding |
//! | add a waiver              | gone        |
//! | rename or move the fn     | changes — reported as `moved`, not `fixed` |
//! | reformat the whole file   | changes — the honest limitation |
//!
//! Two identical lines inside one function collide on purpose. They are
//! interchangeable, so the differ compares *counts* per fingerprint rather than
//! trying to pair them up.
//!
//! # Stability
//!
//! FNV-1a rather than `DefaultHasher`: std makes no promise that its hasher's
//! output is stable across releases, and a baseline file that silently
//! invalidates on a Rust upgrade is worse than no baseline. [`SCHEME`] is mixed
//! in and written to baseline files, so changing what goes into the hash
//! reports "baseline from a different scheme" instead of "everything is new".

use crate::emit::Val;

/// Bump when the hash input changes. Baselines record it; a mismatch is
/// reported rather than silently producing a wall of false `new` rows.
///
/// v2: qualified paths in a workspace lost their bogus `src` segment
/// (`mycrate::src::f` → `mycrate::f`), and qpaths are identity cells, so every
/// workspace fingerprint moved. Single-crate baselines are unaffected in
/// content and are still invalidated by this bump — one `--write-baseline` is
/// a far cheaper mistake than a workspace being told its whole codebase is new.
///
/// v3: `file.rs` / `file.rs:N` tokens inside text cells are dropped (see
/// [`normalize`]). `concepts` lists a cluster's other members as
/// `path:line qpath` pairs in one cell, so its fingerprints moved whenever a
/// line was inserted above *another* member — and under `--since`, where the
/// ref is scanned from a temp directory, the cell carried that directory's
/// absolute path, so every concepts row read as gone-and-new on every run.
pub const SCHEME: u32 = 3;

pub const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
pub const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// FNV-1a over a byte slice.
///
/// Shared with [`crate::cache`], which keys its entries by content hash. The
/// two had a copy each — `clones` reported them, and a cache whose hash drifted
/// from this one would not be wrong so much as unexplainable.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h = FNV_OFFSET;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

/// Strip everything from a cell that varies without the finding changing.
///
/// * `name@120-140` → `name`. `--spans` re-embeds line numbers in the fn
///   label; leaving them in would undo the whole point.
/// * `cyclo:58` → `cyclo`. `metrics` renders its measurements as cells; the
///   identity of that row is "this fn is over the threshold", not the exact
///   number, which shifts on any edit inside the fn.
/// * whitespace collapses, so reindentation is not a change.
/// * a token that is a source location — `src/a.rs` or `src/a.rs:120` — is
///   dropped. Where a cell embeds one it sits beside the qualified name that
///   identifies the item, and the location is both line numbers (which shift
///   on an edit elsewhere) and a path (which, for a `--since` snapshot, is a
///   temp directory).
pub fn normalize(s: &str) -> String {
    let s = s.split('@').next().unwrap_or(s);
    let s = match s.rsplit_once(':') {
        Some((head, tail)) if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => s,
    };
    s.split_whitespace()
        .filter(|t| !is_location(t))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `path.rs` or `path.rs:N` — a whole token naming a source location.
fn is_location(token: &str) -> bool {
    let path = match token.rsplit_once(':') {
        Some((head, tail)) if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => token,
    };
    path.ends_with(".rs") && path.len() > 3
}

/// Cells a flag *adds* to a row that is already a row without them: what the
/// row says about the item, not which item it is.
///
/// `was` is `metrics --since`'s previous value, which `audit --changed-since`
/// now prints too; `attrs` is `fields --attrs`. Hashed, either one gave the
/// same finding a second fingerprint whenever the flag was on, so a baseline
/// written by a scoped audit read every metrics row of a plain one as new.
/// Excluding them changes no fingerprint a run without the flags produces.
const ANNOTATION_CELLS: &[&str] = &["was", "attrs"];

/// The identifying part of a row: text cells, normalized. Measurements
/// (`Num`/`Float`/`Bool`) and the `Site` itself are excluded — the first
/// carries values that drift, the second is the line number we are trying to
/// stop depending on.
fn identity_cells(cells: &[(&'static str, Val)]) -> Vec<String> {
    cells
        .iter()
        .filter(|(k, _)| !ANNOTATION_CELLS.contains(k))
        .filter_map(|(_, v)| match v {
            Val::Str(s) => Some(normalize(s)),
            Val::List(items) => Some(
                items
                    .iter()
                    .map(|i| normalize(i))
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            // `Span` joins `Site` here for the same reason: it is line numbers,
            // which is exactly what a fingerprint must not depend on.
            Val::Num(_) | Val::Float(_) | Val::Bool(_) | Val::Site { .. } | Val::Span { .. } => {
                None
            }
        })
        .collect()
}

/// Twelve hex chars: enough that a collision inside one codebase is not a
/// practical concern, short enough to sit in a TSV column.
pub fn of(check: &str, cells: &[(&'static str, Val)], site_text: Option<&str>) -> String {
    let mut input = String::with_capacity(128);
    input.push_str(&SCHEME.to_string());
    input.push('\u{1}');
    input.push_str(check);
    for c in identity_cells(cells) {
        input.push('\u{1}');
        input.push_str(&c);
    }
    if let Some(t) = site_text {
        input.push('\u{1}');
        input.push_str(&normalize(t));
    }
    format!("{:012x}", fnv1a(input.as_bytes()) & 0xffff_ffff_ffff)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(vals: &[(&'static str, Val)]) -> Vec<(&'static str, Val)> {
        vals.to_vec()
    }

    #[test]
    fn spans_and_measurements_are_stripped() {
        assert_eq!(normalize("app::foo::bar@120-140"), "app::foo::bar");
        assert_eq!(normalize("cyclo:58"), "cyclo");
        assert_eq!(normalize("  a   b  "), "a b");
        // A qualified name ending in a segment, not a number, survives intact.
        assert_eq!(normalize("NodeContent::Group"), "NodeContent::Group");
    }

    /// `concepts` puts a cluster's other members in one cell as `path:line
    /// qpath`; the qpath is the identity, the location is noise — and under
    /// `--since` it is a temp directory's absolute path.
    #[test]
    fn embedded_source_locations_are_dropped() {
        let here = "duplicate | a::f src/a.rs:553 b::g src/b.rs";
        let snap = "duplicate | a::f /var/folders/x/T/unruster-baseline-1-HEAD/src/a.rs:571 b::g /var/folders/x/T/unruster-baseline-1-HEAD/src/b.rs";
        assert_eq!(normalize(here), normalize(snap));
        assert_eq!(normalize(here), "duplicate | a::f b::g");
        // Not a location: no `.rs`, or `.rs` is the whole token.
        assert_eq!(
            normalize("foo.rsx bar.rs.bak .rs"),
            "foo.rsx bar.rs.bak .rs"
        );
    }

    #[test]
    fn an_annotation_cell_does_not_participate() {
        let plain = cells(&[
            ("name", Val::Str("unrouted".into())),
            ("at", crate::emit::site("src/x.rs", 4)),
        ]);
        let mut annotated = plain.clone();
        annotated.push(("attrs", Val::Str("#[serde(default)]".into())));
        annotated.push(("was", Val::Str("was:new".into())));
        assert_eq!(of("fields", &plain, None), of("fields", &annotated, None));
    }

    #[test]
    fn the_line_number_does_not_participate() {
        let a = cells(&[
            ("kind", Val::Str("let-_".into())),
            ("context", Val::Str("foo::bar".into())),
            ("at", crate::emit::site("src/x.rs", 12)),
        ]);
        let b = cells(&[
            ("kind", Val::Str("let-_".into())),
            ("context", Val::Str("foo::bar".into())),
            ("at", crate::emit::site("src/x.rs", 900)),
        ]);
        assert_eq!(
            of("error-swallows", &a, Some("let _ = f();")),
            of("error-swallows", &b, Some("let _ = f();")),
            "inserting lines above a finding must not change its identity"
        );
    }

    #[test]
    fn measurements_drifting_does_not_change_identity() {
        let mk = |cyclo: &str| {
            cells(&[
                ("kind", Val::Str("fn".into())),
                ("cyclo", Val::Str(cyclo.into())),
                ("qpath", Val::Str("app::big".into())),
                ("at", crate::emit::site("src/x.rs", 5)),
            ])
        };
        assert_eq!(
            of("metrics", &mk("cyclo:58"), Some("fn big() {")),
            of("metrics", &mk("cyclo:57"), Some("fn big() {")),
            "a fn that is still over threshold is still the same finding"
        );
    }

    #[test]
    fn editing_the_flagged_line_is_a_different_finding() {
        let c = cells(&[
            ("kind", Val::Str("let-_".into())),
            ("at", crate::emit::site("src/x.rs", 12)),
        ]);
        assert_ne!(
            of("error-swallows", &c, Some("let _ = f();")),
            of("error-swallows", &c, Some("let _ = g();")),
        );
    }

    #[test]
    fn the_check_name_separates_otherwise_identical_rows() {
        let c = cells(&[("context", Val::Str("foo::bar".into()))]);
        assert_ne!(of("casts", &c, None), of("stringly", &c, None));
    }

    #[test]
    fn fingerprints_are_stable_across_process_runs() {
        // Hand-computed against the FNV-1a definition rather than a recorded
        // value, so this fails if the algorithm is swapped for something whose
        // stability std does not promise.
        assert_eq!(fnv1a(b""), FNV_OFFSET);
        let expect = {
            let mut h = FNV_OFFSET;
            for b in b"abc" {
                h ^= u64::from(*b);
                h = h.wrapping_mul(FNV_PRIME);
            }
            h
        };
        assert_eq!(fnv1a(b"abc"), expect);
    }
}
