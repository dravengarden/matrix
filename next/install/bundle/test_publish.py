"""Exercise the command without an account, network access or real Wrangler."""
import io
import os
import sys
import tempfile
import unittest
from contextlib import chdir
from pathlib import Path
from unittest.mock import patch
from email.message import Message

import publish


class Public(io.BytesIO):
    status = 200
    headers = Message()
    headers["Content-Type"] = "text/javascript"
    headers["Cache-Control"] = "public, immutable"
    headers["Access-Control-Allow-Origin"] = "https://page.test"
    headers["Access-Control-Expose-Headers"] = (
        "Access-Control-Allow-Origin, Cross-Origin-Resource-Policy, X-Content-Type-Options")
    headers["Cross-Origin-Resource-Policy"] = "cross-origin"
    headers["X-Content-Type-Options"] = "nosniff"


class Publisher(unittest.TestCase):
    def test_publish(self):
        with tempfile.TemporaryDirectory() as directory, chdir(directory):
            for name in ["one", "two"]:
                Path(name, "assets").mkdir(parents=True)
                Path(name, "assets/main-12345678.js").write_bytes(b"good")
                Path(name, "index.html").write_text("never upload")
            fake = Path("wrangler")
            fake.write_text("""#!/bin/sh
set -eu
test "$1" = deploy
test "$(find public -type f | wc -l)" = 2
grep -q https://page.test public/_headers
grep -q files.test wrangler.jsonc
cp public/assets/main-12345678.js "$OUT"
""")
            fake.chmod(0o755)
            out = Path(directory, "copied")
            args = ["publish", "https://files.test", "https://page.test", "one", "two"]
            with patch.dict(os.environ, PATH=directory + ":" + os.environ["PATH"], OUT=str(out)), \
                    patch.object(sys, "argv", args), patch.object(publish, "build_opener") as opener:
                opener.return_value.open.side_effect = lambda *a, **kw: Public(out.read_bytes())
                publish.main()
                self.assertIn("assets/main-12345678.js", Path("SHA256SUMS").read_text())
                args.append("--verify-only")
                out.write_bytes(b"bad")
                with self.assertRaisesRegex(ValueError, "verification"):
                    publish.main()
                with patch.object(publish, "COUNT", 0), self.assertRaisesRegex(ValueError, "too many"):
                    publish.main()
                with patch.object(publish, "LIMIT", 1), self.assertRaisesRegex(ValueError, "size"):
                    publish.main()
                Path("two/assets/main-12345678.js").write_bytes(b"different")
                with self.assertRaisesRegex(ValueError, "two contents"):
                    publish.main()
                Path("one/assets/index.html").write_bytes(b"private")
                with self.assertRaisesRegex(ValueError, "unexpected"):
                    publish.main()


if __name__ == "__main__":
    unittest.main()
