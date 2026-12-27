"""Offline ACP provider. Only the real worker speaks the broker protocol."""
import json
import os
from pathlib import Path
import sys
import time

assert __debug__ and os.getuid() == 1000 and Path("/run/real-program-guest").is_file()
root = Path("/run/user/1000/story")/provider
projects = (root/"projects").exists()
short = projects or (root/"seventy").exists()
session = "guest-thread-" + (guest_id if short else provider)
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
        if projects:
            fresh = root/"fresh-path"
            expected = Path(fresh.read_text()) if fresh.exists() else Path("/home/fixture/trees")/guest_id
            assert Path.cwd() == expected, Path.cwd()
            draft = Path("draft")
            if method == "session/new":
                assert not draft.exists() and Path("file").read_text() == "committed"
                draft.write_text(guest_id)
            else:
                assert draft.read_text() == guest_id
                record("restored-" + guest_id)
        if method != "session/new":
            assert params["sessionId"] == session
        send(id=ident, result=dict(sessionId=session, configOptions=[]))
    elif method == "session/prompt":
        assert params["sessionId"] == session and turn is None
        turn = ident
        text, = [block["text"] for block in params["prompt"] if block["type"] == "text"]
        if short:
            assert text == guest_id or (text == "more" and (root/"codex-timer").exists())
            if projects and Path("z-bulk").is_dir():
                (root/"file-count").write_text(str(sum(1 for _ in Path("z-bulk").iterdir())))
            record(text)
            if text == "n-a" and any((root/name).exists() for name in ("codex-timer","codex-pressure")):
                deadline = time.monotonic() + 45
                while not (root/"finish").exists():
                    assert time.monotonic() < deadline
                    time.sleep(.02)
            if (root/"codex-messages").exists():
                for message, chunk in [("a","hello"), ("a","!"), ("b","next")]:
                    send(method="session/update", params=dict(sessionId=session, update=dict(
                        sessionUpdate="agent_message_chunk", messageId=message,
                        content=dict(type="text", text=chunk))))
            else:
                send(method="session/update", params=dict(sessionId=session, update=dict(
                    sessionUpdate="agent_message_chunk", content=dict(type="text", text="answer " + text))))
            send(id=turn, result=dict(stopReason="end_turn"))
            turn = None
            continue
        name = {"one": "first", "two": "second"}[text]
        record(name)
        if name == "first" and not (root/"no-question").exists():
            deadline = time.monotonic() + (420 if (root/"remote").exists() else 45)
            while not (root/"queued").exists():
                assert time.monotonic() < deadline
                time.sleep(.02)
        send(method="session/update", params=dict(sessionId=session, update=dict(
            sessionUpdate="agent_message_chunk", content=dict(type="text", text="answer " + name))))
        if name == "first" and (root/"crash").exists():
            data = dict(codexErrorInfo="contextWindowExceeded")
            if (root/"uncertain").exists():
                # The release worker allocates its own uncertainty sequence.
                data["cowboy"] = dict(uncertain_effect="fixture")
            send(id=turn, error=dict(code=-32603, message="Internal error", data=data))
            turn = None
        elif name == "first" and (root/"suspend").exists():
            send(id=turn, error=dict(code=-32603, message="Internal error",
                                     data=dict(codexErrorInfo="misalignmentPolicyViolation")))
            turn = None
        elif name == "first" and not (root/"no-question").exists():
            send(method="session/request_permission", id=request_id, params=dict(
                sessionId=session, toolCall=dict(toolCallId="fixture-tool", title="fixture"),
                options=[dict(kind="allow_once", optionId="yes", name="Allow once"),
                         dict(kind="reject_once", optionId="no", name="Reject")]))
            if (root/"remote").exists():
                (root/"produced").touch()
        elif name == "first" and (root/"idle").exists():
            send(id=turn,result=dict(stopReason="end_turn"))
            turn = None
        elif name == "second" and (root/"thread-story").exists():
            send(id=turn, result=dict(stopReason="end_turn"))
            turn = None
    elif method is None and ident == request_id:
        assert turn is not None and frame["result"]["outcome"]["optionId"] == "yes"
        record("approve")
        if (root/"thread-story").exists() or (root/"stop-first").exists():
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
