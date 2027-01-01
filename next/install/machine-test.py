"""Synthetic Machine packaging checks. Never start a resident on the build host."""
import json
import subprocess
import sys
import tempfile
from pathlib import Path

here = Path(__file__).parent
unit = (here / "matrix-next-machine.service").read_text().splitlines()
for line in ("Restart=on-failure", "RestartSec=15s", "StartLimitBurst=6",
             "StartLimitIntervalSec=5min", "WantedBy=default.target", "PrivateTmp=no",
             "RuntimeDirectoryPreserve=no", "RuntimeDirectoryMode=0700"):
    assert line in unit, line

# The code Machine differs only in its name, root and sockets. It has no workers
# and no limits of its own.
limits = ["# The workers run in units of their own and outlive a restart of this one.",
          "MemoryMax=3G", "MemorySwapMax=512M", "TasksMax=1024"]
at = unit.index(limits[0])
assert unit[at:at + len(limits)] == limits
del unit[at:at + len(limits)]
code = (here / "matrix-next-code.service").read_text().splitlines()
assert [a for a, b in zip(unit, code, strict=True) if a != b] == [
    "Description=Separate Machine resident for the new service",
    "WorkingDirectory=%h/.config/matrix-next-machine", "RuntimeDirectory=matrix-next-01",
    "EnvironmentFile=%h/.config/matrix-next-machine/config/resident.env"]

with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    source = root / "service.json"
    output = root / "workspaces.json"

    def generate(config, ok=True):
        source.write_text(json.dumps(config))
        result = subprocess.run([sys.executable, "-I", here / "workspaces.py",
                                 source, "one", output], capture_output=True)
        assert (result.returncode == 0) == ok, result.stderr
        assert b"private-value" not in result.stderr + result.stdout
        assert output.stat().st_mode & 0o777 == 0o600
        return json.loads(output.read_text())

    legacy = {"place": {"machine": "one"}, "cwd": "/legacy"}
    cfg = {"machines": {"one": "private-value", "two": ""}, "account": legacy}
    old = generate(cfg)
    assert old["version"] == 1 and old["revision"]
    assert [s.split("=", 1)[1] for s in old["workspaces"]] == ["/legacy"]
    del cfg["account"]
    cfg["accounts"] = {"a": legacy, "b": legacy, "c": {"place": {"machine": "two"}, "cwd": "/other"}}
    cfg["projects"] = [{"name": "demo", "machine": "one", "source_path": "/source tree"},
                       {"name": "elsewhere", "machine": "two", "source_path": "/foreign"}]
    new = generate(cfg)
    assert new == generate(cfg) and new["revision"] != old["revision"]
    assert sorted(s.split("=", 1)[1] for s in new["workspaces"]) == ["/legacy", "/source tree"]
    assert len({s.split("=", 1)[0] for s in new["workspaces"]}) == 2
    assert "private-value" not in output.read_text()
    cfg["execution"] = {"code": "one", "worker": "two", "workspace": "demo", "source_path": "/far"}
    assert "demo=/far" in generate(cfg)["workspaces"]
    cfg["execution"]["code"] = "two"
    assert generate(cfg) == new
    for path in ("/", "relative", "/source/../other", "/a\nb", "//a"):
        cfg["projects"][0]["source_path"] = path
        assert generate(cfg, False) == new
    assert generate({"machines": {"one": ""}}, False) == new
    assert generate({"machines": {}, "account": legacy}, False) == new

    # Inspect the exec boundary with an inert resident, before any enrollment.
    import os
    import runpy
    from unittest.mock import patch
    launcher = (here / "machine.py").resolve()
    os.chdir(root)
    for directory in ("pins/machine/bin", "state", "worktrees", "config"):
        Path(directory).mkdir(parents=True)
    resident = Path("pins/machine/bin/next-machine-copy").resolve()
    resident.touch(mode=0o700)
    Path("state/machine-id").write_text("one")
    output.rename("config/workspaces.json")
    settings = dict(NEXT_SERVICE_ID="service", NEXT_MACHINE_ID="one", NEXT_URL="fixture",
                    NEXT_GENERATION="test", NEXT_WORKER=str(resident), UNRELATED="excluded")

    launched = []

    def launch(**overrides):
        with patch.dict(os.environ, {**settings, **overrides}, clear=True), \
                patch.object(sys, "argv", [str(launcher), tmp, "fixture", tmp]), \
                patch.object(os, "execve") as execute:
            runpy.run_path(str(launcher))
            _, args, env = execute.call_args.args
            assert "UNRELATED" not in env and "NEXT_WORKER" not in env
            launched.append(args)
            return args[args.index("--max-sessions") + 1], env

    assert launch()[0] == "2"
    places, env = launch(NEXT_MAX_SESSIONS="10", NEXT_TMPDIR=tmp, NEXT_XDG_CACHE_HOME=tmp,
                         NEXT_CARGO_BUILD_JOBS="3")
    assert places == "10" and env["TMPDIR"] == env["XDG_CACHE_HOME"] == tmp
    assert env["CARGO_BUILD_JOBS"] == "3"
    # The Device file decides what it sets, nothing else changes.
    assert "--draining=false" in launched[-1]
    plain = launched[-1]
    device = Path("state/config/matrix-device.toml")
    device.parent.mkdir()
    legacy_name = device.with_name("cowboy-device.toml")
    both = ["--max-sessions", "10", "--draining=false"]
    for file, text, passed in (
            (device, "schema = 1\n", both), (device, "not toml", both), (device, "capacity = 1", both),
            (device, "schema = 1\ncapacity.max_sessions = 5\n", both[2:]),
            (device, "schema = 1\n[capacity]\ndraining = true\n", both[:2]),
            (legacy_name, "schema = 1\n[capacity]\nmax_sessions = 5\ndraining = true\n", [])):
        file.write_text(text)
        try:
            launch(NEXT_MAX_SESSIONS="10", NEXT_TMPDIR=tmp)
        except ValueError:  # no --max-sessions to look at
            pass
        assert sorted(launched[-1]) == sorted([a for a in plain if a not in both] + passed), text
        file.unlink()
    device.parent.rmdir()
    # Without the file search program the resident starts as before.
    assert not any("code-adapter" in arg for args in launched for arg in args)
    link = Path("state/bootstrap/cowboy-code-adapter")
    assert not link.parent.exists()
    for _ in range(2):
        launch(NEXT_FILES=str(resident))
        assert f"--code-adapter-socket={tmp}/matrix-next-01/files.sock" in launched[-1]
        assert link.readlink() == resident
    # Another unit on the same host has sockets of its own.
    launch(RUNTIME_DIRECTORY=tmp + "/matrix-next-code")
    assert f"--socket={tmp}/matrix-next-code/broker.sock" in launched[-1]
    assert not any("--execution-config" in arg for args in launched for arg in args)
    stored = next(p for p in Path("/nix/store").iterdir() if p.is_file() and not p.is_symlink())
    launch(NEXT_EXECUTION=str(stored))
    assert launched[-1].count(f"--execution-config={stored}") == 1
    for wrong in ("", str(resident), str(stored) + "-missing"):
        try:
            launch(NEXT_EXECUTION=wrong)
        except SystemExit as error:
            assert error.code == 78
        else:
            raise AssertionError(wrong)
    assert not any("floor" in arg for args in launched for arg in args)
    launch(NEXT_FLOOR="/nix/store/fixture-floor.toml")
    assert "--machine-floor=/nix/store/fixture-floor.toml" in launched[-1]
    for floor in ("", "relative", "/etc/floor.toml", "/nix/store/a/b", "/nix/store/../floor"):
        try:
            launch(NEXT_FLOOR=floor)
        except SystemExit as error:
            assert error.code == 78
        else:
            raise AssertionError(floor)
    # A local forward is passed on only as a port on this host's loopback.
    assert not any("controller-address" in arg for args in launched for arg in args)
    launch(NEXT_ADDRESS="127.0.0.1:18443")
    assert "--controller-address=127.0.0.1:18443" in launched[-1] and "--controller-url=fixture" in launched[-1]
    for address in ("", "18443", "127.0.0.1", "127.0.0.1:443", "192.0.2.1:18443", "localhost:18443", "127.0.0.1:18443\n"):
        try:
            launch(NEXT_ADDRESS=address)
        except SystemExit as error:
            assert error.code == 78
        else:
            raise AssertionError(address)
    # No Machine browser unless it is switched on by name.
    assert all("--no-browser" in args and "--plugin-operation-admission" not in args for args in launched)
    own = Path(tmp).resolve() / "elsewhere"
    own.mkdir()
    (own / "machine-id").write_text("one")
    _, env = launch(NEXT_BROWSER="1", NEXT_STATE=str(own))
    assert "--plugin-operation-admission" in launched[-1]
    assert "--no-browser" not in launched[-1] and env["MATRIX_MACHINE_BROWSER"] == "1"
    assert f"--state-dir={own}" in launched[-1]
    # A Machine that has only the browser knows no worker and no project.
    roots, worker = Path("config/workspaces.json").read_text(), settings.pop("NEXT_WORKER")
    Path("config/workspaces.json").write_text('{"version":1,"revision":"browser","workspaces":[]}')
    launch(NEXT_BROWSER="only", NEXT_STATE=str(own))
    assert any(a.startswith("--worker-command=") and a.endswith("/false") for a in launched[-1]) and "--draining=true" in launched[-1]
    assert "--plugin-operation-admission" in launched[-1]
    refused = [dict(NEXT_BROWSER="only", NEXT_WORKER=worker), dict(NEXT_BROWSER="only", NEXT_MAX_SESSIONS="1"), {}]
    for given in refused:
        try:
            launch(**given)
        except SystemExit as error:
            assert error.code == 78
        else:
            raise AssertionError(given)
    Path("config/workspaces.json").write_text(roots)
    settings["NEXT_WORKER"] = worker
    for invalid in (dict(NEXT_BROWSER="yes"), dict(NEXT_STATE="state"), dict(NEXT_STATE=str(own) + "/none"),
                    dict(NEXT_MAX_SESSIONS="11"), dict(NEXT_TMPDIR="relative"),
                    dict(NEXT_CARGO_BUILD_JOBS="0"), dict(NEXT_FILES="relative"),
                    dict(NEXT_FILES=tmp + "/missing")):
        try:
            launch(**invalid)
        except SystemExit as error:
            assert error.code == 78
        else:
            raise AssertionError(invalid)

    # Only the host's path wiring can select local storage. In particular an
    # extra member of the exported workspace list is not an instruction.
    from shlex import join
    storage = root / "project disk"
    checkout = storage / "checkout"
    checkout.mkdir(parents=True)
    marker = storage / ".cowboy-storage"

    route = f"{checkout}={storage}"
    roots = dict(version=1, revision="test", workspaces=[f"local={checkout}"],
                 workspace_storage_roots=[route])
    Path("config/workspaces.json").write_text(json.dumps(roots))
    launch()
    assert not any("storage-root" in s for s in launched[-1])
    (checkout / ".git").mkdir()
    marker.write_text("cowboy-workspace-storage-v1\n")
    _, clean = launch(NEXT_WORKSPACE_STORAGE_ROOTS=join([route]))
    assert "--workspace-storage-root=" + route in launched[-1]
    assert "NEXT_WORKSPACE_STORAGE_ROOTS" not in clean

    def reject(*entries):
        try:
            launch(NEXT_WORKSPACE_STORAGE_ROOTS=join(entries))
        except SystemExit as error:
            assert error.code == 78
        else:
            raise AssertionError(entries)

    other = root / "other"
    (other / "checkout/.git").mkdir(parents=True)
    (other / ".cowboy-storage").write_bytes(marker.read_bytes())
    second = f"{other}/checkout={other}"
    roots["workspaces"].append(f"second={other}/checkout")
    Path("config/workspaces.json").write_text(json.dumps(roots))
    launch(NEXT_WORKSPACE_STORAGE_ROOTS=join([route, second]))
    assert [s for s in launched[-1] if s.startswith("--workspace-storage-root=")] == [
        "--workspace-storage-root=" + pair for pair in (route, second)]
    from contextlib import redirect_stderr
    from io import StringIO

    failures = []

    def probe(case, code, message, expected=(), **settings):
        diagnostics = StringIO()
        with redirect_stderr(diagnostics), patch("time.sleep") as sleep:
            try:
                launch(**settings)
                actual = 0
            except SystemExit as error:
                actual = error.code
        if (actual != code or message not in diagnostics.getvalue()
                or (code == 0 and [s for s in launched[-1] if s.startswith("--workspace-storage-root=")]
                    != ["--workspace-storage-root=" + pair for pair in expected])
                or (code == 75 and (not sleep.called or sleep.call_args.args[0] < 60))):
            failures.append((case, actual, diagnostics.getvalue()))

    listed = Path("config/workspaces.json")
    both = dict(NEXT_WORKSPACE_STORAGE_ROOTS=join([route, second]))
    listed.write_text(json.dumps(dict(roots, workspaces=[roots["workspaces"][1]])))
    probe("withdrawn", 0, "not registered", [second], **both)
    storage.rename(root / "offline")
    probe("withdrawn offline", 0, "not registered", [second], **both)
    listed.write_text(json.dumps(roots))
    probe("missing volume", 75, "retry", **both)
    checkout.mkdir(parents=True)
    probe("empty underlying directories", 75, "retry", **both)
    checkout.rmdir()
    storage.rmdir()
    (root / "offline").rename(storage)
    marker.rename(storage / ".saved")
    probe("missing marker", 75, "retry", **both)
    (storage / ".saved").rename(marker)
    probe("restored", 0, "", [route, second], **both)
    probe("no routes", 78, "requires")
    probe("one omitted", 78, "requires", NEXT_WORKSPACE_STORAGE_ROOTS=join([second]))
    probe("typo", 78, "unknown", NEXT_WORKSPACE_STORAGE_ROOT=join([route]), **both)
    probe("unknown", 78, "unknown", NEXT_UNUSED="x", **both)
    envfile = Path("config/resident.env")
    envfile.write_text("# good key below\nNEX_WORKSPACE_STORAGE_ROOTS=typo\n")
    probe("misspelt prefix", 78, "unknown", **both)
    envfile.unlink()
    listed.write_text(json.dumps(dict(roots, workspaces=[f"new={root}/development/checkout"])))
    probe("no route and no volume", 78, "requires")
    listed.write_text(json.dumps(roots))
    marker.write_text("partial")
    probe("marker not ready", 75, "retry", **both)
    marker.write_bytes((other / ".cowboy-storage").read_bytes())
    assert not failures, failures
    roots["workspaces"].pop()
    listed.write_text(json.dumps(roots))
    (checkout / ".git").rmdir()
    reject(route)
    (checkout / ".git").mkdir()
    reject(route, route)
    reject(f"{root}={storage}")
    reject(f"{checkout}=project")
    reject(f"{checkout}={storage}/../other")
    reject(f"{checkout}={checkout}")
    link = root / "link"
    link.symlink_to(storage)
    reject(f"{checkout}={link}")
    reject(f"{checkout}={link}/checkout")
    with patch.object(os, "getuid", return_value=os.getuid()+1):
        reject(route)
    marker.unlink()
    marker.symlink_to(root / "state/machine-id")
    reject(route)
