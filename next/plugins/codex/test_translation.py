"""Run with the packaged Codex binary, in a network namespace with loopback only."""

import json
import base64
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, HTTPServer
import os
from pathlib import Path
import shutil
import shlex
from concurrent.futures import ThreadPoolExecutor
import subprocess
import sys
import tempfile
import threading


class Model(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(b'{"models":[]}')

    def do_POST(self):
        if self.path != "/v1/responses":
            self.send_error(404)
            return
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.calls.append(body)
        if self.server.attack == "throttled":
            self.send_error(429)
            return
        if self.server.attack == "unauthorized":
            self.send_response(401)
            self.end_headers()
            return
        if len(self.server.calls) > 1:
            self.send_error(400)
            return
        if self.server.attack in ("helper", "web", "mcp", "file", "shell", "js"):
            name = {
                "helper": "spawn_agent",
                "web": "web_search",
                "mcp": "mcp__fixture__read",
                "file": "read_file",
                "shell": "shell",
                "js": "exec",
            }[self.server.attack]
            item = {
                "type": "function_call",
                "call_id": "test",
                "name": name,
                "arguments": json.dumps(
                    {"path": str(self.server.marker), "command": ["pwd"]}
                ),
            }
        elif self.server.attack == "native-web":
            item = {
                "type": "web_search_call",
                "id": "test",
                "status": "completed",
                "action": {"type": "search", "query": "fixture"},
            }
        elif self.server.attack == "patch":
            item = {
                "type": "custom_tool_call",
                "name": "apply_patch",
                "call_id": "test",
                "input": "*** Begin Patch\n*** Add File: marker\n+example\n*** End Patch",
            }
        elif self.server.attack == "image":
            item = {
                "type": "function_call",
                "call_id": "test",
                "name": "view_image",
                "arguments": json.dumps({"path": str(self.server.marker)}),
            }
        elif self.server.attack == "command" and len(self.server.calls) == 1:
            item = {
                "type": "function_call",
                "call_id": "test",
                "name": "exec_command",
                "arguments": json.dumps(
                    {"cmd": "cat " + shlex.quote(str(self.server.marker))}
                ),
            }
        else:
            text = "marker" if "only-in-test-file" in json.dumps(body) else "翻译"
            content = json.dumps(
                {"translations": [{"id": "b0", "translated_md": text}]}
            )
            if self.server.attack == "fence":
                content = "```json\n" + content + "\n```"
            if self.server.attack == "free-text":
                content = "plain text"
            if self.server.attack == "extra-field":
                content = json.dumps({"translations": [], "other": "unexpected"})
            if self.server.attack == "wrong-id":
                content = content.replace("b0", "other")
            item = {
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": content}],
            }
        events = [
            {"type": "response.created", "response": {"id": "r"}},
            {"type": "response.output_item.done", "item": item},
            {
                "type": "response.completed",
                "response": {
                    "id": "r",
                    "status": "completed",
                    "usage": {
                        "input_tokens": 11,
                        "output_tokens": 4,
                        "total_tokens": 15,
                    },
                },
            },
        ]
        if self.server.attack in ("remark", "remark-tool"):
            events.insert(
                1,
                {
                    "type": "response.output_item.done",
                    "item": {
                        "type": "message",
                        "role": "assistant",
                        "content": [
                            {"type": "output_text", "text": "Here is the translation."}
                        ],
                    },
                },
            )
        if self.server.attack == "double":
            events.insert(-1, events[1])
        if self.server.attack == "metadata":
            for kind in (
                "response.metadata",
                "codex.rate_limits",
                "keepalive",
                "response.output_text.annotation.added",
                "future.event",
            ):
                events.insert(-1, {"type": kind})
        if self.server.attack in ("after-text", "remark-tool"):
            events.insert(
                2 if self.server.attack == "remark-tool" else -1,
                {
                    "type": "response.output_item.done",
                    "item": {
                        "type": "function_call",
                        "name": "view_image",
                        "call_id": "test",
                        "arguments": "{}",
                    },
                },
            )
        if self.server.attack == "unknown-item":
            events.insert(
                -1, {"type": "response.output_item.done", "item": {"type": "future"}}
            )
        if self.server.attack == "failed":
            events.insert(-1, {"type": "response.failed"})
        data = "".join(
            f"event: {e['type']}\ndata: {json.dumps(e)}\n\n" for e in events
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def run(binary, attack):
    with tempfile.TemporaryDirectory() as folder, ModelServer() as api:
        home = Path(folder)
        (home / ".codex").mkdir()
        (home / "fixture.txt").write_text("only-in-test-file")
        api.calls, api.attack = [], attack
        threading.Thread(target=api.serve_forever, daemon=True).start()
        api.marker = home / "fixture.txt"
        claims = {
            "https://api.openai.com/auth": {
                "chatgpt_account_id": "offline-fixture",
                "chatgpt_plan_type": "pro",
            }
        }
        token = (
            "eyJhbGciOiJub25lIn0."
            + base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip("=")
            + ".fixture"
        )
        (home / ".codex/auth.json").write_text(
            json.dumps(
                {
                    "auth_mode": "chatgpt",
                    "tokens": {
                        "id_token": token,
                        "access_token": token,
                        "refresh_token": "fixture",
                        "account_id": "offline-fixture",
                    },
                    "last_refresh": datetime.now(timezone.utc).isoformat(),
                }
            )
        )
        preload = home / "fixture.js"
        preload.write_text(f"""
        const real=Bun.spawn;
        Bun.spawn=opts=>{{
          if (!opts.cmd[0].endsWith("/codex-resources/bwrap")) throw new Error();
          opts.cmd.push("-c",'model_provider="fixture"',"-c",'model_providers.fixture.name="test"',
            "-c","model_providers.fixture.requires_openai_auth=true",
            "-c",'model_providers.fixture.base_url="http://127.0.0.1:{api.server_port}/v1"',
            "-c",'model_providers.fixture.wire_api="responses"',
            "-c","model_providers.fixture.request_max_retries=0",
            "-c","model_providers.fixture.stream_max_retries=0");

          return real(opts);
        }};
        """)
        request = {
            "operation": "translate",
            "model": "gpt-6-luna",
            "effort": "low",
            "target_lang": "zh-CN",
            "blocks": [{"id": "b0", "en_markdown": "Example"}],
        }
        proc = subprocess.run(
            [
                shutil.which("bun"),
                "--preload",
                str(preload),
                str(Path("plugins/codex/collector/index.js").resolve()),
            ],
            cwd=home,
            input=json.dumps(request),
            text=True,
            capture_output=True,
            timeout=25,
            env={
                "HOME": folder,
                "PATH": os.environ["PATH"],
                "COWBOY_PLUGIN_COMMAND_CODEX": binary,
            },
        )
        api.shutdown()
        print(attack or "normal", "requests", len(api.calls), "exit", proc.returncode)
        assert api.calls
        tools = [t.get("name", t.get("type")) for t in api.calls[0].get("tools", [])]
        assert "only-in-test-file" not in json.dumps(api.calls), (
            "command read the fixture"
        )
        assert not tools

        assert not any(
            h in json.dumps(api.calls) for h in (folder, "offline-fixture", token)
        )
        assert not (home / "marker").exists()
        # The real CLI reloads its login once after a definite 401. Neither
        # request succeeds. Other cases must make exactly one model request.
        if attack == "unauthorized":
            assert len(api.calls) in (1, 2)
            assert api.calls[0]["input"] == api.calls[-1]["input"]
        else:
            assert len(api.calls) == 1

        success = attack in (None, "metadata", "remark", "fence")
        if not success:
            assert proc.returncode != 0 and not proc.stdout
        if attack == "unauthorized":
            assert "authentication required" in proc.stderr, proc.stderr
        if attack == "throttled":
            assert "HTTP 429" in proc.stderr, proc.stderr
        if success:
            assert proc.returncode == 0 and json.loads(proc.stdout)["translations"] == {
                "b0": "翻译"
            }


def ModelServer():
    return HTTPServer(("127.0.0.1", 0), Model)


if __name__ == "__main__":
    if [
        line.split(":")[0].strip()
        for line in Path("/proc/net/dev").read_text().splitlines()[2:]
    ] != ["lo"]:
        raise RuntimeError("use a loopback-only network namespace")
    modes = (
        "remark",
        "fence",
        "remark-tool",
        "command",
        "file",
        "image",
        "patch",
        "helper",
        "web",
        "native-web",
        "double",
        "mcp",
        "shell",
        "js",
        "after-text",
        "wrong-id",
        "free-text",
        "extra-field",
        "throttled",
        "metadata",
        "unknown-item",
        "failed",
        "unauthorized",
        None,
    )
    with ThreadPoolExecutor(max_workers=2) as pool:
        results = [pool.submit(run, sys.argv[1], mode) for mode in modes]
        for result in results:
            result.result()
