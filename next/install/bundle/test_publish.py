"""Exercise the command without an account, network access or real Wrangler."""
import base64
import gzip
import hashlib
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from contextlib import chdir
from copy import deepcopy
from pathlib import Path
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.parse import parse_qs, urlsplit
from email.message import Message

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from bundle import packed, publish


def brotli(data):
    return subprocess.run(["node", "-e", "process.stdout.write(require('zlib').brotliCompressSync("
                           "require('fs').readFileSync(0)))"], input=data, stdout=subprocess.PIPE, check=True).stdout


SMALL = brotli(b"good")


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
    (page / "packed").mkdir()
    (page / "packed/main-12345678.js.br").write_bytes(SMALL)
    (page / "packed/hashes.json").write_text(json.dumps({
        "main-12345678.js.br": base64.b64encode(hashlib.sha256(SMALL).digest()).decode()}))


def negative(request):
    query = parse_qs(urlsplit(request.full_url).query)
    return {"Status": 3, "TC": False, "Question": [
        {"name": query["name"][0] + ".", "type": publish.QUESTIONS[query["type"][0]]},
    ]}


class Publisher(unittest.TestCase):
    def test_missing_rights_stop_before_name_checks(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(publish, "inventory") as inspect, \
                patch.object(publish.subprocess, "run") as run:
            root = Path(directory)
            (root / "wrangler.jsonc").write_text('{"name":"fixture"}')
            for right in publish.REQUIRED:
                run.return_value.stdout = json.dumps(dict(
                    loggedIn=True, tokenPermissions=[r for r in publish.REQUIRED if r != right]))
                with self.subTest(right=right), self.assertRaisesRegex(ValueError, right):
                    publish.deploy(root, {}, "files.test", True)
            for result in [b'{}', b'not json', b'{"loggedIn":true,"tokenPermissions":"all"}']:
                run.return_value.stdout = result
                with self.assertRaisesRegex(ValueError, "Cannot confirm"):
                    publish.deploy(root, {}, "files.test", False)
            inspect.assert_not_called()
            for call in run.call_args_list:
                self.assertEqual(call.args[0], ["wrangler", "whoami", "--json"])

    def test_each_resolver_and_type_must_confirm(self):
        with patch.object(publish, "build_opener") as opener:
            for target in range(6):
                for change in [{"Status": 0}, {"Status": 2}, {"Status": 5}, {"TC": True},
                               {"Answer": [{"type": 5}]}, {"Question": []},
                               {"Question": [{"name": "other.test", "type": 1}]},
                               {"Question": [{"name": "files.test", "type": 15}]}]:
                    seen = []
                    def answer(request, timeout):
                        data = negative(request)
                        if len(seen) == target:
                            data.update(change)
                        seen.append(request.full_url)
                        return Public(json.dumps(data).encode())

                    opener.return_value.open.side_effect = answer
                    with self.subTest(target=target, change=change), self.assertRaisesRegex(ValueError, "NXDOMAIN"):
                        publish.require_unused("files.test")
                    self.assertEqual(len(seen), target + 1)

    def test_unclear_dns(self):
        with patch.object(publish, "build_opener") as opener:
            for error in [TimeoutError(), OSError(), Public(b"broken"), Public(b"{}")]:
                opener.return_value.open.side_effect = [error]
                with self.assertRaisesRegex(ValueError, "NXDOMAIN"):
                    publish.require_unused("files.test")

    def test_binding_and_override(self):
        with tempfile.TemporaryDirectory() as directory, chdir(directory), \
                patch.object(publish, "check_profile"), patch.object(publish.subprocess, "run") as run, \
                patch.object(publish, "build_opener") as opener:
            root = Path(directory)
            (root / "wrangler.jsonc").write_text('{"name":"fixture"}')
            run.return_value.stdout = b'{"token":"fixture"}'
            zone = dict(name="test", id="2"*32, account=dict(id="1"*32))
            script = dict(id="fixture", created_on="now")
            own = dict(id="domain", hostname="files.test", service="fixture", zone_id=zone["id"])
            for scripts, domains in [([], [own]), ([script], [own, own]), ([script], [{}]),
                                     ([script], [dict(own, service="other")]),
                                     ([script], [dict(own, hostname="other.test")]),
                                     ([script], [dict(own, zone_id="other")]), ([script], [])]:
                responses = [Public(json.dumps(dict(success=True, result=rows)).encode())
                             for rows in [[zone], scripts, domains]]
                responses.append(Public(b'{"Status":0}'))
                opener.return_value.open.side_effect = responses
                with self.subTest(domains=domains), self.assertRaisesRegex(ValueError, "domain|NXDOMAIN"):
                    publish.deploy(root, {}, "files.test", True)
            for call in run.call_args_list:
                self.assertEqual(call.args[0], ["wrangler", "auth", "token", "--json"])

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

    def test_packed_file_of_another(self):
        """The list beside the packed files fits them. Only their contents tell."""
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            release(root)
            for out, data in enumerate([brotli(b"other"), b"not packed at all"]):
                (root / str(out)).mkdir()
                (root / "packed/main-12345678.js.br").write_bytes(data)
                (root / "packed/hashes.json").write_text(json.dumps({
                    "main-12345678.js.br": base64.b64encode(hashlib.sha256(data).digest()).decode()}))
                with self.assertRaisesRegex(ValueError, "holds other bytes"):
                    publish.stage(root / str(out), [root], "https://files.test", "https://page.test")

    def test_earlier_packed_file_of_another(self):
        with tempfile.TemporaryDirectory() as directory:
            earlier, page = Path(directory, "earlier"), Path(directory, "page")
            for root in (earlier, page):
                (root / "assets").mkdir(parents=True)
                (root / "assets/one-12345678.js").write_bytes(b"one()")
                (root / "assets/two-12345678.js").write_bytes(b"two()")
            (earlier / "packed").mkdir()
            kept = brotli(b"two()")
            for name in ["one", "two"]:
                (earlier / f"packed/{name}-12345678.js.br").write_bytes(kept)
            packed.pack(page, [earlier])
            self.assertEqual({path.name[:3]: held for path, held in publish.unpacked(page.glob("packed/*.br")).items()},
                             {name[:3]: hashlib.sha256(name.encode()).hexdigest() for name in ["one()", "two()"]})
            self.assertEqual((page / "packed/two-12345678.js.br").read_bytes(), kept)

    def test_names(self):
        with tempfile.TemporaryDirectory() as directory, chdir(directory), \
                patch.object(publish, "check_profile"), patch.object(publish, "inventory") as inspect, \
                patch.object(publish.subprocess, "run") as run:
            root = Path(directory)
            (root / "wrangler.jsonc").write_text('{"name":"fixture"}')
            free = dict(account="1" * 32, scripts=[], domains=[])
            own = dict(free, scripts=[["tag", "date"]], domains=[["id", "fixture"]])
            for key in ("scripts", "domains"):
                with self.subTest(key=key), self.assertRaisesRegex(ValueError, "already in use"):
                    inspect.return_value = {**free, key: own[key]}
                    publish.deploy(root, {}, "files.test", False)
            run.assert_not_called()
            inspect.side_effect = [free, own]
            publish.deploy(root, {}, "files.test", False)
            inspect.side_effect = None
            inspect.return_value = own
            publish.deploy(root, {}, "files.test", False)
            for key in ("scripts", "domains", "account"):
                inspect.return_value = {**own, key: "changed"}
                with self.subTest(key=key), self.assertRaisesRegex(ValueError, "already in use"):
                    publish.deploy(root, {}, "files.test", False)
            self.assertEqual(run.call_count, 2)
            inspect.return_value = dict(own, scripts=[["other", "later"]])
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
if test "$1" = whoami; then
  echo '{"loggedIn":true,"tokenPermissions":["account:read","zone:read","workers_scripts:write","workers_routes:write"]}'
  exit
fi
if test "$1" = auth; then echo '{"token":"fixture"}'; exit; fi
test "$1" = deploy
grep -q 11111111111111111111111111111111 wrangler.jsonc
test "$(find public -type f | wc -l)" = 2
cmp public/packed/main-12345678.js.br "$HOME"/one/packed/main-12345678.js.br
test -s host.js
grep -q https://page.test wrangler.jsonc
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
                queries = []
                coding = ["br"]
                shown = []
                def respond(request, timeout):
                    self.assertEqual(request.get_header("User-agent"), "Static-Asset-Verifier/1.0")
                    if request.host == "files.test":
                        self.assertIsNone(request.get_header("Authorization"))
                        if "/packed/" in request.full_url:
                            if shown:
                                return Public(SMALL)
                            raise HTTPError(request.full_url, 404, "", Message(), io.BytesIO())
                        if request.get_header("Accept-encoding") == "gzip":
                            answer = Public(gzip.compress(out.read_bytes()))
                            answer.headers = deepcopy(Public.headers)
                            answer.headers["Content-Encoding"] = "gzip"
                            return answer
                        if request.get_header("Accept-encoding") != publish.BROWSER:
                            return Public(out.read_bytes())
                        answer = Public(SMALL)
                        answer.headers = deepcopy(Public.headers)
                        answer.headers["Content-Encoding"] = coding[0]
                        return answer
                    if request.host in ("dns.google", "cloudflare-dns.com"):
                        self.assertIsNone(request.get_header("Authorization"))
                        self.assertEqual(request.get_header("Accept"), "application/dns-json")
                        queries.append(request.full_url)
                        return Public(json.dumps(negative(request)).encode())
                    self.assertEqual(request.host, "api.cloudflare.com")
                    self.assertEqual(request.get_header("Authorization"), "Bearer fixture")
                    results = {
                        "/zones?name=test": [{"name": "test", "id": "2"*32, "account": {"id": "1"*32}}],
                        "/accounts/" + "1"*32 + "/workers/scripts":
                            [{"id": "matrix-app", "created_on": "now"}] if out.exists() else [],
                        "/accounts/" + "1"*32 + "/workers/domains?hostname=files.test":
                            [{"id": "domain", "hostname": "files.test", "service": "matrix-app",
                              "zone_id": "2"*32}] if out.exists() else [],
                    }
                    rows = results[request.selector.removeprefix("/client/v4")]
                    return io.BytesIO(json.dumps(dict(success=True, result=rows)).encode())

                opener.return_value.open.side_effect = respond
                publish.main()
                self.assertCountEqual(queries, [
                    f"{resolver}?name=files.test&type={kind}"
                    for resolver in ["https://dns.google/resolve", "https://cloudflare-dns.com/dns-query"]
                    for kind in ["A", "AAAA", "CNAME"]
                ])
                self.assertIn("assets/main-12345678.js", Path("SHA256SUMS").read_text())
                args.append("--verify-only")
                shown.append("packed")
                with self.assertRaisesRegex(ValueError, "not a public path"):
                    publish.main()
                shown.clear()
                publish.main()
                # Packed twice, or by the host itself.
                coding[0] = "gzip"
                with self.assertRaisesRegex(ValueError, "verification"):
                    publish.main()
                coding[0] = "br"
                Path("one/packed/main-12345678.js.br").write_bytes(b"other")
                with self.assertRaisesRegex(ValueError, "unexpected packed"):
                    publish.main()
                Path("one/packed/main-12345678.js.br").write_bytes(SMALL)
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
