#!/usr/bin/env bash
# Run in the pinned shell with the unassembled web package as the argument.
set -euo pipefail
root=$(mktemp -d)
trap 'chmod -R u+w "$root"; rm -rf "$root"' EXIT
export BUNDLE_TEST=1 ROUNDS=1 PAGE_BEFORE="$root/installed"
origin=https://localhost:34871
generation=$(date +%s)
cat next/gui/{push,off}-worker.js >"$root/guard"
bash next/install/adapter.sh next/gui "$root/adapter"
python3 -B next/install/assemble.py --bundle "$origin" "$1" "$root/adapter" "$PAGE_BEFORE" "$generation" "$root/guard"
# A new adapter and a genuinely new main file, absent from the installed hashes.
echo >>"$root/adapter"
cp -r "$1" "$root/web"
chmod -R u+w "$root/web"
python3 - "$root/web" <<'PY'
import hashlib, re, sys
from pathlib import Path
web = Path(sys.argv[1])
index = web / "index.html"
html = index.read_text()
old, = re.findall(r'<script type="module"[^>]* src="/assets/(main-[^"]+\.js)"', html)
data = (web / "assets" / old).read_bytes() + b"\n"
new = "main-" + hashlib.sha256(data).hexdigest() + ".js"
(web / "assets" / new).write_bytes(data)
index.write_text(html.replace(old, new))
PY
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
