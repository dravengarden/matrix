"""Run each case of the official program and count what it asked for.

Truth is the list of the counter, never what the program says of itself. Each
case has a home of its own. Nothing of a real account is in this guest: the
key and the sign-in record below are words made up here.
"""
import http.client
import json
import os
from pathlib import Path
import queue
import signal
import ssl
import subprocess
import threading
import time

assert __debug__ and os.getuid() == 1000 and Path("/guest/counter.py").is_file()
APP = Path("/app/runtime")
CLI = APP / "provider_cli-claude/content/package/claude"
ADAPTER = APP / "provider_adapter-claude/content/bin/claude-agent-acp"
NODE = APP / "acp_runtime-node/bin"
MODE = Path("/run/person/mode")
LOG = Path("/run/counter/log")
TEXT = "fixture question"
MADE_UP = "made-up-in-an-offline-guest"
QUIET = float(next(w for w in Path("/proc/cmdline").read_text().split() if w.startswith("quiet_s=")).split("=")[1])
# The package's own settings and the switches its launcher adds for the CLI.
PACKAGE = {k: v for k, v in json.loads(Path("/guest/environment.json").read_text()).items() if isinstance(v, str)}
assert "CLAUDE_CODE_RETRY_WATCHDOG" not in PACKAGE and PACKAGE["CLAUDE_CODE_DISABLE_BACKGROUND_TASKS"] == "1"
SWITCHES = dict(DISABLE_TELEMETRY="1", DISABLE_ERROR_REPORTING="1", DISABLE_AUTOUPDATER="1",
                CLAUDE_CODE_DISABLE_AUTO_MEMORY="1")
NO_REPEAT = dict(CLAUDE_CODE_MAX_RETRIES="0")
# The strict package of the new service. Only a session that is bound to a
# code Machine takes the tools for background work away as well.
STRICT = (APP / "provider_adapter-claude/content/app/one-turn.mjs").is_file()
results = []


def rows():
    return [json.loads(line) for line in LOG.read_text().splitlines()] if LOG.exists() else []


def asked(found):
    return [r for r in found if r["what"] == "request" and r["path"].split("?")[0] == "/v1/messages"
            and r["method"] == "POST" and "model" in r]


def mode(name):
    new = MODE.with_suffix(".new")
    new.write_text(name)
    new.rename(MODE)


def others():
    """Every other process of this user."""
    found = []
    for p in Path("/proc").iterdir():
        try:
            if p.name.isdigit() and int(p.name) != os.getpid() and p.stat().st_uid == 1000:
                found.append((int(p.name), (p / "cmdline").read_bytes().replace(b"\0", b" ").decode()[:200]))
        except OSError:
            continue
    return [(pid, line) for pid, line in found if line]


def home(name, login):
    place = Path("/home/person") / name
    (place / ".claude").mkdir(parents=True)
    work = place / "work"
    work.mkdir()
    subprocess.run(["git", "init", "-q", work], check=True)
    env = dict(HOME=str(place), USER="person", LOGNAME="person", PATH="/bin", SHELL="/bin/bash", TMPDIR="/tmp",
               LANG="C.UTF-8", NODE_EXTRA_CA_CERTS="/etc/ssl/certs/ca-certificates.crt", **PACKAGE, **SWITCHES)
    if login == "key":
        env["ANTHROPIC_API_KEY"] = MADE_UP
    if login == "record":
        record = dict(claudeAiOauth=dict(accessToken=MADE_UP, refreshToken=MADE_UP,
                                         expiresAt=int(time.time() * 1000) + 8 * 3600 * 1000,
                                         scopes=["user:inference", "user:profile"], subscriptionType="max"))
        (place / ".claude/.credentials.json").write_text(json.dumps(record))
        (place / ".claude/.credentials.json").chmod(0o600)
    return env, work


def settle(before, seconds=QUIET):
    """Wait until nothing new has been asked for a while."""
    last, end = -1, time.monotonic() + seconds
    while time.monotonic() < end:
        now = len(rows())
        if now != last:
            last, end = now, time.monotonic() + seconds
        time.sleep(.2)
    return rows()[before:]


def finish(name, expected, before, began, answer, **more):
    left = others()
    for pid, _ in left:
        try:
            os.kill(pid, signal.SIGKILL)
        except OSError:
            pass
    found = settle(before, 3)
    count = len(asked(found))
    verdict = "as expected" if count == expected else "more" if count > expected else "fewer"
    # Every counted request must have met the answer this case is about.
    if more.get("by_itself"):
        verdict = "by itself"
    if more.get("late") or (expected and answer not in {r["mode"] for r in asked(found)}):
        verdict = "unproven"
    row = dict(case=name, expected=expected, requests=count, verdict=verdict, seconds=round(time.monotonic() - began, 1),
               left_running=[line for _, line in left],
               names=sorted({r["name"] for r in found if r["what"] == "name"}),
               other=[f"{r['method']} {r['host']}{r['path']}" for r in found if r["what"] == "request" and "model" not in r],
               faults=[r for r in found if r["what"] in ("handshake failed", "connection lost", "tool not offered")][:8],
               asked=[{k: r.get(k) for k in ("at", "mode", "host", "model", "max_tokens", "messages", "prompt", "retry", "signed",
                                             "stream", "agent", "last")} | dict(tools=len(r.get("tools") or []))
                      for r in asked(found)], **more)
    results.append(row)
    print("CASE", json.dumps(row), flush=True)


def direct(name, answer, expected=1, login="key", args=None, extra=None, limit=600):
    """The program alone, one question, as its documented print mode."""
    env, work = home(name, login)
    mode(answer)
    before, began, late = len(rows()), time.monotonic(), False
    args = args or ["--print", "--output-format", "stream-json", "--verbose", TEXT]
    child = subprocess.Popen([CLI, *args], env=env | (extra or {}), cwd=work, stdin=subprocess.DEVNULL,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
    try:
        out, _ = child.communicate(timeout=limit)
    except subprocess.TimeoutExpired:
        late = True
        os.killpg(child.pid, signal.SIGKILL)
        out, _ = child.communicate()
    settle(before)
    finish(name, expected, before, began, answer, code=child.returncode, late=late, said=out[-600:])


class Adapter:
    """The reviewed adapter over its own protocol, as the worker speaks it."""

    def __init__(self, env, work):
        self.work, self.number, self.updates, self.answers = work, 0, [], {}
        self.errors = (Path(env["HOME"]) / "stderr").open("ab")
        self.child = subprocess.Popen([ADAPTER], env=env | dict(CLAUDE_CODE_EXECUTABLE=str(CLI)), cwd=work, text=True,
                                      stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.errors,
                                      start_new_session=True)
        self.lines = queue.Queue()
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.child.stdout:
            self.lines.put(line)
        self.lines.put(None)

    def send(self, **frame):
        self.child.stdin.write(json.dumps(dict(jsonrpc="2.0", **frame)) + "\n")
        self.child.stdin.flush()

    def start(self, method, **params):
        self.number += 1
        self.send(id=self.number, method=method, params=params)
        return self.number

    def wait(self, number, limit=600):
        end = time.monotonic() + limit
        while number not in self.answers:
            line = self.lines.get(timeout=max(.1, end - time.monotonic()))
            if line is None:
                raise RuntimeError("the adapter ended")
            try:
                frame = json.loads(line)
            except ValueError:
                continue
            if "method" in frame:
                self.updates.append(json.dumps(frame)[:300])
                if "id" in frame:
                    # The driver offers no file or terminal service and approves nothing.
                    self.send(id=frame["id"], error=dict(code=-32601, message="not offered"))
            elif "id" in frame:
                self.answers[frame["id"]] = frame
        return self.answers[number]

    def call(self, method, limit=600, **params):
        answer = self.wait(self.start(method, **params), limit)
        if "error" in answer:
            raise RuntimeError(json.dumps(answer["error"])[:400])
        return answer["result"]

    def open(self, session=None):
        self.call("initialize", 90, protocolVersion=1, clientCapabilities={})
        if session:
            self.call("session/load", 120, sessionId=session, cwd=str(self.work), mcpServers=[])
        else:
            session = self.call("session/new", 120, cwd=str(self.work), mcpServers=[])["sessionId"]
        self.call("session/set_mode", 60, sessionId=session, modeId="bypassPermissions")
        self.session = session
        return session

    def ask(self, text=TEXT, limit=600):
        return self.wait(self.prompt(text), limit)

    def prompt(self, text=TEXT):
        return self.start("session/prompt", sessionId=self.session, prompt=[dict(type="text", text=text)])

    def end(self):
        try:
            self.child.stdin.close()
            self.child.wait(20)
        except (OSError, subprocess.TimeoutExpired):
            os.killpg(self.child.pid, signal.SIGKILL)
        self.errors.close()


def short(answer):
    return json.dumps(answer.get("result") or answer.get("error"))[:300]


def adapted(name, answer, expected, story, login="key"):
    """`story` gets the open adapter and says what it saw."""
    env, work = home(name, login)
    mode(answer)
    before, began, late, said = len(rows()), time.monotonic(), False, []
    link, alone = Adapter(env, work), 0
    try:
        link.open()
        # Starting a session is no question. Whatever it asked already is reported.
        said.append(f"before the first prompt: {len(asked(settle(before)))} requests")
        alone = story(link, said, env, before) or 0
    except (queue.Empty, RuntimeError, OSError) as error:
        late = True
        said.append(f"stopped: {error!r}")
    settle(before)
    link.end()
    finish(name, expected, before, began, answer, late=late, by_itself=alone, said=said, updates=link.updates[-6:],
           errors=(Path(env["HOME"]) / "stderr").read_text()[-800:])


def once(link, said, *_):
    said.append(short(link.ask()))


def twice(link, said, *_):
    once(link, said)
    once(link, said)


def stop(link, said, _, before):
    number = link.prompt()
    end = time.monotonic() + 90
    while not asked(rows()[before:]) and time.monotonic() < end:
        time.sleep(.1)
    link.send(method="session/cancel", params=dict(sessionId=link.session))
    said.append("after Stop: " + short(link.wait(number, 60)))
    mode("normal")
    said.append(f"{len(asked(settle(before)))} requests after Stop and a wait")


def pause(link, said, _, before):
    """Stop while the program waits before its own repeat."""
    number = link.prompt()
    end = time.monotonic() + 90
    while not asked(rows()[before:]) and time.monotonic() < end:
        time.sleep(.1)
    time.sleep(3)
    try:
        link.wait(number, .5)
    except queue.Empty:
        pass
    else:
        raise RuntimeError("the program did not wait, so there was no pause to stop")
    first = len(asked(rows()[before:]))
    mode("normal")
    link.send(method="session/cancel", params=dict(sessionId=link.session))
    said.append("after Stop: " + short(link.wait(number, 60)))
    # Longer than the pause it was told.
    return len(asked(settle(before, max(QUIET, 30)))) - first


def resumed(how):
    """Resume after a turn that did not end well. Alone it must ask nothing."""
    def story(link, said, env, before):
        number = link.prompt()
        if how == "cut":
            said.append("cut: " + short(link.wait(number)))
        else:
            end = time.monotonic() + 90
            while not asked(rows()[before:]) and time.monotonic() < end:
                time.sleep(.1)
            if how == "stop":
                link.send(method="session/cancel", params=dict(sessionId=link.session))
                said.append("after Stop: " + short(link.wait(number, 60)))
            else:
                for pid, _ in others():
                    os.kill(pid, signal.SIGKILL)
        mode("normal")
        link.end()
        count = len(asked(settle(before)))
        again = Adapter(env, link.work)
        try:
            again.open(link.session)
            alone = len(asked(settle(before))) - count
            said.append(f"{count} requests before Resume, {alone} by Resume alone")
            said.append(short(again.ask()))
        finally:
            again.end()
        return alone
    return story


def compact(link, said, *_):
    once(link, said)
    said.append("compact: " + short(link.ask("/compact")))


def resume(link, said, env, before):
    once(link, said)
    session = link.session
    link.end()
    count = len(asked(settle(before)))
    again = Adapter(env, link.work)
    try:
        again.open(session)
        said.append(f"Resume alone asked {len(asked(settle(before))) - count} times")
        said.append(short(again.ask()))
    finally:
        again.end()


def version(program):
    out = subprocess.run([program, "--version"], capture_output=True, text=True, timeout=120,
                         env=dict(HOME="/home/person", PATH="/bin"))
    print("VERSION", program.name, out.returncode, out.stdout.strip()[:80], out.stderr.strip()[:200], flush=True)


def counted():
    """The counter must see this driver's own requests before any program runs."""
    before = len(rows())
    for host, answer, status in (("api.anthropic.com", "normal", 200), ("elsewhere.example", "529", 529)):
        mode(answer)
        tls = ssl.create_default_context(cafile="/etc/ssl/certs/ca-certificates.crt")
        client = http.client.HTTPSConnection(host, timeout=30, context=tls)
        client.request("POST", "/v1/messages", json.dumps(dict(
            model="control", stream=True, messages=[dict(role="user", content=TEXT)])))
        reply = client.getresponse()
        assert reply.status == status and (b"message_stop" in reply.read()) == (status == 200)
        client.close()
    found = [r["host"] for r in asked(rows()[before:])]
    assert found == ["api.anthropic.com", "elsewhere.example"], found
    print("COUNTER PASS", flush=True)


def everything():
    counted()
    version(NODE)
    direct("a version", "normal", 0, None, ["--version"], limit=120)
    direct("a no login at all", "normal", 0, None, limit=180)
    for answer in ("normal", "empty", "nothing", "429", "429-later", "529", "cut-before", "cut-middle",
                   "authentication", "held"):
        direct("b " + answer, answer)
    # The documented setting for no repeat, so one run answers both questions.
    for answer in ("429", "529", "cut-before", "nothing"):
        direct(f"c {answer} without repeats", answer, extra=NO_REPEAT)
    for answer in ("normal", "empty", "nothing", "429", "529", "cut-before"):
        adapted("d adapter " + answer, answer, 1, once)
    adapted("d adapter two prompts", "normal", 2, twice)
    adapted("d adapter Stop", "wait", 1, stop)
    adapted("d adapter Stop in the pause before a repeat", "429-pause", 1, pause)
    adapted("d adapter Resume after a cut", "cut-before", 2, resumed("cut"))
    adapted("d adapter Resume after a kill", "wait", 2, resumed("kill"))
    adapted("d adapter Resume after Stop", "wait", 2, resumed("stop"))
    adapted("d adapter compact", "normal", 2, compact)
    adapted("d adapter Resume", "normal", 2, resume)
    # The tool call and its result are two requests. A third had no prompt.
    adapted("d adapter background command", "background", 2, once)
    # A bound strict session has no such tool: the answer that asks for it never
    # comes. Otherwise the subagent asks for itself as well.
    adapted("d adapter subagent", "subagent", 1 if STRICT else 3, once)
    if Path("/app/with-record").exists():
        # A sign-in record of made-up words, only if the readers allowed it.
        for answer in ("normal", "429", "529", "login", "verification"):
            direct("e record " + answer, answer, login="record")


everything()
print("SUMMARY", json.dumps({r["case"]: [r["expected"], r["requests"], r["verdict"]] for r in results}), flush=True)
