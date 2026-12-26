#!/usr/bin/env bash
# Print the parent for disposable build and test directories.
set -euo pipefail

fast_scratch() {
  local fast0="$1" fleet_tmp="$2" scratch
  # Fleet bind-mounts the slot's fast storage at a short path. pwd -P
  # resolves symlinks but retains the bind mount's path.
  if [[ -n "${TMPDIR:-}" ]] && scratch="$(cd -- "$TMPDIR" 2>/dev/null && pwd -P)" &&
    [[ ( "$scratch/" == "$fast0/"* || ( -n "$fleet_tmp" && "$scratch/" == "$fleet_tmp/"* ) ) &&
      -w "$scratch" && -x "$scratch" ]] &&
    mountpoint -q "$fast0" && [[ "$(stat -c %d "$scratch")" == "$(stat -c %d "$fast0")" ]]; then
    printf '%s\n' "$scratch"
  else
    echo "Set TMPDIR to a writable directory on mounted $fast0 before running Matrix gates or builds" >&2
    return 1
  fi
}

if [[ ${BASH_SOURCE[0]} != "$0" ]]; then return 0; fi
fast0=/srv/storage/fast0
host="$(hostname -s)"
if [[ "$host" == falcon ]]; then
  scratch="$(cd -- "${TMPDIR:-/var/tmp}" && pwd -P)"
  [[ -w "$scratch" && -x "$scratch" ]] || {
    echo "Set TMPDIR to a writable directory before running Matrix gates or builds" >&2
    exit 1
  }
  printf '%s\n' "$scratch"
elif [[ "$host" == hawk ]]; then
  fast_scratch "$fast0" /run/fleet-job/tmp
elif [[ "$(pwd -P)/" == "$fast0/"* ]]; then
  fast_scratch "$fast0" ""
else
  (cd -- "${TMPDIR:-/tmp}" && pwd -P)
fi
