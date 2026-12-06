# Changelog

One line per user-visible change, newest release first. A fix for a field
report names its entry in `FIELD_REPORTS.md`.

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
