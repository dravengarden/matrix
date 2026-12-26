"""Check package declarations rather than Cargo's unified feature graph."""
import json
from pathlib import Path
import subprocess


def missing(metadata):
    root = Path(metadata["workspace_root"]) / "Cargo.toml"
    for package in metadata["packages"]:
        # These libraries read or bind unsigned SQL integers in production.
        if (Path(package["manifest_path"]) != root
                and package["name"] not in ("matrix-machine", "matrix-store")):
            continue
        if not any(
            dep["name"] == "rusqlite" and dep["kind"] is None
            and dep["target"] is None and "fallible_uint" in dep["features"]
            for dep in package["dependencies"]
        ):
            yield f'{package["name"]} must directly enable rusqlite/fallible_uint'


def workspace():
    return json.loads(subprocess.check_output([
        "cargo", "metadata", "--locked", "--offline", "--no-deps", "--format-version", "1",
    ]))
