#!/usr/bin/env bash
# In the pinned shell: scale.sh OUTPUT_DIRECTORY [ASSEMBLED_PAGE]
set -euo pipefail
mkdir -p "$1"
page=${2:-}
if [[ -z $page ]]; then
  temp=$(mktemp -d -p "$(bash tools/gate-tmpdir.sh)")
  trap 'rm -rf "$temp"' EXIT
  page=$temp/page
  (cd web && node_modules/.bin/vite build --logLevel error)
  cat next/gui/push-worker.js next/gui/off-worker.js >"$temp/worker.js"
  bash next/install/adapter.sh next/gui "$temp/adapter.js"
  python3 next/install/assemble.py web/dist "$temp/adapter.js" "$page" 99999999999 "$temp/worker.js"
fi
bun tests/parity/scale.mjs "$page" "$1" "${FILTER:-.}"
