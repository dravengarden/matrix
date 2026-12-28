import unittest
from inventory import entries, verify


class Inventory(unittest.TestCase):
    def test_reasons(self):
        rows = entries("| `A.tsx` | Needs access state. |\n| `B.ts` |  |")
        self.assertEqual(rows, {"A.tsx"})
        with self.assertRaisesRegex(SystemExit, "Missing reason"):
            verify({"A.tsx", "B.ts"}, rows, 1)
        with self.assertRaisesRegex(SystemExit, "obsolete"):
            verify(set(), rows, 1)

    def test_total(self):
        paths = {f"file{i}.ts" for i in range(26)}
        with self.assertRaisesRegex(SystemExit, "25 Web exceptions"):
            verify(paths, paths, 1)

    def test_kept_exception_is_not_transferable(self):
        paths = {f"file{i}.ts" for i in range(25)}
        approved = paths | {"protocol.ts", "TrashItemDetails.tsx"}
        verify(approved, approved, 0)
        with self.assertRaisesRegex(SystemExit, "Missing reason"):
            verify(approved, paths, 0)
        with self.assertRaisesRegex(SystemExit, "grew"):
            verify({"Other.tsx"}, {"Other.tsx"}, 0)
        with self.assertRaisesRegex(SystemExit, "25 Web exceptions"):
            verify(paths | {"Other.ts"}, paths | {"Other.ts"}, 0)

    def test_growth_with_reasons(self):
        paths = {"A.tsx", "B.test.tsx", "C.ts"}
        verify(paths, paths, 2)
        with self.assertRaisesRegex(SystemExit, "grew"):
            verify(paths, paths, 1)


if __name__ == "__main__":
    unittest.main()
