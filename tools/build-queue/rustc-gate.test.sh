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
# Inspect the actual reservation in MiB from a fake compiler. Warm books the same.
root_unit() {
  local expected=$1 source=$2
  shift 2
  "$b/bin/rustc-gate" bash -c '
    shopt -s nullglob
    tickets=("$HOME"/worktrees/matrix-agents/locks/booked/*)
    if [[ $1 == 0 ]]; then [[ ${#tickets[@]} == 0 ]]; exit; fi
    [[ ${#tickets[@]} == 1 ]] || exit 1
    { read -r gib state && read -r mib; } <"${tickets[0]}"
    [[ $state == run && $mib == "$1" && $gib == $((($1+1023)/1024)) ]]
  ' compiler "$expected" --crate-name renamed_root "$source" --out-dir root-out --crate-type lib "$@"
}
root_unit 9472 src/lib.rs --test
mkdir -p "$tmp/inc/renamed_root-1"
root_unit 9472 "$PWD/src/lib.rs" --test -C "incremental=$tmp/inc"
root_unit 6144 src/lib.rs
root_unit 6144 src/lib.rs --test --emit=metadata
root_unit 4352 src/lib.rs --emit=metadata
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
run matrix_server_routes # 16+5+2.5<24
block matrix_machine # 16+5+4.25>24
rm "$older"
block matrix_machine # head still owns its space
echo '16 run' >"$head"
run matrix_server_routes
rm "$young"
# Always book the release, whatever this host's memory and Fleet jobs are.
touch "$b/locks/release-full"
echo "12 $release" >"$b/locks/release"
block matrix_server_routes # lowered budget
echo '16 wait' >"$head"
run matrix_server_routes # a head that cannot fit beside the release reserves nothing
rm "$head"
run matrix_machine
echo "aggregate reservation, head drain, reduced release budget and oversized head passed"
