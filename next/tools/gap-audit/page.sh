#!/usr/bin/env bash
# page.sh OUT: the page of this checkout, as a release assembles it.
set -euo pipefail
cd "$(dirname "$0")/../../.."
out=$1; work=$(mktemp -d); trap 'chmod -R u+w "$work"; rm -rf "$work"' EXIT
(cd web && bun run build)
bash next/install/adapter.sh next/gui "$work/adapter.js"
cat next/gui/push-worker.js next/gui/off-worker.js >"$work/worker.js"
if [[ -e $out ]]; then chmod -R u+w "$out"; rm -rf "$out"; fi
python3 -B next/install/assemble.py web/dist "$work/adapter.js" "$out" 99999999999 "$work/worker.js"
