"""python3 next/release/test_page.py: what is refused, and that the undo changes the page alone."""
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).parent))
import page
import service


class Test(unittest.TestCase):
    def test_refuses_everything_but_the_page(self):
        self.assertEqual(page.outside(["next/gui/line.ts", "web/shown.ts", "web/src/App.tsx", "next/install/phone-guard.ts",
                                       "tests/session-choice/select.mts", "next/release/page.py",
                                       # Only assemble.py imports it, and only to put a page together.
                                       "next/install/bundle/release.py", "next/install/test_bundle.py"]), [])
        for path in ("next/crates/service/src/http.rs", "next/contract/commands.generated.ts", "next/install/matrix-next.service",
                     "next/install/login-guard.ts", "next/install/bundle/publish.py", "next/install/bundle/history.py", "next/gui/signIn.ts", "components/server/src/a.rs", "flake.nix", "next/Cargo.lock"):
            self.assertEqual(page.outside([path]), [path])

    def test_back_names_the_previous_page_and_keeps_later_settings(self):
        host = {"page": page.PAGES + "/b/page", "places": 8}
        sent, state = {}, {"commit": "b", "kind": "page", "before": "a"}

        def remote(command, stdin=None):
            if command.startswith("cat " + page.STATE):
                return 0, json.dumps(state)
            if page.STATE in command:
                state.clear()
                state.update(json.loads(stdin))
                return 0, ""
            if "jq -er .page" in command:
                return 0, host["page"]
            if command.startswith("sudo cat"):
                self.assertEqual(command, f"sudo cat {page.PAGES}/b/was")
                return 0, page.PAGES + "/a/page"
            if "python3 -I -" in command:
                self.assertIn("dict(json.loads(data), page=sys.argv[1])", stdin)
                sent.update(host, page=command.split()[4])
                return 0, "0" * 64
            self.assertIn("setting.sh back-", command)
            self.assertTrue(command.endswith("0 --busy"))
            host.update(sent)
            return 0, "SET"
        with patch.object(page, "remote", remote):
            page.back()
        self.assertEqual(host, {"page": page.PAGES + "/a/page", "places": 8})
        self.assertEqual(state, {"commit": "a"})
        with patch.object(page, "remote", remote), self.assertRaises(SystemExit):
            page.back()

    def test_the_service_lane(self):
        self.assertEqual(service.outside(["next/crates/service/src/host/mcp/help.rs", "next/crates/service/tests/join/gateway.rs"]), [])
        for path in ("next/gui/line.ts", "next/crates/machine-link/src/lib.rs", "next/crates/service/src/host/login.rs", "next/Cargo.lock"):
            self.assertEqual(service.outside([path]), [path])
        queue = "next/crates/service/src/host/mcp/control/queue.rs"
        self.assertEqual((service.outside([queue]), service.outside([queue], [queue])), ([queue], []))
        now = {"page": "/p/page", "places": 8, "plugins": [{"directory": "/a/session", "replay": "/a/replay", "digest": "d"}]}
        new = service.moved(now, "/a", "/b")
        self.assertEqual(new, {"page": "/p/page", "places": 8, "plugins": [{"directory": "/b/session", "replay": "/b/replay", "digest": "d"}]})
        self.assertEqual(service.moved(new, "/b", "/a"), now)

    def test_a_check_that_cannot_be_made_goes_back(self):
        with tempfile.TemporaryDirectory() as home:
            out = Path(home) / "b"
            (out / "page").mkdir(parents=True)
            (out / "tried").touch()
            (out / "commit").write_text("b")
            (out / "was").write_text("/opt/a/page")
            with patch.multiple(page, KEEP=Path(home), publish=Mock(), run=Mock(), counts=Mock(), released=lambda: {"commit": "a"}, remember=Mock(), live_page=lambda: "/opt/a/page",
                                remote=lambda *_: (0, "next timer in 3000 s"), switch=lambda *_: 0,
                                healthy=Mock(side_effect=ValueError), back=Mock()), self.assertRaises(SystemExit):
                try:
                    page.live("b", 1)
                finally:
                    page.back.assert_called_once()

    def test_no_way_back_from_a_full_release(self):
        with patch.object(page, "remote", lambda command, *_: (1, "") if page.STATE in command else (0, "/nix/store/x/share/matrix-next/page")), self.assertRaises(SystemExit):
            page.back()


if __name__ == "__main__":
    unittest.main()
