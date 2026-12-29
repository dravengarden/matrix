#!/usr/bin/env bash
# From next/ with SESSION_FIXTURE pointing to the staged session Pack.
# Only this throwaway test graph has the two pre-cutover gates open.
set -euo pipefail
: "${SESSION_FIXTURE:?stage the session Pack first}"
SESSION_FIXTURE=$(realpath "$SESSION_FIXTURE")
export SESSION_FIXTURE
bun test gui/wire.test.ts -t claude_safety_tests
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
cp -r Cargo.toml Cargo.lock contract crates gui install plugins packs "$scratch/"
cd "$scratch"
sed -i 's/^const BEFORE_CUTOVER: bool = true;/const BEFORE_CUTOVER: bool = false;/' \
  crates/service/src/join/provider.rs crates/machine-link/src/connection/floor.rs
echo '#[path = "claude_safety_tests/hop.rs"] mod claude_safety_tests;' >> crates/service/tests/joined.rs
# Never let Cargo reuse the test-only binaries outside this copy.
cargo test --target-dir "$scratch/target" --locked --manifest-path crates/service/Cargo.toml --test joined -- claude_safety_tests --nocapture
