#!/bin/bash
# Offline staging only. Do not load launchd jobs, replace the running worker or read a login.
set -euo pipefail
[[ $(uname -s) == Darwin && $(uname -m) == arm64 && $# == 5 ]] || exit 2
resident=$1 worker=$2 worker_sha=$3 generation=$4 out=$5
[[ $generation =~ ^worker-[a-f0-9]{20}$ && $worker_sha =~ ^[a-f0-9]{64}$ ]] || exit 2
[[ -f $resident && -x $resident && ! -L $resident && -f $worker && -x $worker && ! -L $worker ]]
[[ $out == /* && ! -e $out && ! -L $out ]] || exit 2
umask 077
tmp=$(mktemp -d "$(dirname "$out")/.machine.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
cd_root=$(cd "$(dirname "$0")/../../.." && pwd)
cp "$cd_root/packaging/xyz.stormbird.matrix-machine.plist" "$tmp/template.plist"
cp "$resident" "$tmp/next-machine-copy"
cp "$worker" "$tmp/matrix-acp-worker"
cd "$tmp"
printf '%s  matrix-acp-worker\n' "$worker_sha" | shasum -a 256 -c -
plutil -lint template.plist
for binary in matrix-acp-worker next-machine-copy; do
    lipo -verify_arch arm64 "$binary"
done
# Retain every byte of the previously signed worker. Never re-sign an untrusted input.
codesign --verify --strict --verbose=2 matrix-acp-worker
codesign --force --options runtime --sign "${CODE_SIGN_IDENTITY:--}" next-machine-copy
codesign --verify --strict --verbose=2 next-machine-copy
printf '%s\n' "$generation" > worker-generation
shasum -a 256 matrix-acp-worker next-machine-copy template.plist worker-generation > SHA256SUMS
shasum -a 256 -c SHA256SUMS
cd /
mv "$tmp" "$out"
trap - EXIT
