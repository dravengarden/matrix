"""Export only this Machine's trusted roots from the private service config."""
import hashlib
import json
import os
import sys
import tempfile
from pathlib import Path


def document(config, machine):
    if machine not in config["machines"]:
        raise ValueError
    accounts = list(config.get("accounts", {}).values())
    if config.get("account") is not None:
        accounts.append(config["account"])
    roots = {a["cwd"] for a in accounts if a["place"]["machine"] == machine}
    roots.update(p["source_path"] for p in config.get("projects", []) if p["machine"] == machine)
    named = {}
    execution = config.get("execution")
    if execution is not None and execution["code"] == machine:
        # The service asks for this source by its name.
        named[execution["source_path"]] = execution["workspace"]
        roots.add(execution["source_path"])
    if not roots:
        raise ValueError
    entries = []
    for path in sorted(roots):
        if (not path.startswith("/") or len(path.encode()) > 4096 or not path.isprintable()
                or any(part in ("", ".", "..") for part in path[1:].split("/"))):
            raise ValueError
        name = named.get(path) or "root-" + hashlib.sha256(path.encode()).hexdigest()[:24]
        if "=" in name:
            raise ValueError
        entries.append(f"{name}={path}")
    revision = hashlib.sha256(json.dumps(entries).encode()).hexdigest()
    return {"version": 1, "revision": revision, "workspaces": entries}


if __name__ == "__main__":
    if len(sys.argv) != 4:
        sys.exit("usage: matrix-next-workspaces SERVICE_JSON MACHINE_ID OUTPUT")
    source, machine, output = Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3])
    try:
        if source.resolve() == output.resolve():
            raise ValueError
        data = document(json.loads(source.read_bytes()), machine)
    except (ValueError, KeyError, TypeError, AttributeError):
        sys.exit("invalid configuration, unknown Machine or no trusted directories")
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        stage = Path(tmp) / "roots"
        with stage.open("x") as file:
            os.fchmod(file.fileno(), 0o600)
            json.dump(data, file)
            file.write("\n")
        os.replace(stage, output)
