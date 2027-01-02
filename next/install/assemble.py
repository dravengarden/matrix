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
        # Nothing may hold back the first paint: no file of its own is waited for
        # before the body. The guard asks for the large modules after this one.
        startup += f'<script data-old="off" data-main="{main}" src="{path}" defer fetchpriority="high"></script>'
        # WebKit can keep a page without text or picture blank while scripts are
        # on their way. This picture is part of the page and shows nothing.
        splash = '<div id="app-splash" class="boot-shell" aria-label="Loading" role="status">'
        if html.count(splash) != 1:
            raise ValueError("expected one loading screen")
        blank = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='64' height='64'/%3E"
        html = html.replace(splash, splash + f'<img alt="" src="{blank}" style="position:absolute;pointer-events:none">')
        preloads = re.findall(r'<link rel="modulepreload"[^>]*>', html)
        # Old web inputs have no surface graph. Leave their total unknown.
        graph = re.search(r'<script type="application/json" id="start-files">([^<]+)</script>', html)
        if graph:
            desktop, phone = map(set, json.loads(graph[1]))
            common = {main, *re.findall(r'href="(/assets/[^"]+)"', "".join(preloads))}
            sizes = {path: (len(data), 3)}
            for file in sorted(common | desktop | phone):
                mask = 3 if file in common else int(file in desktop) + 2 * int(file in phone)
                sizes[file] = ((base / file[1:]).stat().st_size, mask)
            # After the first paint. bind_entry rewrites the main URL here too.
            totals = json.dumps(sizes, separators=(",", ":"))
            html = html.replace(graph[0], "").replace(
                "</body>", f'<script type="application/json" id="start-bytes">{totals}</script></body>')
        for link in preloads:
            html = html.replace(link, "")
        startup += f'<template id="start-modules">{"".join(preloads)}</template>'
        # The adapter waits for /v1/me. The main module's load listener can
        # therefore arrive too late to register the old-off fetch guard.
        startup += (
            # A new installation shows its first screen before it stores the app.
            # Otherwise the same large files come twice at the same time.
            '<script>window.addEventListener("load", () => {'
            'if (!("serviceWorker" in navigator)) return;'
            'const add = () => navigator.serviceWorker.register("/sw.js")'
            '.catch(() => console.warn("Service worker registration failed"));'
            'if (navigator.serviceWorker.controller) return;'
            'const wait = setInterval(() => {'
            'if (document.getElementById("app-splash")) return;'
            'clearInterval(wait); void add();'
            '}, 250);'
            '}, {once:true})</script>'
        )
        # The stored app is compared with the deployed one at every start. The
        # service says "the same" in a few bytes when the browser may hold it.
        fresh = 'fetch("/", { cache: "no-store", credentials: "same-origin" })'
        if worker.count(fresh) != 1:
            raise ValueError("expected one question for the deployed page")
        cached = "event.waitUntil(refreshShell());"
        if worker.count(cached) != 2:
            raise ValueError("expected a cached navigation and a network fallback")
        worker = worker.replace(fresh, "conditionalShell()")
        worker = worker.replace(cached, "event.waitUntil(refreshAfterOpening());", 1)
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
    if guard is not None:
        # Standalone install pages do not run the adapter. Only change display
        # text, icon descriptions and the Apple home screen title.
        for page in (output / "app-icons").glob("*/*/install.html"):
            body, separator, script = page.read_text().partition("<script")
            body = re.sub(r'(?<=>)[^<]+(?=<)|alt="[^"]*"|name="apple-mobile-web-app-title" content="[^"]*"',
                          lambda m: m.group().replace("Cowboy", "Matrix"), body)
            if re.search(r"\bcowboy\b", body, re.I):
                raise ValueError(f"check install page name in {page.name}")
            page.chmod(0o644)
            page.write_text(body + separator + script)
    # Store inputs have read-only directories. Only the copy receives the new asset.
    (output / "assets").chmod(0o755)
    for name, contents in [("index.html", html.encode()), ("sw.js", worker.encode()), (path[1:], data)]:
        file = output / name
        if file.exists():
            file.chmod(0o644)
        file.write_bytes(contents)
    if bundle:
        from bundle.history import retain
        from bundle.packed import pack
        from bundle.release import bind_entry, enable, set_apart
        # What the page itself names, and what it starts from.
        set_apart(output, set(re.findall(r'"(/assets/[^"]+)"', html)))
        bind_entry(output, main)
        retain(output, earlier)
        enable(output, bundle)
        pack(output, earlier)
    else:
        keep_earlier(output, earlier)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", help="HTTPS address of the page itself, for a page that checks every file")
    parser.add_argument("web", type=Path)
    parser.add_argument("adapter", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("generation", type=int)
    parser.add_argument("guard", type=Path, nargs="?")
    parser.add_argument("earlier", type=Path, nargs="*")
    args = parser.parse_args()
    assemble(args.web, args.adapter, args.output, args.generation, args.guard, args.earlier, args.bundle)
