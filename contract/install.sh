#!/usr/bin/env bash
# Keep the experimental compiler outside the pinned workspace dependency graph.
set -euo pipefail
scratch=$(bash tools/gate-tmpdir.sh)
work=$(mktemp -d -p "$scratch")
trap 'rm -rf -- "$work"' EXIT
printf '%s\n' '{"private":true,"dependencies":{"@typespec/compiler":"1.9.0","typescript":"7.1.2","@types/node":"24.19.2"}}' >"$work/package.json"
bun install --cwd "$work" --no-save --ignore-scripts
mkdir -p contract/node_modules
cp -a "$work/node_modules/." contract/node_modules/
