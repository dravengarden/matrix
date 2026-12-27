"""Offline ACP provider. Only the real worker speaks the broker protocol."""
import json
import os
from pathlib import Path
import sys
import time

assert __debug__ and os.getuid() == 1000 and Path("/run/real-program-guest").is_file()
root = Path("/run/user/1000/story")/provider
session = "guest-thread-" + provider
turn = None


def record(name):
    with (root/"provider-calls").open("a") as log:
        print(name, file=log, flush=True)
    print("ACP", name, file=sys.stderr, flush=True)


def send(**message):
    print(json.dumps(dict(jsonrpc="2.0", **message)), flush=True)


for line in sys.stdin:
    frame = json.loads(line)
    method = frame.get("method")
    ident = frame.get("id")
    params = frame.get("params", {})
    if method == "initialize":
        record("initialize")
        send(id=ident, result=dict(protocolVersion=1, agentCapabilities=dict(loadSession=True),
                                   authMethods=[]))
    elif method in ("session/new", "session/load", "session/resume"):
        record(method)
        if method != "session/new":
            assert params["sessionId"] == session
        send(id=ident, result=dict(sessionId=session, configOptions=[]))
    elif method == "session/prompt":
        assert params["sessionId"] == session and turn is None
        turn = ident
        text, = [block["text"] for block in params["prompt"] if block["type"] == "text"]
        name = {"one": "first", "two": "second"}[text]
        record(name)
        if name == "first":
            deadline = time.monotonic() + 15
            while not (root/"queued").exists():
                assert time.monotonic() < deadline
                time.sleep(.02)
        send(method="session/update", params=dict(sessionId=session, update=dict(
            sessionUpdate="agent_message_chunk", content=dict(type="text", text="answer " + name))))
        if name == "first":
            send(method="session/request_permission", id="ask", params=dict(
                sessionId=session, toolCall=dict(toolCallId="fixture-tool", title="fixture"),
                options=[dict(kind="allow_once", optionId="yes", name="Allow once"),
                         dict(kind="reject_once", optionId="no", name="Reject")]))
    elif method is None and ident == "ask":
        assert turn is not None and frame["result"]["outcome"]["optionId"] == "yes"
        record("approve")
        send(id=turn, result=dict(stopReason="end_turn"))
        turn = None
    elif method == "session/cancel":
        assert turn is not None and params["sessionId"] == session
        record("stop")
        send(id=turn, result=dict(stopReason="cancelled"))
        turn = None
    elif ident is not None:
        send(id=ident, error=dict(code=-32601, message="unsupported fixture request"))
