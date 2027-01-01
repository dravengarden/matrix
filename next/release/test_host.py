from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import page


class Host(unittest.TestCase):
    def test_default_choice_and_refusal(self):
        with TemporaryDirectory() as folder:
            keep = Path(folder)
            self.assertEqual(page.target(keep), "ovh")
            (keep / "host").write_text("tencent\n")
            self.assertEqual(page.target(keep), "tencent")
            for bad in ("", "-oProxyCommand=x", "ovh-ca"):
                (keep / "host").write_text(bad)
                with self.assertRaises(SystemExit):
                    page.target(keep)

    def test_no_command_names_a_fixed_host(self):
        for name in ("page.py", "service.py"):
            text = (Path(__file__).parent / name).read_text()
            self.assertNotIn('"ovh:', text)
            self.assertNotIn('"ovh", command', text)


if __name__ == "__main__":
    unittest.main()
