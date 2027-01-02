"""python3 next/release/test_page.py: what is refused, and that the undo changes the page alone."""
import json
import os
import runpy
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).parent))
import page
import service


class Test(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch.object(page, "worker_proof", return_value="fixture"))
        self.enterContext(patch.object(service, "pack_digest", return_value=None))

    def test_page_reader_across_service_move(self):
        for crate in ("service", "service-core"):
            path = f"next/crates/{crate}/src/host/page.rs"
            with patch.object(service, "run", side_effect=[path, "reader"]) as run:
                self.assertEqual(service.page_reader("before"), "reader")
                run.assert_called_with("git", "show", f"before:{path}")

    def test_effective_page_and_original_metadata(self):
        slot = "/opt/matrix-next/page-updates/" + "a" * 64
        calls = []
        def copy(*args):
            calls.append(args)
            if args[0] == "rsync":
                Path(args[-1], "index.html").write_text("effective")
        with tempfile.TemporaryDirectory() as home, patch.multiple(
                page, KEEP=Path(home), run=copy,
                asked=lambda command: page.PAGES + "/base/page" if command.endswith("/source") else "original"):
            effective = page.local(slot + "/payload")
            self.assertEqual((effective / "index.html").read_text(), "effective")
            self.assertEqual(page.beside(slot + "/payload", "commit"), "original")
            self.assertIn("ovh:" + slot + "/payload/", calls[0])
            self.assertEqual(page.local(slot + "/payload"), effective)
            self.assertEqual(len(calls), 2)

    def test_service_back_returns_later_page_before_switch(self):
        state = dict(new="new", old="old", before="base", page="/opt/matrix-next/pages/base/page")
        host = dict(page="/opt/matrix-next/pages/later/page", component_updates="/updates", plugins=[])
        events = []
        def change(target, previous):
            self.assertEqual(previous, host["page"])
            events.append("page")
            host["page"] = target
        with patch.multiple(page, live_page=lambda: host["page"], alone=change, remember=Mock()), patch.multiple(
                service, current=lambda: "new", manifest=lambda label: {"service": "/" + label},
                live_config=lambda: host.copy(), put=lambda cfg, name: events.append(cfg["page"]),
                remote=lambda command, stdin=None: (1, "") if "test -e" in command else (0, "BACK")):
            service.back(state)
        self.assertEqual(events, ["page", state["page"]])

    def test_service_back_leaves_out_an_account_the_service_before_refuses(self):
        def account(scope, provider):
            return {name: dict(provider=provider, one_sign_in=scope, provider_policy=f"/opt/matrix-next/provider/{scope}/grant.json")
                    for name in (scope, scope + "-far")}
        packs = {scope: dict(directory=f"/opt/matrix-next/provider/{scope}/pack", digest=scope) for scope in ("pi", "grok")}
        live = dict(page="/page", plugins=list(packs.values()), provider_kinds=dict(pi="deepseek", grok="grok"),
                    accounts=account("pi", "matrix-pi-deepseek") | account("grok", "grok"))
        sent = []
        with patch.multiple(page, released=lambda: {}, return_proof=Mock(return_value="{}"), remember=Mock()), patch.multiple(
                service, current=lambda: "new", manifest=lambda label: {"service": "/" + label}, live_config=lambda: live,
                host_source=lambda rev, name: {"page.rs": service.LIST, "login/shared.rs": '("grok", "xai-account")'}[name], put=lambda cfg, name: sent.append(cfg),
                remote=lambda command, stdin=None: (0, "")):
            service.back(dict(new="new", old="old", before="base"))
        # Asked about first, then used.
        self.assertEqual(sent, 2 * [live | dict(plugins=[packs["grok"]], accounts=account("grok", "grok"))])

    def test_back_leaves_the_page_alone_while_a_key_is_left(self):
        row = dict(provider="matrix-pi-deepseek", one_sign_in="pi", provider_policy="/opt/matrix-next/provider/pi/grant.json")
        live = dict(page="/new", plugins=[dict(directory="/opt/matrix-next/provider/pi/pack", digest="pi")],
                    provider_kinds=dict(pi="deepseek"), accounts={"pi": row, "pi-far": row})
        for left in (True, False):
            order = []

            def remote(command, stdin=None):
                if "signed_out" in command:
                    order.append("asked")
                    return (1, "pi: still signed in") if left else (0, "")
                if "back.sh" in command:
                    order.append("back")
                return 0, ""
            with self.subTest(left=left), patch.multiple(
                    page, released=lambda: {}, return_proof=Mock(return_value="{}"), remember=Mock(), source=lambda p: p,
                    live_page=lambda: "/new", switch=lambda *_, **__: order.append("page")), patch.multiple(
                    service, current=lambda: "new", manifest=lambda label: {"service": "/" + label}, live_config=lambda: live,
                    host_source=lambda rev, name: {"page.rs": service.LIST, "login/shared.rs": '("grok", "xai-account")'}[name],
                    put=Mock(), remote=remote, asked=lambda *_: ""):
                state = dict(new="new", old="old", before="base", page="/old")
                if left:
                    with self.assertRaisesRegex(SystemExit, "still signed in"):
                        service.back(state)
                else:
                    service.back(state)
            self.assertEqual(order, ["asked"] if left else ["asked", "page", "back"])

    def test_accounts_need_a_provider_that_the_service_before_knows(self):
        row = dict(provider="matrix-pi-deepseek", one_sign_in="pi", provider_policy="/opt/matrix-next/provider/pi/grant.json")
        live = dict(page="/page", plugins=[], provider_kinds={}, accounts={}, other=1)
        wanted = live | dict(plugins=[dict(directory="/opt/matrix-next/provider/pi/pack", digest="pi")],
                             provider_kinds=dict(pi="deepseek"), accounts={"pi": row, "pi-far": row})
        for source, file, refusal in (('("grok", "xai-account")', wanted, "one service release later"),
                                      ('("matrix-pi-deepseek", "api-key")', wanted | dict(other=2), "other"),
                                      ('("matrix-pi-deepseek", "api-key")', wanted, None)):
            sent = []
            with self.subTest(refusal=refusal), patch.multiple(
                    page, released=lambda: dict(kind="service", old="old", new="new", before="base"), before_change=Mock(),
                    local=Mock(), healthy=Mock(return_value=[])), patch.multiple(
                    service, live_config=lambda: live, host_source=lambda *_: source,
                    setting=lambda name, change, minutes, **_: sent.append(change(live))):
                made = service.sharing().made_from(live, file)
                if refusal:
                    with self.assertRaisesRegex(SystemExit, refusal):
                        service.accounts(file, made, 1)
                else:
                    service.accounts(file, made, 1)
            self.assertEqual(sent, [] if refusal else [wanted])

    def test_an_outdated_accounts_candidate_is_refused(self):
        row = dict(provider="deepseek-harness", one_sign_in="ds", admitted=True)
        live = dict(page="/page", plugins=[], provider_kinds={}, accounts={"ds": row, "ds-far": row})
        with tempfile.TemporaryDirectory() as folder:
            config, candidate = Path(folder, "live.json"), Path(folder, "candidate.json")
            config.write_text(json.dumps(live))
            tool = Path(service.__file__).parents[1] / "install/paid/share-providers/share.py"
            subprocess.run([sys.executable, "-B", tool, "close", config, candidate, "--scope", "ds"], check=True, stdout=subprocess.PIPE)
            wanted, made = json.loads(candidate.read_text()), json.loads(Path(f"{candidate}.from").read_text())
        sent = Mock()
        for now, record in ((live | dict(accounts=live["accounts"] | {"new": row}), made), (live, None)):
            with patch.multiple(service, live_config=lambda: now, setting=sent), self.assertRaisesRegex(SystemExit, "not made from"):
                service.accounts(wanted, record, 1)
        sent.assert_not_called()
        with patch.multiple(service, live_config=lambda: live, setting=sent, under=lambda: dict(before="b"), keeps_return=Mock()), patch.multiple(
                page, before_change=Mock(), local=Mock(), healthy=Mock(return_value=[])):
            service.accounts(wanted, made, 1)
        sent.assert_called_once()

    def test_faulty_accounts_go_back_while_somebody_works_or_are_named_live(self):
        was = dict(page="/page", plugins=[], provider_kinds={"old": "deepseek"}, accounts={})
        wanted = was | dict(provider_kinds={"old": "deepseek", "new": "deepseek"}, accounts={"new": {}})
        # A write under way is waited for. What the host cannot do is told as it is.
        for codes, end in (([2, 0], "as before"), ([1], "STILL LIVE")):
            host, put, tries = dict(was), {}, list(codes)

            def remote(command, stdin=None):
                if "setting.sh accounts-" in command:
                    self.assertNotIn("--busy", command)
                else:
                    self.assertRegex(command, "setting.sh undo-accounts-.* --busy$")
                    if code := tries.pop(0):
                        return code, ""
                host.clear()
                host.update(put["config"])
                return 0, "SET"
            with self.subTest(codes=codes), patch.multiple(
                    page, before_change=Mock(), local=Mock(), healthy=Mock(return_value=["red"]), worker_proof=lambda *_: "{}",
                    when_quiet=lambda change, _: change()), patch.multiple(
                    service, live_config=lambda: dict(host), remote=remote, asked=lambda *_: "sha", under=lambda: dict(before="b"),
                    keeps_return=Mock(), put=lambda config, _: put.update(config=config)), patch.object(
                    service.time, "sleep"), self.assertRaisesRegex(SystemExit, end):
                service.accounts(wanted, service.sharing().made_from(was, wanted), 1)
            self.assertEqual(tries, [])
            # The kind stays, for a session that somebody started meanwhile.
            self.assertEqual(host, wanted if codes == [1] else wanted | dict(accounts={}))

    def test_refuses_everything_but_the_page(self):
        self.assertEqual(page.outside(["next/gui/line.ts", "web/shown.ts", "web/src/App.tsx", "next/install/phone-guard.ts",
                                       "tests/session-choice/select.mts", "next/release/page.py",
                                       # Only assemble.py imports them, and only to put a page together.
                                       "next/install/bundle/release.py", "next/install/bundle/history.py", "next/install/test_bundle.py"]), [])
        for path in ("next/crates/service-core/src/http.rs", "next/contract/commands.generated.ts", "next/install/matrix-next.service",
                     "next/install/login-guard.ts", "next/gui/signIn.ts", "components/server/src/a.rs", "flake.nix", "next/Cargo.lock"):
            self.assertEqual(page.outside([path]), [path])

    def test_a_small_repair_leaves_worker_store_and_start_alone(self):
        self.assertIsNone(page.too_much({"web/src/composerExpand.ts": "", "next/gui/link.ts": "", "tests/session-choice/select.mts": "caches.open()",
                                         **{f"web/src/a{n}.test.ts": "" for n in range(9)}}))
        for name, text in (("web/public/sw.js", ""), ("next/gui/off-worker.js", ""), ("next/gui/queue.ts", ""), ("web/src/store/rows.ts", ""),
                           ("web/src/main.tsx", ""), ("web/index.html", ""), ("next/install/start-guard.js", ""), ("web/src/other.ts", "await caches.open(name)")):
            self.assertIn(name, page.too_much({name: text}))
        self.assertIn("6 files", page.too_much({f"web/src/a{n}.ts": "" for n in range(6)}))

    def test_an_unsteady_case_is_kept_and_named_again(self):
        with tempfile.TemporaryDirectory() as home, patch.object(page, "KEEP", Path(home)), patch.object(page, "step") as step:
            page.unsteady([("webkit-phone link", "late")], "a" * 40)
            page.unsteady([], "b" * 40)
            self.assertIn("webkit-phone link: 1 times", step.call_args.args[0])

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

    def test_copies_of_killed_checks_go_and_used_ones_stay(self):
        names = [".rehearsal-ab12_cde", ".sixteenth-check-ab12cd_3", ".read-ab12cd_4"]
        tool = runpy.run_path(str(Path(page.__file__).parent / "kit/leftovers.py"))
        main, scope = tool["main"], tool["main"].__globals__
        for used, stays in (([], []), (["service --config HOME/.rehearsal-ab12_cde/x"], names[:1]), (["HOME/.read-ab12cd_4/ledger.sqlite"], names[2:]),
                            (["ReadWritePaths=HOME/.sixteenth-check-ab12cd_3"], names[1:2]), (["python3 -I /opt/matrix-next/kit/rehearse.py a b"], names),
                            (["bash /var/tmp/matrix-next-sixteenth-tools/back.sh"], names),
                            (["python3 -I reader.py a b c d"], names), (["sudo python3 -IB /opt/matrix-next/kit/leftovers.py"], [])):
            with self.subTest(used), tempfile.TemporaryDirectory() as home:
                for name in [*names, "pages", ".read-me", ".read-settings", "kit"]:
                    os.mkdir(f"{home}/{name}")
                    Path(home, name, "ledger.sqlite").touch()
                Path(home, names[0], "component.sock").touch()
                Path(home, ".read-settings/notes").touch()
                os.symlink(f"{home}/pages", f"{home}/.read-linkto12")
                with patch.dict(scope, HOME=Path(home), running=lambda: [x.replace("HOME", home) for x in used]), patch("builtins.print"):
                    main()
                self.assertEqual({p.name for p in Path(home).iterdir()}, {*stays, "pages", ".read-me", ".read-settings", "kit", ".read-linkto12"})
                self.assertTrue(Path(home, "pages/ledger.sqlite").exists())

    def test_the_service_lane(self):
        self.assertEqual(service.outside(["next/crates/service-mcp/src/host/mcp/help.rs", "next/crates/service/tests/join/gateway.rs"]), [])
        for path in ("next/gui/line.ts", "next/crates/machine-link/src/lib.rs", "next/crates/service-core/src/host/login.rs", "next/Cargo.lock"):
            self.assertEqual(service.outside([path]), [path])
        queue = "next/crates/service-mcp/src/host/mcp/control/queue.rs"
        self.assertEqual((service.outside([queue]), service.outside([queue], [queue])), ([queue], []))
        now = {"page": "/p/page", "places": 8, "plugins": [{"directory": "/a/session", "replay": "/a/replay", "digest": "d"}]}
        new = service.moved(now, "/a", "/b")
        self.assertEqual(new, {"page": "/p/page", "places": 8, "plugins": [{"directory": "/b/session", "replay": "/b/replay", "digest": "d"}]})
        self.assertEqual(service.moved(new, "/b", "/a"), now)
        # A release with its own session Pack: both ways name the Pack that lies there, and no other Pack changes.
        other = {"directory": "/a/provider", "digest": "p"}
        two = {"plugins": [*now["plugins"], other]}
        there = service.moved(two, "/a", "/b", "f")
        self.assertEqual([p["digest"] for p in there["plugins"]], ["f", "p"])
        self.assertEqual(service.moved(there, "/b", "/a", "d"), two)
        own = {"plugins": [{"directory": "/opt/matrix-next/provider/3.7.28-one-signin/pack", "digest": "e"}, now["plugins"][0]]}
        self.assertEqual(service.moved(own, "/a", "/b")["plugins"], [own["plugins"][0], {"directory": "/b/session", "replay": "/b/replay", "digest": "d"}])
        for other in ("/c/provider", "/opt/matrix-next/releases/x/provider"):
            with self.assertRaises(SystemExit):
                service.moved({"plugins": [{"directory": other}]}, "/a", "/b")
        kept = {"account": {"policy": {"gap": 5, "on": True}}, "x": 1}
        new, before = service.changed(kept, {"account.policy.gap": 1})
        self.assertEqual((new, before), ({"account": {"policy": {"gap": 1, "on": True}}, "x": 1}, {"account.policy.gap": 5}))
        self.assertEqual(service.changed(new, before)[0], kept)
        for path, value in (("account.policy.none", 1), ("none.gap", 1), ("account.policy.gap", "1"), ("account.policy.on", 1)):
            with self.assertRaises(SystemExit):
                service.changed(kept, {path: value})

    def test_new_settings_go_out_again_with_the_service(self):
        kept = {"page": "/p", "uploads": True}
        new = service.opened(kept, {"agent_messages": True})
        self.assertEqual((new, service.closed(new, ["agent_messages"])), ({**kept, "agent_messages": True}, kept))
        for change in (lambda: service.opened(kept, {"uploads": False}), lambda: service.closed(kept, ["agent_messages"])):
            with self.assertRaises(SystemExit):
                change()
        below = {"commit": "b", "kind": "service", "new": "n", "old": "o", "before": "a", "page": "/p"}
        for state in (dict(below), {"commit": "c", "kind": "page", "before": "b", "under": dict(below)}):
            files, saved = {}, []
            with self.subTest(state["kind"]), patch.multiple(page, live_page=lambda: "/p", released=lambda: state, remember=saved.append):
                service.note(state, ["agent_messages"])
                self.assertEqual(service.under(), {**below, "added": ["agent_messages"]})
                with patch.multiple(service, current=lambda: "n", manifest=lambda _: {"service": "/s"}, live_config=lambda: {**new, "plugins": []},
                                    put=lambda config, name: files.update({name: config}), remote=lambda *_: (0, ""), run=lambda *_: "the older page.rs"):
                    with self.assertRaises(SystemExit):      # the page beside its list needs the newer program
                        service.back(service.under())
                    self.assertEqual(files, {})
                    service.remote = lambda command, *_: (int("test -e" in command), "")
                    service.back(service.under())
                self.assertEqual(files, {"service.of-o.json": {**kept, "plugins": []}})

    def test_only_a_commit_with_green_tests_goes_live(self):
        with tempfile.TemporaryDirectory() as home:
            out = Path(home) / "x"
            out.mkdir()
            (out / "from.json").write_text(json.dumps({"commit": "new", "base": "old", "old": "r"}))
            good = {"commit": "new", "base": "old", "green": True}
            remote = Mock(side_effect=AssertionError("ovh was touched"))
            for record in (None, {**good, "green": False}, {**good, "commit": "other"}, {**good, "base": "other"}):
                with self.subTest(record), patch.multiple(service, KEEP=Path(home), remote=remote, asked=remote, run=remote), self.assertRaises(SystemExit):
                    (out / "tested.json").write_text(json.dumps(record)) if record else None
                    service.live("x", 1)
            (out / "tested.json").write_text(json.dumps(good))
            service.tested(out, "new", "old")

    def test_a_check_that_cannot_be_made_goes_back(self):
        with tempfile.TemporaryDirectory() as home:
            out = Path(home) / "b"
            (out / "page").mkdir(parents=True)
            (out / "tried").touch()
            (out / "commit").write_text("b")
            (out / "was").write_text("/opt/a/page")
            with patch.multiple(page, KEEP=Path(home), near=Mock(), run=Mock(), before_change=Mock(), released=lambda: {"commit": "a"}, remember=Mock(), live_page=lambda: "/opt/a/page",
                                remote=lambda *_: (0, "next timer in 3000 s"), switch=lambda *_: 0,
                                healthy=Mock(side_effect=ValueError), back=Mock()), self.assertRaises(SystemExit):
                try:
                    page.live("b", 1)
                finally:
                    page.back.assert_called_once()

    def test_a_release_does_not_wait_for_guangzhou(self):
        for error in (subprocess.TimeoutExpired("rsync", 300), subprocess.CalledProcessError(255, "rsync"), OSError("no rsync")):
            with patch.object(page, "run", side_effect=error), patch.object(page, "step") as said:
                page.near(Path("/pages/x/page"))
            self.assertIn("WARNING", said.call_args[0][0])

    def test_the_service_under_a_page_can_still_be_taken_back(self):
        service_state = {"commit": "b", "kind": "service", "new": "n", "old": "o", "before": "a"}
        with patch.object(page, "released", lambda: {"commit": "c", "kind": "page", "before": "b", "under": service_state}):
            self.assertEqual(service.under(), service_state)
            kept = Mock()
            pages = iter(["/p/c/page", "/p/b/page"])
            with patch.multiple(page, live_page=lambda: next(pages), beside=lambda *_: "/p/b/page", switch=lambda *_, **__: 0, remember=kept):
                page.back()
            kept.assert_called_once_with(service_state)
        with patch.object(page, "released", lambda: {"commit": "c", "kind": "page", "before": "b"}), self.assertRaises(SystemExit):
            service.under()

    def test_no_way_back_from_a_full_release(self):
        with patch.object(page, "remote", lambda command, *_: (1, "") if page.STATE in command else (0, "/nix/store/x/share/matrix-next/page")), self.assertRaises(SystemExit):
            page.back()


if __name__ == "__main__":
    unittest.main()
