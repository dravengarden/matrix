"""Synthetic JSONL app-server below the installed Codex ACP adapter."""
import json
import os
from pathlib import Path
import pty
import subprocess
import sys

assert __debug__ and os.getuid() == 1000 and Path("/run/real-program-guest").is_file()
root = Path("/run/user/1000/story/codex")
assert (root/"real-adapter").is_file()


def record(name):
    with (root/"native-calls").open("a") as log:
        print(name, file=log)


if "app-server" not in sys.argv:
    if "mcp" in sys.argv and "list" in sys.argv:
        print("[]")
        sys.exit(0)
    if "--version" in sys.argv:
        print("codex-cli 0.1.0")
        sys.exit(0)
    record("unexpected CLI")
    sys.exit(1)


def send(**body):
    print(json.dumps(body), flush=True)


def notify(method, **params):
    send(method=method, params=dict(threadId=thread["id"], **params))


model = "gpt-6.3-astra"
cwd = os.getcwd()
title_id = "22222222-2222-4222-8222-222222222222"
thread = dict(id="11111111-1111-4111-8111-111111111111", cwd=cwd, preview="", turns=[],
              createdAt=1, updatedAt=1, modelProvider="openai", source="cli", status=dict(type="idle"))
profile = dict(thread=thread, cwd=cwd, model=model, modelProvider="openai", reasoningEffort="medium",
               approvalPolicy="never", sandbox=dict(type="dangerFullAccess"))
terminal = None
turn = None
for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message or "method" not in message:
        continue
    method, ident = message["method"], message["id"]
    params = message.get("params") or {}
    record(method)
    result = {}
    if method == "initialize":
        result = dict(userAgent="fixture/1", platformFamily="unix", platformOs="linux")
    elif method == "account/read":
        result = dict(account=dict(type="chatgpt",email="fixture@example.invalid",planType="plus"),
                      requiresOpenaiAuth=True)
    elif method == "model/list":
        result = dict(data=[dict(id=model, model=model, displayName=model, description="fixture",
                                isDefault=True, hidden=False, defaultReasoningEffort="medium",
                                supportedReasoningEfforts=[dict(reasoningEffort="medium",description="fixture")],
                                inputModalities=["text"], supportsPersonality=False)], nextCursor=None)
    elif method == "config/read":
        result = dict(config=dict(model=model,model_reasoning_effort="medium"),origins={},layers=[])
    elif method == "thread/start" and params.get("ephemeral"):
        # The adapter titles the session on a separate read-only thread.
        assert params["sandbox"] == "read-only"
        result = dict(profile, thread=dict(thread, id=title_id))
    elif method == "turn/start" and params["threadId"] == title_id:
        assert "User's first message:" in params["input"][0]["text"]
        record("title")
        title = dict(id="title", status="inProgress", items=[], error=None)
        send(id=ident, result=dict(turn=title))
        send(method="turn/started", params=dict(threadId=title_id, turn=title))
        title.update(status="completed", items=[dict(type="agentMessage",id="title-text",text="Example")])
        send(method="turn/completed", params=dict(threadId=title_id, turn=title))
        continue
    elif method == "thread/start":
        result = profile
        notify("thread/started",thread=thread)
        servers = set(json.loads(os.environ.get("COWBOY_CODEX_AWAIT_MCP_SERVERS", "[]")))
        servers.update((params.get("config") or {}).get("mcp_servers", {}))
        for name in servers:
            notify("mcpServer/startupStatus/updated", name=name, status="ready", error=None, failureReason=None, environmentId=None)
    elif method == "thread/read":
        result = dict(thread=thread)
    elif method == "thread/backgroundTerminals/list":
        rows = []
        if terminal:
            assert terminal.poll() is None and params["threadId"] == thread["id"]
            rows.append(dict(itemId="terminal", processId=str(terminal.pid),command="cat",cwd=cwd))
        record(f"inventory {len(rows)}")
        result = dict(data=rows,nextCursor=None)
    elif method == "turn/start":
        assert turn is None and params["threadId"] == thread["id"]
        text, = [i["text"] for i in params["input"] if i["type"] == "text"]
        assert text in ("one","two")
        record("prompt "+text)
        turn = dict(id="turn-"+text, status="inProgress", items=[], error=None)
        send(id=ident,result=dict(turn=turn))
        notify("turn/started",turn=turn)
        user = dict(type="userMessage", id="user-"+text, content=params["input"], clientId=params["clientUserMessageId"])
        notify("item/started", turnId=turn["id"], item=user)
        notify("item/completed", turnId=turn["id"], item=user)
        turn["items"].append(user)
        if text == "one":
            master, slave = pty.openpty()
            terminal = subprocess.Popen(["/run/current-system/sw/bin/cat"],stdin=slave,stdout=slave,stderr=slave)
            os.close(slave)
            (root/"terminal").write_text(str(terminal.pid))
        else:
            assert terminal.poll() is None
            item = dict(type="agentMessage", id="reply", text="", phase="final_answer", memoryCitation=None)
            notify("item/started", turnId=turn["id"], item=item)
            item["text"] = "answer two"
            notify("item/agentMessage/delta", turnId=turn["id"], itemId=item["id"], delta=item["text"])
            notify("item/completed", turnId=turn["id"], item=item)
            turn["items"].append(item)
            turn["status"] = "completed"
            notify("turn/completed",turn=turn)
            turn = None
        continue
    elif method == "turn/interrupt":
        if turn is None and params["turnId"] == "turn-one":
            send(id=ident,result={})
            continue
        assert turn and params["turnId"] == turn["id"] and terminal.poll() is None
        send(id=ident,result={})
        turn["status"] = "interrupted"
        notify("turn/completed",turn=turn)
        turn = None
        continue
    elif method.endswith("/list"):
        result = dict(data=[],nextCursor=None)
    send(id=ident,result=result)
