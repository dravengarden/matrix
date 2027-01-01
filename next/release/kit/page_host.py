"""Root-only page entry and recovery. The service and cleanup share the kit lock."""
import hashlib
import json
from pathlib import Path
import ssl
import re
import shutil
import tempfile
import http.client
import socket
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import page_switch as gate

HOME = Path("/opt/matrix-next")
CONFIG = Path("/etc/matrix-next/service.json")


def preflight(file):
    subprocess.run(["bash", "-ec", '. "$0/common.sh"; preflight "$(basename "$(readlink "$H/current")")" "$1"',
                    HERE, file], check=True)
    if (HOME / "previous").is_symlink():
        previous = (HOME / "previous").resolve(strict=True)
        saved = CONFIG.with_name(f"service.of-{previous.name}.json")
        old = json.loads(saved.read_bytes())
        old["page"] = json.loads(file.read_bytes())["page"]
        with tempfile.TemporaryDirectory(dir=CONFIG.parent) as tmp:
            probe = Path(tmp) / "back"
            gate.durable(probe, json.dumps(old).encode())
            subprocess.run(["bash", "-ec", '. "$0/common.sh"; check_places "$1"; check_config "$2" "$1"',
                            HERE, probe, previous.name], check=True)


def verify(pid, page):
    edge = dict(line.split("=", 1) for line in CONFIG.with_name("edge.env").read_text().splitlines()
                if "=" in line and not line.startswith("#"))
    for path, name in (("/", "index.html"), ("/sw.js", "sw.js"), ("/bundle-hashes.json", gate.LIST),
                       ("/healthz", None)):
        conn = http.client.HTTPSConnection(edge["NEXT_NAME"], timeout=12)
        with socket.create_connection((edge["NEXT_BIND4"], 443), timeout=12) as raw:
            conn.sock = ssl.create_default_context().wrap_socket(raw, server_hostname=edge["NEXT_NAME"])
            try:
                conn.request("GET", path)
                result = conn.getresponse()
                body = result.read()
                gate.require(result.status == 200 and (body == (page / name).read_bytes() if name
                             else json.loads(body)["blocked"] is False), "edge verification failed")
            finally:
                conn.close()
    gate.require(pid == main_pid(), "service changed")


def main_pid():
    return int(subprocess.check_output(["systemctl", "show", "matrix-next.service", "-p", "MainPID", "--value"]))


def prune(root, keep):
    """Only this gate's generated slots. Pin boot, current, predecessor and service return."""
    saved = HOME / "previous"
    if saved.is_symlink():
        name = saved.resolve(strict=True).name
        keep.add(Path(json.loads(CONFIG.with_name(f"service.of-{name}.json").read_bytes())["page"]))
    for path in list(keep):
        seen = set()
        while path.parent.parent == root and path.name == "payload":
            gate.require(path not in seen, "cyclic source")
            seen.add(path)
            path = Path((path.parent / "source").read_text())
            keep.add(path)
        was = path.parent / "was"
        if path.parent.parent == HOME / "pages" and was.is_file():
            keep.add(Path(was.read_text().strip()))
    for slot in root.iterdir():
        if (not re.fullmatch("[0-9a-f]{64}", slot.name) or slot.is_symlink() or not slot.is_dir()
                or {f.name for f in slot.iterdir()} != {"payload", "source"}):
            continue
        payload = slot / "payload"
        if payload not in keep and (slot / "source").is_file():
            # The service canonicalizes links before serving files. Only
            # generated views need to outlive the switch, never a link.
            if payload.is_symlink() or (payload / gate.LIST).is_file():
                shutil.rmtree(slot)


def main(args):
    gate.require(not (HOME / ".sixteenth-step").exists(), "unfinished service step")
    pid = main_pid()
    boot = json.loads(Path(f"/proc/{pid}/root/run/credentials/matrix-next.service/service.json").read_bytes())
    target = None if not args else Path(args[0])
    expected = args[1] if args else hashlib.sha256(CONFIG.read_bytes()).hexdigest()
    if target:
        gate.require(json.loads(CONFIG.read_bytes())["page"] == args[2], "different page base")
    before = json.loads(CONFIG.read_bytes())
    result = gate.switch(CONFIG, boot, pid, expected, target, preflight, lambda path: verify(pid, path))
    prune(Path(before["component_updates"]), {result, Path(before["page"]), Path(boot["page"])})
    print(result)


if __name__ == "__main__":
    main(sys.argv[1:])
