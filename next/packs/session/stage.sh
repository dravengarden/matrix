#!/usr/bin/env bash
# Stage the three files consumed by pack-host Directory::read. Catalog owns
# directory identity, grants, replay and publication.
set -euo pipefail
if [[ $# != 2 ]]; then
    echo "usage: stage.sh <session-core.wasm> <new-directory>" >&2
    exit 2
fi
source_dir=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d -- "$2.XXXXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
cp -- "$1" "$tmp/core"
digest=$(sha256sum < "$tmp/core")
mv -- "$tmp/core" "$tmp/${digest%% *}.wasm"
cp -- "$source_dir/manifest.json" "$tmp/"
bun build "$source_dir/index.ts" --target browser --format esm --outfile "$tmp/index.js"
mv -Tn -- "$tmp" "$2"
if [[ -d "$tmp" ]]; then
    echo "destination already exists" >&2
    exit 1
fi
