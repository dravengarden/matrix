"""Packed forms of the public program files, beside the plain ones."""
import base64
import hashlib
import json
import shutil
import subprocess
from pathlib import Path

from .publish import PACKABLE, PACKED, files, unpacked

HERE = Path(__file__).parent


def digest(data):
    return base64.b64encode(hashlib.sha256(data).digest()).decode()


def pack(page, earlier=()):
    """Each file is packed once. A page of an earlier release hands its own on
    if it really holds the file. Any other is packed again."""
    folder = page / PACKED
    folder.mkdir()
    jobs = []
    program = [file for file in files(page) if file.suffix in PACKABLE]
    offered = {file.name: [kept for it in earlier if (kept := it / PACKED / (file.name + ".br")).is_file()]
               for file in program}
    held = unpacked(kept for row in offered.values() for kept in row)
    for file in program:
        target = folder / (file.name + ".br")
        plain = hashlib.sha256(file.read_bytes()).hexdigest()
        kept = next((kept for kept in offered[file.name] if held[kept] == plain), None)
        if kept:
            shutil.copyfile(kept, target)
        else:
            jobs.append(f"{file}\t{target}\n")
    if jobs:
        subprocess.run(["node", HERE / "pack.mjs"], input="".join(jobs), text=True, check=True)
    # The service binds what it reads to these, as it does for the plain files.
    (folder / "hashes.json").write_text(json.dumps(
        {file.name: digest(file.read_bytes()) for file in sorted(folder.iterdir())}, separators=(",", ":")))
