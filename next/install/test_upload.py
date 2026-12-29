import importlib.util
from pathlib import Path
from types import SimpleNamespace
import unittest

spec = importlib.util.spec_from_file_location("upload", Path(__file__).with_name("upload.py"))
upload = importlib.util.module_from_spec(spec)
spec.loader.exec_module(upload)
HOUR = 3_600_000


def copies(*ages, size=1 << 20):
    now = 500_000 * HOUR + HOUR - 1
    return [(now - age, f"copy-{age}", SimpleNamespace(st_size=size)) for age in ages]


class Surplus(unittest.TestCase):
    def left(self, rows):
        gone = upload.surplus(rows)
        return [row for row in rows if row not in gone]

    def test_many_copies_in_one_hour_leave_the_days_before(self):
        burst = copies(*range(0, 3_000_000, 60_000))
        days = copies(*range(HOUR, 60 * HOUR, HOUR))
        left = self.left(burst + days)
        self.assertEqual(len(left), 48)
        self.assertEqual(left[:12], burst[:12])
        self.assertEqual(left[12:], days[:36])

    def test_a_large_ledger_keeps_three(self):
        rows = copies(*range(0, 10 * HOUR, HOUR), size=1 << 30)
        self.assertEqual(self.left(rows), rows[:3])
        rows = copies(*range(0, 10 * HOUR, HOUR), size=400 << 20)
        self.assertEqual(self.left(rows), rows[:5])


if __name__ == "__main__":
    unittest.main()
