"""python3 -B tests/related-links/test_links.py   (a throwaway repository, no recording)"""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import links  # noqa: E402


class Links(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.folder.name)
        self.git("init", "-q")
        self.base = self.commit("a.ts", "const LIMIT = 3;\nexport function f(x: number) {\n  if (x > LIMIT) {\n    return 1;\n  }\n  return 0;\n}\n")
        cases = ["stand:one@chromium-phone", "stand:two@chromium-phone", "stand:three@chromium-phone", "stand:four@chromium-phone", "stand:five@chromium-phone"]
        rows = [(2, 7, frozenset(range(5)), "f"), (3, 5, frozenset({1}), "f {}"), (6, 6, frozenset({0, 2, 3, 4}), "f {}")]
        self.store = links.Store(self.base, cases, {"web/a.ts": rows}, {})

    def git(self, *args):
        return subprocess.check_output(["git", "-c", "user.name=t", "-c", "user.email=t@invalid", *args], text=True).strip()

    def commit(self, _, body):
        Path("web").mkdir(exist_ok=True)
        Path("web/a.ts").write_text(body)
        self.git("add", ".")
        self.git("commit", "-qm", "x")
        return self.git("rev-parse", "HEAD")

    def edit(self, old, new):
        return self.commit("", Path("web/a.ts").read_text().replace(old, new))

    def chosen(self, head):
        return {c.split("@")[0][6:] for c in links.choose(self.store, self.base, head).why}

    def test_a_branch_selects_only_who_took_it(self):
        self.assertEqual(self.chosen(self.edit("return 1", "return 2")), {"two"})

    def test_a_shared_first_line_keeps_the_callers(self):
        self.assertEqual(len(self.chosen(self.edit("(x > LIMIT)", "(x >= LIMIT)"))), 5)

    def test_a_constant_reaches_the_lines_that_name_it(self):
        self.assertEqual(len(self.chosen(self.edit("= 3", "= 4"))), 5)

    def test_added_lines_belong_to_the_code_around_them(self):
        self.assertEqual(self.chosen(self.edit("    return 1;\n", "    void x;\n    return 1;\n")), {"two"})

    def test_code_nobody_runs_is_a_gap_not_a_test(self):
        self.store.files["web/a.ts"][1] = (3, 5, frozenset(), "f {}")
        choice = links.choose(self.store, self.base, self.edit("return 1", "return 2"))
        self.assertFalse(choice.why)
        self.assertTrue(choice.gaps)

    def test_common_code_needs_one_witness(self):
        choice = links.choose(self.store, self.base, self.edit("export function f(x: number)", "export function f(x: bigint)"))
        self.assertEqual((len(choice.why), len(choice.compact())), (5, 1))

    def test_store_and_merge_keep_every_link(self):
        head = self.edit("const LIMIT", "// more\nconst LIMIT")
        self.store.save(Path("old.gz"))
        self.assertEqual(links.load("old.gz").files, self.store.files)
        fresh = links.Store(head, ["stand:two@chromium-phone"], {"web/a.ts": [(3, 8, frozenset({0}), "f")]}, {})
        fresh.save(Path("fresh.gz"))

        class Args:
            links, fresh, out = Path("old.gz"), Path("fresh.gz"), Path("new.gz")
        Args.head = head
        links.merge(Args)
        merged = links.load("new.gz")
        named = {row[:2]: {merged.cases[i] for i in row[2]} for row in merged.files["web/a.ts"]}
        self.assertEqual(len(named[3, 8]), 5)
        # The fresh store left out 4-6 because its case ran both blocks alike.
        self.assertEqual(named[4, 6], {"stand:two@chromium-phone"})
        self.assertEqual(merged.revision, head)

    def test_packed_sets(self):
        for numbers in ([], [0], [0, 1, 2], [5, 6, 9, 10, 11, 40]):
            self.assertEqual(links.unpack(links.pack(numbers)), frozenset(numbers))


if __name__ == "__main__":
    unittest.main()
