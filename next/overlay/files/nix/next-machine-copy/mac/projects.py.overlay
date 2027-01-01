"""Produce a Machine workspace file from two explicit project lists on the Mac."""
import hashlib
import json
from pathlib import Path
import sys


def document(old, registered, home):
    if (old.get("version") != 1 or not isinstance(old.get("workspaces"), list)
            or not isinstance(registered, list)):
        raise ValueError("expected a workspace export and a list of registered paths")
    offered = set()
    for item in old["workspaces"]:
        name, sep, path = item.partition("=")
        if not name.strip() or not sep or not path.startswith("/") or "/" in name:
            raise ValueError("invalid previous workspace")
        offered.add(path)
    entries = []
    home = home.resolve(strict=True)
    for path in sorted(registered):
        if path not in offered or not path.isprintable() or len(path.encode()) > 4096:
            raise ValueError("project absent from previous Machine")
        root = Path(path)
        if (not root.is_absolute() or str(root.resolve(strict=True)) != path
                or not root.is_dir() or root == home or root in home.parents
                or root.parent == Path("/") or root.parent == home.parent):
            raise ValueError("expected a canonical project directory")
        entries.append("root-" + hashlib.sha256(path.encode()).hexdigest()[:24] + "=" + path)
    if len(set(entries)) != len(entries):
        raise ValueError("duplicate project")
    revision = hashlib.sha256(json.dumps(entries).encode()).hexdigest()
    return dict(version=1, revision=revision, workspaces=entries)


if __name__ == "__main__":
    previous, wanted = (json.loads(Path(p).read_bytes()) for p in sys.argv[1:])
    print(json.dumps(document(previous, wanted, Path.home())))
