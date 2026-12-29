# From the repository root, with an operator-supplied set of immutable test inputs.
set -euo pipefail
case "${1:-}" in signals|agent|repeat|cut) ;; *) exit 64 ;; esac
export SCENARIO="$1"
export BINARIES="$(realpath "$2")"
export GUEST_INPUTS="$(realpath "$3")"
test "$(cat "$BINARIES/ref")" = "$(git rev-parse HEAD)"
work=$(mktemp -d -p "$(bash tools/gate-tmpdir.sh)")
trap 'rm -rf "$work"' EXIT
VM=$(python3 next/tests/claude/prepare.py "$work/trial")
export VM
nix build --impure --no-link --print-out-paths -L --expr '
  let
    inputs = import (builtins.toPath (builtins.getEnv "GUEST_INPUTS"));
    guest = import (builtins.toPath (builtins.getEnv "VM"));
  in guest (inputs // {
    binaries = builtins.path { path = builtins.toPath (builtins.getEnv "BINARIES"); name = "guest-programs"; };
    suite = "split";
    scenario = builtins.getEnv "SCENARIO";
  })'
