#!/usr/bin/env bash
set -euo pipefail
root=$2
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
