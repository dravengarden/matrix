"""Bind the infrastructure builder to an exact, independently supplied release.

Run with python3 -I. The checkout and public trust directory are trusted inputs,
never paths selected by an archive. No extraction or host operations here.
"""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile


def check(label, manifest, package, tree):
    omit = ("id", "archive_sha256") if manifest["schema"] == 1 else ("id",)
    content = {k: v for k, v in manifest.items() if k not in omit}
    actual = hashlib.sha256(json.dumps(content, sort_keys=True).encode()).hexdigest()
    if (manifest["schema"] not in (1, 2) or manifest["id"] != label or actual[:12] != label
            or manifest["service"] != package or manifest["paths"][package] != tree):
        raise ValueError("release ID, installer or tree does not match")


def verify(gate, archive, papers, keys, expected):
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    if digest != expected:
        raise ValueError("unexpected watchdog digest")
    with tempfile.TemporaryDirectory() as work:
        gate.HOLD = Path(work)
        gate.KEYS = keys.resolve(strict=True)
        gate.accepted(digest, json.loads(papers.read_bytes()))
    print("verified both signatures", digest)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("gate", type=Path, help="trusted release tool directory")
    actions = parser.add_subparsers(dest="action", required=True)
    build = actions.add_parser("build")
    build.add_argument("release")
    build.add_argument("manifest", type=Path)
    build.add_argument("recipe", type=Path)
    build.add_argument("output", type=Path)
    signed = actions.add_parser("verify")
    for name in ("archive", "papers", "keys"):
        signed.add_argument(name, type=Path)
    signed.add_argument("digest")
    args = parser.parse_args()
    tools = args.gate.resolve(strict=True)
    sys.path.insert(0, str(tools))
    import gate

    if args.action == "verify":
        verify(gate, args.archive, args.papers, args.keys, args.digest)
        return

    recipe = json.loads(args.recipe.read_bytes())
    manifest = json.loads(args.manifest.read_bytes())
    service = Path(recipe["service"])
    check(args.release, manifest, str(service), gate.watch_image.tree(service))
    units = (service / "share/matrix-next/machine").resolve(strict=True)
    command = ["bash", tools / "watch-bundle.sh", recipe["template"], args.output.resolve(),
               "--release", args.release, "--units", units, "--places", str(recipe["places"]),
               "--worker", recipe["worker"], "--generation", recipe["generation"]]
    for role, unit_dir in (("service", service), ("machine", units)):
        path = Path(recipe[role])
        info = gate.watch_image.describe(recipe[role + "_profile"], path, unit_dir, [])
        if role == "machine" and info["package_sha256"] != recipe["machine_sha256"]:
            raise ValueError("wrong resident package")
        command.extend(["--" + role, path, info["package_sha256"], info["digest"], info["fragment"]])
    subprocess.run(command, check=True, cwd=tools.parents[3])


if __name__ == "__main__":
    main()
