"""Guest-only synthetic Messages endpoint. No forwarding, no account input."""
from contextlib import contextmanager
from http.client import HTTPSConnection
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import ssl
import subprocess
import time
from threading import Thread
from urllib.parse import urlsplit

ROOT = Path("/run/user/1000/messages")
ERRORS = {
    "login": (401, "authentication_error", "oauth_org_not_allowed"),
    "verification": (403, "permission_error", "verification_required"),
    "held": (403, "permission_error", "account_on_hold"),
    "disabled": (400, "invalid_request_error", "account disabled"),
    "authentication": (403, "authentication_error", "authentication failed"),
    "region": (403, "permission_error", "unsupported_region"),
    "unknown": (400, "fixture_error", "unlisted"),
    "429": (429, "rate_limit_error", "limited"),
    "529": (529, "overloaded_error", "overloaded"),
}
TEXT = {"empty": "", "refusal": "", "plain": "account_on_hold", "normal": "answer first"}


def isolated():
    if (not __debug__ or os.getuid() != 1000 or
            not Path("/run/real-program-guest").is_file() or
            not set(os.listdir("/sys/class/net")) <= {"lo", "offline"}):
        raise SystemExit("requires loopback-only test VM")
    subprocess.run(["systemd-detect-virt", "--vm"], check=True, timeout=5)


def response(mode, stream):
    if mode in ERRORS:
        status, kind, message = ERRORS[mode]
        return status, "application/json", json.dumps(dict(
            type="error", error=dict(type=kind, message=message))).encode()
    text = TEXT[mode]
    stop = "refusal" if mode == "refusal" else "end_turn"
    blocks = [dict(type="text", text=text)] if text else []
    message = dict(id="msg_fixture", type="message", role="assistant", model="fixture",
                   content=[], stop_reason=None, stop_sequence=None,
                   usage=dict(input_tokens=1, output_tokens=0))
    usage = dict(output_tokens=len(blocks))
    if not stream:
        message.update(content=blocks, stop_reason=stop)
        message["usage"].update(usage)
        return 200, "application/json", json.dumps(message).encode()
    frames = [dict(type="message_start", message=message)]
    if blocks:
        frames.extend([
            dict(type="content_block_start", index=0, content_block=dict(type="text", text="")),
            dict(type="content_block_delta", index=0, delta=dict(type="text_delta", text=text)),
            dict(type="content_block_stop", index=0)])
    frames.extend([dict(type="message_delta", delta=dict(stop_reason=stop, stop_sequence=None),
                        usage=usage), dict(type="message_stop")])
    return 200, "text/event-stream", "".join(
        f"event: {f['type']}\ndata: {json.dumps(f)}\n\n" for f in frames).encode()


class Local(HTTPServer):
    def get_request(self):
        connection, peer = super().get_request()
        connection.settimeout(3)
        return self.tls.wrap_socket(connection, server_side=True), peer


class Messages(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        self.connection.settimeout(3)
        if urlsplit(self.path).path != "/v1/messages":
            return self.send_error(404)
        # Count before reading or answering, including interrupted requests.
        with (ROOT / "requests").open("a") as log:
            print(self.server.mode, file=log, flush=True)
            os.fsync(log.fileno())
        try:
            length = int(self.headers["Content-Length"])
            if self.headers.get("Transfer-Encoding") or not 0 < length <= 2**20:
                return self.send_error(400)
            data = json.loads(self.rfile.read(length))
            if not isinstance(data, dict) or not isinstance(data.get("messages"), list):
                return self.send_error(400)
        except (TypeError, ValueError):
            return self.send_error(400)
        # A case may hold the answer back to cut a line in the middle.
        for _ in range(3000):
            if not (ROOT / "wait").exists():
                break
            time.sleep(.02)
        status, mime, body = response(self.server.mode, data.get("stream", False))
        self.send_response(status)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


@contextmanager
def serve(mode):
    isolated()
    if mode not in ERRORS and mode not in TEXT:
        raise ValueError(mode)
    with Local(("127.0.0.1", 0), Messages) as server:
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(ROOT / "cert", ROOT / "key")
        server.tls = tls
        server.mode = mode
        (ROOT / "port").write_text(str(server.server_port))
        thread = Thread(target=server.serve_forever, args=(.02,), daemon=True)
        thread.start()
        try:
            yield
        finally:
            server.shutdown()
            thread.join(3)


def prompt(stream=True, text="one", seconds=4):
    tls = ssl.create_default_context(cafile=str(ROOT / "cert"))
    client = HTTPSConnection("127.0.0.1", int((ROOT / "port").read_text()), timeout=seconds, context=tls)
    try:
        client.request("POST", "/v1/messages", json.dumps(dict(
            model="fixture", max_tokens=12, stream=stream,
            messages=[dict(role="user", content=text)])), {"Content-Type": "application/json"})
        reply = client.getresponse()
        return reply.status, reply.read()
    finally:
        client.close()


def once():
    assert (ROOT / "requests").read_text().splitlines() == ["normal"], "duplicate request"


if __name__ == "__main__":
    isolated()
    ROOT.mkdir(mode=0o700)
    subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
                    "-nodes", "-days", "30", "-subj", "/CN=fixture.invalid", "-addext",
                    "subjectAltName=IP:127.0.0.1", "-keyout", ROOT / "key", "-out", ROOT / "cert"],
                   check=True, timeout=10)
    # A retry after the listener restarts must still count twice.
    for _ in range(2):
        with serve("normal"):
            assert prompt()[0] == 200
    try:
        once()
    except AssertionError as error:
        assert str(error) == "duplicate request"
    else:
        raise AssertionError("counter missed the retry")
    (ROOT / "requests").unlink()
    for mode in [*ERRORS, *TEXT]:
        for stream in (True, False):
            with serve(mode):
                status, body = prompt(stream)
                if mode in ERRORS:
                    assert status == ERRORS[mode][0]
                    assert json.loads(body)["error"]["type"] == ERRORS[mode][1]
                elif stream:
                    assert status == 200 and b"event: message_stop" in body
                    assert (b"content_block_delta" in body) == bool(TEXT[mode])
                    assert (b'"stop_reason": "refusal"' in body) == (mode == "refusal")
                else:
                    assert status == 200 and bool(json.loads(body)["content"]) == bool(TEXT[mode])
    assert (ROOT / "requests").read_text().splitlines() == [
        mode for mode in [*ERRORS, *TEXT] for _ in range(2)]
    (ROOT / "requests").unlink()
    print("PASS local TLS endpoint and request counter")
