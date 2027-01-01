"""Check a service-only update pack against the exact workspace used to build it."""
import json
from pathlib import Path
import sys
import tarfile

work, pack = map(Path, sys.argv[1:])
manifest = json.loads((pack / "manifest.json").read_bytes())
out = Path(manifest["service"])
archive = pack / "closure.tar.gz"
with tarfile.open(archive) as data:
    names = [f.name for f in data if "share/matrix-next/page/" in f.name]
print(archive.stat().st_size, "bytes,", len(names), "page entries")
assert not names and not (out / "share/matrix-next/page").exists()
assert str(work) not in manifest["paths"], "workspace leaked through a wrapper"
assert all("machine-units" not in path for path in manifest["carried"])
assert (work / "bin/.service-wrapped").read_bytes() == (out / "bin/.service-wrapped").read_bytes()
for marker in ["share/matrix-next/automation-reader", "share/actor-contract/descriptor.json"]:
    assert (work / marker).read_bytes() == ((out / "bin").resolve().parent / marker).read_bytes()
assert (out / "share/matrix-next/session/manifest.json").is_file()
assert (out / "share/matrix-next/upload").is_file()
