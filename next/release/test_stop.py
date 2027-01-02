"""A stop of the service: the time it gets, and how the kit takes the moment without an answer."""
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

KIT = Path(__file__).parent / "kit"
UNIT = Path(__file__).parents[1] / "install/matrix-next.service"


class Stop(unittest.TestCase):
    def test_systemd_waits_longer_than_the_service_takes(self):
        """Its own limits: gateway 1 s, requests 10 s, ledger 1 s, threads 2 s. After that systemd kills the whole unit."""
        limit = int(re.search(r"^TimeoutStopSec=(\d+)s$", UNIT.read_text(), re.M)[1])
        self.assertGreaterEqual(limit, 1 + 10 + 1 + 2 + 5)

    def test_a_missed_answer_never_hides_another_run(self):
        """`steady` may miss an answer, as during a stop. It counts only when the same process answers afterwards."""
        for misses, runs, good in ((0, "a a a", True), (2, "a a a", True), (2, "a a b", False), (0, "a b b", False), (99, "a a a", False)):
            with self.subTest(misses=misses, runs=runs), tempfile.TemporaryDirectory() as tmp:
                done = subprocess.run(["bash", "-c", """
                    . "$1/common.sh"; cd "$2"; echo "$3" > misses; echo "$4" > runs
                    health() { :; }; sleep() { :; }
                    answer() { local n; n=$(<misses); echo $((n - 1)) > misses; [ "$n" -le 0 ]; }
                    same_run() { local now rest; read -r now rest < runs; echo "$rest" > runs; echo "$now ActiveState=active"; }
                    steady""", "test", str(KIT), tmp, str(misses), runs])
                self.assertEqual(done.returncode == 0, good)


if __name__ == "__main__":
    unittest.main()
