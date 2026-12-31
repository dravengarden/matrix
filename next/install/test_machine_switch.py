import unittest
from dataclasses import replace

from machine_switch import Evidence, Worker, compare


class Transfer(unittest.TestCase):
    def setUp(self):
        self.worker = Worker("n-one", "epoch", "old", 123, "unit", 9, ("q",), ("task",), ("command",))
        self.before = Evidence("fixture", "config", "barrier", "link", (self.worker,))
        self.after = replace(self.before, link="next")

    def test_advance(self):
        compare(self.before, replace(self.after, workers=(replace(self.worker, sequence=10),)), {"old"})

    def test_not_a_reconnect(self):
        for change in (dict(epoch="late"), dict(pid=124), dict(invocation="new"),
                       dict(generation="new"), dict(sequence=8), dict(questions=()),
                       dict(tasks=()), dict(commands=())):
            with self.assertRaises(ValueError):
                compare(self.before, replace(self.after, workers=(replace(self.worker, **change),)), {"old"})
        for change in (dict(barrier=""), dict(link="link"), dict(config="edit"),
                       dict(workers=()), dict(workers=(self.worker, self.worker))):
            with self.assertRaises(ValueError):
                compare(self.before, replace(self.after, **change), {"old"})


if __name__ == "__main__":
    unittest.main()
