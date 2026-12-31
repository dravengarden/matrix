"""Execution of named selections. No widening when a runner is unavailable."""

import json
from pathlib import Path
import re
import subprocess
import sys

from selection import HERE
from baseline import stage
import candidate
import probes


def walk(name, env, stream):
    # The measurement tool normally reports failures and continues. Here
    # every action must produce exactly one clean result in the expected order.
    logs = Path(env["logs"])

    def pin(key):
        return candidate.package(logs, env["head"], key)

    env = dict(
        env,
        SERVICE=str(pin("service") / "bin/service"),
        SESSION_FIXTURE=str(pin("session")),
        HOST_TEST=candidate.program(env, "HOST_TEST", stream),
    )
    cmd = ["bash", "tests/slow-line/stand.sh", env["SLOW_LEDGER"], pin("page")]
    if name in ("real:mixedHistory", "real:lostAnswer"):
        action = name.split(":")[1]
        env["SLOW_CONFIG"] = json.dumps({"transcript_follow": True})
        subprocess.run(["timeout", "75s", *cmd, logs / action, action],
                       env=env, check=True, stdout=stream, stderr=subprocess.STDOUT)
        return
    if name == "real:queueRows":
        for follow in [False, True]:
            env["SLOW_CONFIG"] = json.dumps({"transcript_follow": follow})
            subprocess.run(
                [*cmd, logs / ("queue-" + str(follow)), "queueRows"],
                env=env,
                check=True,
                stdout=stream,
                stderr=subprocess.STDOUT,
            )
        return
    if name == "real:walk":
        out = logs / "walk"
        out.mkdir()
        env["SLOW_CONFIG"] = json.dumps({"transcript_follow": True})
        subprocess.run(
            ["timeout", "-k", "10s", "120s", *cmd, out, "releaseWalk"],
            env=env,
            check=True,
            stdout=stream,
            stderr=subprocess.STDOUT,
        )
        verify_actions(
            (out / "actions.jsonl").read_text(), (out / "service.log").read_text()
        )
        return
    actions = ["cold"]
    out = logs / "dispatcher"
    subprocess.run(
        [*cmd, out, "near", "desktop", "rounds=1", *actions],
        env=env,
        check=True,
        stdout=stream,
        stderr=subprocess.STDOUT,
    )
    verify_walk((out / "rows.jsonl").read_text(), actions)


ACTIONS = ["delivered", "navigate", "reload", "stop", "approve", "takeBack"]
COMMANDS = ["ensure_session", "prompt", "prompt", "cancel_turn", "prompt", "permission"]


def verify_actions(actions, service):
    rows = [json.loads(line) for line in actions.splitlines()]
    if not rows or not isinstance(op := rows[0].get("operation"), str) or not op:
        raise RuntimeError("missing delivered operation")
    if rows != [dict(name=name, operation=op) for name in ACTIONS]:
        raise RuntimeError("incomplete or failed real-service walk")
    events = [line for line in service.splitlines() if line.startswith("MACHINE ")]
    if len(events) != len(COMMANDS) or any(
        not re.fullmatch(r'MACHINE [0-9]+ n-t0000000 "' + cmd + '"', line)
        for cmd, line in zip(COMMANDS, events)
    ):
        raise RuntimeError("unexpected Machine commands")
    if service.splitlines().count("test websocket::slow_guest::serve ... ok") != 1:
        raise RuntimeError("missing clean host exit")


def verify_walk(text, actions):
    rows = [json.loads(line) for line in text.splitlines()]
    if [row["name"] for row in rows] != actions or any(
        row.get("failed")
        or (row["line"], row["kind"], row["round"]) != ("near", "desktop", 1)
        for row in rows
    ):
        raise RuntimeError("incomplete or failed real-service walk")


def service_test(name):
    for label, binary, flags in [
        ("guards:service::joined:", "JOINED_TEST", ["--ignored"]),
        ("guards:service::host:", "HOST_TEST", []),
        ("guards:service:", "SERVICE_LIB_TEST", []),
        ("gate:cli::http:", "CLI_HTTP_TEST", []),
        ("gate:service::host:", "HOST_TEST", []),
        ("gate:service::joined:", "JOINED_TEST", []),
        ("gate:service:", "SERVICE_LIB_TEST", []),
        ("joined:service::joined:", "JOINED_TEST", ["--ignored"]),
        ("websocket:service::host:", "HOST_TEST", ["--ignored"]),
    ]:
        if name.startswith(label):
            test = name[len(label) :]
            if re.fullmatch(r"\w+(?:::\w+)*", test):
                if label == "guards:service::host:" and test.startswith("websocket::"):
                    flags = ["--ignored"]
                if label == "guards:service:" and "claude_safety_tests_handoff" in test:
                    flags = ["--ignored"]
                return binary, test, flags
    if name.startswith("gate:") and name[5:] in {
        "states_and_notices_have_one_order",
        "an_open_conversation_is_sent_as_it_grows",
        "quiet_record_preserves_notices_and_recovery_text",
        "text_work_stops_at_a_control_and_at_the_received_prefix",
    }:
        return "SERVICE_LIB_TEST", "join::gui_read::" + name[5:], []
    if re.fullmatch(r"gate:\w+", name):
        return "SERVICE_LIB_TEST", name[5:], []
    return None


def execute(name, env, stream, args):
    candidate.reject(env)
    env = {k: v for k, v in env.items() if k != "CLAUDECODE"}

    def command(*cmd):
        subprocess.run(
            cmd, env=env, stdout=stream, stderr=subprocess.STDOUT, check=True
        )

    if name in (
        "real:walk",
        "real:queueRows",
        "real:mixedHistory",
        "real:lostAnswer",
        "group:slow-line near cold (dispatch control)",
    ):
        walk(name, env, stream)
    elif name in (
        "check:harness-types",
        "check:inventory",
    ):
        if name != "check:inventory":
            command(
                "node_modules/.bin/tsc",
                "--noEmit",
                "-p",
                "tests/session-choice/tsconfig.json",
            )
        if name != "check:harness-types":
            from selection import CASES

            observed = json.loads(
                subprocess.check_output(
                    ["node", "tests/session-choice/select.mts", "--inventory"],
                    env=dict(env, PAGE="inventory", BUNDLE_TEST="1"),
                )
            )
            if sorted(observed) != sorted(getattr(args, "inventory", CASES)):
                raise RuntimeError("browser inventory mismatch")
    elif name in ("check:types", "check:bindings", "measure:queue_gap"):
        command(
            "bash",
            HERE / "steps",
            {"measure:queue_gap": "long-conversation"}.get(name, name.split(":")[1]),
        )
    elif name == "nix:workspace":
        command(
            "nix",
            "build",
            "--no-link",
            "--print-out-paths",
            "--impure",
            "--cores",
            "4",
            "--max-jobs",
            "1",
            "-L",
            "-f",
            "next/tools/release-package.nix",
            "workspaceTests",
        )
    elif name == "check:selector":
        command(sys.executable, "-B", HERE / "test_selection.py")
        command(sys.executable, "-B", HERE / "test_policy.py")
    elif name.startswith("selector:"):
        command(
            sys.executable,
            "-B",
            HERE / "test_selection.py",
            "Selection." + name.split(":", 1)[1],
        )
    elif name.startswith("bun:"):
        path, _, prefix = name[4:].partition("#")
        output = subprocess.run(
            [
                "bun",
                "test",
                "./" + path,
                *(["-t", "^" + re.escape(prefix)] if prefix else []),
            ],
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
        )
        stream.write(output.stdout)
        output.check_returncode()
        if not re.search(r"^\(pass\) " + re.escape(prefix), output.stdout, re.M):
            raise RuntimeError("no named Bun pass")
    elif (target := service_test(name)) is not None:
        binary, exact, flags = target
        if binary in ("HOST_TEST", "JOINED_TEST"):
            env["SESSION_FIXTURE"] = str(
                candidate.package(env["logs"], env["head"], "session")
            )
        probes.program_test(
            binary, exact, flags, env, stream, name.startswith("guards:")
        )
    elif name == "contract:producer:Attachments":
        probes.contract(env, stream)
    elif name.startswith("group:screen mapping for "):
        probes.screen(name.removeprefix("group:screen mapping for "), args, stream)
    else:
        if not args.driver:
            raise RuntimeError(
                f"no offline runner for {name}. Supply --driver for this group"
            )
        output = subprocess.run(
            [args.driver, env["head"], name, env["logs"]],
            env=env,
            text=True,
            stdout=subprocess.PIPE,
            stderr=stream,
        )
        stream.write(output.stdout)
        output.check_returncode()
        if json.loads(output.stdout) != {
            "head": env["head"],
            "group": name,
            "passed": True,
        }:
            raise RuntimeError("wrong or missing focused receipt")


def pictures(screens, env, stream):
    out = Path(env["logs"]) / "pictures"
    pattern = "^(?:" + "|".join(map(re.escape, sorted(screens))) + ")$"
    stage(screens, Path(env["PICTURE_BASELINE"]), out)
    page = candidate.package(env["logs"], env["head"], "page")
    if not page.is_dir():
        raise RuntimeError("picture comparison requires the built candidate page")
    for cmd in (
        ["bun", "tests/parity/run.mjs", page, page, out, "--accepted-reference"],
        ["node", "tests/parity/compare.mjs", out],
    ):
        subprocess.run(
            cmd,
            env=dict(env, FILTER=pattern, FONTCONFIG_FILE=env["MATRIX_VISUAL_FONTS"]),
            check=True,
            stdout=stream,
            stderr=subprocess.STDOUT,
        )
    for suffix in ("-old.png", "-new.png", "-new-undimmed.png", "-diff.png"):
        if {p.name for p in out.glob("*" + suffix) if p.stat().st_size} != {
            s + suffix for s in screens
        }:
            raise RuntimeError("unexpected picture selection " + suffix)
    rows = re.findall(
        r"^\| ([^ ]+) \| [0-9.]+ \| (\d+) \|", out.with_suffix(".md").read_text(), re.M
    )
    if sorted(key for key, _ in rows) != sorted(screens):
        raise RuntimeError("missing or duplicate comparison")
    changed = {key: int(count) for key, count in rows if int(count)}
    if changed:
        print("Changed pixels requiring acceptance", changed, file=stream)
    return changed
