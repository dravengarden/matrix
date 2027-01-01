from pathlib import Path
import unittest

from machine_switch import Evidence
from worker_pair import select, Bundle, edit, choose, settings


class Pair(unittest.TestCase):
    def setUp(self):
        self.old = Bundle("worker-old", Path("/nix/store/old"))
        self.new = Bundle("worker-new", Path("/nix/store/new"))

    def test_switch_and_return(self):
        src = b"NAME=same\nNEXT_WORKER=/nix/store/old/bin/matrix-acp-worker\nNEXT_GENERATION=worker-old\n"
        result = edit(src, self.old, self.new)
        self.assertEqual(src, edit(result, self.new, self.old))
        for bad in (src * 2, result, src.replace(b"old", b"odd"), src + b"NEXT_GENERATION=other\n"):
            with self.assertRaises(ValueError):
                edit(bad, self.old, self.new)

    def test_no_fallback_start(self):
        pair = (self.old, self.new)
        self.assertEqual(choose(pair, "worker-new", None), self.new)
        self.assertEqual(choose(pair, "worker-old", "worker-new"), self.new)
        self.assertEqual(choose(pair, "worker-new", "worker-old"), self.old)
        for current in ("", "third"):
            with self.assertRaises(ValueError):
                choose(pair, "worker-old", current)
        with self.assertRaises(ValueError):
            choose(pair, "third", "worker-old")


    def test_selection_checks_the_program_even_without_workers(self):
        pair = (self.old, self.new)
        slots = tuple((item.generation, str(item.executable)) for item in pair)
        stale = (slots[0], (self.new.generation, "/other"))
        seen = []
        def change(_, old, new):
            seen.append((old, new))
            return new
        for a, b in (pair, pair[::-1]):
            def choose_slot(mapping):
                proof = Evidence("m", "configuration", "barrier", "link", (), (a.generation,), mapping, mapping)
                select(pair, a.generation, b.generation, proof, change)
            with self.assertRaisesRegex(ValueError, "executable"):
                choose_slot(stale)
            choose_slot(slots)
        self.assertEqual(seen, [("worker-old", "worker-new"), ("worker-new", "worker-old")])

    def test_account_scope(self):
        def account(machine):
            return dict(place=dict(machine=machine), generation="old", admitted=False,
                        provider_generation_digest="unchanged")
        src = dict(machines={"here": "", "away": ""}, account=account("here"),
                   accounts={"one": account("here"), "two": account("away")})
        result = settings(src, "here", "old", "new")
        self.assertEqual(result["account"]["generation"], "new")
        self.assertEqual(result["accounts"]["one"]["generation"], "new")
        self.assertEqual(result["accounts"]["two"], src["accounts"]["two"])
        self.assertEqual(settings(result, "here", "new", "old"), src)
        with self.assertRaises(ValueError):
            settings(result, "here", "old", "new")


if __name__ == "__main__":
    unittest.main()
