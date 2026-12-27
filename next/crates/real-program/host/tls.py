"""Guest only. The deployment proxy terminates HTTPS and WSS on port 443."""
import contextlib
import http.client
import json
from pathlib import Path
import select
import socket
import socketserver
import sys

sys.path.insert(0, "/etc")
from guest import NAME, SERVICE_ID, Refused, guest_only, thread
from provider import wait_for
from remote import Remote


class TLS(Remote):
    def http(self, path):
        # Enrollment is already behind the proxy when the relay forwards it.
        if path == "/v1/commands":
            return http.client.HTTPSConnection(NAME, timeout=10)
        return super().http(path)

    def enroll(self, path, headers, body):
        # Forward the proxy's request without the browser fixture's cookie,
        # Origin or host override. Preserve the host response for the Machine.
        assert headers["Host"] in (NAME, NAME + ":443")
        assert headers["X-Forwarded-Proto"] == "https"
        assert "Cookie" not in headers and "Authorization" not in headers
        with contextlib.closing(self.http(path)) as upstream:
            upstream.request("POST", path, body, dict(headers.items()))
            response = upstream.getresponse()
            reply = response.read()
        if response.status == 200:
            self.enrolled = json.loads(reply)["service_id"]
        return response.status, reply

    def upstream(self):
        # Preserve the host's own signature verification and HTTP routing.
        # Only the Machine path requires the existing fixture translation.
        relay = self.listen(("127.0.0.1", 0))
        host = self

        class Forward(socketserver.BaseRequestHandler):
            def handle(self):
                client = self.request
                prefix = client.recv(18, socket.MSG_PEEK | socket.MSG_WAITALL)
                machine = prefix.startswith((b"GET /api/machine/", b"POST /api/machine/"))
                with socket.create_connection(("127.0.0.1", relay if machine else host.port)) as target:
                    target.settimeout(None)
                    for stream in (client, target):
                        stream.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                    while True:
                        for source in select.select([client, target], [], [])[0]:
                            data = source.recv(65536)
                            if not data:
                                return
                            (target if source == client else client).sendall(data)

        server = self.stack.enter_context(socketserver.ThreadingTCPServer(("127.0.0.1", 8100), Forward))
        server.daemon_threads = True
        thread(server.serve_forever)
        self.stack.callback(server.shutdown)

    def observe(self, frame):
        if not getattr(self, "end_command", None):
            return
        if frame.get("type") == "snapshot":
            worker = frame["worker"]
            if (worker["session_id"] == "n-test" and worker["worker_epoch"] == self.old_epoch
                    and worker["state"] == "exited" and worker.get("exit_detail") == "hibernated"):
                self.exit_seen = True
        if frame.get("type") == "command_ack" and frame["command_id"] == self.end_command:
            assert self.exit_seen and frame["session_id"] == "n-test" and frame["accepted"]
            self.ended = True

    def send(self, body):
        cmd = json.loads(body).get("frame", {}).get("command", {})
        if self.case in ("worker", "power") and cmd:
            if cmd["command"] == "hibernate_session":
                assert self.ending and not self.ended and cmd["session_id"] == "n-test"
                assert cmd["expected_worker_epoch"] == self.old_epoch and not self.end_command
                self.end_command = cmd["command_id"]
                self.ws.send(body)
                return
            if len(self.writes) >= 2:
                assert self.resuming and self.ended and self.writes == self.original
                assert cmd["command"] == "ensure_session"
        super().send(body)

    def loss(self):
        self.order = ["start", "first", "start"]
        self.ending = self.ended = self.resuming = False
        self.call("create", "one", first="one", provider="fixture")
        self.until(lambda: "turn_started" in self.events())
        self.old_epoch = self.snapshot["worker_epoch"]
        self.end_command = None
        self.exit_seen = False
        self.original = self.writes.copy()
        assert len(self.original) == 2
        old = self.ws
        (self.root/"busy").touch()
        wait_for("killed", 20)
        if self.case == "power":
            self.wait_for(lambda: self.request("/healthz")["machine_away_since_ms"]["fixture"] is not None, 40)
            (self.root/"away").touch()
            self.wait_for(lambda: self.ws is not old, 90)
            self.connect()
        else:
            self.wait_for(lambda: self.snapshot and self.snapshot["state"] in ("crashed","exited"), 20)
        self.input("inspect")
        assert self.writes == self.original
        assert [i["text"] for i in self.state["items"]] == ["one"]
        print("before End", self.state["items"], flush=True)
        self.ending = True
        try:
            self.call("end_worker", "end", attempt_id=self.original[1].split()[1])
        except Refused as end:
            print("End refused", end, flush=True)
            try:
                self.call("resume", "resume")
            except Refused as resume:
                print("Resume refused", resume, flush=True)
                self.pump(2)
                assert self.writes == self.original
                self.verify_calls()
                (self.root/"closed").touch()
                raise AssertionError("person cannot recover the lost worker") from end
            raise AssertionError("Resume accepted despite refused End") from end
        self.wait_for(lambda: self.ended)
        self.pump(2)
        assert self.writes == self.original
        self.resuming = True
        self.call("resume", "resume")
        self.until(lambda: sum(e["event"] == "status" and e["state"] == "running"
                               for e in self.state["events"]) == 2)
        self.pump(2)
        assert self.snapshot["worker_epoch"] == "fresh"
        assert [i["text"] for i in self.state["items"]] == ["one"]
        assert self.state["items"][0]["state"]["tag"] == "unknown"
        assert self.writes == self.original + ["start"]
        self.verify_calls()

    def queued(self):
        if self.case == "tls":
            self.rtt()
            (self.root/"queued-offline").touch()
        else:
            super().queued()

    def run(self):
        self.setup()
        self.case = sys.argv[1]
        config = json.loads((self.root/"config").read_bytes())
        assert config["public_name"] == NAME == "service.invalid"
        assert config["service_id"] == SERVICE_ID != NAME
        self.enrolled = None
        with contextlib.ExitStack() as self.stack:
            self.start()
            self.upstream()
            (self.root/"listener").touch()
            self.connect()
            assert self.enrolled == SERVICE_ID
            print("TLS enrollment and authenticated Machine", NAME, SERVICE_ID, flush=True)
            if self.case in ("worker", "power"):
                self.loss()
            else:
                self.story()
            (self.root/"verified").touch()
            wait_for("finish",30)


if __name__ == "__main__":
    guest_only()
    TLS(Path.cwd(),None,False).run()
