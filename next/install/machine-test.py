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
    for path in ("/", "relative", "/source/../other", "/a\nb", "//a"):
        cfg["projects"][0]["source_path"] = path
        assert generate(cfg, False) == new
    assert generate({"machines": {"one": ""}}, False) == new
    assert generate({"machines": {}, "account": legacy}, False) == new
