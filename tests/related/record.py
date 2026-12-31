"""Run one exact instrumented Rust case offline. Emit only positive coverage edges."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from related import git


def ranges(data, root):
    result = set()
    for unit in data["data"]:
        for file in unit["files"]:
            path = Path(file["filename"]).resolve()
            if not path.is_relative_to(root):
                continue
            segments = file["segments"]
            for entry, following in zip(segments, segments[1:]):
                line, _, count, has_count, _, gap = entry
                if count > 0 and has_count and not gap:
                    last = following[0] - (following[1] == 1)
                    if last >= line:
                        result.add((str(path.relative_to(root)), line, last))
    return sorted(result)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("case")
    parser.add_argument("--ignored", action="store_true")
    parser.add_argument("--object", action="append", default=[])
    args = parser.parse_args()
    root = Path.cwd()
    if git("status", "--porcelain"):
        raise SystemExit("use a clean isolated tree")
    tree = git("rev-parse", "HEAD").strip()
    with tempfile.TemporaryDirectory() as folder:
        cmd = [args.binary.resolve(), "--exact", args.case]
        if args.ignored:
            cmd.append("--ignored")
        result = subprocess.run(
            cmd,
            check=True,
            text=True,
            capture_output=True,
            cwd=root / "next/crates/service",
            env=dict(os.environ, LLVM_PROFILE_FILE=folder + "/%m-%p.profraw"),
        )
        if re.findall(r"^test (\S+) \.\.\. ok$", result.stdout, re.M) != [args.case]:
            raise SystemExit("expected exactly one named pass")
        raw = list(Path(folder).glob("*.profraw"))
        if not raw:
            raise SystemExit("no LLVM profiles")
        profile = folder + "/case.profdata"
        subprocess.run(
            ["llvm-profdata", "merge", "-sparse", *raw, "-o", profile], check=True
        )
        objects = [x for obj in args.object for x in ["-object", obj]]
        data = json.loads(
            subprocess.check_output(
                [
                    "llvm-cov",
                    "export",
                    args.binary,
                    *objects,
                    "-instr-profile=" + profile,
                    "-skip-expansions",
                    "-skip-functions",
                ]
            )
        )
        hits = ranges(data, root)
        if not hits:
            raise SystemExit("unmapped sources")
        for path, first, last in hits:
            print(
                json.dumps(
                    dict(
                        tree=tree,
                        input=path,
                        first=first,
                        last=last,
                        case="native:" + args.case,
                        proof="LLVM positive segment " + args.binary.name,
                    )
                )
            )


if __name__ == "__main__":
    main()
