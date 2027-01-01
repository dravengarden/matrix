#!/usr/bin/env python3
"""Checks on a bare Mac: no secret, no private host.

    gate.py --suite probe|web|actors --out DIR --cache DIR [--budget-s N]

`web` checks the Desktop UI in a browser, without Nix.
Installs pinned, hash-checked Bun, Node and Chrome for Testing under the cache, installs the
locked npm packages, and runs the checks in a headless Chrome that listens on 127.0.0.1 only.
Writes `gate.json` with exact counts and `screenshots/*.png`. Exit 0 is green, 1 is a failure,
2 means the time ran out: call it again and it continues from the cache.

`actors` runs the command of actors/README.md on one actor: in a new checkout, again without a
change, and after a change to its rules. It installs a pinned Nix machine-wide with sudo, so it is
for a disposable Mac. `actors-first.json` must equal the receipt of the same commit on Linux.
"""
import argparse
import contextlib
import getpass
import hashlib
import json
import os
import platform
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TOOLS = {
    "bun": (
        "https://github.com/oven-sh/bun/releases/download/bun-v1.5.0/bun-darwin-aarch64.zip",
        "f194c2c97c18cf3b1e55b5be86bcc6f31d8fb614e196da266986df44027e6e67",
        "bun-darwin-aarch64/bun",
    ),
    "node": (
        "https://nodejs.org/dist/v24.24.0/node-v24.24.0-darwin-arm64.tar.gz",
        "a729e07b7a04780eaf657544ab0a6d6c25a64a06f835cbc4caf50d9fe4126e14",
        "node-v24.24.0-darwin-arm64/bin/node",
    ),
    "chrome": (
        "https://storage.googleapis.com/chrome-for-testing-public/159.0.8154.112/mac-arm64/chrome-mac-arm64.zip",
        "5e17989f49537c43cc79c976d395f59fdae24d3e5c819922fd7ead662d9ad743",
        "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
    ),
    "nix": (
        "https://releases.nixos.org/nix/nix-2.34.8/nix-2.34.8-aarch64-darwin.tar.xz",
        "ae3b2b1a74b956110d14dd813bee80ea46626a51ddce28d142e0805379a34acf",
        "nix-2.34.8-aarch64-darwin/install",
    ),
}
NIX = Path("/nix/var/nix/profiles/default/bin/nix")
ACTOR = "actors/pack-example"
# The same rule written differently: another bundle with the same answers.
EDIT = ("(state?.count ?? 0) + 1", "1 + (state?.count ?? 0)")
ACTOR_RUNS = ("first", "again", "edited")
# Each check gets the DevTools endpoint and an absolute directory for its screenshots.
CHECKS = {"switcher": "tools/cdp-switcher-acceptance.ts", "palette": "tools/cdp-palette-acceptance.ts"}
CHROME = ()
# tools/mac-fonts-check sends a built page and this one check instead of the checkout. It compares
# system fonts, which Chrome asks for in the size of the real screen.
FONTS_PAGE = ROOT / "web/mac-fonts-page"
if FONTS_PAGE.is_dir():
    CHECKS, CHROME = {"fonts": "tools/mac-fonts-acceptance.ts"}, ("--force-device-scale-factor=2",)


class OutOfTime(Exception):
    pass


class Gate:
    def __init__(self, args):
        self.out, self.cache = Path(args.out).resolve(), Path(args.cache).resolve()
        self.deadline = time.monotonic() + args.budget_s
        self.step, self.notes = "preflight", []

    def left(self):
        left = self.deadline - time.monotonic()
        if left < 5:
            raise OutOfTime
        return left

    def run(self, argv, env, log=None):
        try:
            done = subprocess.run(
                argv, cwd=ROOT, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT, timeout=self.left(), check=False,
            )
        except subprocess.TimeoutExpired as err:
            raise OutOfTime from err
        text = done.stdout.decode("utf-8", "replace")
        print(text, flush=True)
        if log:
            (self.out / log).write_text(text, encoding="utf-8")
        return done.returncode, text

    def tool(self, name):
        url, sha256, member = TOOLS[name]
        home = self.cache / f"{name}-{sha256[:12]}"
        if not (home / member).exists():
            self.step = f"install-{name}"
            self.cache.mkdir(parents=True, exist_ok=True)
            with tempfile.TemporaryDirectory(dir=self.cache) as scratch:
                archive, tree = Path(scratch) / url.rsplit("/", 1)[1], Path(scratch) / "tree"
                digest = hashlib.sha256()
                with urllib.request.urlopen(url, timeout=60) as source, open(archive, "wb") as sink:
                    while block := source.read(1 << 20):
                        self.left()
                        digest.update(block)
                        sink.write(block)
                if digest.hexdigest() != sha256:
                    raise RuntimeError(f"{name} has sha256 {digest.hexdigest()}")
                tree.mkdir()
                # `ditto` and `tar` keep the modes, links and signature of an app bundle.
                unpack = ["ditto", "-xk", archive, tree] if archive.suffix == ".zip" else ["tar", "-xzf", archive, "-C", tree]
                subprocess.run(unpack, check=True, timeout=self.left())
                shutil.rmtree(home, ignore_errors=True)
                tree.rename(home)
        return home / member

    def environment(self):
        paths = [str(self.tool(name).parent) for name in ("bun", "node")]
        return {
            "HOME": os.environ["HOME"],
            "TMPDIR": tempfile.gettempdir(),
            "PATH": ":".join([*paths, "/usr/bin", "/bin", "/usr/sbin", "/sbin"]),
            "BUN_INSTALL_CACHE_DIR": str(self.cache / "bun-packages"),
        }

    @contextlib.contextmanager
    def chrome(self):
        binary = self.tool("chrome")
        self.step = "chrome"
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as profile:
            with open(self.out / "chrome.log", "wb") as log:
                child = subprocess.Popen(
                    [
                        binary, "--headless=new", "--remote-debugging-port=0", f"--user-data-dir={profile}",
                        "--no-first-run", "--no-default-browser-check", "--use-mock-keychain",
                        "--disable-background-networking", "--disable-component-update", *CHROME, "about:blank",
                    ],
                    stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True,
                )
            try:
                port = Path(profile) / "DevToolsActivePort"
                started = time.monotonic()
                while not (port.exists() and port.read_text().strip()):
                    if child.poll() is not None or time.monotonic() - started > 60:
                        raise RuntimeError("Chrome did not start")
                    time.sleep(0.2)
                yield f"http://127.0.0.1:{port.read_text().split()[0]}"
            finally:
                with contextlib.suppress(ProcessLookupError, PermissionError):
                    os.killpg(child.pid, signal.SIGKILL)
                child.wait()

    def web(self, report):
        env = self.environment()
        self.step = "packages"
        begun = time.monotonic()
        if not FONTS_PAGE.is_dir():
            code, _ = self.run(["bun", "install", "--frozen-lockfile", "--ignore-scripts"], env, "packages.log")
            if code:
                raise RuntimeError("bun install failed")
        report["build_ms"] = int((time.monotonic() - begun) * 1000)
        shots = self.out / "screenshots"
        shots.mkdir(exist_ok=True)
        begun = time.monotonic()
        with self.chrome() as endpoint:
            for name, script in CHECKS.items():
                self.step = name
                code, text = self.run(["bun", script, endpoint, str(shots)], env, f"{name}.log")
                report["tests_failed" if code else "tests_passed"] += 1
                report["tests_skipped"] -= 1
                if code:
                    self.notes.append(f"{name}: {text[-1200:]}")
        report["test_ms"] = int((time.monotonic() - begun) * 1000)

    def timed(self, step, argv, env):
        self.step = step
        begun = time.monotonic()
        code, text = self.run(argv, env, f"{step}.log")
        spent = time.monotonic() - begun
        self.notes.append(f"{step} {spent:.1f} s")
        if code:
            raise RuntimeError(text[-1200:])
        return int(spent * 1000)

    def daemon(self, env):
        self.step = "nix-daemon"
        begun = time.monotonic()
        while self.run([str(NIX), "store", "info"], env)[0]:
            if time.monotonic() - begun > 60:
                for command in (["launchctl", "print", "system/org.nixos.nix-daemon"], ["tail", "/var/log/nix-daemon.log"]):
                    self.notes.append(self.run(["sudo", *command], env)[1][-800:])
                raise RuntimeError("the Nix daemon does not answer")
            time.sleep(1)

    def actors(self, report):
        env = {
            "HOME": os.environ["HOME"],
            "USER": getpass.getuser(),
            "TMPDIR": tempfile.gettempdir(),
            "PATH": f"{NIX.parent}:/usr/bin:/bin:/usr/sbin:/sbin",
            "NIX_CONFIG": "experimental-features = nix-command flakes",
            "NIX_REMOTE": "daemon",
        }
        if not NIX.exists():
            install = [str(self.tool("nix")), "--daemon", "--yes", "--no-channel-add", "--no-modify-profile"]
            # The sandbox has umask 077, but the build users must read the store that the installer copies.
            subprocess.run(["chmod", "-R", "a+rX", str(Path(install[0]).parent)], check=True)
            # The installer starts over after a failure, except for the shell profiles it had changed.
            for saved in Path("/etc").glob("*.backup-before-nix"):
                subprocess.run(["sudo", "mv", str(saved), str(saved.with_suffix(""))], check=True)
            mask = os.umask(0o022)
            try:
                self.timed("install-nix", install, env)
            finally:
                os.umask(mask)
        self.daemon(env)
        shell = [str(NIX), "develop", "./actors", "-c"]
        report["build_ms"] = self.timed("shell", [*shell, "true"], env)
        shutil.rmtree(ROOT / "actors/node_modules", ignore_errors=True)
        # The sandbox receives no symlinks, and the typed linter needs these.
        for folder in ("contract", "contracts", "tools"):
            link = ROOT / folder / "tsconfig.json"
            if not link.exists():
                link.symlink_to("../actors/tsconfig.json")
        rules, receipts = ROOT / ACTOR / "rules.ts", {}
        source = rules.read_text(encoding="utf-8")
        if source.count(EDIT[0]) != 1:
            raise RuntimeError(f"{ACTOR} has other rules now")
        report["test_ms"] = 0
        try:
            for name in ACTOR_RUNS:
                if name == "edited":
                    rules.write_text(source.replace(*EDIT), encoding="utf-8")
                receipt = self.out / f"actors-{name}.json"
                command = [*shell, "bash", "-c", 'bash actors/dev.sh "$1" > "$2"', "_", ACTOR, str(receipt)]
                report["test_ms"] += self.timed(f"actors-{name}", command, env)
                receipts[name] = json.loads(receipt.read_text(encoding="utf-8"))
                first = receipts["first"]
                same = receipts[name]["replies"] == first["replies"]
                if not same or (receipts[name]["artifact"] == first["artifact"]) != (name != "edited"):
                    raise RuntimeError(f"unexpected receipt: {receipts[name]}")
                report["tests_passed"] += 1
                report["tests_skipped"] -= 1
        finally:
            rules.write_text(source, encoding="utf-8")


def main(args):
    gate = Gate(args)
    gate.out.mkdir(parents=True, exist_ok=True)
    planned = {"web": CHECKS, "actors": ACTOR_RUNS}
    report = {"tests_passed": 0, "tests_failed": 0, "tests_skipped": len(planned.get(args.suite, ()))}
    code = 1
    try:
        if (platform.system(), platform.machine()) != ("Darwin", "arm64"):
            raise RuntimeError("this gate needs an Apple silicon Mac")
        if args.suite in planned:
            getattr(gate, args.suite)(report)
            gate.step = args.suite
        else:
            gate.step = "probe"
            gate.notes.append(f"macOS {platform.mac_ver()[0]}")
        code = 1 if report["tests_failed"] else 0
    except OutOfTime:
        code = 1 if report["tests_failed"] else 2
        gate.notes.append(f"out of time in {gate.step}")
    except Exception as err:  # noqa: BLE001 - the report must be written for any defect
        gate.notes.append(f"{gate.step}: {type(err).__name__}: {err}")
    report.update(ok=code == 0, complete=code != 2, step=gate.step, notes=gate.notes)
    (gate.out / "gate.json").write_text(json.dumps(report), encoding="utf-8")
    print(json.dumps(report))
    return code


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--suite", choices=("probe", "web", "actors"), required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--cache", required=True)
    ap.add_argument("--budget-s", type=int, default=720)
    sys.exit(main(ap.parse_args()))
