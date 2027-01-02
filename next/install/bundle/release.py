"""Bind a page and its worker to the same immutable file set."""
import base64
import hashlib
import json
import re
from pathlib import Path

from .files import TYPES, files, origin
from .history import HISTORY

HERE = Path(__file__).parent
LIST = "bundle-hashes.json"


def bind_entry(page, main):
    """An open client compares only the entry URL. Name it after the whole
    page: most releases change the adapter or the document alone, and the
    client would never hear of them."""
    data = (page / main[1:]).read_bytes()
    index = page / "index.html"
    entry = "/assets/main-" + hashlib.sha256(data + index.read_bytes()).hexdigest() + ".js"
    target = page / entry[1:]
    if target.exists():
        if target.read_bytes() != data:
            raise ValueError(f"two contents for {entry}")
    else:
        target.write_bytes(data)
    # Preserve the original URL for readers of earlier pages. Change the
    # template, adapter and boot manifest together before computing integrity.
    index.write_text(index.read_text().replace(f'"{main}"', f'"{entry}"'))


def set_apart(page, first):
    """The digests of the files the first view does not need, as a file of the
    release. The page names it with the files it starts from. So the document
    of a new device stays small."""
    hashes = {path: digest for path, digest in digests(page).items() if path not in first}
    data = json.dumps(hashes, separators=(",", ":")).encode()
    path = f"/assets/release-files-{hashlib.sha256(data).hexdigest()}.js"
    (page / path[1:]).write_bytes(data)
    index = page / "index.html"
    html = index.read_text()
    block, = re.findall(r'<script type="application/json" id="cowboy-boot-assets">(.*?)</script>', html)
    # Stored with the app: without a network the worker still needs them.
    index.write_text(html.replace(block, json.dumps([*json.loads(block), path], separators=(",", ":"))))


def digests(page):
    return {
        "/assets/" + file.name: base64.b64encode(hashlib.sha256(file.read_bytes()).digest()).decode()
        for file in files(page)
    }


def enable(page, site):
    """`site` is the address of the page itself. Its files come from there alone.
    The service reads it in the first line of the worker to make its policy."""
    origin(site)
    html = (page / "index.html").read_text()
    worker = (page / "sw.js").read_text()
    if "self.matrixBundle.download" not in worker:
        raise ValueError("web input lacks the verified download hook")
    hashes = digests(page)
    # Every kept file, for the service and for a tab of an earlier release. The
    # page itself names only the first of its own, and a file that names the rest.
    (page / LIST).write_text(json.dumps(hashes, separators=(",", ":")))
    own = json.loads((page / HISTORY).read_text())[0]
    apart, = re.findall(r'"(/assets/release-files-[0-9a-f]{64}\.js)"', html)
    rest = json.loads((page / apart[1:]).read_text())
    manifest = json.dumps({path: hashes[path] for path in (f"/assets/{name}" for name in own) if path not in rest},
                          separators=(",", ":"))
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
    html = html.replace("</head>", f'<meta name="matrix-bundle" content="{site}"><script>{start}</script></head>')
    # Keep the manifest after the splash, out of the first paint.
    html = html.replace("</body>", f'<script type="application/json" id="bundle-hashes">{manifest}</script></body>')
    if html.count('id="bundle-hashes"') != 1 or html.count('id="bundle-start"') != 1:
        raise ValueError("missing bundle entry or manifest")
    mime = {suffix[1:]: values for suffix, values in TYPES.items()}
    setup = (HERE / "worker.js").read_text()
    worker = (f"// bundle {site}\n{setup}\n"
              f"self.matrixBundle = verifiedBundle({{}},{json.dumps(mime)});\n"
              + worker)
    (page / "index.html").write_text(html)
    (page / "sw.js").write_text(worker)
