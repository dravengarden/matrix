#!/usr/bin/env bash
set -euo pipefail
tmp=$(mktemp -d -p "$(bash tools/gate-tmpdir.sh)")
cleanup() {
  for pid in $(jobs -pr); do kill "$pid" 2>/dev/null || :; done
  wait || :
  rm -rf "$tmp"
}
trap cleanup EXIT
export HOME=$tmp
b=$tmp/worktrees/matrix-agents
book=$b/locks/booked
mkdir -p "$book" "$b"/{log,bin}
cp tools/build-queue/rustc-gate "$b/bin/rustc-gate"
echo 24 >"$b/locks/budget"
# Inspect the actual reservation from a fake compiler, including a warm test.
root_unit() {
  local expected=$1 source=$2
  shift 2
  "$b/bin/rustc-gate" bash -c '
    shopt -s nullglob
    tickets=("$HOME"/worktrees/matrix-agents/locks/booked/*-"$PPID")
    if [[ $1 == 0 ]]; then [[ ${#tickets[@]} == 0 ]]; exit; fi
    [[ ${#tickets[@]} == 1 && $(<"${tickets[0]}") == "$1 run" ]]
  ' compiler "$expected" --crate-name renamed_root "$source" --out-dir root-out --crate-type lib "$@"
}
root_unit 8 src/lib.rs --test
mkdir -p "$tmp/inc/renamed_root-1"
root_unit 6 "$PWD/src/lib.rs" --test -C "incremental=$tmp/inc"
root_unit 5 src/lib.rs
root_unit 5 src/lib.rs --test --emit=metadata
root_unit 4 src/lib.rs --emit=metadata
root_unit 0 components/store/src/lib.rs --test

# Simulated live processes. Name their argv[0] as the liveness check expects.
mkfifo "$tmp/hold" "$tmp/ready"; exec 9<>"$tmp/hold"
live() {
  bash -c 'echo ready >"$HOME/ready"; read -t 60 -u 9' "$1" & id=$!
  read -r -t 5 ready <>"$tmp/ready"
}
now=${EPOCHREALTIME/./}
live rustc-gate; older=$book/$((now-70000000))-$id; echo '10 run' >"$older"
live rustc-gate; head=$book/$((now-60000000))-$id; echo '16 wait' >"$head"
live rustc-gate; young=$book/$((now-50000000))-$id; echo '5 run' >"$young"
live controller-release; release=$id
run() { timeout 2 "$b/bin/rustc-gate" true --crate-name "$1" --out-dir out --crate-type lib; }
block() { local rc=0; run "$1" || rc=$?; [[ $rc == 124 ]]; }
run matrix_server_routes # 16+5+3=24
block matrix_machine # 16+5+4>24
rm "$older"
block matrix_machine # head still owns its space
echo '16 run' >"$head"
run matrix_server_routes
rm "$young"
echo "12 $release" >"$b/locks/release"
block matrix_server_routes # lowered budget
echo '16 wait' >"$head"
block matrix_server_routes # oversized head will run alone
rm "$head"
run matrix_machine
echo "aggregate reservation, head drain, reduced release budget and oversized head passed"
