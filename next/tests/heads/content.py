"""A reviewed manifest in a package whose programs are all fakes."""
from importlib.util import module_from_spec, spec_from_file_location
import json
from pathlib import Path
import sys

here = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
spec = spec_from_file_location("signed", here.parent / "claude/whole/content.py")
signed = module_from_spec(spec)
spec.loader.exec_module(signed)


def write(target):
    target.mkdir()
    for name in ("plugin.json", "provider.json", "host.json"):
        data = json.loads((here.parents[2] / "plugins" / sys.argv[3] / name).read_text())
        # Its programs are not part of this source, and it asks no provider.
        data.pop("usage", None)
        (target / name).write_text(json.dumps(data))


signed.build(Path(sys.argv[1]).resolve(), sys.argv[2], sys.argv[3], write, here / "fake.py")
