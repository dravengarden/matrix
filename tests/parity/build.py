"""Build both production pages in isolation and replay against them."""
import os
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

from inventory import OLD_MATRIX


def run(*args, cwd=None):
    subprocess.run(args, cwd=cwd, check=True)


def build(base, output, gate):
    if output.exists():
        sys.exit("Choose a fresh directory so previous pictures cannot enter this comparison")
    old = subprocess.check_output(["git", "rev-parse", "--verify", base + "^{commit}"], text=True).strip()
    if gate:
        run("just", "parity-sources")
    parent = subprocess.check_output(["bash", "tools/gate-tmpdir.sh"], text=True).strip()
    with TemporaryDirectory(dir=parent) as temp:
        root = Path(temp)
        with (root / "src.tar").open("wb") as archive:
            subprocess.run(["git", "archive", old], stdout=archive, check=True)
        run("tar", "xf", "src.tar", cwd=root)
        run("bun", "install", "--frozen-lockfile", cwd=root)
        run("just", "install")
        for repo in (root, Path.cwd()):
            run("node_modules/.bin/vite", "build", "--logLevel", "error", cwd=repo / "web")
        gui = Path("next/gui")
        install = Path("next/install")
        worker = root / "worker.js"
        worker.write_bytes(b"".join((gui / name).read_bytes() for name in ("push-worker.js", "off-worker.js")))
        adapter = root / "adapter.js"
        run("bash", install / "adapter.sh", gui, adapter)
        page = root / "candidate"
        run(sys.executable, install / "assemble.py", "web/dist", adapter, page, "99999999999", worker)
        run(sys.executable, install / "check-pages.py", page)
        print("Original Web", old, flush=True)
        output.mkdir(parents=True)
        revision = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
        (output / "commits.txt").write_text(f"original {old}\ncandidate {revision}\n")
        flags = ["--gate"] if gate else []
        run("bash", "tests/parity/check.sh", root / "web/dist", page, output, *flags)


if __name__ == "__main__":
    if (len(sys.argv) != 2 and sys.argv[2:] != ["--gate"]) or ("FILTER" in os.environ and len(sys.argv) == 3):
        sys.exit("usage: python3 tests/parity/build.py OUTPUT_DIRECTORY [--gate]")
    build(OLD_MATRIX, Path(sys.argv[1]).resolve(), len(sys.argv) == 3)
