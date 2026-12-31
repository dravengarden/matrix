"""Standalone diagnostic for the builder. Releases never read this status."""

import json
import re
from selection import git


def require_green(directory, head):
    state, key, commit = (directory / "latest").read_text().split()
    if state != "green" or not re.fullmatch(r"[0-9]{8}T[0-9]{6}Z", key):
        raise RuntimeError("nightly round incomplete or red")
    receipt = json.loads((directory / key / "result.json").read_text())
    if (
        receipt["head"] != commit
        or receipt["passed"] is not True
        or receipt["tier"] != "e"
        or not re.fullmatch(r"[0-9a-f]{40}", commit)
    ):
        raise RuntimeError("invalid nightly receipt")
    git("merge-base", "--is-ancestor", commit, head)
    return key
