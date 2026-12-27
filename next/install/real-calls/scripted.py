"""Scripted ACP endpoints for C8. Only the Machine may provide the context."""
import json
import os
from pathlib import Path
import subprocess
import sys
import time

root = Path("/run/user/1000/story/codex")
assert __debug__ and os.getuid() == 1000 and Path("/run/real-program-guest").is_file()


def execute(op, action, args):
    with subprocess.Popen(["/etc/matrix", "mcp"], text=True, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=log) as client:
        def rpc(i, method, params):
            packet = dict(jsonrpc="2.0", method=method, params=params)
            if i:
                packet["id"] = i
            print(json.dumps(packet), file=client.stdin, flush=True)
            if i:
                return json.loads(client.stdout.readline())["result"]
        try:
            rpc(1, "initialize", dict(protocolVersion="2025-06-18", capabilities={},
                                      clientInfo=dict(name="fixture", version="1")))
            rpc(None, "notifications/initialized", {})
            result = rpc(2, "tools/call", dict(name="matrix_execute", arguments=dict(
                action=action, arguments=args, operation=op)))
            print(action, op, result, file=log, flush=True)
            return result["isError"], json.loads(result["content"][0]["text"])
        finally:
            client.stdin.close()
            client.wait(timeout=5)


def prompt(provider, sid, text):
    with (root/"prompts.log").open("a") as out:
        print(text, file=out)
    if text == "one":
        target = "antigravity" if provider == "codex" else "codex"
        task = dict(title="test", purpose="task", provider=target, text="work")
        denied, why = execute("forbidden", "approve", {})
        assert denied and why["error"]["code"] == "unsupported_action", why
        failed, first = execute("start", "calls.start", task)
        assert not failed and first["call"].startswith("c-"), first
        assert execute("start", "calls.start", task) == (False, first)
        assert execute("extra", "calls.start", dict(task, text="another"))[0]
        (root/"checked").touch()
    elif text == "work":
        (root/"child").write_text(provider + " " + sid)
        end = time.monotonic() + 60
        while not (root/"finish").exists():
            assert time.monotonic() < end
            time.sleep(.02)
    else:
        assert text.startswith("Call c-")
        (root/"noticed").touch()


def send(**packet):
    print(json.dumps(dict(jsonrpc="2.0", **packet)), flush=True)


def serve(provider, sid):
    global log
    log = (root/"peer.log").open("a", buffering=1)
    sys.stderr = log
    session = "thread-" + sid
    turn = None
    for line in sys.stdin:
        frame = json.loads(line)
        method = frame.get("method")
        ident = frame.get("id")
        if method == "initialize":
            send(id=ident, result=dict(protocolVersion=1, agentCapabilities=dict(loadSession=True), authMethods=[]))
        elif method in ("session/new", "session/load"):
            send(id=ident, result=dict(sessionId=session, configOptions=[]))
        elif method == "session/cancel":
            if turn is None:
                continue
            with (root/"prompts.log").open("a") as out:
                print("cancel", file=out)
            send(id=turn, result=dict(stopReason="cancelled"))
            turn = None
        elif method == "session/prompt":
            text, = [b["text"] for b in frame["params"]["prompt"] if b["type"] == "text"]
            if "-approval" in Path("/etc/case").read_text():
                with (root/"prompts.log").open("a") as out:
                    print(text, file=out)
                if text == "one":
                    turn = ident
                    send(method="session/request_permission", id="ask", params=dict(
                        sessionId=session, toolCall=dict(toolCallId="tool", title="test"),
                        options=[dict(kind="allow_once", optionId="yes", name="Allow once"),
                                 dict(kind="reject_once", optionId="no", name="Reject")]))
                    continue
                assert text == "two"
                (root/"again").touch()
            else:
                prompt(provider, sid, text)
            send(method="session/update", params=dict(sessionId=session, update=dict(
                sessionUpdate="agent_message_chunk", content=dict(type="text", text="answer"))))
            send(id=ident, result=dict(stopReason="end_turn"))


def agy():
    action = Path("/etc/case").read_text().split("-", 1)[1]
    old = None
    for line in sys.stdin:
        packet = json.loads(line)
        method, ident = packet.get("method"), packet.get("id")
        with (root/"native-calls").open("a") as log:
            print(method, file=log)
        if method == "initialize":
            send(id=ident, result=dict(protocolVersion=1, agentCapabilities=dict(loadSession=True), authMethods=[]))
        elif method == "session/new":
            send(id=ident, result=dict(sessionId="thread", configOptions=[]))
        elif method == "session/prompt":
            if old is None:
                old = ident
                continue
            assert any(b.get("text") == "more" for b in packet["params"]["prompt"])
            (root/"second").touch()
            if action == "injected":
                send(id=old, result=dict(stopReason="end_turn"))
            elif action == "not_delivered":
                send(id=ident, error=dict(code=-32603, message="declined"))
            elif action == "unknown":
                sys.exit(1)
            elif action == "stop":
                # The worker serializes ACP cancellation behind the steer.
                # Answer the second prompt after the service writes Stop.
                end = time.monotonic() + 8
                while not (root/"cancel-written").exists():
                    assert time.monotonic() < end
                    time.sleep(.01)
                send(id=ident, error=dict(code=-32603, message="declined"))
            else:
                assert action == "stop-timeout"
        elif method == "session/cancel":
            assert action in ("stop", "stop-timeout") and (root/"second").exists()
            if old is not None:
                send(id=old, result=dict(stopReason="cancelled"))
                old = None
        elif ident is not None:
            send(id=ident, result={})
