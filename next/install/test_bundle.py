"""Release retention and filename collisions."""
import tempfile
import unittest
from pathlib import Path

from bundle.history import retain


class Retention(unittest.TestCase):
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
