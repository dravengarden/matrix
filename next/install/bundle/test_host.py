"""The asset host in the real Workers runtime, with a plain folder as its files."""
import shutil
import socket
import subprocess
import tempfile
import time
import unittest
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

HERE = Path(__file__).parent
CONFIG = """using Workerd = import "/workerd/workerd.capnp";
const config :Workerd.Config = (
  services = [
    (name = "main", worker = (
      modules = [(name = "host.js", esModule = embed "host.js")],
      compatibilityDate = "2026-01-01",
      bindings = [
        (name = "ASSETS", service = "files"),
        (name = "PAGE_ORIGIN", text = "https://page.test"),
      ],
    )),
    (name = "files", disk = (path = "%s")),
  ],
  sockets = [(name = "http", address = "127.0.0.1:%d", http = (), service = "main")],
);
"""


@unittest.skipUnless(shutil.which("workerd"), "needs workerd")
class Host(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        for name, data in [("assets/part-12345678.js", b"plain"), ("packed/part-12345678.js.br", b"packed"),
                           ("assets/alone-12345678.woff2", b"font"), ("secret.txt", b"no")]:
            (root / "public" / name).parent.mkdir(parents=True, exist_ok=True)
            (root / "public" / name).write_bytes(data)
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            port = probe.getsockname()[1]
        shutil.copyfile(HERE / "host.js", root / "host.js")
        (root / "host.capnp").write_text(CONFIG % (root / "public", port))
        run = subprocess.Popen(["workerd", "serve", root / "host.capnp"], stderr=subprocess.PIPE)
        self.addCleanup(lambda: (run.kill(), run.wait(), run.stderr.close()))
        self.address = f"http://127.0.0.1:{port}"
        for _ in range(100):
            try:
                socket.create_connection(("127.0.0.1", port), 1).close()
                return
            except OSError:
                time.sleep(0.05)
        self.fail("no answer")

    def ask(self, path, coding="identity", method="GET"):
        try:
            with urlopen(Request(self.address + path, method=method, headers={"Accept-Encoding": coding}), timeout=10) as it:
                return it.status, it.headers, it.read()
        except HTTPError as error:
            with error:
                return error.code, error.headers, error.read()

    def test_answers(self):
        script = "/assets/part-12345678.js"
        for coding, expected in [("br", b"packed"), ("gzip, deflate, br;q=0.9", b"packed"),
                                 ("identity", b"plain"), ("br;q=0", b"plain"), ("gzip, brx", b"plain")]:
            with self.subTest(coding=coding):
                status, headers, body = self.ask(script, coding)
                # The runtime itself may pack the plain form for gzip.
                self.assertEqual((status, headers.get("Content-Encoding")),
                                 (200, "br" if expected == b"packed" else None))
                self.assertEqual(body, expected)
                self.assertEqual(headers["Content-Type"], "text/javascript")
                self.assertEqual(headers["Access-Control-Allow-Origin"], "https://page.test")
                self.assertEqual(headers["Cross-Origin-Resource-Policy"], "cross-origin")
                self.assertEqual(headers["X-Content-Type-Options"], "nosniff")
                self.assertIn("immutable", headers["Cache-Control"])
                self.assertEqual(headers["Vary"], "Accept-Encoding")
        status, headers, body = self.ask("/assets/alone-12345678.woff2", "br")
        self.assertEqual((status, body, headers.get("Content-Encoding")), (200, b"font", None))
        self.assertEqual(self.ask(script, "br", "HEAD")[::2], (200, b""))
        self.assertEqual(self.ask(script, "br", "POST")[0], 405)
        for path in ["/", "/secret.txt", "/packed/part-12345678.js.br", "/assets/gone-12345678.js",
                     "/assets/../secret.txt", "/assets/part-12345678.js.br", "/assets/constructor.constructor"]:
            with self.subTest(path=path):
                self.assertEqual(self.ask(path, "br")[::2], (404, b""))


if __name__ == "__main__":
    unittest.main()
