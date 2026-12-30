"""Every name leads here, and every request is written down before its answer.

The name server answers each name with the loopback address. The endpoint
shows a certificate of the guest's own authority for whatever name is asked.
Nothing is forwarded and nothing could be.
"""
from datetime import datetime, timezone
import hashlib
import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import socket
import ssl
import subprocess
import sys
import threading
import time

sys.path.insert(0, "/guest")
import endpoint  # noqa: E402

ROOT = Path("/run/counter")
LOCK = threading.Lock()
MODE = Path("/run/person/mode")
assert __debug__ and os.getuid() == 1001


def note(**row):
    row["at"] = datetime.now(timezone.utc).isoformat()
    with LOCK, (ROOT / "log").open("a") as log:
        print(json.dumps(row), file=log, flush=True)


def mode():
    # Never a default: an answer nobody chose would prove nothing.
    return MODE.read_text()


def names():
    """A name server for one question at a time."""
    server = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    server.bind(("127.0.0.1", 53))
    while True:
        data, peer = server.recvfrom(4096)
        labels, at = [], 12
        while data[at]:
            labels.append(data[at + 1:at + 1 + data[at]].decode("ascii", "replace"))
            at += data[at] + 1
        question = data[12:at + 5]
        kind = int.from_bytes(data[at + 1:at + 3])
        note(what="name", name=".".join(labels), type=kind)
        found = kind == 1
        answer = b"\xc0\x0c\x00\x01\x00\x01\x00\x00\x00\x05\x00\x04\x7f\x00\x00\x01" if found else b""
        server.sendto(data[:2] + b"\x81\x80\x00\x01" + int(found).to_bytes(2) + b"\0\0\0\0" + question + answer, peer)


CONTEXTS = {}


def context(name):
    with LOCK:
        if name in CONTEXTS:
            return CONTEXTS[name]
        base = ROOT / hashlib.sha256(name.encode()).hexdigest()[:16]
        subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes",
                        "-days", "20", "-subj", "/CN=guest-leaf", "-addext", "subjectAltName=DNS:" + name,
                        "-addext", "basicConstraints=critical,CA:FALSE", "-addext", "extendedKeyUsage=serverAuth",
                        "-addext", "keyUsage=critical,digitalSignature",
                        "-CA", ROOT / "ca.pem", "-CAkey", ROOT / "ca.key", "-keyout", f"{base}.key",
                        "-out", f"{base}.pem"], check=True, capture_output=True, timeout=20)
        made = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        made.load_cert_chain(f"{base}.pem", f"{base}.key")
        CONTEXTS[name] = made
        return made


def choose(connection, name, _):
    connection.asked = name or "unnamed"
    connection.context = context(name or "unnamed.invalid")


class Server(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 64

    def finish_request(self, request, peer):
        front = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        front.load_cert_chain(ROOT / "ca.pem", ROOT / "ca.key")
        front.sni_callback = choose
        request.settimeout(600)
        try:
            request = front.wrap_socket(request, server_side=True)
        except OSError as error:
            return note(what="handshake failed", error=str(error))
        super().finish_request(request, peer)

    def handle_error(self, request, peer):
        note(what="connection lost", error=repr(sys.exc_info()[1]))


def words(content):
    if isinstance(content, str):
        return content
    return " ".join(b.get("text", "") for b in content if isinstance(b, dict) and b.get("type") == "text")


def tool(name, data):
    """An answer that asks for one tool, then ends the turn."""
    block = dict(type="tool_use", id="toolu_fixture", name=name, input={})
    return [dict(type="content_block_start", index=0, content_block=block),
            dict(type="content_block_delta", index=0,
                 delta=dict(type="input_json_delta", partial_json=json.dumps(data))),
            dict(type="content_block_stop", index=0)]


ASKED = {
    "background": ("Bash", dict(command="sleep 3; echo later", description="wait", run_in_background=True)),
    "subagent": ("Agent", dict(description="look", prompt="look around", subagent_type="general-purpose")),
}


class Requests(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def reply(self, status, kind, body, **headers):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        for name, value in headers.items():
            self.send_header(name.replace("_", "-"), value)
        self.end_headers()
        self.wfile.write(body)

    def handle_any(self):
        now = mode()
        length = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(length) if length else b""
        path = self.path.split("?")[0]
        row = dict(what="request", mode=now, host=getattr(self.connection, "asked", ""), method=self.command,
                   path=self.path, bytes=length, retry=self.headers.get("x-stainless-retry-count"),
                   agent=self.headers.get("User-Agent"),
                   signed="api key" if self.headers.get("x-api-key") else
                   "bearer" if self.headers.get("Authorization") else "none")
        try:
            data = json.loads(raw) if raw else {}
        except ValueError:
            data = {}
        messages = data.get("messages") if isinstance(data, dict) else None
        if messages:
            row.update(model=data.get("model"), stream=data.get("stream", False), max_tokens=data.get("max_tokens"),
                       messages=len(messages), tools=[t.get("name") for t in data.get("tools", [])],
                       last=words(messages[-1].get("content", ""))[-300:],
                       prompt=any("fixture question" in words(m.get("content", "")) for m in messages))
        # Written down before any answer, so a lost one still counts.
        note(**row)
        if path != "/v1/messages" or self.command != "POST" or not messages:
            if path == "/v1/messages/count_tokens":
                return self.reply(200, "application/json", b'{"input_tokens":10}')
            return self.reply(404, "application/json", json.dumps(dict(
                type="error", error=dict(type="not_found_error", message="fixture"))).encode())
        if now == "wait":
            # The driver cuts or stops the turn while nothing was answered yet.
            for _ in range(6000):
                if mode() != "wait":
                    break
                time.sleep(.05)
            now = "normal"
        if now == "cut-before":
            return self.cut()
        if now == "nothing":
            return self.reply(200, "text/event-stream", b"")
        if now == "429-later":
            status, kind, body = endpoint.response("429", False)
            return self.reply(status, kind, body, retry_after="3600")
        if now == "429-pause":
            # The program is told to wait, so that Stop can meet the pause.
            status, kind, body = endpoint.response("429", False)
            return self.reply(status, kind, body, retry_after="20")
        if now in ASKED and not self.answered(messages):
            name, inputs = ASKED[now]
            if name in row["tools"] and data.get("stream"):
                return self.frames(tool(name, inputs), "tool_use", data["model"])
            note(what="tool not offered", tool=name)
        known = now if now in endpoint.ERRORS or now in endpoint.TEXT else "normal"
        status, kind, body = endpoint.response(known, data.get("stream", False))
        body = body.replace(b'"model": "fixture"', b'"model": ' + json.dumps(data.get("model")).encode())
        if now == "cut-middle":
            self.send_response(status)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body[:body.find(b"event: content_block_stop")])
            self.wfile.flush()
            time.sleep(.5)
            return self.cut()
        self.reply(status, kind, body)

    def cut(self):
        # Without a TLS goodbye, as when the line itself is gone.
        self.close_connection = True
        os.close(self.connection.detach())

    @staticmethod
    def answered(messages):
        return any(isinstance(m.get("content"), list) and
                   any(b.get("type") == "tool_result" for b in m["content"]) for m in messages)

    def frames(self, blocks, stop, model):
        message = dict(id="msg_fixture", type="message", role="assistant", model=model, content=[], stop_reason=None,
                       stop_sequence=None, usage=dict(input_tokens=1, output_tokens=0))
        rows = [dict(type="message_start", message=message), *blocks,
                dict(type="message_delta", delta=dict(stop_reason=stop, stop_sequence=None),
                     usage=dict(output_tokens=1)), dict(type="message_stop")]
        self.reply(200, "text/event-stream", "".join(
            f"event: {f['type']}\ndata: {json.dumps(f)}\n\n" for f in rows).encode())

    do_GET = do_POST = do_HEAD = do_PUT = do_DELETE = do_OPTIONS = do_PATCH = handle_any


def plain():
    """Any other well-known port: written down and closed."""
    server = socket.create_server(("127.0.0.1", 80))
    while True:
        peer, _ = server.accept()
        note(what="plain connection")
        peer.close()


for job in (names, plain):
    threading.Thread(target=job, daemon=True).start()
context("api.anthropic.com")
with Server(("127.0.0.1", 443), Requests) as front:
    (ROOT / "ready").touch()
    front.serve_forever(.05)
