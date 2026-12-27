"""Exercise the host executable and Machine in disposable NixOS guests."""
import contextlib
import http.client
import json
import os
from pathlib import Path
import signal
import socket
import traceback
import sqlite3
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from websockets.sync.client import connect
from websockets.sync.server import serve

sys.path.insert(0, "/etc")
import story
from provider import guest_only

NAME = "service.invalid"
SERVICE_ID = "svc-0123456789abcdef0123456789abcdef"
BASE = Path("/run/user/1000/story")
MISSING_DIGEST = story.DIGEST
story.DIGEST = "digest"


def thread(fn, *args):
    threading.Thread(target=fn, args=args, daemon=True).start()


class Refused(Exception):
    """A definitive HTTP refusal, distinct from an uncertain answer."""


class Host(story.Trial):
    def http(self, path):
        return http.client.HTTPConnection("127.0.0.1", self.port, timeout=8)

    def request(self, path, data=None):
        h = self.http(path)
        try:
            h.request("POST" if data else "GET", path, data, {
                "Host": NAME, "Content-Type": "application/json",
                "Origin": "https://"+NAME, "Cookie": "__Host-session=synthetic"})
            response = h.getresponse()
            body = response.read()
            if response.status == 500 and path == "/v1/commands":
                op = json.loads(data).get("operation")
                if op and json.loads(data)["tag"] != "lookup":
                    lookup = json.dumps(dict(tag="lookup", session=json.loads(data)["session"], operation=op))
                    print("HTTP 500",self.root,op,"checking original ID",file=sys.stderr)
                    found = self.request(path, lookup)
                    print("outcome unknown", self.root, op, "lookup", found, file=sys.stderr)
            if response.status == 409:
                if path == "/v1/account" and not body:
                    raise Refused("account conflict")
                raise Refused(json.loads(body)["rule"])
            assert response.status == 200, (path, response.status, body[:250])
            return json.loads(body)
        except (OSError, http.client.HTTPException):
            self.check()
            raise
        finally:
            h.close()

    def start(self):
        self.killed = threading.Event()
        child = self.driver = self.stack.enter_context(subprocess.Popen(
            [getattr(self, "service_binary", "/etc/as-service"),"--config","config"], cwd=self.root,
            start_new_session=True, text=True, stdout=subprocess.PIPE))
        self.stack.callback(lambda: child.poll() is None and os.killpg(child.pid, signal.SIGKILL))
        self.port = None
        def watch():
            for line in child.stdout:
                if line.startswith("commit "):
                    if not self.restarted:
                        self.commits = int(line.split()[1])
                elif line.startswith("kill "):
                    assert int(line.split()[1]) == self.cut
                    self.kill()
                    return
                elif line.startswith("127.0.0.1:"):
                    self.port = int(line.split(":")[1])
        thread(watch)
        self.wait_for(lambda: self.port)
        self.check()

    def wait_for(self, predicate, seconds=15):
        end = time.monotonic()+seconds
        while not predicate():
            self.check()
            assert time.monotonic() < end, (self.writes,self.state)
            time.sleep(.02)

    def kill(self):
        self.ready.clear()
        self.killed.set()
        os.killpg(self.driver.pid,signal.SIGKILL)
        if threading.current_thread() == self.runner:
            raise story.Cut

    def check(self):
        if self.killed.is_set():
            raise story.Cut
        if self.error:
            raise self.error
        assert self.driver.poll() is None, self.driver.returncode

    def input(self, text):
        self.check()
        try:
            if text.startswith("call "):
                return self.request("/v1/commands",text[5:])
            assert text == "inspect"
            listing = self.request("/v1/commands",'{"tag":"list"}')["sessions"]
            items = self.request("/v1/commands",'{"tag":"history","session":"n-test"}')["items"] if listing else []
            with contextlib.closing(sqlite3.connect(self.path.as_uri()+"?mode=ro", uri=True)) as db:
                # Link-only frames have no session number. Worker sequences
                # start over at one for each new stream.
                events = [json.loads(row[0])["frame"]["event"] for row in db.execute(
                    "SELECT frame FROM transcript_events LEFT JOIN transcript_streams USING(session,epoch) "
                    "WHERE session='n-test' ORDER BY ordinal NULLS LAST, epoch, seq")]
                attempts = list(db.execute("SELECT attempt_id FROM attempts ORDER BY number"))
            self.state = dict(items=items, sessions=listing, events=events, attempts=attempts)
        except Exception:
            self.check()
            raise

    def receive(self, timeout=8):
        self.killed.wait(timeout)
        self.check()

    def observe(self, frame):
        pass

    floor = None
    machine_options = ()

    def machine_only(self, packet):
        return False

    def bridge(self, peer):
        # The guest relay forwards enrollment and the signed Hello unchanged.
        # Only the fixture's launch maps to the built-in worker command.
        if not self.ready.wait(15):
            return
        killed = self.killed
        try:
            with connect("ws://"+NAME+"/api/machine/connect",
                         sock=socket.create_connection(("127.0.0.1",self.port)),
                         compression=None,ping_interval=None,close_timeout=.2,proxy=None) as host:
                self.ws = peer
                observation = self.floor() if self.floor else None
                def relay():
                    try:
                        for raw in peer:
                            if observation and observation.consume(raw):
                                continue
                            packet = json.loads(raw)
                            if self.machine_only(packet):
                                continue
                            if packet.get("type") == "hello":
                                self.inventory = packet["hello"]["plugins"]
                            inner = packet.get("frame",{})
                            if inner.get("type") == "welcome":
                                self.snapshot = next(iter(inner["workers"]),None)
                            if inner.get("type") == "snapshot":
                                self.snapshot = inner["worker"]
                            if not inner.get("accepted",True):
                                self.refusal = inner.get("reason")
                            if inner.get("type") in ("welcome","snapshot") and self.snapshot:
                                launch = self.snapshot.get("launch")
                                if self.provider == "fixture" and launch and not launch.get("provider_generation_digest"):
                                    assert launch["provider"] == "fixture"
                                    launch.update(provider_generation_digest=story.DIGEST,
                                                  provider_auth_generation=1)
                                    raw = json.dumps(packet)
                            # Delay only the guest link. The worker must
                            # remain free to replay turn_started after a cut.
                            if (self.provider == "fixture" and self.local and inner.get("type") == "worker_event"
                                    and inner["event"]["event"] == "update"):
                                while not self.queued_prompt.wait(.02):
                                    if killed.is_set():
                                        return
                            self.observe(inner)
                            self.last_frame = time.monotonic()
                            host.send(raw)
                    except Exception as e:
                        if isinstance(e, AssertionError):
                            self.error = e
                        if not killed.is_set():
                            print("upstream",repr(e),file=sys.stderr)
                    finally:
                        host.close_socket()
                thread(relay)
                for raw in host:
                    story.check_frame(json.loads(raw))
                    if killed.is_set():
                        break
                    self.send(raw)
                    if observation and json.loads(raw)["type"] == "welcome":
                        observation.challenge(peer)
        except Exception as e:
            if isinstance(e,(AssertionError,IndexError)):
                self.error = e
            if not killed.is_set():
                print("downstream",repr(e),file=sys.stderr)
        finally:
            # The relay remains alive when only the service is killed.
            # Do not discard a queued command by resetting the Machine TCP
            # socket while a reply is arriving.
            peer.close()

    def enroll(self, path, headers, body):
        return 200, json.dumps(self.request(path, body)).encode()

    def listen(self, addr):
        trial = self
        class Enrollment(BaseHTTPRequestHandler):
            def do_POST(self):
                assert self.path == "/api/machine/enroll"
                body = self.rfile.read(int(self.headers["Content-Length"]))
                # Enrollment can arrive during a startup cut. Forward
                # only once, to the listener of the running process.
                assert trial.ready.wait(15)
                status, reply = trial.enroll(self.path, self.headers, body)
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length",str(len(reply)))
                self.end_headers()
                self.wfile.write(reply)
        server = self.stack.enter_context(HTTPServer(addr,Enrollment))
        def serve_machine():
            server.handle_request()
            with serve(self.bridge,sock=server.socket,compression=None,
                       ping_interval=None,close_timeout=.2) as ws:
                self.stack.callback(ws.shutdown)
                ws.serve_forever()
        thread(serve_machine)
        return server.server_port

    def connect(self):
        self.ready.set()
        if self.local and not self.machine:
            # Do not launch against a process killed during startup.
            self.request("/healthz")
            self.check()
            self.launch()
        self.wait_for(lambda: self.request("/healthz")["machine_away_since_ms"]["fixture"] is None)

    def setup(self):
        self.path = self.root/"ledger/ledger.sqlite"
        self.killed = threading.Event()
        self.ready = threading.Event()
        self.queued_prompt = threading.Event()
        self.runner = threading.current_thread()
        self.local = self.root != Path.cwd()
        self.machine = None
        self.error = None
        if self.stop_first:
            (self.root/"stop-first").touch()
        if self.mode == "die":
            (self.root/"die").touch()
        subprocess.run(["/etc/prepare","--ignored","--exact","websocket::guest_setup"],
                       env=dict(os.environ, GUEST_PROVIDER=self.provider, SESSION_FIXTURE="/etc/session-fixture",
                                GUEST_PACKAGE=str(getattr(self, "content", ""))),
                       cwd=self.root,check=True)
        path = self.root/"config"
        config = json.loads(path.read_text())
        config["signin"]["session_seconds"] = 1800
        if self.mode == "refuse":
            config["account"]["provider_generation_digest"] = MISSING_DIGEST
        path.write_text(json.dumps(config))

    def diagnostic(self, stage):
        from cuts import calls
        data = dict(stage=stage, calls=calls(self.root), writes=self.writes,
                    drained=self.drained, alive=self.pid.exists(), state=self.state)
        print("worker diagnostic", json.dumps(data), file=sys.stderr)

    def run(self):
        self.root.mkdir()
        (self.root/"state").mkdir()
        self.setup()
        if sys.argv[3] in ("race", "overlap"):
            self.queued_prompt.set()
        with contextlib.ExitStack() as self.stack:
            if self.cut:
                (self.root/"cut").write_text(str(self.cut))
            try:
                self.start()
                self.connect()
                self.story()
                assert self.cut is None, ("missed cut",self.cut,self.commits)
            except story.Cut:
                assert self.driver.wait(timeout=5) == -signal.SIGKILL
                self.recover()
            assert self.restarted == (bool(self.cut) or self.mode != "normal")
            # Closing the Machine can itself update the ledger. The sweep
            # ends at the verified story, before fixture teardown.
            self.finished_commits = self.commits
            print("passed",self.root.parent.name,self.root.name,self.commits,len(self.writes),file=sys.stderr)

    def queued(self):
        # Let the fake worker ask its question after the second prompt
        # has a receipt. A restart can also find the turn already finished.
        if not self.restarted:
            assert self.state["items"][1]["state"]["tag"] == "waiting"
        self.queued_prompt.set()
        super().queued()

    def launch(self, restart=False):
        if not restart:
            self.relay_port = self.listen(("127.0.0.1",0))
        self.machine = child=self.stack.enter_context(subprocess.Popen([
            sys.argv[1],*self.machine_options,"--no-browser","--machine-id","fixture","--service-id",SERVICE_ID,
            "--socket",str(self.root/"broker"),"--provider-usage-socket",str(self.root/"usage"),
            "--state-dir",str(self.root/"state"),"--workspace-config","/etc/matrix-machine/workspaces.json",
            "--spawn-mode","systemd-user","--desired-generation","fixture","--worker-command",sys.argv[2],
            "--controller-url",f"http://127.0.0.1:{self.relay_port}","--max-sessions","1",
            *([] if restart else ["--enrollment-token","synthetic-one-use-token"])],
            start_new_session=getattr(self, "isolate_machine", False), stdout=subprocess.DEVNULL))
        self.stack.callback(child.kill)


def exercise(mode):
    story.DIGEST = MISSING_DIGEST if mode == "refuse" else "digest"
    try:
        Host(BASE/mode,None,True,mode).run()
    except story.UnexpectedCalls as mismatch:
        actual, expected = mismatch.args
        assert mode == "duplicate" and actual == expected[:3] + expected[2:]
        print("caught duplicate approval",file=sys.stderr)
    else:
        assert mode != "duplicate"


def sweep(stop_first, selected=None):
    label = "stop" if stop_first else "drain"
    case = BASE/label
    case.mkdir()
    normal = Host(case/"normal",None,stop_first)
    normal.run()
    cuts = normal.order + list(range(1,normal.finished_commits+1))
    if selected:
        cuts = [int(n) if n.isdigit() else n for n in selected]
        assert all(n in normal.order or isinstance(n,int) and n > 0 for n in cuts)
    failed = []
    for cut in cuts:
        print("testing",label,cut,file=sys.stderr,flush=True)
        trial = Host(case/str(cut),cut,stop_first)
        try:
            trial.run()
        except Exception:
            log = trial.root/"calls"
            calls = log.read_text().splitlines() if log.exists() else []
            print("failed cut",label,cut,"restarted",trial.restarted,
                  "wire",[w.split()[0] for w in trial.writes],
                  "worker",[w.split()[0] for w in calls],
                  "match",calls==trial.writes,file=sys.stderr)
            traceback.print_exc()
            failed.append(cut)
    print(label,len(cuts),"cuts, failures",failed,file=sys.stderr)
    assert not failed


if __name__ == "__main__":
    guest_only()
    BASE.mkdir()
    (BASE/"workspace").mkdir()
    suite = sys.argv[3]
    if suite == "smoke":
        Host(BASE/"normal",None,False).run()
    elif suite == "overlap":
        def overlap(n):
            Host(BASE/str(n),None,False).run()
        with story.ThreadPoolExecutor(max_workers=2) as pool:
            list(pool.map(overlap,range(24)))
    elif suite in ("both","race"):
        with story.ThreadPoolExecutor(max_workers=2) as pool:
            list(pool.map(sweep, (True,False)))
    elif suite.split("-")[0] in ("stop","drain"):
        label,*selected = suite.split("-")
        sweep(label=="stop",selected)
    else:
        assert suite == "edge"
        failures = []
        for mode in ("refuse","die","duplicate"):
            try:
                exercise(mode)
            except Exception:
                traceback.print_exc()
                failures.append(mode)
        assert not failures, failures
