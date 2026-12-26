#!/usr/bin/env bash
# Run from the workspace root. The full graph still runs these same tests.
set -euo pipefail
export LC_ALL=C
unset CARGO_BUILD_BUILD_DIR
tmp=$(mktemp -d -p "$(bash tools/gate-tmpdir.sh)")
trap 'rm -rf -- "$tmp"' EXIT

cargo test --locked --no-default-features -p matrix-integration-tests --lib \
    --target-dir target/source-scans --jobs 2 --no-run --message-format=json-render-diagnostics >"$tmp/build"
jq -es '
    [ .[] | select(.reason == "compiler-artifact") ] as $artifacts |
    if any($artifacts[]; .target.name == "matrix_store" or .target.name == "matrix_server_runtime")
    then error("source scans pulled in the full build") else
    [$artifacts[] | select(.profile.test and .executable != null) | .executable] |
    if length != 1 then error("expected one source scan suite") else .[0] end end
' -r "$tmp/build" >"$tmp/binary"
binary=$(<"$tmp/binary")
"$binary" --test-threads 2 --format pretty | tee "$tmp/results"
awk '/^test .* \.\.\. ok$/ { print $2 }' "$tmp/results" | sort >"$tmp/passed"
cut -f3 tools/source-scans/tests.tsv | sort >"$tmp/expected"
test -s "$tmp/expected"
diff -u "$tmp/expected" "$tmp/passed"
