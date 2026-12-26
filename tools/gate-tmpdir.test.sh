#!/usr/bin/env bash
set -euo pipefail
source tools/gate-tmpdir.sh
scratch="$(bash tools/gate-tmpdir.sh)"
tmp="$(mktemp -d -p "$scratch")"
trap 'rm -rf -- "$tmp"' EXIT
fast="$tmp/fast"
slot="$tmp/run/fleet-job/tmp"
mkdir -p "$fast/local" "$slot/nix-shell" "$slot-other"
ln -s "$slot-other" "$slot/escape"

# Only the mountpoint check is simulated. The paths and device IDs are real.
mounted=yes
mountpoint() { [[ "$mounted" == yes && "$2" == "$fast" ]]; }
refused() {
  local message
  if message="$(TMPDIR="$1" fast_scratch "$fast" "$2" 2>&1)"; then
    echo "unexpected scratch directory: $message" >&2
    exit 1
  fi
  [[ "$message" == "Set TMPDIR to a writable directory on mounted $fast before running Matrix gates or builds" ]]
}
[[ "$(TMPDIR="$fast/local" fast_scratch "$fast" "")" == "$fast/local" ]]
[[ "$(TMPDIR="$slot" fast_scratch "$fast" "$slot")" == "$slot" ]]
[[ "$(TMPDIR="$slot/nix-shell" fast_scratch "$fast" "$slot")" == "$slot/nix-shell" ]]
refused "$slot-other" "$slot"
refused "$slot/escape" "$slot"
refused "$slot" ""
mounted=no
refused "$slot" "$slot"
mounted=yes
# Use a different filesystem without needing mount privileges.
for other in /dev/shm /tmp /var/tmp; do
  if [[ -w "$other" && -x "$other" && "$(stat -c %d "$other")" != "$(stat -c %d "$fast")" ]]; then
    refused "$other" "$other"
    exit 0
  fi
done
echo "no writable second filesystem for scratch regression" >&2
exit 1
