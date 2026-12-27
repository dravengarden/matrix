"""Run with the staged SESSION_FIXTURE and path to the joined test binary."""
import collections
import os
from pathlib import Path
import random
import shutil
import signal
import subprocess
import sys
import tempfile
import time


def fixture(root, mode, delay=0):
    env = dict(os.environ, CALL_KILL_ROOT=str(root), CALL_KILL_MODE=mode)
    child = subprocess.Popen([sys.argv[1], "--exact", "calls::calls_kill_fixture",
                              "--ignored", "--nocapture"], env=env,
                             start_new_session=True, stdout=subprocess.PIPE,
                             stderr=subprocess.STDOUT)
    try:
        if mode == "cut":
            deadline = time.monotonic() + 15
            while not (root / "ready").exists():
                if child.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError("fixture stopped before recovery")
                time.sleep(0.0003)
            time.sleep(delay)
            os.killpg(child.pid, signal.SIGKILL)
        log = child.communicate(timeout=20)[0].decode()
        if mode == "cut":
            assert child.returncode == -signal.SIGKILL, log
        else:
            assert child.returncode == 0 and "1 passed" in log, log
        return log
    finally:
        if child.poll() is None:
            os.killpg(child.pid, signal.SIGKILL)
            child.wait()


rng = random.Random(71)
counts = collections.Counter()
with tempfile.TemporaryDirectory() as temp:
    seed = Path(temp) / "seed"
    seed.mkdir()
    fixture(seed, "prepare")
    for i in range(1000):
        home = Path(temp) / "case"
        shutil.copytree(seed, home)
        fixture(home, "cut", rng.uniform(0, 0.032))
        log = fixture(home, "check")
        counts[log.split("observed ")[1].splitlines()[0]] += 1
        shutil.rmtree(home)
        if i % 100 == 99:
            print(i + 1, counts, flush=True)
assert set(counts) == {"none", "owed", "queued"}
