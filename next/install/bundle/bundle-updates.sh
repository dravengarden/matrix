#!/usr/bin/env bash
# Run in the pinned shell with the unassembled web package as the argument.
set -euo pipefail
root=$(mktemp -d)
trap 'chmod -R u+w "$root"; rm -rf "$root"' EXIT
export BUNDLE_TEST=1 ROUNDS=1 PAGE_BEFORE="$root/installed"
# Only the policy of the worker names it.
origin=https://localhost
generation=$(date +%s)
cat next/gui/{push,off}-worker.js >"$root/guard"
bash next/install/adapter.sh next/gui "$root/adapter"
python3 -B next/install/assemble.py --bundle "$origin" "$1" "$root/adapter" "$PAGE_BEFORE" "$generation" "$root/guard"
bash next/install/bundle/new-assets.sh "$1" "$root"
status=0
for transition in offline off; do
  flags=()
  if [[ $transition == offline ]]; then flags=(--bundle "$origin"); fi
  echo "Installed bundle to $transition"
  export BUNDLE_TRANSITION=$transition PAGE="$root/$transition"
  python3 -B next/install/assemble.py "${flags[@]}" "$root/web" "$root/adapter" "$PAGE" "$((generation+1))" "$root/guard" "$PAGE_BEFORE"
  bash tests/session-choice/select.sh updateInstalled || status=1
done
exit "$status"
