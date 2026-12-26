import unittest

import standalone_features as features


class StandaloneFeatures(unittest.TestCase):
    def test_workspace(self):
        self.assertEqual(list(features.missing(features.workspace())), [])

    def test_dev_or_target_dependency_cannot_supply_library_features(self):
        metadata = features.workspace()
        store = next(p for p in metadata["packages"] if p["name"] == "matrix-store")
        dep = next(d for d in store["dependencies"] if d["name"] == "rusqlite")
        for change in (dict(kind="dev"), dict(target="cfg(unix)"), dict(features=[])):
            with self.subTest(change=change):
                store["dependencies"] = [dict(dep, **change)]
                self.assertEqual(list(features.missing(metadata)),
                                 ["matrix-store must directly enable rusqlite/fallible_uint"])


if __name__ == "__main__":
    unittest.main()
