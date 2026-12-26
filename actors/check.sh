#!/usr/bin/env bash
# The actor compiler needs newer Bun and Node declarations than the Web workspace.
# Keep the pinned tools private to this lane, like the contract compiler.
set -euo pipefail
tools='{"private":true,"dependencies":{"typescript":"7.1.2","@types/bun":"1.5.0","@types/node":"26.6.12","oxlint":"1.99.0","oxlint-tsgolint":"7.1.2000"}}'
if ! cmp -s <(echo "$tools") actors/node_modules/.actor-tools; then
  scratch=$(bash tools/gate-tmpdir.sh)
  work=$(mktemp -d -p "$scratch")
  trap 'rm -rf -- "$work"' EXIT
  echo "$tools" > "$work/package.json"
  bun install --cwd "$work" --no-save --ignore-scripts
  mkdir -p actors/node_modules
  cp -a "$work/node_modules/." actors/node_modules/
  cp "$work/package.json" actors/node_modules/.actor-tools
fi
export PATH="$PWD/actors/node_modules/.bin:$PATH"
roots=(actors contracts/actor-sdk-v1)
mapfile -d '' files < <(find "${roots[@]}" -name node_modules -prune -o -type f -name '*.ts' -print0)
bun actors/layout.mjs
tsc -p actors/tsconfig.json
oxlint --disable-nested-config --type-aware --tsconfig actors/tsconfig.json -c actors/oxlint.json "${files[@]}"
bun test ./contracts/actor-sdk-v1 ./tools/replay-supervisor-strategy_test.ts ./actors
