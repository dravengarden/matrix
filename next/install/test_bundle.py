"""Release retention and filename collisions."""
import hashlib
import json
import re
import tempfile
import unittest
from pathlib import Path

from bundle.history import retain
from bundle.release import bind_entry, enable, set_apart


class Retention(unittest.TestCase):
    def test_switch_with_identical_web_build(self):
        with tempfile.TemporaryDirectory() as root:
            page = Path(root)
            (page / "assets").mkdir()
            main = "/assets/main-12345678.js"
            original = page / main[1:]
            original.write_bytes(b"same code")
            index = page / "index.html"
            index.write_text(f'<script src="{main}"></script><script data-main="{main}"></script>["{main}"]')
            document = index.read_bytes()
            bind_entry(page, main)
            entry = "/assets/main-" + hashlib.sha256(b"same code" + document).hexdigest() + ".js"
            self.assertNotIn(main, index.read_text())
            self.assertEqual(index.read_text().count(entry), 3)
            self.assertEqual(original.read_bytes(), b"same code")
            self.assertEqual((page / entry[1:]).read_bytes(), original.read_bytes())
            # An open page must notice a release that changes only the adapter.
            index.write_bytes(document + b"<!-- another adapter -->")
            bind_entry(page, main)
            self.assertNotIn(entry, index.read_text())

    def test_page_names_first_files_and_one_that_names_the_rest(self):
        with tempfile.TemporaryDirectory() as root:
            page = Path(root)
            (page / "assets").mkdir()
            main, later = "/assets/main-12345678.js", "/assets/later-12345678.js"
            for path in (main, later):
                (page / path[1:]).write_text(path)
            (page / "sw.js").write_text("self.matrixBundle.download")
            (page / "index.html").write_text(
                f'<head></head><script data-old="off" data-main="{main}" src="{main}"></script>'
                f'<script type="application/json" id="cowboy-boot-assets">["{main}"]</script></body>')
            set_apart(page, {main})
            bind_entry(page, main)
            retain(page, [])
            enable(page, "https://files.example")
            html = (page / "index.html").read_text()
            first = json.loads(re.search(r'id="bundle-hashes">([^<]+)<', html)[1])
            apart, = [path for path in first if "/release-files-" in path]
            rest = json.loads((page / apart[1:]).read_text())
            self.assertEqual(list(rest), [later])
            self.assertEqual(first | rest, json.loads((page / "bundle-hashes.json").read_text()))
            self.assertIn(apart, json.loads(re.search(r'boot-assets">([^<]+)<', html)[1]))

    def test_window(self):
        with tempfile.TemporaryDirectory() as root:
            previous = []
            for n in range(33):
                page = Path(root, str(n))
                assets = page / "assets"
                assets.mkdir(parents=True)
                (assets / f"part-{n:08}.js").write_text(str(n))
                retain(page, previous)
                previous = [page]
            self.assertEqual(sorted(file.name for file in assets.iterdir()),
                             [f"part-{n:08}.js" for n in range(2, 33)])
            other = Path(root, "other")
            (other / "assets").mkdir(parents=True)
            (other / "assets/part-00000032.js").write_text("changed")
            with self.assertRaisesRegex(ValueError, "two contents"):
                retain(other, previous)


if __name__ == "__main__":
    unittest.main()
