"""Exercise both sides of a release rehearsal without loading a credential."""
import unittest
from pathlib import Path

from kit.rehearse import prepare_signin


class Rehearsal(unittest.TestCase):
    def test_each_release_uses_its_selected_credential_in_the_closed_unit(self):
        for protocol in (None, "v4", "v1"):
            with self.subTest(protocol=protocol):
                settings = {"client_secret_file": "old", "v1_seed_file": "new"}
                if protocol:
                    settings["protocol"] = protocol
                field, name = (("v1_seed_file", "signin-v1-seed") if protocol == "v1"
                               else ("client_secret_file", "signin-key.json"))
                self.assertEqual(prepare_signin(settings, Path("/copy"), "trial"), name)
                self.assertEqual(settings["state_dir"], "/copy/signin")
                self.assertEqual(settings[field], f"/run/credentials/trial.service/{name}")
                self.assertEqual(settings["client_secret_file" if protocol == "v1" else "v1_seed_file"],
                                 "old" if protocol == "v1" else "new")

    def test_unknown_protocol_is_refused(self):
        with self.assertRaises(ValueError):
            prepare_signin({"protocol": "other"}, Path("/copy"), "trial")
