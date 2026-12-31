"""Release retention and filename collisions."""
import hashlib
import tempfile
import unittest
from pathlib import Path

from bundle.history import retain
from bundle.release import bind_entry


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
