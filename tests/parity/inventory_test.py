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

    def test_growth_with_reasons(self):
        paths = {"A.tsx", "B.test.tsx", "C.ts"}
        verify(paths, paths, 2)
        with self.assertRaisesRegex(SystemExit, "grew"):
            verify(paths, paths, 1)


if __name__ == "__main__":
    unittest.main()
