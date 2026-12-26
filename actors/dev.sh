#!/usr/bin/env bash
# Developer feedback only. Run from the checkout root inside the pinned shell.
set -euo pipefail
trap 'echo "Not checked here: other Packs’ tests, Web, native Rust or host integration, signing, deployment, cross-machine equality or the full gate." >&2' EXIT
cd -P .
export LC_ALL=C TZ=UTC
if [[ $# -lt 1 || $# -gt 2 || ! $1 =~ ^actors/[a-z][a-z0-9-]*/?$ ]]; then
  echo "usage: bash actors/dev.sh actors/<name> [stored.json]" >&2
  exit 2
fi
if ! output=$(bash actors/check.sh "$@"); then
  printf '%s\n' "$output" >&2
  exit 1
fi
printf '%s\n' "$output" >&2
timeout 5s bun contract/compare.ts "$PWD/$1" <<<"${output##*$'\n'}"
