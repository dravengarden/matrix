"""Read-only accepted references. Capturing a page never promotes it."""

from hashlib import sha256
import json
from pathlib import Path
import re

HERE = Path(__file__).parent
INDEX = HERE / "picture-baseline.json"
ACCEPTANCES = HERE / "picture-acceptances.json"
BASE = "0b670d77b66d39459be19946c1ada50d191bc437"
PIN = "894f2920b64fa22e409440e245b0eefd2ecd36916532ab77d6935f6fe1ed258d"


def references():
    raw = INDEX.read_bytes()
    data = json.loads(raw)
    if data["revision"] != BASE or sha256(raw).hexdigest() != PIN:
        raise ValueError("release 16 picture manifest changed")
    return data["pairs"]


def accepted(pairs, changes):
    result = {key: row["new"] for key, row in pairs.items()}
    for row in changes:
        key = row["screen"]
        if (
            key not in result
            or row["previous"] != result[key]
            or not re.fullmatch("[a-f0-9]{64}", row["sha256"])
            or not re.fullmatch("[a-f0-9]{40}", row["revision"])
            or row.get("accepted") is not True
            or not row.get("decision", "").strip()
        ):
            raise ValueError("missing or stale acceptance for " + key)
        result[key] = row["sha256"]
    return result


def stage(screens, source, out):
    pairs = references()
    changes = json.loads(ACCEPTANCES.read_text())
    current = accepted(pairs, changes)
    out.mkdir()
    receipts = {}
    for key in sorted(screens):
        for side, digest in pairs[key].items():
            data = (source / f"{key}-{side}.png").read_bytes()
            if sha256(data).hexdigest() != digest:
                raise ValueError("wrong baseline " + key + " " + side)
        digest = current[key]
        origin = (
            source / (key + "-new.png")
            if digest == pairs[key]["new"]
            else source / "accepted" / (digest + ".png")
        )
        data = origin.read_bytes()
        if sha256(data).hexdigest() != digest:
            raise ValueError("unverified accepted image " + key)
        (out / (key + "-old.png")).write_bytes(data)
        receipts[key] = dict(
            sha256=digest, decisions=[r for r in changes if r["screen"] == key]
        )
    (out / "references.json").write_text(
        json.dumps(dict(base=BASE, screens=receipts), indent=2) + "\n"
    )
