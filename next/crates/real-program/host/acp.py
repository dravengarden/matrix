"""Offline ACP provider. Only the real worker speaks the broker protocol."""
import json
import os
from pathlib import Path
import sys
import time

assert __debug__ and os.getuid() == 1000 and Path("/run/real-program-guest").is_file()
root = Path("/run/user/1000/story")/provider
session = "guest-thread-" + provider
request_id = 42 if (root/"numeric-id").exists() else "ask"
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
        if text.startswith("paired-"):
            record(text)
            if text == "paired-refusal":
                send(id=turn, error=dict(code=-32000, message="synthetic provider refusal"))
            else:
                if text in ("paired-live", "paired-reboot"):
                    deadline = time.monotonic() + 150
                    while not (root/text).exists():
                        assert time.monotonic() < deadline
                        time.sleep(.05)
                send(method="session/update", params=dict(sessionId=session, update=dict(
                    sessionUpdate="agent_message_chunk", content=dict(type="text", text="answer " + text))))
                send(id=turn, result=dict(stopReason="end_turn"))
            turn = None
            continue
        name = {"one": "first", "two": "second", "held after change": "third"}[text]
        record(name)
        if name == "first" and not (root/"no-question").exists():
            deadline = time.monotonic() + 15
            while not (root/"queued").exists():
                assert time.monotonic() < deadline
                time.sleep(.02)
        send(method="session/update", params=dict(sessionId=session, update=dict(
            sessionUpdate="agent_message_chunk", content=dict(type="text", text="answer " + name))))
        if name == "first" and not (root/"no-question").exists():
            send(method="session/request_permission", id=request_id, params=dict(
                sessionId=session, toolCall=dict(toolCallId="fixture-tool", title="fixture"),
                options=[dict(kind="allow_once", optionId="yes", name="Allow once"),
                         dict(kind="reject_once", optionId="no", name="Reject")]))
        elif name in ("second", "third") and (root/"thread-story").exists():
            send(id=turn, result=dict(stopReason="end_turn"))
            turn = None
    elif method is None and ident == request_id:
        assert turn is not None and frame["result"]["outcome"]["optionId"] == "yes"
        record("approve")
        if (root/"thread-story").exists():
            continue
        send(id=turn, result=dict(stopReason="end_turn"))
        turn = None
    elif method == "session/cancel":
        assert params["sessionId"] == session
        if turn is None:
            # Keep every notification. An already completed RPC has no second response.
            record("cancel-after-finish")
            continue
        record("stop")
        send(id=turn, result=dict(stopReason="cancelled"))
        turn = None
    elif ident is not None:
        send(id=ident, error=dict(code=-32601, message="unsupported fixture request"))
