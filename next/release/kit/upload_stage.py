"""Pack at the builder, stage from a root-owned directory, then select under the kit lock."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import release
import upload_switch as upload


def pack(output, directory, present):
    paths = subprocess.check_output(["nix-store", "-qR", output], text=True).splitlines()
    manifest = {"output": str(output), "paths": {p: release.tree_digest(Path(p)) for p in paths}}
    directory.mkdir(mode=0o700)
    have = set(present.read_text().split())
    missing = [Path(p).name for p in paths if Path(p).name not in have]
    with release.tarfile.open(directory / "upload.tar.gz", "w:gz") as archive:
        for name in missing:
            archive.inodes.clear()
            archive.add(release.STORE / name, arcname=name, filter=release.normal)
    manifest["archive"] = release.sha256(directory / "upload.tar.gz")
    raw = json.dumps(manifest, sort_keys=True).encode()
    (directory / "upload.json").write_bytes(raw)
    print(hashlib.sha256(raw).hexdigest())


def stage(directory, expected):
    raw = (directory / "upload.json").read_bytes()
    upload.require(hashlib.sha256(raw).hexdigest() == expected, "wrong upload inventory")
    manifest = json.loads(raw)
    paths, output = manifest["paths"], Path(manifest["output"])
    upload.require(str(output) in paths and all(release.STORE_PATH.fullmatch(p) for p in paths),
                   "invalid closure")
    upload.require(release.sha256(directory / "upload.tar.gz") == manifest["archive"], "wrong archive")
    root = release.GCROOTS / ("ovh-matrix-upload-" + output.name[:32])
    root.mkdir(exist_ok=True)
    release.write(root / "closure-manifest.json", json.dumps({"paths": sorted(paths)}).encode())
    with tempfile.TemporaryDirectory(dir=release.STORE, prefix=".matrix-next-upload-") as tmp:
        missing = {p for p in paths if not os.path.lexists(p)}
        with release.opened(directory / "upload.tar.gz", release.MAX_BYTES) as archive:
            def top(member):
                return str(release.STORE / member.name.split("/")[0])
            items = release.members(archive, lambda member: top(member) in paths, release.MAX_MEMBERS)
            release.extract(archive, [m for m in items if top(m) in missing], Path(tmp))
        for name, wanted in paths.items():
            src = Path(tmp) / Path(name).name if name in missing else Path(name)
            upload.require(release.tree_digest(src) == wanted, f"missing or different path: {name}")
        os.sync()
        for name in sorted(paths):
            if name in missing:
                (Path(tmp) / Path(name).name).rename(name)
            release.link(name, root / Path(name).name)
        os.sync()
    print(output)


def require_pin(output):
    root = release.GCROOTS / ("ovh-matrix-upload-" + output.name[:32])
    upload.require((root / output.name).readlink() == output, "uploader not staged")


if __name__ == "__main__":
    action, *args = sys.argv[1:]
    if action == "pack":
        pack(*map(Path, args))
    elif action == "stage":
        stage(Path(args[0]), args[1])
    elif action == "bootstrap":
        output, = map(Path, args)
        require_pin(output)
        upload.require(not os.path.lexists(upload.ACTIVE) and
                       (output / "upload").resolve(strict=True) == Path("/opt/matrix-next/current/service/share/matrix-next/upload").resolve(strict=True),
                       "not the installed launcher")
        upload.select(output)
    elif action in ("forward", "back"):
        old, new = map(Path, args)
        require_pin(old)
        require_pin(new)
        print(upload.switch(old, new, returning=action == "back"))
    else:
        sys.exit("expected pack, stage, bootstrap, forward or back")
