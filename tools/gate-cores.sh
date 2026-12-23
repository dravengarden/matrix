#!/usr/bin/env bash
# How many CPUs this process may really use: `nproc` ignores a CPU quota on a
# parent cgroup. A gate that starts more jobs than its quota is paused as a whole,
# for up to half a second, and tests that watch the clock fail.
set -euo pipefail
cores="$(nproc 2>/dev/null || echo 8)"
root="${GATE_CGROUP_ROOT:-/sys/fs/cgroup}"
group="$(sed -n 's/^0:://p' "${GATE_CGROUP_FILE:-/proc/self/cgroup}" 2>/dev/null || true)"
while [[ "$group" == /?* ]]; do
  if read -r quota period 2>/dev/null <"$root$group/cpu.max" && [[ "$quota" != max ]]; then
    allowed=$((quota / period))
    ((allowed >= 1)) || allowed=1
    ((allowed < cores)) && cores=$allowed
  fi
  group="${group%/*}"
done
echo "$cores"
