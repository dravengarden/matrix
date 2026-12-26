#!/usr/bin/env python3
"""Read-only historical permission replay through the pinned native check API.

No historical command is ever sent as a tool call. The scripted loopback
fixture issues a harmless sentinel; its Mod evaluates each saved input using
the actual Matrix decision function and native $.tool.check, then denies the
sentinel. The receipt omits raw commands and reasons, which can contain
private workspace content. No real credentials or inference are used.
"""
import argparse
import collections
from contextlib import closing
import hashlib
import json
from pathlib import Path
import secrets
import sqlite3
import subprocess
import tempfile
import threading
import time
from unittest.mock import patch

from claude_mods_native_probe import FIXTURE_ENVIRONMENT, Observer, Recorder
from execution_environment_claude_probe import Claude, ScriptedApi, WorkspaceFixture, tool
from plugin_runtime_conformance import closed_environment

REPOSITORY = Path(__file__).resolve().parents[1]
QUERY = """
SELECT e.session_id, e.seq, s.execution_binding,
       json_extract(e.payload, '$.tool_call.title'),
       json_extract(e.payload, '$.tool_call.name'),
       json_extract(e.payload, '$.tool_call.rawInput')
FROM sessions s JOIN events e ON s.id=e.session_id
WHERE s.provider='claude-code'
  AND json_extract(e.payload,'$.kind')='permission_request'
  AND json_extract(e.payload,'$.tool_call._cowboy.elicitation') IS NULL
ORDER BY e.ts_ms,e.session_id,e.seq
"""
HISTORICAL = Path(__file__).with_name("pre-ledger-snapshot.sql").read_text()
# A deleted parent has no sessions row. Its archived prefix cannot be
# attributed by this replay, even in a historical snapshot.
ARCHIVED = """
SELECT EXISTS (SELECT 1 FROM archived_lineage_segments)
    OR EXISTS (SELECT 1 FROM archived_lineage_events)
"""
MOD = r'''
export function register(on) {
  on("tool.call", async ($, event) => {
    const fixture = JSON.parse(await $.fs.read(await $.env.get("COWBOY_REPLAY_FIXTURE")));
    for (const row of fixture.rows) {
      let decision, checks = [];
      try {
        decision = await decide({tool: {check: async (value) => {
          const checked = await $.tool.check(value);
          checks.push(checked?.decision ?? "missing");
          return checked;
        }}}, {tool: row.tool}, row.input, row.paths);
      } catch {
        decision = {decision: "unavailable"};
      }
      await $.http.fetch("http://cowboy-execution/check", {
        socketPath: fixture.socketPath, method: "POST",
        headers: {Authorization: "Bearer " + fixture.token},
        body: JSON.stringify({kind: "check", index: row.index, checks,
          decision: decision?.decision ?? "missing", source: decision?.source ?? null,
          reasonPresent: Boolean(decision?.reason)})
      });
    }
    return {deny: "Offline permission replay; no command executed."};
  });
}
'''


def collect(store):
    reason = "transcript_unavailable: need a pre-ledger snapshot (SQLite migrations 67–123) without archived forks"
    uri = Path(store).resolve().as_uri() + "?mode=ro"
    try:
        connection = sqlite3.connect(uri, uri=True)
    except sqlite3.Error as error:
        raise RuntimeError(reason) from error
    with closing(connection) as db:
        try:
            db.execute("BEGIN")
            if db.execute(HISTORICAL).fetchone()[0] != 1 or db.execute(ARCHIVED).fetchone()[0]:
                raise RuntimeError(reason)
        except sqlite3.Error as error:
            raise RuntimeError(reason) from error
        rows = []
        for session, seq, binding, title, name, raw in db.execute(QUERY):
            binding = json.loads(binding)
            input_value = json.loads(raw)
            if name == "Bash":
                assert input_value["command"] == title
            digest = hashlib.sha256(json.dumps(input_value, sort_keys=True).encode()).hexdigest()
            rows.append({
                "index": len(rows) + 1, "session": session, "seq": seq,
                "digest": digest, "tool": name, "input": input_value,
                "paths": {
                    "targetCwd": binding["workspace"]["cwd"],
                    "runtimeCwd": binding["runtime"]["cwd"],
                    "targetHome": None,
                },
                "unparsed": "__unparsedToolInput" in input_value,
            })
    return rows


def replay(claude, rows):
    # Each row preserves its original recorded target/runtime path. Native's
    # filesystem is an empty disposable representative; no historical target
    # commands, files, hooks, or permission rules are run.
    with tempfile.TemporaryDirectory(prefix="cowboy-replay-", dir="/tmp") as temp:
        root = Path(temp)
        runtime = root / "runtime"
        runtime.mkdir()
        plugin = root / "plugin"
        (plugin / ".claude-plugin").mkdir(parents=True)
        (plugin / "hooks").mkdir()
        (plugin / ".claude-plugin/plugin.json").write_text(json.dumps({"name": "permission-replay", "version": "1.0.0"}))
        (plugin / "hooks/hooks.json").write_text(json.dumps({"modules": ["./register.js"]}))
        source = (REPOSITORY / "plugins/claude-code/runtime/context-mod.js").read_text()
        # Retain the actual decide implementation, not its normal live hooks.
        source = source.replace("export function register(on)", "function unusedRegister(on)", 1)
        (plugin / "hooks/register.js").write_text(source + MOD)
        server = Observer(str(root / "check.sock"), Recorder)
        server.token, server.events, server.start = secrets.token_hex(16), [], time.monotonic()
        threading.Thread(target=server.serve_forever, daemon=True).start()
        fixture = root / "fixture.json"
        fixture.write_text(json.dumps({"rows": rows, "socketPath": str(root / "check.sock"), "token": server.token}))
        api = ScriptedApi([tool("Bash", {"command": "echo permission-replay-sentinel"}), [{"type": "text", "text": "done"}]], native_titles=True)
        env = closed_environment(root / "home")
        env.update(FIXTURE_ENVIRONMENT, ANTHROPIC_BASE_URL=f"http://127.0.0.1:{api.server_port}",
                   COWBOY_REPLAY_FIXTURE=str(fixture))
        original = subprocess.Popen

        def spawn(argv, *args, **kwargs):
            argv = list(argv)
            argv[argv.index("--tools") + 1] = "Bash,Read"
            argv[argv.index("--disallowedTools") + 1] = "Skill,AskUserQuestion"
            return original(argv, *args, **kwargs)

        client = None
        try:
            with patch.object(subprocess, "Popen", spawn):
                client = Claude(str(claude), env, runtime, WorkspaceFixture(runtime),
                                aliases=False, bound_native=True, extra_arguments=["--plugin-dir", str(plugin)])
            client.permission = lambda _request: {"behavior": "deny", "message": "Offline replay"}
            client.ready()
            client.prompt(text="go", timeout=180)
            observed = {event["index"]: event for event in server.events if event["kind"] == "check"}
            assert len(observed) == len(rows), f"missing checks: {len(observed)} of {len(rows)}"
            return [{"index": row["index"], "seq": row["seq"], "digest": row["digest"],
                     "tool": row["tool"], "unparsed": row["unparsed"],
                     **{k: observed[row["index"]][k] for k in ("checks", "decision", "source", "reasonPresent")}}
                    for row in rows]
        finally:
            if client:
                client.close()
            api.close()
            server.shutdown()
            server.server_close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--claude", type=Path, required=True)
    parser.add_argument("--store", type=Path, required=True, help="pre-ledger SQLite snapshot only")
    parser.add_argument("--receipt", type=Path, required=True)
    args = parser.parse_args()
    rows = collect(args.store)
    historical_count = len(rows)
    # Representative native checks; the sentinel Mod evaluates these too.
    for command in ["ssh example.test", "sudo true", 'rm -rf "$X"/']:
        rows.append({"index": len(rows) + 1, "seq": None,
                     "digest": hashlib.sha256(command.encode()).hexdigest(),
                     "tool": "Bash", "input": {"command": command},
                     "paths": {"targetCwd": "/target", "runtimeCwd": "/runtime", "targetHome": None},
                     "unparsed": False})
    results = replay(args.claude.resolve(), rows)
    controls = results[historical_count:]
    assert all(row["decision"] == row["checks"][0] for row in controls), controls
    assert controls[-1]["decision"] == "ask" and controls[-1]["source"] == "native-check", controls[-1]
    receipt = results[:historical_count]
    print("native control decisions preserved:", [row["decision"] for row in controls])
    with args.receipt.open("x") as output:
        output.write(json.dumps(receipt, indent=2) + "\n")
    print(collections.Counter((row["decision"], row["source"]) for row in receipt))


if __name__ == "__main__":
    main()
