#!/usr/bin/env python3
"""A scripted ACP agent for the legacy stack. It makes no model request.

The words of a prompt choose what the turn does, so the same day can be played
on the legacy stack and, by the scripted Machine, on the new one.
"""
import json
import queue
import sys
import threading
import time

PNG = "iVBORw0KGgoAAAANSUhEUgAAAAoAAAAKCAYAAACNMs+9AAAAFUlEQVR42mNk+M9Qz0AEYBxVSF+FABJADveWkH6oAAAAAElFTkSuQmCC"
KINDS = ""  # legacy-stack.py names a file of lines [ms, {"event":"update","update":{}}]
out = threading.Lock()
answers: dict = {}
cancelled: set = set()
counter = [100]
options = [
    {"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "small",
     "options": [{"value": "small", "name": "Small"}, {"value": "large", "name": "Large"}]},
    {"id": "reasoning_effort", "name": "Reasoning", "category": "thought_level", "type": "select", "currentValue": "medium",
     "options": [{"value": "low", "name": "Low"}, {"value": "medium", "name": "Medium"}, {"value": "high", "name": "High"}]},
    {"id": "mode", "name": "Access", "category": "mode", "type": "select", "currentValue": "agent",
     "options": [{"value": "read-only", "name": "Read-only"}, {"value": "agent", "name": "Auto review"}]},
]


def write(value):
    with out:
        print(json.dumps({"jsonrpc": "2.0", **value}), flush=True)


def ask(method, params):
    counter[0] += 1
    number = counter[0]
    answers[number] = queue.Queue()
    write({"id": number, "method": method, "params": params})
    return answers[number].get()


def turn(number, params):
    session = params["sessionId"]
    words = " ".join(part.get("text", "") for part in params["prompt"])
    cancelled.discard(session)

    def say(**update):
        write({"method": "session/update", "params": {"sessionId": session, "update": update}})

    def text(value, kind="agent_message_chunk"):
        say(sessionUpdate=kind, content={"type": "text", "text": value})

    def call(name, title, kind, content, raw=None, status="completed", wait=0.3, **more):
        say(sessionUpdate="tool_call", toolCallId=name, title=title, kind=kind, status="in_progress", rawInput=raw or {}, **more)
        time.sleep(wait)
        say(sessionUpdate="tool_call_update", toolCallId=name, status=status, content=content)

    def body(value):
        return [{"type": "content", "content": {"type": "text", "text": value}}]

    text("Looking at the module first.", "agent_thought_chunk")
    time.sleep(0.5)
    if "kinds" in words:
        for line in open(KINDS) if KINDS else ():
            wait, event = json.loads(line.replace("-@", f"-{number}"))
            time.sleep(wait / 1000)
            if event["event"] == "context_usage":
                say(sessionUpdate="usage_update", used=event["used"], size=event["size"])
            else:
                say(**event["update"])
    if "ask me" in words:
        say(sessionUpdate="tool_call", toolCallId="a-run", title="git push", kind="execute", status="pending", rawInput={"command": "git push"})
        reply = ask("session/request_permission", {"sessionId": session, "toolCall": {"toolCallId": "a-run", "title": "git push", "kind": "execute"},
                    "options": [{"optionId": "allow", "name": "Allow once", "kind": "allow_once"}, {"optionId": "deny", "name": "Reject", "kind": "reject_once"}]})
        say(sessionUpdate="tool_call_update", toolCallId="a-run", status="completed", content=body("permission: " + json.dumps(reply.get("outcome", {})) + "\n"))
    if "may I" in words:
        reply = ask("session/request_permission", {"sessionId": session, "toolCall": {"toolCallId": f"p{number}", "title": "cargo test", "kind": "execute"},
                    "options": [{"optionId": "allow", "name": "Allow once", "kind": "allow_once"}, {"optionId": "deny", "name": "Reject", "kind": "reject_once"}]})
        text("ANSWER RECEIVED " + json.dumps(reply.get("outcome", {})))
        return write({"id": number, "result": {"stopReason": "end_turn"}})
    if "question" in words:
        reply = ask("elicitation/create", {"sessionId": session, "mode": "form", "message": "The agent needs your input to continue.", "requestedSchema": {"type": "object", "properties": {
            "q1": {"type": "string", "title": "Which store?", "oneOf": [{"const": "SQLite", "title": "SQLite"}, {"const": "Files", "title": "Files"}]},
            "q1_other": {"type": "string", "title": "Other"}}}})
        text("ANSWER RECEIVED " + json.dumps(reply))
        return write({"id": number, "result": {"stopReason": "end_turn"}})
    if "children" in words:
        def child(n, state):
            say(sessionUpdate="subagent_update", sessionId=f"sub-{number}-{n}", title=f"Check part {n}", capabilities={"cancel": {}}, state={"state": state})
        for n in range(2):
            child(n, "running")
        for k in range(30):
            for n in range(2):
                write({"method": "session/update", "params": {"sessionId": f"sub-{number}-{n}", "update": {"sessionUpdate": "agent_message_chunk", "messageId": "m1", "content": {"type": "text", "text": f"child{n} line {k}. "}}}})
            time.sleep(1)
        for n in range(2):
            child(n, "idle")
    if "crash" in words:
        text("About to fall over. ")
        time.sleep(3)
        import os
        print("fixture agent falls over", file=sys.stderr, flush=True)
        os._exit(101)
    if "talk long" in words:
        for n in range(1200):
            if session in cancelled:
                break
            text(f"flow{n} ")
            time.sleep(0.05)
    elif "long" in words:
        for n in range(600):
            if session in cancelled:
                break
            text(f"flow{n} ")
            time.sleep(0.1)
    elif "table" in words:
        text("# Result\n\n| Part | State |\n|---|---|\n| A | done |\n| B | open |\n\n```rust\nfn main() {}\n```\n\n- [x] one\n- [ ] two\n\nSee `src/main.rs:2` and https://example.invalid/.\n")
    else:
        for n in range(12):
            text(f"word{n} ")
            time.sleep(0.05)
    write({"id": number, "result": {"stopReason": "cancelled" if session in cancelled else "end_turn"}})


def main():
    if "--version" in sys.argv:
        print("fixture-agent 1.0.0")
        return
    for line in sys.stdin:
        message = json.loads(line)
        method, number, params = message.get("method"), message.get("id"), message.get("params") or {}
        if method is None:
            if number in answers:
                answers[number].put(message.get("result") or {})
            continue
        if method == "session/cancel":
            cancelled.add(params["sessionId"])
            continue
        if number is None:
            continue
        if method == "session/prompt":
            threading.Thread(target=turn, args=(number, params), daemon=True).start()
            continue
        result = {}
        if method == "initialize":
            result = {"protocolVersion": 1, "agentCapabilities": {"loadSession": True, "promptCapabilities": {"image": True}}, "authMethods": [], "_meta": {"steering": {"supported": True, "idleBehavior": "promptRequired", "priorities": ["now", "next"]}}}
        elif method in ("session/new", "session/load", "session/resume"):
            result = {"sessionId": params.get("sessionId") or f"fixture-native-{time.time_ns()}", "configOptions": options}
        elif method == "session/set_config_option":
            for option in options:
                if option["id"] == params["configId"]:
                    option["currentValue"] = params["value"]
            result = {"configOptions": options}
        elif method == "_session/steering":
            write({"method": "session/update", "params": {"sessionId": params["sessionId"], "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "STEERED here. "}}}})
            result = {"outcome": "injected"}
        write({"id": number, "result": result})


if __name__ == "__main__":
    main()
