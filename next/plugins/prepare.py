"""Emit the isolated provider definition to use before building and signing."""
import sys
import json
import subprocess
from pathlib import Path


def patched(file, delta):
    root = Path(__file__).resolve().parents[2]
    file, delta = root / file, root / delta
    return subprocess.run(["patch", "--fuzz=0", "-s", "-o", "-", file, delta],
                          check=True, capture_output=True).stdout.decode()


def manifest(name):
    if name not in ("codex-deepseek","grok"):
        raise ValueError(name)
    return json.loads(patched(f"plugins/{name}/provider.json", f"next/plugins/{name}/provider.patch"))


def verify(name, signed):
    expected = manifest(name)["runtime"]
    actual = signed["runtime"]
    if name == "grok" and actual["environment"] != expected["environment"]:
        raise ValueError("provider requires a new signed build")
    if signed["id"] != name or any(actual[key] != expected[key] for key in ("arguments", "behavior")):
        raise ValueError("provider requires a new signed build")


if __name__ == "__main__":
    print(json.dumps(manifest(sys.argv[1]), ensure_ascii=False, indent=2))
