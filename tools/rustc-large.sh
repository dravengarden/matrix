#!/usr/bin/env bash
# RUSTC_WRAPPER of the complete gate: compiles the largest crates one at a time.
# One of these rustc processes needs 8 to 12 GB and Cargo starts a library and
# its test build together, so the gate alone could fill a 20 GB build slice.
# Every other crate compiles beside them as usual.
#
# MATRIX_RUSTC_LOCKS names the directory of the lock (`rustc1.lock`), for a host
# where other builds take the same one. MATRIX_RUSTC_CACHE is the compiler cache.
set -euo pipefail
cache=()
if [[ -n "${MATRIX_RUSTC_CACHE:-}" ]]; then cache=("$MATRIX_RUSTC_CACHE"); fi
name="" previous=""
for argument in "$@"; do
  if [[ "$previous" == --crate-name ]]; then name="$argument"; break; fi
  previous="$argument"
done
case "$name" in
  matrix_server_runtime | matrix_store | matrix_machine | cowboy)
    locks="${MATRIX_RUSTC_LOCKS:-${XDG_RUNTIME_DIR:-/tmp}/cowboy-gate-slots}"
    mkdir -p "$locks"
    exec {lock}>"$locks/rustc1.lock"
    flock "$lock"
    # The lock ends with this process; nothing the compiler starts inherits it.
    status=0
    "${cache[@]}" "$@" {lock}>&- || status=$?
    exit "$status"
    ;;
esac
exec "${cache[@]}" "$@"
