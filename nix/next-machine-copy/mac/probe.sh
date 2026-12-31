#!/bin/bash
# mac-matrix only, in a disposable public source snapshot. Enrollment test only.
set -euo pipefail
[[ $(uname -s) == Darwin && $(uname -m) == arm64 && ${1:-} == mac-matrix ]] || exit 2
cd "$(dirname "$0")/../../.."
probe=$PWD/nix/next-machine-copy/mac
[[ -z ${NEXT_CHECKOUT_WRITER_REVISION:-} ]] || exit 2
python3 -I -c 'import websockets.sync.server'
scratch=$(mktemp -d "${TMPDIR:-/var/tmp}/next-machine.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/src"
# Keep patching out of the checkout and reuse the sandbox task's Cargo cache.
tar --exclude='./.git' --exclude='./target' --exclude='node_modules' -cf - . |
    tar -C "$scratch/src" -xf -
cd "$scratch/src"
delta=nix/next-machine-copy
for change in copy questions checkout person-only; do
    patch -p1 -F 0 -t < "$delta/$change.patch"
done
cp "$delta"/{checkout,isolated}.rs components/machine/src/machine_cli/
cat "$delta/retire.rs" >>components/store/src/session_workspace/reclaim.rs
cat "$delta/terminal.rs" >>components/machine/src/machine_broker/deleted_session_cleanup.rs
# This probe has no checkout writer, worker or Git transport. No project is attached.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$scratch/target}"
CARGO_PROFILE_DEV_DEBUG=0 cargo build --locked --no-default-features --features machine-host \
    --jobs 2 -p matrix-machine --bin matrix-machine
bin=$scratch/next-machine-copy
cp "$CARGO_TARGET_DIR/debug/matrix-machine" "$bin"
lipo -verify_arch arm64 "$bin"
codesign --force --options runtime --sign - "$bin"
codesign --verify --strict --verbose=2 "$bin"
python3 -IB "$probe/enroll.py" "$bin"
