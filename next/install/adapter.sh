#!/usr/bin/env bash
# Bundle an approved adapter with the target service's wire decoders.
set -euo pipefail
test "$#" = 2 || { echo "usage: adapter.sh GUI_DIRECTORY OUTPUT.js" >&2; exit 2; }
next=$(cd "$(dirname "$0")/.." && pwd)
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/crates/service" "$stage/contract"
cp -R "$1" "$stage/gui"
cp "$next"/contract/*generated.ts "$stage/contract/"
cp "$next"/crates/service/*generated.ts "$stage/crates/service/"
bun build "$stage/gui/install.ts" --target browser --format iife --outfile "$2"
