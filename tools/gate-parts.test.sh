#!/usr/bin/env bash
# The parts of the gate together are the full gate: each lane that `check-gate`
# names belongs to one part, and it starts no recipe around `ours`.
set -euo pipefail
source tools/gate-parts.sh
fail() { echo "gate-parts: $1" >&2; exit 1; }

gate="$(sed -n '/^check-gate:/,/^# Real diagnostic CLI/p' justfile | grep -v '^ *#')"
[[ -n $gate ]] || fail "no check-gate in the justfile"
named="$(
  {
    grep -oE '(^|[ ;])(background|timed_lane|run_post|ours) [a-z][a-z-]+' <<<"$gate" | awk '{print $NF}'
    sed -nE 's/.*(^|[ ;])(steps|just) ([a-z -]+).*/\3/p' <<<"$gate" | tr ' ' '\n' | sed '/^$/d'
  } | sort -u
)"
listed="$(sed -n '/^gate_part_of()/,/^}/p' tools/gate-parts.sh | sed -nE 's/^ +([a-z][a-z |-]+)\) echo .*/\1/p' | tr -d ' ' | tr '|' '\n')"
[[ -z "$(sort <<<"$listed" | uniq -d)" ]] || fail "a lane has two lines"
[[ "$named" == "$(sort <<<"$listed")" ]] ||
  fail "the lanes of check-gate and of the list differ: $(diff <(echo "$named") <(sort <<<"$listed") | grep '^[<>]' | tr '\n' ' ')"

# A recipe started directly would run in every part, or be missed by this test.
# Only the line of the failure signals does, because every part has to run it.
direct="$(grep -E '(^|then|[;&|]) *just ' <<<"$gate" | grep -vE '^    just [a-z -]*failure-signals-check [a-z -]*$' || true)"
[[ -z $direct ]] || fail "started without steps or a lane: $direct"

# Each lane runs in the full gate and in one part, or in all of them.
count=$(wc -w <<<"$gate_parts")
for name in $named; do
  owner="$(gate_part_of "$name")"
  runs=0
  for part in $gate_parts; do
    if ours "$name"; then runs=$((runs + 1)); fi
  done
  if [[ $owner == every ]]; then ((runs == count)); else ((runs == 1)); fi || fail "$name runs in $runs parts"
  part=all
  ours "$name" || fail "$name is missing in the full gate"
done

# Anything unknown stops the gate, also where the answer is only a condition.
if (part=all; if ours no-such-lane; then :; fi) 2>/dev/null; then fail "an unknown lane passed"; fi
if (part=all; steps site-check no-such-lane) >/dev/null 2>&1; then fail "an unknown step passed"; fi
if (MATRIX_GATE_PART=nothing gate_part_check) 2>/dev/null; then fail "an unknown part passed"; fi
(unset MATRIX_GATE_PART; gate_part_check; [[ $part == all ]]) || fail "the default is not the full gate"

# `steps` keeps the order and never calls `just` without a recipe.
just() { echo "just $*"; }
part=checks
[[ "$(steps site-check test-graph-build design-check)" == "just site-check design-check" ]] || fail "steps took the wrong recipes"
part=rust
[[ -z "$(steps site-check design-check)" ]] || fail "steps called just for nothing"
