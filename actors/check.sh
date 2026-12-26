#!/usr/bin/env bash
set -euo pipefail
# The Web workspace still uses an older compiler and Bun declarations.
tools='{"private":true,"dependencies":{"@typespec/compiler":"1.9.0","typescript":"7.1.2","@types/bun":"1.5.0","@types/node":"26.6.12","oxlint":"1.99.0","oxlint-tsgolint":"7.1.2000"}}'
schema=209f6575318c0238a602a7888f8885c5a9afc0d55f8a89b330fdc6e1e9d8173f
if ! cmp -s <(echo "$tools $schema") actors/node_modules/.actor-tools; then
  scratch=$(bash tools/gate-tmpdir.sh)
  work=$(mktemp -d -p "$scratch")
  trap 'rm -rf -- "$work"' EXIT
  echo "$tools" > "$work/package.json"
  bun install --cwd "$work" --no-save --ignore-scripts --backend=copyfile >&2
  # TypeSpec 1.9 declares UnionVariant.node with explicit undefined but omits
  # that case on its base. Correct the private declaration copy only, keeping
  # exactOptionalPropertyTypes and library checks on for the entire project.
  types="$work/node_modules/@typespec/compiler/dist/src/core/types.d.ts"
  echo "$schema  $types" | sha256sum --check --status
  sed -i '/^export interface BaseType {/,/^}/ s/node?: Node;/node?: Node | undefined;/' "$types"
  mkdir -p actors/node_modules
  cp -a "$work/node_modules/." actors/node_modules/
  echo "$tools $schema" > actors/node_modules/.actor-tools
fi
mkdir -p contract/node_modules
ln -sfn ../../actors/node_modules/@typespec contract/node_modules/@typespec
export PATH="$PWD/actors/node_modules/.bin:$PATH"

# Validate the selection before passing any path to the test runner.
selection=$(bun tools/pack-gate/layout.ts "$@")
mapfile -t packs <<<"$selection"
roots=(actors contracts/actor-sdk-v1 contract tools/pack-gate)
mapfile -d '' files < <(find "${roots[@]}" -name node_modules -prune -o -type f -name '*.ts' -print0)
tsc -p actors/tsconfig.json
oxlint --disable-nested-config --type-aware --tsconfig actors/tsconfig.json -c actors/oxlint.json "${files[@]}"
if [[ -z ${1:-} ]]; then
  bash tools/pack-gate/view-release.test.sh
  fixture=components/server-runtime/src/pack_views
  bun contract/build.ts "$fixture" --check
  bun test ./contract ./tools/pack-gate "./$fixture/contract.test.ts" ./contracts/actor-sdk-v1 ./tools/replay-supervisor-strategy_test.ts ./actors
else
  timeout 5s bun test "${packs[0]}"
fi
for dir in "${packs[@]}"; do
  timeout 5s bun tools/pack-gate/gate.ts "$dir" "${2:-}"
done
