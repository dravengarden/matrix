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

    def test_names(self):
        with tempfile.TemporaryDirectory() as directory, chdir(directory), \
                patch.object(publish, "inventory") as inspect, patch.object(publish.subprocess, "run") as run:
            root = Path(directory)
            (root / "wrangler.jsonc").write_text('{"name":"fixture"}')
            free = dict(account="1" * 32, scripts=[], domains=[], records=[])
            own = dict(free, scripts=[["tag", "date"]], domains=[["id", "fixture"]], records=[["record"]])
            for key in ("scripts", "domains", "records"):
                with self.subTest(key=key), self.assertRaisesRegex(ValueError, "already in use"):
                    inspect.return_value = {**free, key: own[key]}
                    publish.deploy(root, {}, "files.test", False)
            run.assert_not_called()
            inspect.side_effect = [free, own]
            publish.deploy(root, {}, "files.test", False)
            inspect.side_effect = None
            inspect.return_value = own
            publish.deploy(root, {}, "files.test", False)
            for key in ("scripts", "domains", "records", "account"):
                inspect.return_value = {**own, key: "changed"}
                with self.subTest(key=key), self.assertRaisesRegex(ValueError, "already in use"):
                    publish.deploy(root, {}, "files.test", False)
            self.assertEqual(run.call_count, 2)
            inspect.return_value = dict(own, records=[["other"]])
            publish.deploy(root, {}, "files.test", True)
            self.assertEqual(run.call_count, 3)
            with self.assertRaisesRegex(ValueError, "already in use"):
                publish.deploy(root, {}, "files.test", False)

    def test_incomplete_inventory(self):
        with patch.object(publish.subprocess, "run") as run, patch.object(publish, "build_opener") as opener:
            run.return_value.stdout = b'{"token":"fixture"}'
            for body in [b'{"success":false,"result":[]}',
                         b'{"success":true,"result":[],"result_info":{"total_pages":2}}']:
                opener.return_value.open.return_value = io.BytesIO(body)
                with self.assertRaisesRegex(ValueError, "incomplete"):
                    publish.inventory(Path.cwd(), {}, "files.example.test", "fixture")

    def test_publish(self):
        with tempfile.TemporaryDirectory() as directory, chdir(directory):
            for name in ["one", "two"]:
                Path(name).mkdir()
                release(Path(name))
            fake = Path("wrangler")
            fake.write_text("""#!/bin/sh
set -eu
if test "$1" = auth; then echo '{"token":"fixture"}'; exit; fi
test "$1" = deploy
grep -q 11111111111111111111111111111111 wrangler.jsonc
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
                def respond(request, timeout):
                    self.assertEqual(request.get_header("User-agent"), "Static-Asset-Verifier/1.0")
                    if request.host == "files.test":
                        self.assertIsNone(request.get_header("Authorization"))
                        return Public(out.read_bytes())
                    self.assertEqual(request.host, "api.cloudflare.com")
                    self.assertEqual(request.get_header("Authorization"), "Bearer fixture")
                    results = {
                        "/zones?name=test": [{"name": "test", "id": "2"*32, "account": {"id": "1"*32}}],
                        "/accounts/" + "1"*32 + "/workers/scripts":
                            [{"id": "matrix-app", "created_on": "now"}] if out.exists() else [],
                        "/accounts/" + "1"*32 + "/workers/domains?hostname=files.test":
                            [{"id": "domain", "service": "matrix-app"}] if out.exists() else [],
                        "/zones/" + "2"*32 + "/dns_records?name=files.test": [],
                    }
                    rows = results[request.selector.removeprefix("/client/v4")]
                    return io.BytesIO(json.dumps(dict(success=True, result=rows)).encode())

                opener.return_value.open.side_effect = respond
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
