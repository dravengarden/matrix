"""Check declarations, never the resolved union of all workspace features."""
import json
import subprocess
import unittest


class StandaloneFeatures(unittest.TestCase):
    def test_unsigned_sql_bindings(self):
        metadata = json.loads(subprocess.check_output([
            "cargo", "metadata", "--locked", "--offline", "--no-deps", "--format-version", "1",
        ]))
        packages = {p["name"]: p for p in metadata["packages"]}
        # These crates bind or read u64 and usize. A dev dependency cannot
        # supply the conversion implementations for a normal library build.
        for name in ("cowboy", "matrix-machine", "matrix-store"):
            with self.subTest(package=name):
                deps = packages[name]["dependencies"]
                self.assertTrue(any(
                    d["name"] == "rusqlite" and d["kind"] is None
                    and d["target"] is None and "fallible_uint" in d["features"]
                    for d in deps
                ), f"{name} must directly enable rusqlite/fallible_uint")


if __name__ == "__main__":
    unittest.main()
