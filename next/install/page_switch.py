"""Page-only part of the host gate. Called under its release lock, never by HTTP.

The configuration is the boot decision. The component socket makes that exact
decision visible in the running process. A cut between them leaves a marker:
recover by applying the boot decision again, never by guessing which one won.
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import struct
import subprocess
import sys
import tempfile

LIST = "bundle-hashes.json"
HISTORY = ".bundle-history"
PACKED = "packed/hashes.json"


def require(ok, why):
    if not ok:
        raise ValueError(why)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def durable(path, data):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as out:
        out.write(data)
        out.flush()
        os.fsync(out.fileno())
    os.replace(out.name, path)
    sync_dir(path.parent)


def sync_dir(path):
    fd = os.open(path, os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def checked(path):
    # Only immutable pages staged by the host gate. Do not follow a link
    # while constructing the return view, even for files outside assets/.
    require(path.is_absolute() and path.resolve(strict=True) == path, "not a staged directory")
    for entry in [path, *path.rglob("*")]:
        stat = entry.lstat()
        require(stat.st_uid == 0 and not stat.st_mode & 0o022 and not entry.is_symlink()
                and (entry.is_file() or entry.is_dir()), "page is not host-owned")
    subprocess.run([sys.executable, "-IB", Path(__file__).with_name("check-pages.py"), path], check=True)
    hashes = json.loads((path / LIST).read_bytes())
    history = json.loads((path / HISTORY).read_bytes())
    require(1 <= len(history) <= 31 and all("/assets/" + name in hashes
            for names in history for name in names), "bad page history")
    return hashes, history


def stage(root, target, current, cache):
    """Keep the selected shell and its worker byte for byte in both directions."""
    for path in (target, current):
        if path not in cache:
            cache[path] = checked(path)
    new, history = cache[target]
    old, earlier = cache[current]
    require(all(old[k] == new[k] for k in old.keys() & new.keys()), "immutable asset changed")
    # Match bundle.history's 31-generation bound. Do not re-import a
    # generation the assembler deliberately retired on the next upgrade.
    keep = {"/assets/" + name for row in earlier[:30] for name in row}
    old = {k: old[k] for k in keep}
    # The previous release cannot know a future tab's lazy imports. Keep
    # them in the same checked manifest, never in the unverified chunk fallback.
    ident = digest(json.dumps([str(target), str(current), digest((target / "index.html").read_bytes()),
                               digest((current / LIST).read_bytes())]).encode())
    slot = root / ident
    if not slot.exists():
        with tempfile.TemporaryDirectory(dir=root) as scratch:
            prepared = Path(scratch) / "slot"
            prepared.mkdir()
            prepared.chmod(0o755)
            view = prepared / "payload"
            if old.keys() <= new.keys():
                view.symlink_to(target)
            else:
                shutil.copytree(target, view, copy_function=os.link,
                                ignore=lambda d, names: [LIST, HISTORY] if Path(d) == target
                                else ["hashes.json"] if Path(d) == target / "packed" else [])
                packed = json.loads((target / PACKED).read_bytes())
                beside = json.loads((current / PACKED).read_bytes())
                for name in old.keys() - new.keys():
                    os.link(current / name[1:], view / name[1:])
                    small = name.removeprefix("/assets/") + ".br"
                    if small in beside:
                        os.link(current / "packed" / small, view / "packed" / small)
                        packed[small] = beside[small]
                (view / PACKED).write_text(json.dumps(packed, separators=(",", ":")))
                (view / LIST).write_text(json.dumps(old | new, separators=(",", ":")))
                generations = history[:1] + [row for row in earlier if row != history[0]]
                (view / HISTORY).write_text(json.dumps(generations[:31], separators=(",", ":")))
                for name in (HISTORY, LIST, PACKED):
                    (view / name).chmod(0o644)
                    with (view / name).open("rb") as file:
                        os.fsync(file.fileno())
                for directory in [view, *(p for p in view.rglob("*") if p.is_dir())]:
                    sync_dir(directory)
            durable(prepared / "source", os.fsencode(target))
            prepared.rename(slot)
            sync_dir(root)
    payload = slot / "payload"
    if payload.is_symlink():
        require(payload.readlink() == target and old.keys() <= new.keys(), "wrong target")
        return ident, target
    cache[payload] = checked(payload)
    merged, _ = cache[payload]
    require(merged == old | new and all((payload / n).read_bytes() == (target / n).read_bytes()
            for n in ("index.html", "sw.js")), "wrong return view")
    return ident, payload


class Refused(RuntimeError):
    """The listener explicitly rejected this selection."""


def publish(boot, pid, ident):
    path = Path(boot["ledger"]).parent / "component.sock"
    base = digest(os.fsencode(boot["page"]))
    with socket.socket(socket.AF_UNIX) as peer:
        peer.settimeout(35)
        peer.connect(str(path))
        pid_seen, _, _ = struct.unpack("3i", peer.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
        require(pid == pid_seen, "service changed")
        peer.sendall(json.dumps([base, {"page": ident}]).encode())
        peer.shutdown(socket.SHUT_WR)
        with peer.makefile("rb") as result:
            answer = result.read(3)
            if answer == b"no":
                raise Refused("service refused page")
            require(answer == b"ok", "page receipt missing")


def switch(config, boot, pid, expected, target, preflight, verify):
    """Both callbacks raise on failure. boot is the running unit's loaded credential.
    expected covers the exact config whose page was used to build and test target.
    """
    raw = config.read_bytes()
    before = json.loads(raw)
    require(digest(raw) == expected, "stale release")
    require(dict(boot, page=before["page"]) == before, "service settings changed")
    root = Path(before["component_updates"])
    require(root.is_absolute() and root.resolve(strict=True) == root and root.stat().st_uid == 0
            and not root.stat().st_mode & 0o022, "untrusted component directory")
    require(not (root / "chunks").exists() and not list(root.glob("*.json")), "mixed component gate")
    marker = root / "page.pending"

    def document(page):
        return json.dumps(dict(before, page=str(page)), indent=1).encode() + b"\n"

    if target is not None:
        require(not marker.exists(), "recover interrupted page first")
        previous = Path(before["page"])
        cache = {}
        ident, page = stage(root, target, previous, cache)
        # Prepare the return before exposing a new document. It includes
        # files a tab may start requesting even before verification finishes.
        back, rollback = stage(root, previous, page, cache)
        original, _ = stage(root, previous, previous, cache)
        with tempfile.TemporaryDirectory(dir=config.parent) as temp:
            probe = Path(temp) / config.name
            for selected in (rollback, page):
                durable(probe, document(selected))
                preflight(probe)
                require(probe.read_bytes() == document(selected), "changed preflight input")
        require(config.read_bytes() == raw, "settings moved during checks")
        candidate = document(page)
        intent = dict(old=expected, new=digest(candidate), undo=digest(document(rollback)),
                      forward=ident, original=original, back=back, rollback=str(rollback))
        durable(marker, json.dumps(intent).encode())
        durable(config, candidate)
    else:
        intent = json.loads(marker.read_bytes())
        page = Path(before["page"])
        if expected == intent["new"]:
            ident = intent["forward"]
        elif expected == intent["old"]:
            ident = intent["original"]
        else:
            require(expected == intent["undo"], "different interrupted change")
            ident = intent["back"]
        require((root / ident / "payload").resolve(strict=True) == page, "wrong recovery page")
        checked(page)
        preflight(config)

    def finish():
        marker.unlink()
        sync_dir(root)

    # A lost socket reply is not a refusal. Retain the marker so recovery
    # can reassert the same selection, even across a service restart.
    try:
        publish(boot, pid, ident)
    except Refused as error:
        failure = error
    else:
        try:
            verify(page)
        except Exception as error:
            failure = error
        else:
            finish()
            return page
    if ident == intent["forward"] and digest(config.read_bytes()) == intent["new"]:
        rollback = Path(intent["rollback"])
        require(digest(document(rollback)) == intent["undo"], "different return settings")
        checked(rollback)
        durable(config, document(rollback))
        publish(boot, pid, intent["back"])
        verify(rollback)
        finish()
    raise failure
