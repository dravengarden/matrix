"""The synthetic endpoint as a process of its own. A file names the answer."""
from pathlib import Path
import ssl
import sys

# Both files are links into the store, each at a place of its own.
sys.path.insert(0, "/etc")
import endpoint  # noqa: E402


class Server(endpoint.Local):
    @property
    def mode(self):
        return (endpoint.ROOT / "mode").read_text()


endpoint.isolated()
with Server(("127.0.0.1", 0), endpoint.Messages) as server:
    server.tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    server.tls.load_cert_chain(endpoint.ROOT / "cert", endpoint.ROOT / "key")
    (endpoint.ROOT / "port").write_text(str(server.server_port))
    server.serve_forever(.02)
