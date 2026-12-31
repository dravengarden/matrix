"""Run with two independently built installers and the directory containing gate.py."""
import filecmp
import json
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory


def host(installation, directory):
    shutil.copytree(installation / "lib/systemd/system", directory)
    directory.chmod(0o700)
    shutil.copyfile(installation / "share/matrix-next/init.conf", directory / "init.conf")
    return directory


def switch(root, label, installation):
    release = root / "releases" / label
    release.mkdir(parents=True, exist_ok=True)
    (release / "service").symlink_to(installation)
    (root / "new").symlink_to(release)
    (root / "new").replace(root / "current")


def reader(script, change):
    # Pause the real launcher at the Python handoff. No bucket or credentials.
    hook = """
        function exec() {
            echo ready
            read -r
            type -P service
        }
        source "$1"
    """
    with subprocess.Popen(["bash", "-ec", hook, "probe", script],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as job:
        assert job.stdout.readline() == "ready\n"
        change()
        output, _ = job.communicate("\n", timeout=10)
        assert job.returncode == 0
        return Path(output.strip()).resolve(strict=True)


def check(root, first, second, gate):
    old, new = (i / "bin/service" for i in (first, second))
    assert not filecmp.cmp(old, new, shallow=False), "need distinct service builds"
    gate.release.HOME = root
    label = "000000000001"
    switch(root, label, first)
    release = root / "current"
    (release / "manifest.json").write_text(json.dumps({"service": str(first)}))
    a = host(first, release / "host")
    b = host(second, root / "candidate")
    gate.same_host(label, b, str(second))
    unit = "matrix-next-upload.service"
    assert (a / unit).read_bytes() == (b / unit).read_bytes()
    line, = (s for s in (a / unit).read_text().splitlines() if s.startswith("ExecStart="))
    script = root / Path(line.split("=", 1)[1]).relative_to("/opt/matrix-next")
    assert reader(script, lambda: switch(root, "000000000002", second)) == old.resolve()
    assert reader(script, lambda: None) == new.resolve()


if __name__ == "__main__":
    first, second, directory = (Path(arg).resolve(strict=True) for arg in sys.argv[1:])
    sys.path.insert(0, str(directory))
    import gate

    with TemporaryDirectory() as tmp:
        check(Path(tmp), first, second, gate)
    print("Gate accepted both builds. Running upload kept its reader, next upload switched.")
