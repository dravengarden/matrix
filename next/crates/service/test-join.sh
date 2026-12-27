#!/usr/bin/env bash
# Run from next/ in the pinned shell with the Wasm target available.
set -euo pipefail
wasm=$(bash crates/session-core/build-wasm.sh | tail -1)
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
bash packs/session/stage.sh "$wasm" "$stage/session"
SESSION_FIXTURE="$stage/session" cargo test --locked -p service --test joined -- --ignored --skip recovery --nocapture
