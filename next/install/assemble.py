"""Assemble one immutable GUI directory from production web and browser IIFE inputs."""
import hashlib
import json
import re
import shutil
import sys
from pathlib import Path


def assemble(base, adapter, output, generation, guard=None):
    html = (base / "index.html").read_text()
    worker = (base / "sw.js").read_text()
    module, = re.findall(r'<script type="module"[^>]* src="/assets/main-[^"]+\.js"></script>', html)
    main, = re.findall(r'src="([^"]+)"', module)
    manifest, = re.findall(r'<script type="application/json" id="cowboy-boot-assets">(.*?)</script>', html)
    assets = json.loads(manifest)
    data = adapter.read_bytes()
    path = "/assets/adapter-" + hashlib.sha256(data).hexdigest() + ".js"
    if not data or 'data-old="' in html or not (base / main[1:]).is_file():
        raise ValueError("expected an unassembled shell and browser adapter")
    if guard is None:
        proof = '<script src="/device-proof.js"></script>'
        if not (base / "device-proof.js").is_file():
            raise ValueError("missing device proof")
        startup = proof + f'<script data-old="on" src="{path}"></script>' + module
        assets.append("/device-proof.js")
    else:
        # An open page and its recovery find the deployed build by its module
        # tag. A template never runs it.
        startup = f"<template>{module}</template>"
        startup += f'<script data-old="off" data-main="{main}" src="{path}"></script>'
        # The adapter waits for /v1/me. The main module's load listener can
        # therefore arrive too late to register the old-off fetch guard.
        startup += (
            '<script>window.addEventListener("load", () => {'
            'if ("serviceWorker" in navigator) navigator.serviceWorker.register("/sw.js")'
            '.catch(() => console.warn("Service worker registration failed"));'
            '}, {once:true})</script>'
        )
        worker = guard.read_text() + "\n" + worker
    assets.extend([main, path])
    html = html.replace(module, startup).replace(manifest, json.dumps(list(dict.fromkeys(assets)), separators=(",", ":")))
    old, = re.findall(r'const VERSION = "cowboy-v(\d+)";', worker)
    build, = re.findall(r'name="cowboy-web-build" content="([^"]+)"', html)
    if generation <= int(old):
        raise ValueError("worker generation must advance")
    version = f"cowboy-v{generation}"
    html = html.replace(f'name="cowboy-web-build" content="{build}"', f'name="cowboy-web-build" content="{version}"')
    worker = worker.replace(f'const VERSION = "cowboy-v{old}";', f'const VERSION = "{version}";')
    shutil.copytree(base, output)
    # Store inputs have read-only directories. Only the copy receives the new asset.
    (output / "assets").chmod(0o755)
    for name, contents in [("index.html", html.encode()), ("sw.js", worker.encode()), (path[1:], data)]:
        file = output / name
        if file.exists():
            file.chmod(0o644)
        file.write_bytes(contents)


if __name__ == "__main__":
    if len(sys.argv) not in (5, 6):
        sys.exit("assemble.py WEB ADAPTER OUTPUT GENERATION [OFF_WORKER]")
    assemble(*map(Path, sys.argv[1:4]), int(sys.argv[4]), Path(sys.argv[5]) if len(sys.argv) == 6 else None)
