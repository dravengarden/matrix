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
  # Each Cargo invocation also has an implicit job outside the FIFO. Below
  # 32 GiB run one lane, reserving 8 GiB for that job and 6 GiB per token.
  if ((gate_memory_mib < 32768)); then
    serial=1
    local cap=$(((gate_memory_mib - 8192) / 6144))
    ((cap >= 1)) || cap=1
    ((tokens <= cap)) || tokens=$cap
  fi
  echo "gate: $cores CPUs, $gate_memory_mib MiB, $tokens shared compile jobs, serial=$serial"
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
  set -euo pipefail
  gate_memory
fi
