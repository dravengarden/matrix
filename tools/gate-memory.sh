#!/usr/bin/env bash
# Print the effective memory ceiling in bytes, or source for gate_budget.
# A slot can have no limit of its own while its parent throttles both slots.
gate_memory() {
  local root="${GATE_CGROUP_ROOT:-/sys/fs/cgroup}" group limit file value
  limit=$(awk '/^MemTotal:/ {printf "%.0f\n", $2 * 1024}' "${GATE_MEMINFO:-/proc/meminfo}") || return 1
  [[ $limit =~ ^[0-9]+$ ]] || return 1
  group=$(sed -n 's/^0:://p' "${GATE_CGROUP_FILE:-/proc/self/cgroup}" 2>/dev/null || true)
  while [[ $group == /* ]]; do
    for file in memory.max memory.high; do
      if read -r value 2>/dev/null <"$root$group/$file" &&
          [[ $value =~ ^[0-9]+$ ]] && ((value < limit)); then
        limit=$value
      fi
    done
    [[ $group != / ]] || break
    group=${group%/*}
    group=${group:-/}
  done
  echo "$limit"
}

gate_budget() {
  local cores bytes
  cores=$(bash tools/gate-cores.sh) || return 1
  bytes=$(gate_memory) || return 1
  gate_memory_mib=$((bytes / 1048576))
  tokens=$((cores > 4 ? cores - 4 : 2))
  serial=0
  # Every Cargo lane has one implicit job outside the shared FIFO.
  if ((gate_memory_mib < 32768)); then
    serial=1
    tokens=0
    # Cargo prefers an inherited jobserver to CARGO_BUILD_JOBS. Fleet
    # supplies both flags, so otherwise a single lane still fans out.
    unset CARGO_MAKEFLAGS MAKEFLAGS MFLAGS
    cargo_js=CARGO_BUILD_JOBS=1
    export "$cargo_js"
  else
    cargo_js="MAKEFLAGS=--jobserver-auth=fifo:$1"
  fi
  echo "gate: $cores CPUs, $gate_memory_mib MiB, $tokens shared compile tokens, serial=$serial"
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
  set -euo pipefail
  gate_memory
fi
