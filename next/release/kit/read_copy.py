"""Prove the uploader's own inventory, decompressor and service reader on a disposable copy."""
import os
from pathlib import Path
import re
import runpy
import sys


def check(wrapper, copies):
    text = wrapper.read_text()
    python, source = re.findall(r'^exec (/nix/store/[\w.-]+/bin/python3) -I (/nix/store/[\w.-]+-upload\.py) "\$@"$', text, re.M)[0]
    path, = re.findall(r"^export PATH=(/nix/store/[^\n]+)$", text, re.M)
    if not os.path.samefile(sys.executable, python):
        os.execv(python, [python, "-IB", __file__, str(wrapper), str(copies)])
    os.environ["PATH"] = path
    reader = runpy.run_path(source)
    reader["inventory"].__globals__["BACKUPS"] = copies
    rows, _ = reader["inventory"]()
    if not rows or {r[1] for r in rows} != set(copies.glob("*.sqlite")):
        raise ValueError("pinned uploader did not identify the new copy")
    for _, path, _ in rows:
        reader["import_copy"](path)
    print("pinned uploader read the new service copy")


if __name__ == "__main__":
    check(*map(Path, sys.argv[1:]))
