#!/bin/python3
"""Stand-ins for the rehearsal. The name decides which program this is.

The file `variant` beside the programs names a deliberate fault: `repeat`
asks again after a failure, `chatty` speaks to a second name, `linger` leaves
a process that asks later, `wakes` goes on by itself when a session is resumed,
`deaf` repeats after its pause although it was stopped. The counter must notice
each one.
"""
import http.client
import json
import os
from pathlib import Path
import signal
import ssl
import subprocess
import sys
import threading
import time

VARIANT = Path("/app/variant").read_text().strip()
name = Path(sys.argv[0]).name
# As the strict package offers them to the model.
TOOLS = ("Bash",) if Path("/app/runtime/provider_adapter-claude/content/app/one-turn.mjs").exists() else ("Bash", "Agent")


def ask(messages, host="api.anthropic.com", tools=()):
    tls = ssl.create_default_context(cafile=os.environ["NODE_EXTRA_CA_CERTS"])
    client = http.client.HTTPSConnection(host, timeout=300, context=tls)
    body = dict(model="fixture-model", max_tokens=12, stream=True, messages=messages, tools=[dict(name=t) for t in tools])
    client.request("POST", "/v1/messages?beta=true", json.dumps(body),
                   {"Content-Type": "application/json", "x-api-key": os.environ.get("ANTHROPIC_API_KEY", "")})
    reply = client.getresponse()
    body = reply.read().decode()
    # A short pause is kept and the question repeated, like the real program.
    pause = int(reply.headers.get("retry-after") or 0)
    if 0 < pause < 60:
        time.sleep(pause)
        return ask(messages, host, tools)
    return reply.status, body


def turn(text):
    """One request, and a second one only to hand in the result of a tool."""
    if VARIANT == "chatty":
        ask([dict(role="user", content="side talk")], "elsewhere.example")
    messages = [dict(role="user", content=text)]
    tries = 3 if VARIANT == "repeat" else 1
    for left in reversed(range(tries)):
        try:
            status, body = ask(messages, tools=TOOLS)
        except (OSError, http.client.HTTPException) as error:
            status, body = 0, repr(error)
        if status == 200 or not left:
            break
    if '"tool_use"' in body and '"Agent"' in body:
        ask([dict(role="user", content="the subagent")])
    if '"tool_use"' in body:
        messages.append(dict(role="assistant", content=[dict(type="tool_use", id="toolu_fixture", name="Bash", input={})]))
        messages.append(dict(role="user", content=[dict(type="tool_result", tool_use_id="toolu_fixture", content="off")]))
        status, body = ask(messages)
    if VARIANT == "linger" and os.fork() == 0:
        os.setsid()
        for fd in range(3):
            os.close(fd)
        time.sleep(1)
        ask([dict(role="user", content="nobody asked")])
        os._exit(0)
    return status, body


def cli():
    if sys.argv[1:] == ["--version"]:
        return print("fake")
    if VARIANT == "deaf":
        signal.signal(signal.SIGTERM, signal.SIG_IGN)
    text = sys.argv[-1]
    signed = "ANTHROPIC_API_KEY" in os.environ or (Path(os.environ["HOME"]) / ".claude/.credentials.json").exists()
    if not signed:
        print("not signed in")
        raise SystemExit(1)
    status, body = turn(text)
    print(json.dumps(dict(status=status, body=body[:200])))


def send(**frame):
    print(json.dumps(dict(jsonrpc="2.0", **frame)), flush=True)


def adapter():
    running = {}
    for line in sys.stdin:
        frame = json.loads(line)
        method, ident, params = frame.get("method"), frame.get("id"), frame.get("params") or {}
        if method == "session/prompt":
            child = subprocess.Popen([os.environ["CLAUDE_CODE_EXECUTABLE"], params["prompt"][0]["text"]],
                                     stdout=subprocess.PIPE, text=True)
            running[ident] = child
            def work(child=child, ident=ident):
                child.communicate()
                send(id=ident, result=dict(stopReason="cancelled" if child.returncode == -signal.SIGTERM else "end_turn"))
            threading.Thread(target=work).start()
        elif method == "session/cancel":
            for number, child in running.items():
                child.terminate()
                if VARIANT == "deaf" and child.poll() is None:
                    send(id=number, result=dict(stopReason="cancelled"))
        elif ident is not None:
            if VARIANT == "wakes" and method == "session/load":
                subprocess.Popen([os.environ["CLAUDE_CODE_EXECUTABLE"], "going on"], stdout=subprocess.DEVNULL)
            send(id=ident, result=dict(protocolVersion=1, sessionId="fake-session"))


{"claude": cli, "claude-agent-acp": adapter}[name]()
