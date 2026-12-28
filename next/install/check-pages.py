"""Check assembled release inputs before copying them to the store output."""
import hashlib
import json
import re
import sys
from pathlib import Path


def check(root, joined):
    html = (root / "index.html").read_text()
    worker = (root / "sw.js").read_text()
    generation, = re.findall(r'const VERSION = "cowboy-v(\d+)";', worker)
    assert f'name="cowboy-web-build" content="cowboy-v{generation}"' in html
    assets, = re.findall(r'<script type="application/json" id="cowboy-boot-assets">(.*?)</script>', html)
    boot = json.loads(assets)
    adapter, = re.findall(r'<script data-old="(?:on|off)"[^>]* src="(/assets/adapter-[a-f0-9]+.js)"[^>]*></script>', html)
    main, = set(re.findall(r'(?:src|data-main)="(/assets/main-[^"]+.js)"', html))
    assert main in boot and adapter in boot and (root / main[1:]).is_file()
    digest = hashlib.sha256((root / adapter[1:]).read_bytes()).hexdigest()
    assert adapter == f"/assets/adapter-{digest}.js"
    proof = '<script src="/device-proof.js"></script>'
    if joined:
        assert html.index(proof) < html.index('data-old="on"') < html.index('<script type="module"')
        assert "/device-proof.js" in boot and (root / "device-proof.js").is_file()
    else:
        # The module tag is only named for update checks. It must not start here.
        assert proof not in html and html.count('<script type="module"') == 1
        assert re.search(rf'<template(?: id="bundle-entry")?><script type="module"[^>]* src="{main}"[^>]*></script></template>', html)
        assert f'data-old="off" data-main="{main}"' in html
        assert 'navigator.serviceWorker.register("/sw.js")' in html
        assert worker.index('url.pathname.startsWith("/api/")') < worker.index("importScripts(")
    return int(generation), main, adapter


if len(sys.argv) == 2:
    check(Path(sys.argv[1]), False)
elif len(sys.argv) == 3:
    on, off = [check(Path(sys.argv[n]), n == 1) for n in (1, 2)]
    assert on[0] < off[0] and on[1:] == off[1:]
else:
    sys.exit("usage: check-pages.py [joined] old-off")
