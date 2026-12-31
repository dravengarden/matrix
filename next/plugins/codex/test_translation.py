"""Run with the packaged Codex binary, in a network namespace with loopback only."""

import json
import base64
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, HTTPServer
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading


class Model(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        if self.path != "/v1/responses":
            self.send_error(404)
            return
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.calls.append(body)
        if self.server.attack == "throttled":
            self.send_error(429)
            return
        if self.server.attack in ("unauthorized", "redirect"):
            self.send_response(401 if self.server.attack == "unauthorized" else 307)
            self.send_header("Location", "/v1/responses")
            self.end_headers()
            return
        if self.server.attack == "patch":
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
        if self.server.attack == "metadata":
            for kind in (
                "response.metadata",
                "codex.rate_limits",
                "keepalive",
                "response.output_text.annotation.added",
                "future.event",
            ):
                events.insert(-1, {"type": kind})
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
        const real=globalThis.fetch;
        globalThis.fetch=(url,opts)=>{{
          if(opts.headers.has("x-matrix-translation")||url!=="https://chatgpt.com/backend-api/codex/responses" || opts.redirect!=="error") throw new Error();
          return real("http://127.0.0.1:{api.server_port}/v1/responses",opts);
        }};
        """)
        wrapper = home / "codex"
        wrapper.write_text("#!/bin/sh\nexec " + shlex.quote(binary) + ' "$@"\n')
        wrapper.chmod(0o700)
        # Old collector control, overridden by the isolated runtime.
        (home / ".codex/config.toml").write_text(f"""model_provider="fixture"
[model_providers.fixture]
name="test"
base_url="http://127.0.0.1:{api.server_port}/v1"
wire_api="responses"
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
                "COWBOY_PLUGIN_COMMAND_CODEX": str(wrapper),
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
        assert api.calls[0]["tool_choice"] == "none"
        assert not any(
            h in json.dumps(api.calls)
            for h in (folder, "offline-fixture", "MATRIX_TRANSLATION_NONCE")
        )
        assert not list(home.glob("matrix-doc-translate-*"))
        assert len(api.calls) == 1
        assert not any(item.get("tools") for item in api.calls[0]["input"])
        if attack and attack != "metadata":
            assert proc.returncode != 0 and not proc.stdout
        if attack == "unauthorized":
            assert "authentication required" in proc.stderr, proc.stderr
        if attack == "throttled":
            assert "HTTP 429" in proc.stderr, proc.stderr
        if not attack or attack == "metadata":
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
    for mode in (
        "metadata",
        "throttled",
        "unknown-item",
        "failed",
        "command",
        "image",
        "patch",
        "wrong-id",
        "redirect",
        "unauthorized",
        None,
    ):
        run(sys.argv[1], mode)
