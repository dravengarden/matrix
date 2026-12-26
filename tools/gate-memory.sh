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
    # The three largest ordinary compiles measured 7.4, 5.4 and 4.9 GiB.
    # Budget 6 GiB per job plus 2 GiB for Cargo, cache and other processes.
    local jobs=$(((gate_memory_mib - 2048) / 6144))
    ((jobs >= 1)) || jobs=1
    ((jobs <= cores)) || jobs=$cores
    cargo_js=CARGO_BUILD_JOBS=$jobs
    export "$cargo_js"
    export GATE_RUSTC_LOCK="$1.rustc" GATE_RUSTC_INNER="${RUSTC_WRAPPER:-}"
    export RUSTC_WRAPPER="$PWD/tools/gate-rustc.sh"
    # cc-rs recognizes the C/C++ accelerator by its filename. Keep that
    # name inside the private gate directory without changing PATH.
    if [[ ${GATE_RUSTC_INNER##*/} == sccache ]]; then
      ln -s "$RUSTC_WRAPPER" "${1%/*}/sccache"
      export RUSTC_WRAPPER="${1%/*}/sccache"
    fi
    echo "gate: Cargo jobs=$jobs, exclusive runtime and store compiles"
  else
    cargo_js="MAKEFLAGS=--jobserver-auth=fifo:$1"
  fi
  echo "gate: $cores CPUs, $gate_memory_mib MiB, $tokens shared compile tokens, serial=$serial"
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
  set -euo pipefail
  gate_memory
fi

# An oomd kill bypasses EXIT traps. Leave a snapshot in Fleet's bounded log
# while close to the limit, without logging command lines or environment.
gate_memory_watch() {
  exec python3 - "$@" <<'PY'
from collections import Counter
from pathlib import Path
import sys, time

group = Path("/sys/fs/cgroup" + Path("/proc/self/cgroup").read_text().strip().split("::")[-1])
processes = group / "cgroup.procs"
while not (group / "memory.current").is_file() and group.parent != group:
    group = group.parent
times = Path(sys.argv[2])
while (group / "memory.current").is_file():
    time.sleep(5)
    if int((group / "memory.current").read_text()) < int(sys.argv[1]) * 1048576 * 0.9:
        continue
    stats = dict(line.split() for line in (group / "memory.stat").read_text().splitlines())
    names = Counter()
    for pid in processes.read_text().split():
        try:
            names[Path(f"/proc/{pid}/comm").read_text().strip()] += 1
        except OSError:
            pass
    if times.exists():
        print(*sorted(times.read_text().splitlines(), key=lambda s: int(s.split("s")[0]), reverse=True)[:5], sep="\n")
    print("gate MiB:", *(f"{k}={int(stats[k]) // 1048576}" for k in ("anon", "file", "shmem")), dict(names), flush=True)
PY
}
