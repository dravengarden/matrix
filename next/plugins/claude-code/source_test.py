"""The package of this service starts no turn and no request by itself."""
import json
from pathlib import Path
import sys
import tempfile

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import source

with tempfile.TemporaryDirectory() as folder:
    target = Path(folder, "source")
    source.write(target)
    runtime = json.loads((target / "provider.json").read_text())["runtime"]
    host = json.loads((target / "host.json").read_text())
assert runtime["environment"]["CLAUDE_CODE_DISABLE_BACKGROUND_TASKS"] == "1", "a finished task begins a turn"
assert "CLAUDE_CODE_RETRY_WATCHDOG" not in runtime["environment"]
for provider in ("claude-code", "claude-deepseek", "matrix-pi-anthropic"):
    path = source.shared.parent / provider / "provider.json"
    rules = json.loads(path.read_text())["runtime"]["behavior"]["error_rules"]
    assert rules and all(r.get("retry_once_without_visible_update") is False for r in rules), provider
assert runtime["behavior"] == json.loads((source.shared / "provider.json").read_text())["runtime"]["behavior"]
assert "usage" not in host
print("the strict package holds")
