#!/usr/bin/env bash
# Run from next/ in the pinned shell with the Wasm target available.
set -euo pipefail
for tool in setpriv bash ssh-keygen node npm bun; do command -v "$tool" >/dev/null || { echo "Missing required tool $tool" >&2; exit 1; }; done
wasm=$(bash crates/session-core/build-wasm.sh | tail -1)
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
bash packs/session/stage.sh "$wasm" "$stage/session"
bash translator/check.sh
export TRANSLATOR_FIXTURE="$PWD/translator/.test"
SESSION_FIXTURE="$stage/session" cargo test --locked -p service --test joined -- --ignored --skip recovery --nocapture
SESSION_FIXTURE="$stage/session" cargo test --locked -p service --test host -- --ignored websocket::
