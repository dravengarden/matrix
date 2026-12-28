"""Exercise the command without an account, network access or real Wrangler."""
import base64
import hashlib
import io
import json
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


def release(page):
    digest = base64.b64encode(hashlib.sha256(b"good").digest()).decode()
    manifest = json.dumps({"/assets/main-12345678.js": digest})
    (page / "assets").mkdir()
    (page / "assets/main-12345678.js").write_bytes(b"good")
    (page / "index.html").write_text(
        '<meta name="matrix-bundle" content="https://files.test">'
        f'<script type="application/json" id="bundle-hashes">{manifest}</script>')


class Publisher(unittest.TestCase):
    def test_missing_manifest(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            release(root)
            (root / "index.html").write_text('<meta name="matrix-bundle" content="https://files.test">')
            with self.assertRaisesRegex(ValueError, "missing release manifest"):
                publish.stage(root, [root], "https://files.test", "https://page.test")

    def test_unlisted_file_even_with_public_suffix(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            release(root)
            (root / "assets/extra-12345678.js").write_bytes(b"unlisted")
            with self.assertRaisesRegex(ValueError, "absent"):
                publish.stage(root, [root], "https://files.test", "https://page.test")

    def test_changed_release_bytes(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            release(root)
            (root / "assets/main-12345678.js").write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "mismatched"):
                publish.stage(root, [root], "https://files.test", "https://page.test")

    def test_publish(self):
        with tempfile.TemporaryDirectory() as directory, chdir(directory):
            for name in ["one", "two"]:
                Path(name).mkdir()
                release(Path(name))
            fake = Path("wrangler")
            fake.write_text("""#!/bin/sh
set -eu
test "$1" = deploy
test "$(find public -type f | wc -l)" = 2
grep -q https://page.test public/_headers
grep -q files.test wrangler.jsonc
test -z "${SSH_AUTH_SOCK-}${SERVICE_TOKEN-}${OUT-}"
test "$CLOUDFLARE_AUTH_PROFILE" = fixture
cp public/assets/main-12345678.js "$HOME/copied"
""")
            fake.chmod(0o755)
            out = Path(directory, "copied")
            args = ["publish", "https://files.test", "https://page.test", "one", "two"]
            with patch.dict(os.environ, PATH=directory + ":" + os.environ["PATH"], OUT=str(out), HOME=directory,
                            SSH_AUTH_SOCK="fixture", SERVICE_TOKEN="fixture",
                            CLOUDFLARE_AUTH_PROFILE="fixture"), \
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
