#!/usr/bin/env bash
# Enter only through the privileged recipe; never create host authority paths.
set -euo pipefail
[[ $EUID == 0 && "$(readlink /proc/self/ns/mnt)" != "$1" && "$(readlink /proc/self/ns/net)" != "$2" ]]
[[ $$ == 1 ]]
mount --make-rprivate /
ip link set lo up
profile=/nix/var/nix/profiles/columbus-components
floor=/var/lib/hawk-component-deployments/cowboy-machine
# Require existing directories on Hawk; do not mkdir on the host filesystem.
[[ -d "$profile" && ! -L "$profile" && -d "$floor" && ! -L "$floor" ]]
scratch=$(mktemp -d /tmp/cw-reader.XXXXXX)
trap 'umount "$floor" 2>/dev/null || true; umount "$profile" 2>/dev/null || true; rm -rf -- "$scratch"' EXIT
mkdir -m 700 "$scratch"/{profiles,floors,cases}
mount --bind "$scratch/profiles" "$profile"
mount --bind "$scratch/floors" "$floor"
export MATRIX_TEST_READER_AUTHORITY="$scratch"
export TMPDIR="$scratch/cases" HOME="$scratch"
# Git verifies the caller's committed worktree, without reading root's config.
export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=safe.directory GIT_CONFIG_VALUE_0="$PWD"
export MATRIX_TEST_TELEMETRY_READER_MATRIX="$4" MATRIX_TEST_TELEMETRY_READER_RECEIPT="$5"
"$3" server::telemetry_binding::resolution::tests::reader_conformance::immutable_telemetry_readers --ignored --exact --nocapture
