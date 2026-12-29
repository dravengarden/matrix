import hashlib
import json
import unittest

import watch_release as watch


class Binding(unittest.TestCase):
    def setUp(self):
        self.m = dict(schema=2, service="app", paths={"app": "digest"}, archive_sha256="a"*64)
        self.label = hashlib.sha256(json.dumps(self.m, sort_keys=True).encode()).hexdigest()[:12]
        self.m["id"] = self.label

    def test_exact_release(self):
        watch.check(self.label, self.m, "app", "digest")
        for key, value in (("id", "0"*12), ("archive_sha256", "b"*64), ("schema", 1)):
            with self.assertRaises(ValueError):
                watch.check(self.label, dict(self.m, **{key: value}), "app", "digest")
        for binding in (("old", "digest"), ("app", "wrong")):
            with self.assertRaises(ValueError):
                watch.check(self.label, self.m, *binding)
        with self.assertRaises(ValueError):
            watch.check("f"*12, self.m, "app", "digest")

    def test_require_both_papers_for_these_bytes(self):
        import tempfile
        from pathlib import Path

        class Gate:
            @staticmethod
            def accepted(digest, papers):
                if papers != {"built": digest, "accepted": digest}:
                    raise ValueError("missing or mismatched proof")

        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            candidate, proof = root / "candidate", root / "papers"
            candidate.write_bytes(b"archive")
            digest = hashlib.sha256(candidate.read_bytes()).hexdigest()
            both = {"built": digest, "accepted": digest}
            for omitted in both:
                proof.write_text(json.dumps({k: v for k, v in both.items() if k != omitted}))
                with self.assertRaises(ValueError):
                    watch.verify(Gate, candidate, proof, root, digest)
            proof.write_text(json.dumps(both))
            watch.verify(Gate, candidate, proof, root, digest)
            candidate.write_bytes(b"other")
            with self.assertRaises(ValueError):
                watch.verify(Gate, candidate, proof, root, digest)
