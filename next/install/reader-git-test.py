"""Exercise the packaged reader with no ambient Git executable."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time
import uuid


def project_check(binary, repo, writable):
    # Run a disposable supervisor with synthetic heartbeats and no resident.
    argv = ["systemd-run", "--user", "--quiet", "--wait", "--pipe", "--collect",
            "--slice=matrixchecks.slice", "--unit=matrixcheck-test-" + uuid.uuid4().hex,
            "-p", "RuntimeMaxSec=15", binary, "--check-unit"]
    script = 'test "$(command -v git)" = /tools/git; git status --porcelain; '
    script += 'test -z "$(git config --get color.ui || :)"; '
    script += "git add source" if writable else "test ! -w .git/config"
    check = dict(id="fixture", argv=["sh", "-ec", script], format="lines", gitWrite=writable)
    stat = repo.stat()
    line = json.dumps([str(repo), stat.st_dev, stat.st_ino, check])
    with subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as unit:
        try:
            unit.stdin.write(line + "\n")
            while unit.poll() is None:
                unit.stdin.write(".")
                unit.stdin.flush()
                time.sleep(0.1)
        except BrokenPipeError:
            pass
        result = unit.stdout.read()
        assert unit.wait() == 0 and json.loads(result)["state"] == "passed", result
    assert not (repo / ".git/index").exists()


def run(binary):
    git = binary.with_name("matrix-checkout-git")
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        repo = root / "repo"
        env = dict(HOME=tmp, PATH="/nonexistent")
        config = root / "fixture"
        config.write_text("[user]\n name = Fixture\n[color]\n ui = never\n")
        kept = subprocess.check_output(
            [git, "config", "--file", config, "--list"], env=env, text=True
        )
        assert kept.strip() == "user.name=Fixture", kept
        subprocess.run([git, "init", "-q", repo], env=env, check=True)
        (repo / "source").write_text("one")
        with (repo / ".git/config").open("a") as file:
            file.write("[color]\n ui = never\n")
        project_check(binary, repo, False)
        project_check(binary, repo, True)
        path = str(root / "reader.sock")
        with subprocess.Popen([binary, "--workspace", root, "--socket", path], env=env) as child:
            try:
                for _ in range(100):
                    if os.path.exists(path):
                        break
                    assert child.poll() is None
                    time.sleep(0.02)
                def changes():
                    with socket.socket(socket.AF_UNIX) as client:
                        client.settimeout(10)
                        client.connect(path)
                        ask = dict(type="changes", root=str(repo), base=False)
                        client.sendall(json.dumps(ask).encode() + b"\n")
                        return json.loads(client.makefile("rb").readline())
                result = changes()
                assert result["ok"] and "source" in json.dumps(result), result
            finally:
                child.terminate()


if __name__ == "__main__":
    run(Path(sys.argv[1]).resolve())
