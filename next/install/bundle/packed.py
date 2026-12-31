"""Packed forms of the public program files, beside the plain ones."""
import base64
import hashlib
import json
import shutil
import subprocess
from pathlib import Path

from .publish import PACKABLE, PACKED, files

HERE = Path(__file__).parent


def digest(data):
    return base64.b64encode(hashlib.sha256(data).digest()).decode()


def pack(page, earlier=()):
    """Each file is packed once. A page of an earlier release hands its own on:
    the names hold a hash, and both releases were checked to hold the same file."""
    folder = page / PACKED
    folder.mkdir()
    jobs = []
    for file in files(page):
        if file.suffix not in PACKABLE:
            continue
        target = folder / (file.name + ".br")
        kept = next((it / PACKED / target.name for it in earlier if (it / PACKED / target.name).is_file()), None)
        if kept:
            shutil.copyfile(kept, target)
        else:
            jobs.append(f"{file}\t{target}\n")
    if jobs:
        subprocess.run(["node", HERE / "pack.mjs"], input="".join(jobs), text=True, check=True)
    # The service binds what it reads to these, as it does for the plain files.
    (folder / "hashes.json").write_text(json.dumps(
        {file.name: digest(file.read_bytes()) for file in sorted(folder.iterdir())}, separators=(",", ":")))
