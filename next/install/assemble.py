"""Assemble one immutable GUI directory from production web and browser IIFE inputs."""
import argparse
import hashlib
import json
import re
import shutil
from pathlib import Path


def keep_earlier(output, earlier):
    """An open page of an earlier release still asks for its own parts. Their
    names hold a hash, so they never replace a file of this release."""
    for page in earlier:
        for file in (page / "assets").iterdir():
            target = output / "assets" / file.name
            if file.is_file() and not target.exists():
                shutil.copyfile(file, target)
            elif file.is_file() and target.read_bytes() != file.read_bytes():
                raise ValueError(f"two contents for {file.name}")


def assemble(base, adapter, output, generation, guard=None, earlier=(), bundle=None):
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
        start = (Path(__file__).parent / "start-guard.js").read_text()
        startup = f"<template>{module}</template><script>{start}</script>"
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
    if bundle:
        from bundle.history import retain
        from bundle.release import enable
        retain(output, earlier)
        enable(output, bundle)
    else:
        keep_earlier(output, earlier)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", help="HTTPS origin for verified asset downloads")
    parser.add_argument("web", type=Path)
    parser.add_argument("adapter", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("generation", type=int)
    parser.add_argument("guard", type=Path, nargs="?")
    parser.add_argument("earlier", type=Path, nargs="*")
    args = parser.parse_args()
    assemble(args.web, args.adapter, args.output, args.generation, args.guard, args.earlier, args.bundle)
