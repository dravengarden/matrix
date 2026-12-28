"""Bind a page and its worker to the same immutable file set."""
import base64
import hashlib
import json
import re
from pathlib import Path

from .publish import TYPES, files, origin

HERE = Path(__file__).parent


def enable(page, remote):
    origin(remote)
    html = (page / "index.html").read_text()
    worker = (page / "sw.js").read_text()
    if "self.matrixBundle.download" not in worker:
        raise ValueError("web input lacks the verified download hook")
    hashes = {
        "/assets/" + file.name: base64.b64encode(hashlib.sha256(file.read_bytes()).digest()).decode()
        for file in files(page)
    }
    manifest = json.dumps(hashes, separators=(",", ":"))
    adapter, = re.findall(r'<script data-old="off"[^>]+></script>', html)
    main, = re.findall(r'data-main="([^"]+)"', adapter)
    secured = adapter.replace("></script>", f' data-integrity="sha256-{hashes[main]}"></script>')
    html = html.replace(adapter, f'<template id="bundle-start">{secured}</template>')

    def integrity(match):
        tag, path = match.groups()
        extra = "" if "crossorigin" in tag else ' crossorigin="anonymous"'
        return f'{tag}{extra} integrity="sha256-{hashes[path]}"'

    html = re.sub(r'(<(?:script|link)\b[^>]*?\s(?:src|href)="(/assets/[^"]+)")', integrity, html)
    start = (HERE / "start.js").read_text()
    html = html.replace("</head>", f'<meta name="matrix-bundle" content="{remote}"><script>{start}</script></head>')
    # Keep the full manifest after the splash, out of the first paint.
    html = html.replace("</body>", f'<script type="application/json" id="bundle-hashes">{manifest}</script></body>')
    if html.count('id="bundle-hashes"') != 1 or html.count('id="bundle-start"') != 1:
        raise ValueError("missing bundle entry or manifest")
    mime = {suffix[1:]: values for suffix, values in TYPES.items()}
    setup = (HERE / "worker.js").read_text()
    worker = (f"// bundle {remote}\n{setup}\n"
              f"self.matrixBundle = verifiedBundle({json.dumps(remote)},{manifest},{json.dumps(mime)});\n"
              + worker)
    (page / "index.html").write_text(html)
    (page / "sw.js").write_text(worker)
