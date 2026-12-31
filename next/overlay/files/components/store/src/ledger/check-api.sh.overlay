#!/usr/bin/env bash
# From the repository root in the pinned shell. The record is reviewed, never
# updated by the check. Pass --print to inspect a proposed replacement.
set -euo pipefail
dir=components/store/src/ledger
export LC_ALL=C
(cd "$dir"/../actor_ledger && sha256sum -- *.sql) | diff -u "$dir/schema.sha256" -
if [[ ${1:-} == --schema ]]; then exit 0; fi
doc=target/test-graph/doc/matrix_store.json
read -ra run_env <<<"$(just --evaluate rust_test_env)"
"${run_env[@]}" \
  cargo rustdoc -Z feature-unification --config 'resolver.feature-unification="workspace"' \
  -p matrix-store --lib --all-features --locked --target-dir "$PWD/target/test-graph" \
  -- -Z unstable-options --output-format json \
    -A rustdoc::private_intra_doc_links -A rustdoc::broken_intra_doc_links
tool=$(nix build --no-link --print-out-paths --impure --expr \
  '(builtins.getFlake ("git+file://" + toString ./.)).inputs.nixpkgs.legacyPackages.${builtins.currentSystem}.cargo-public-api')
# Rustdoc expands the conditions of auto traits into private fields, even
# for opaque types. Keep trait polarity and the implementing type. Preserve
# all explicit signatures, including their bounds.
api=$("$tool/bin/cargo-public-api" public-api -s --rustdoc-json "$doc" |
  grep -E 'matrix_store::ledger(::|$|<)' | sed -E '
    /^impl(<[^>]*>)? !?core::(marker|panic)::[^ ]+ for matrix_store::ledger::/s/ where .*//
    s/matrix_store::ledger/ledger/g')
test "$(wc -l <<<"$api")" -le 300
if grep -Ei 'matrix_store::|rusqlite|Connection|CoreTx|provider|vendor|prompt|session|transcript|account|usage|billing|claude|anthropic|codex|openai' <<<"$api"; then
  echo "non-general ledger API" >&2
  exit 1
fi
if [[ ${1:-} == --print ]]; then
  printf '%s\n' "$api"
else
  diff -u "$dir/api.txt" - <<<"$api"
fi
