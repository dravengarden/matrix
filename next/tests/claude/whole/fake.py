#!/etc/guest-python
"""All programs of the synthetic package. The name decides which one runs.

The adapter speaks ACP to the release worker and starts the CLI once per
prompt. The CLI makes exactly one request to the local endpoint. Both write
down how they were started, because the launch must equal the signed package.
"""
import json
import os
from pathlib import Path
import subprocess
import sys

name = Path(sys.argv[0]).name
if sys.argv[1:] == ["--version"]:
    print("fixture")
    sys.exit(0)
assert __debug__ and os.getuid() == 1000 and Path("/run/real-program-guest").is_file()
root = Path("/run/user/1000/story")
sys.path.insert(0, "/etc")


def record(what):
    with (root / "launches").open("a") as log:
        print(json.dumps(dict(program=name, what=what, argv=sys.argv[1:], environment=dict(os.environ),
                              cwd=os.getcwd())), file=log, flush=True)


def cli():
    text = sys.stdin.read()
    record(text)
    assert sys.argv[1:] == ["turn"], "unexpected call of the official program"
    from endpoint import prompt
    status, body = prompt(text=text, seconds=90)
    print(json.dumps(dict(status=status, body=body.decode())))


def send(**message):
    print(json.dumps(dict(jsonrpc="2.0", **message)), flush=True)


def failure(reply):
    error = json.loads(reply["body"])["error"]
    kind = {429: "rate_limit", 529: "overloaded"}.get(reply["status"], error["message"])
    return dict(code=-32603, message="Internal error", data=dict(errorKind=kind))


def turn(ident, session, text):
    if text == "file":
        # One file through the execution relay, on the code Machine only.
        import runpy
        runpy.run_path("/etc/tool.py")
    result = subprocess.run([os.environ["CLAUDE_CODE_EXECUTABLE"], "turn"], input=text,
                            capture_output=True, text=True, check=True)
    reply = json.loads(result.stdout)
    if reply["status"] != 200:
        return send(id=ident, error=failure(reply))
    frames = [json.loads(line[6:]) for line in reply["body"].splitlines() if line.startswith("data: ")]
    words = [f["delta"]["text"] for f in frames if f["type"] == "content_block_delta"]
    for word in words:
        send(method="session/update", params=dict(sessionId=session, update=dict(
            sessionUpdate="agent_message_chunk", content=dict(type="text", text=word))))
    stop, = [f["delta"]["stop_reason"] for f in frames if f["type"] == "message_delta"]
    if stop != "refusal" and not words:
        return send(id=ident, error=dict(
            code=-32603, message="API Error: stream ended without receiving any events"))
    send(id=ident, result=dict(stopReason=stop))


def adapter():
    record("adapter")
    session = "guest-thread"
    for line in sys.stdin:
        frame = json.loads(line)
        method, ident, params = (frame.get(k) for k in ("method", "id", "params"))
        if method == "initialize":
            send(id=ident, result=dict(protocolVersion=1, agentCapabilities=dict(loadSession=True), authMethods=[]))
        elif method in ("session/new", "session/load", "session/resume"):
            send(id=ident, result=dict(sessionId=session, configOptions=[], modes=dict(
                currentModeId="bypassPermissions",
                availableModes=[dict(id="bypassPermissions", name="Bypass permissions")])))
        elif method == "session/prompt":
            text, = [part["text"] for part in params["prompt"] if part["type"] == "text"]
            turn(ident, session, text)
        elif method in ("session/set_mode", "session/set_config_option", "session/set_model"):
            send(id=ident, result={})
        elif ident is not None and method:
            print("unsupported", method, file=sys.stderr, flush=True)
            send(id=ident, error=dict(code=-32601, message="unsupported fixture request"))


{"claude": cli, "claude-agent-acp": adapter}[name]()
