"""BD preview. The normal gate does not invoke this module."""
import difflib
import json
import os
from pathlib import Path
import subprocess
import sys
import time

LIMITS = {"gate": 30, "one-line": 5}
# The pinned development shell's nixpkgs revision, kept local to this workspace.
API_TOOL = "github:NixOS/nixpkgs/23bf3288d87fd6d46b0f2ef6e7050b770839f5d6#cargo-public-api.outPath"


def output(*args, cwd=None):
    return subprocess.check_output(args, cwd=cwd, text=True)


def check_time(label, seconds):
    if seconds > LIMITS[label]:
        sys.exit(f"{label} took {seconds:.4f}s, limit {LIMITS[label]}s")


def compare(root, actual):
    path = root / "interfaces.txt"
    if not path.is_file():
        sys.exit("missing interfaces.txt")
    stored = path.read_text()
    if actual != stored:
        diff = difflib.unified_diff(stored.splitlines(), actual.splitlines(),
                                    "interfaces.txt", "current", n=1, lineterm="")
        print("\n".join(diff), file=sys.stderr)
        sys.exit("interface drift: review the diff before updating the list")
    if output("git", "status", "--porcelain", "--", path.name, cwd=root):
        sys.exit("uncommitted interface list")
    if output("git", "rev-parse", "--is-shallow-repository", cwd=root).strip() != "false":
        sys.exit("interface check requires full Git history")
    history = output("git", "log", "--first-parent",
                     "--format=%H%x09%(trailers:key=Interface-Reason,valueonly,separator=%x20)",
                     "--", path.name, cwd=root)
    if not history.strip():
        sys.exit("missing interface history")
    for line in history.splitlines():
        commit, _, reason = line.partition("\t")
        if not reason.strip():
            sys.exit(f"{commit}: changing interfaces.txt requires an Interface-Reason trailer")


def snapshot():
    tool = Path(output("nix", "eval", "--offline", "--raw", API_TOOL)) / "bin/cargo-public-api"
    metadata = json.loads(output("cargo", "metadata", "--locked", "--no-deps", "--format-version=1"))
    libs = sorted(t["name"] for p in metadata["packages"] for t in p["targets"]
                  if "lib" in t["kind"] or "proc-macro" in t["kind"])
    if not libs or len(libs) != len(set(libs)):
        sys.exit("missing or duplicate library names")
    subprocess.run(["cargo", "doc", "--locked", "--workspace", "--lib", "--all-features",
                    "--no-deps", "-Z", "unstable-options", "--output-format", "json"],
                   env={**os.environ, "RUSTDOCFLAGS": "--document-hidden-items"}, check=True)
    parts = []
    for name in libs:
        doc = Path(metadata["target_directory"]) / "doc" / (name + ".json")
        api = output(tool, "public-api", "--color", "never", "--omit", "blanket-impls",
                     "--rustdoc-json", doc)
        if not api.strip():
            sys.exit(f"empty interface for {name}")
        parts.append(f"# {name}\n{api}")
    # Parse source, including bounds that are invisible in Rust type aliases.
    paths = []
    for root, dirs, files in os.walk("."):
        dirs[:] = [d for d in dirs if d not in {"node_modules", "target", ".git"}]
        if "contract.tsp" in files:
            paths.append(str(Path(root) / "contract.tsp"))
    paths.sort()
    if "contract/contract.tsp" not in paths:
        sys.exit("missing actor contract")
    parts.append(output("bun", "-e", """
import { lower } from "./contract/lower.ts";
for (const path of process.argv.slice(1)) {
  const d = lower(await Bun.file(path).text());
  console.log("#", path, d.namespace, d.version);
  for (const [name, shape] of Object.entries(d.types)) console.log(name, JSON.stringify(shape));
}
""", *paths))
    return "".join(parts)


if __name__ == "__main__":
    action = sys.argv[1]
    if action == "record":
        Path("interfaces.txt").write_text(snapshot())
    elif action == "check":
        compare(Path.cwd(), snapshot())
    elif action == "preview":
        start = time.monotonic()
        subprocess.run(["just", "gate"], check=True)
        compare(Path.cwd(), snapshot())
        elapsed = time.monotonic() - start
        print(f"gate including interfaces: {elapsed:.3f}s", flush=True)
        check_time("gate", elapsed)
    else:
        sys.exit("expected record, check or preview")
