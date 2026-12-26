#!/usr/bin/env bash
set -euo pipefail
source tools/gate-memory.sh
scratch="$(bash tools/gate-tmpdir.sh)"
tmp="$(mktemp -d -p "$scratch")"
trap 'rm -rf -- "$tmp"' EXIT
export GATE_CGROUP_ROOT="$tmp/tree" GATE_CGROUP_FILE="$tmp/group" GATE_MEMINFO="$tmp/meminfo"
mkdir -p "$GATE_CGROUP_ROOT/jobs/slot"
echo 'MemTotal: 67108864 kB' > "$GATE_MEMINFO"
echo '0::/jobs/slot' > "$GATE_CGROUP_FILE"
expect() {
  local actual
  actual=$(bash tools/gate-memory.sh)
  [[ $actual == "$1" ]] || { echo "expected $1 bytes, got $actual" >&2; exit 1; }
}
expect 68719476736
echo max > "$GATE_CGROUP_ROOT/jobs/slot/memory.max"
echo 23622320128 > "$GATE_CGROUP_ROOT/jobs/memory.max"
echo 21474836480 > "$GATE_CGROUP_ROOT/jobs/memory.high"
expect 21474836480
cores=$(bash tools/gate-cores.sh)
(
  export CARGO_MAKEFLAGS=outer MAKEFLAGS=outer MFLAGS=outer RUSTC_WRAPPER=sccache
  gate_budget "$tmp/fifo"
  ((serial && tokens == 0 && CARGO_BUILD_JOBS == (cores < 3 ? cores : 3)))
  [[ $cargo_js == CARGO_BUILD_JOBS="$CARGO_BUILD_JOBS" ]]
  [[ ! -v CARGO_MAKEFLAGS && ! -v MAKEFLAGS && ! -v MFLAGS ]]
  [[ $GATE_RUSTC_INNER == sccache && $RUSTC_WRAPPER == "$tmp/sccache" ]]
  [[ $RUSTC_WRAPPER -ef "$PWD/tools/gate-rustc.sh" ]]
)
echo '100000 100000' > "$GATE_CGROUP_ROOT/jobs/cpu.max"
(
  unset RUSTC_WRAPPER
  gate_budget "$tmp/fifo"
  ((CARGO_BUILD_JOBS == 1))
)
echo 'max 100000' > "$GATE_CGROUP_ROOT/jobs/cpu.max"
echo 10737418240 > "$GATE_CGROUP_ROOT/jobs/slot/memory.max"
expect 10737418240
(
  unset RUSTC_WRAPPER
  gate_budget "$tmp/fifo"
  ((serial && tokens == 0 && CARGO_BUILD_JOBS == 1))
  [[ $RUSTC_WRAPPER == "$PWD/tools/gate-rustc.sh" && -z $GATE_RUSTC_INNER ]]
)
echo 4096 > "$GATE_CGROUP_ROOT/memory.high"
expect 4096
echo '0::/' > "$GATE_CGROUP_FILE"
expect 4096
echo max > "$GATE_CGROUP_ROOT/memory.high"
expect 68719476736
export CARGO_MAKEFLAGS=outer MAKEFLAGS=outer MFLAGS=outer RUSTC_WRAPPER=sccache
gate_budget "$tmp/fifo"
[[ $CARGO_MAKEFLAGS == outer && $MAKEFLAGS == outer && $MFLAGS == outer ]]
[[ $RUSTC_WRAPPER == sccache ]]
((!serial && tokens == (cores > 4 ? cores - 4 : 2)))
[[ $cargo_js == "MAKEFLAGS=--jobserver-auth=fifo:$tmp/fifo" ]]
