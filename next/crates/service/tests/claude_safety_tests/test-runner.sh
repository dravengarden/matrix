#!/usr/bin/env bash
# Both a missing suite and a successful empty filter must identify the guard.
set -euo pipefail
runner=$(realpath crates/service/tests/claude_safety_tests/run.sh)
scratch=$(mktemp -d)
trap 'rm -r "$scratch"' EXIT
cd "$scratch"
mkdir gui
for scenario in absent empty; do
  if [[ $scenario == empty ]]; then
    echo 'import { test } from "bun:test"; test("unrelated", () => {});' >gui/wireReplies.test.ts
  fi
  if SESSION_FIXTURE="$scratch" bash "$runner" >log 2>&1; then
    echo "accepted $scenario page guard" >&2
    exit 1
  fi
  grep -F 'losing a side answer permits only a receipt read did not run' log || { cat log; exit 1; }
done
