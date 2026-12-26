#!/usr/bin/env bash
# RUSTC_WRAPPER for a single low-memory gate. Clippy may put clippy-driver
# before rustc, so find --crate-name rather than assuming argument positions.
set -euo pipefail
mode=--shared
previous=
for arg in "$@"; do
  if [[ $previous == --crate-name ]]; then
    case "$arg" in
      matrix_server_runtime|matrix_store|matrix_server_store) mode=--exclusive ;;
    esac
    break
  fi
  previous=$arg
done

# Admit one waiter at a time. A writer keeps the entrance locked while
# existing readers drain, so new readers cannot keep passing it. Cargo
# already gave this process its implicit job; never borrow another token.
exec {entrance}>"$GATE_RUSTC_LOCK.queue"
flock --exclusive "$entrance"
exec {holder}>"$GATE_RUSTC_LOCK"
flock "$mode" "$holder"
exec {entrance}>&-

# Keep the lock on the exec'd compiler (or synchronous sccache client).
# Restore the original wrapper environment before sccache computes its key.
unset GATE_RUSTC_LOCK RUSTC_WRAPPER
if [[ -n ${GATE_RUSTC_INNER:-} ]]; then
  export RUSTC_WRAPPER="$GATE_RUSTC_INNER"
  set -- "$RUSTC_WRAPPER" "$@"
fi
unset GATE_RUSTC_INNER
exec "$@"
