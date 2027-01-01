"""Release admission uses the selected issuer without contacting a host."""
import json
import unittest
from unittest.mock import mock_open, patch

from kit import signins


class Signins(unittest.TestCase):
    def test_selected_issuer(self):
        for protocol in (None, "v4", "v1"):
            with self.subTest(protocol=protocol):
                settings = {"v1_profile": {"issuer": "https://new.test/oidc/v1"}}
                if protocol is not None:
                    settings["protocol"] = protocol
                if protocol != "v1":
                    settings["issuer"] = "https://old.test/oauth2/v4"
                config = json.dumps({"signin": settings})
                with (patch("builtins.open", mock_open(read_data=config)),
                      patch.object(signins.socket, "getaddrinfo", return_value=[]) as lookup,
                      patch.object(signins.subprocess, "check_output", return_value="")):
                    self.assertEqual(signins.main(), 0)
                    host = "new.test" if protocol == "v1" else "old.test"
                    lookup.assert_called_once_with(host, 443, type=signins.socket.SOCK_STREAM)
