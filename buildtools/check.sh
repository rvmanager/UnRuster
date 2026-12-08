#!/usr/bin/env zsh
# The local gate: run by hand before every commit (there is no CI).
# Whole tree, from the repository root; warnings are errors; the exit code is
# the gate. Cheapest first: formatter, linter, our analyser, tests.
set -euo pipefail

root=${0:A:h:h}

step() {
  print -r -- ""
  print -r -- "--- $1"
}

step "cargo fmt (check)"
(cd $root && cargo fmt --all --check)

step "cargo clippy (all targets, warnings are errors)"
(cd $root && cargo clippy --workspace --all-targets -- -D warnings)

step "unruster audit (whole tree)"
(cd $root && unruster audit --gating-only)

step "cargo test"
(cd $root && cargo test --workspace)

print -r -- ""
print -r -- "gate: all steps passed"
