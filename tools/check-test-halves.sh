#!/usr/bin/env bash
# check-test-halves.sh ALL HALF HALF: three `cargo nextest list --message-format
# json` files. Every test of ALL must be in exactly one HALF, and no HALF may be
# empty. A mistake in a filter would otherwise drop tests from a green gate.
set -euo pipefail
(($# == 3)) || { echo "usage: check-test-halves.sh ALL HALF HALF" >&2; exit 2; }
selected() {
  jq -er '."rust-suites" | to_entries[] | .key as $binary | .value.testcases | to_entries[]
    | select(.value."filter-match".status == "matches") | "\($binary) \(.key)"' "$1" | LC_ALL=C sort
}
all="$(selected "$1")" || { echo "test halves: no tests in the whole graph" >&2; exit 1; }
first="$(selected "$2")" || { echo "test halves: the first half is empty" >&2; exit 1; }
second="$(selected "$3")" || { echo "test halves: the second half is empty" >&2; exit 1; }
both="$(LC_ALL=C sort <<<"$first"$'\n'"$second")"
if [[ "$both" != "$all" ]]; then
  echo "test halves: not every test runs exactly once ('<' never runs, '>' runs twice or is unknown)" >&2
  diff <(echo "$all") <(echo "$both") | grep '^[<>]' >&2 || true
  exit 1
fi
echo "test halves: $(wc -l <<<"$first") + $(wc -l <<<"$second") = $(wc -l <<<"$all") tests, each in exactly one half"
