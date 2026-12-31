"""Export route examples from a supplied old checkout, without building it."""
import json
from pathlib import Path
import re
import sys

root = Path(sys.argv[1])
paths = set()
# Home admission and the local operator have their own private listeners.
for source in (root / "components").glob("server-*/src/**/*.rs"):
    if any(part.startswith(("test", "local_operator", "home_admission_http"))
           or part.endswith("_tests.rs") for part in source.relative_to(root).parts):
        continue
    text = source.read_text()
    paths.update(re.findall(r'\.(?:route|nest|route_service)\(\s*"(/[^"]*)"', text))
    if "agent_api" in source.parts:
        paths.update(re.findall(r'"(?:GET|POST|DELETE|PATCH|PUT)"\s*,\s*"(/[^"]*)"', text))

# The other public registrations use constants. LOCAL_PATH belongs to
# local_routes() only, on the operator socket.
for file, name in [
    ("components/store/src/store/machine_commands.rs", "OWNER_PATH"),
    ("components/wire/src/post_edit_inspect.rs", "POST_EDIT_INSPECT_PATH"),
    ("components/wire/src/machine_protocol/machine_browser.rs", "STREAM_PATH"),
    ("src/machine_lanes.rs", "LANE_PATH"),
]:
    value, = re.findall(r'const ' + name + r': &str = "([^"]+)"', (root / file).read_text())
    paths.add(value)

assert {"/ws", "/healthz", "/api/sessions"} <= paths and len(paths) >= 400
json.dump(sorted(paths), sys.stdout)
