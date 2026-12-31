"""Measure an isolated copy. Run from next in the development shell."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time


def timed(name, phase, command):
    start = time.monotonic()
    load = os.getloadavg()[0]
    with tempfile.TemporaryFile(mode="w+") as output:
        process = subprocess.Popen(command, stdout=output, stderr=subprocess.STDOUT)
        _, status, usage = os.wait4(process.pid, 0)
        process.returncode = os.waitstatus_to_exitcode(status)
        elapsed = time.monotonic() - start
        output.seek(0)
        log = output.read()
        if process.returncode:
            raise SystemExit(log)
    rebuilt = re.findall(r"^\s*(?:Checking|Compiling) (\S+) .*?\(" + re.escape(os.getcwd()) + "/", log, re.M)
    print(json.dumps(dict(name=name, phase=phase, seconds=round(elapsed, 3),
                          peak_kib=usage.ru_maxrss, load=load, rebuilt=sorted(set(rebuilt)))), flush=True)


def rust(cold_crates):
    data = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--no-deps", "--format-version=1"]))
    paths = {}
    for package in data["packages"]:
        targets = [t for t in package["targets"] if t["kind"][0] in ("lib", "bin")]
        target = min(targets, key=lambda t: t["kind"][0] != "lib")
        paths[package["name"]] = Path(target["src_path"])
    if cold_crates:
        for name, path in sorted(paths.items()):
            with path.open("a") as file:
                file.write("\n#[test] fn cold_edit() { assert_eq!(1 + 1, 2); }\n")
            with tempfile.TemporaryDirectory(dir="target") as empty:
                for phase in ("check", "build", "test"):
                    args = ["cargo", phase, "--locked", "-p", name, "--target-dir", empty]
                    if phase == "test":
                        args += ["--", "--test-threads=4"]
                    timed(name + "-cold", phase, args)
    for name in ["cold", "warm", *sorted(paths)]:
        if name in paths:
            with paths[name].open("a") as file:
                file.write("\n#[test] fn measured_edit() { assert_eq!(1 + 1, 2); }\n")
        for phase in ("check", "build", "test"):
            args = ["cargo", phase, "--workspace", "--locked"]
            if phase == "test":
                args = ["cargo", "nextest", "run", "--workspace", "--locked", "--test-threads=4"]
                if name in paths:
                    args.extend(["-E", f"package(={name})"])
            timed(name, phase, args)


def pages(web):
    wasm = subprocess.check_output(["bash", "crates/session-core/build-wasm.sh"], text=True).splitlines()[-1]
    for name, path, project, build, tests in [
        ("actor", "packs/session/index.ts", "packs/session", ["bash", "packs/session/stage.sh", wasm], "./packs/session"),
        ("manifest", "packs/session/manifest.json", "packs/session", ["bash", "packs/session/stage.sh", wasm], "./packs/session"),
        ("adapter", "gui/install.ts", "gui", ["bash", "install/adapter.sh", "gui"], "./gui"),
        ("page", "web/app.ts", ".", ["bun", "web/build.ts"], "./web"),
    ]:
        for mode in ("first", "warm", "edit"):
            if mode == "edit":
                with open(path, "a") as file:
                    file.write("\n " if name == "manifest" else "\n// measured edit\n")
            tag = name + "-" + mode
            dest = [] if name == "page" else [f"target/{tag}.js"]
            timed(tag, "check", ["node_modules/.bin/tsc", "-p", project])
            timed(tag, "build", build + dest)
            timed(tag, "test", ["bun", "test", tests])
    if web:
        guard = Path("target/guard.js")
        guard.write_bytes(Path("gui/push-worker.js").read_bytes() + Path("gui/off-worker.js").read_bytes())
        generation = int(re.search(r'const VERSION = "cowboy-v(\d+)"', (web / "sw.js").read_text())[1])
        for i, mode in enumerate(("first", "warm", "edit"), 1):
            if mode == "edit":
                with guard.open("a") as file:
                    file.write("\n// measured worker edit\n")
            tag = "assembled-" + mode
            dest = "target/" + tag
            timed(tag, "build", ["python3", "install/assemble.py", web, "target/adapter-edit.js",
                                 dest, str(generation + i), guard])
            timed(tag, "check", ["python3", "install/check-pages.py", dest])


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--web", type=Path, help="prebuilt shell for installer measurements")
    parser.add_argument("--cold-crates", action="store_true", help="also build each crate in an empty target")
    options = parser.parse_args()
    shell = options.web.resolve() if options.web else None
    # A shared intermediate directory would survive the disposable target.
    os.environ.pop("CARGO_BUILD_BUILD_DIR", None)
    os.environ.pop("CARGO_TARGET_DIR", None)
    Path("target").mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir="target") as tmp:
        root = Path.cwd()
        try:
            work = Path(tmp).resolve() / "workspace"
            shutil.copytree(root, work, ignore=shutil.ignore_patterns("target", "node_modules", ".git"))
            os.chdir(work)
            subprocess.run(["tools/setup"], check=True)
            pages(shell)
            rust(options.cold_crates)
        finally:
            os.chdir(root)
