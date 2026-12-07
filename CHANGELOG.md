# Changelog

One line per user-visible change, newest release first. A fix for a field
report names its entry in `FIELD_REPORTS.md`.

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
