"""Negative controls on the ordinary guest service, outside the test build."""
import json
import subprocess
from guest import NAME


def config(root):
    original = json.loads((root / "config").read_bytes())
    file = root / "rejected"
    for change in ({}, {"guest": True}, {"provider_kinds": {"fixture": "claude"}}):
        file.write_text(json.dumps(original | change))
        # Invalid action stops immediately after parsing, before contacting the account socket.
        result = subprocess.run(["/etc/as-service", "account", str(file),
                                 "invalid"], timeout=5,
                                capture_output=True, text=True)
        reason = "missing or invalid configuration field" if change else "expected status"
        assert result.returncode and reason in result.stderr, reason
    print("PASS release config refuses guest setting and Claude kind", flush=True)


def absent(trial):
    for tag in ("logout", "usage", "reset", "side_question", "wake_up", "automation",
                "managed_call", "notice"):
        h = trial.http("/v1/commands")
        try:
            h.request("POST", "/v1/commands", json.dumps(dict(tag=tag)), {
                "Host": NAME, "Content-Type": "application/json",
                "Origin": "https://" + NAME, "Cookie": "__Host-session=synthetic"})
            reply = h.getresponse()
            assert reply.status == 422 and json.loads(reply.read())["field"] == "body", tag
        finally:
            h.close()
    print("PASS T10 absent command tags", flush=True)
