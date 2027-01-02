"""Worker check regressions. No external transports."""

import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch

import service
import workers

PROGRAM = "/nix/store/" + "a" * 32 + "-worker/bin/matrix-acp-worker"
GOOD = {"gen": PROGRAM}
ROUTES = {m: dict(host=m, approved=GOOD, embedded={"/example": {}}) for m in ("one", "two")}
REQUESTS = {m: ["gen"] for m in ROUTES}


class GuardRepair(unittest.TestCase):
    def test_off_and_automatic_off(self):
        for auto in (False, True):
            for failure in (TimeoutError("offline"), ValueError("missing worker-pins.json")):
                state = dict(kind="service", added=[] if auto else ["x"])
                config = dict(page="/page")
                if not auto:
                    config["x"] = True
                commands = []

                def proof(*args):
                    if "x" in config:
                        raise failure
                    return "proof"

                def submit(cmd, data):
                    commands.append(cmd)
                    config.clear()
                    config.update(pending)
                    return 0, ""

                pending = {}
                with (
                    patch.multiple(
                        service.page,
                        released=lambda: state,
                        remember=lambda _: None,
                        worker_proof=proof,
                        healthy=lambda *_: ["red"],
                        local=lambda _: None,
                        when_quiet=lambda change, _: change(),
                        before_change=Mock(),
                    ),
                    patch.multiple(
                        service,
                        asked=lambda _: "sha",
                        remote=submit,
                        live_config=lambda: dict(config),
                        put=lambda obj, _: (pending.clear(), pending.update(obj)),
                    ),
                ):
                    if auto:
                        with self.assertRaisesRegex(SystemExit, "as before"):
                            service.turn_on({"x": True}, 1)
                    else:
                        service.turn_off(["x"])
                    self.assertEqual(config, {"page": "/page"})
                    self.assertIn("setting.sh off-", commands[-1])

    def test_host_off_account_removes_one_account_alone(self):
        kit = Path(__file__).resolve().parent / "kit"
        live = {"page": "p", "accounts": {"a": {"m": 1}, "b": {"m": 2}}, "plugins": [{"digest": "a"}, {"digest": "b"}],
                "provider_kinds": {"a": "x", "b": "y"}, "floors": {"h": {"path": "f"}}, "machine_browsers": {"a": "one", "b": "two"},
                "memory_backend": {"url": "u", "bindings": {"a": "k", "b": "l"}}, "memory_defaults": {"a": {}, "b": {}}}
        gone = {**live, "accounts": {"a": {"m": 1}}, "plugins": [{"digest": "a"}], "provider_kinds": {"a": "x"}, "floors": {},
                "machine_browsers": {"a": "one"}, "memory_backend": {"url": "u", "bindings": {"a": "k"}}, "memory_defaults": {"a": {}}}
        wrong = [live, {**gone, "accounts": {}}, {**gone, "accounts": {"a": {"m": 3}}}, {**gone, "accounts": {"c": {}}}, {**gone, "page": "q"},
                 {**gone, "new": 1}, {**gone, "memory_backend": {"url": "v", "bindings": {"a": "k"}}}, {**gone, "provider_kinds": {"a": "y"}},
                 {**gone, "plugins": [{"digest": "c"}]}, {k: v for k, v in gone.items() if k != "floors"}]
        for wanted in (gone, *wrong):
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                (root / "setting.sh").write_bytes((kit / "setting.sh").read_bytes())
                (root / "common.sh").write_text((kit / "common.sh").read_text() + """
E=$ROOT H=$ROOT MARK=$ROOT/mark
lock() { :; }
page_pending() { return 1; }
id() { echo 0; }
stat() { echo 600:0; }
check_places() { echo admitted; exit 0; }
""")
                (root / "service.json").write_text(json.dumps(live))
                (root / "service.set-off-account-1.json").write_text(json.dumps(wanted))
                sha = hashlib.sha256((root / "service.json").read_bytes()).hexdigest()
                # No evidence of any worker, as when its Machine is away.
                r = subprocess.run(["bash", root / "setting.sh", "off-account-1", sha, "--busy"], text=True, input="{}\n",
                                   capture_output=True, env=dict(os.environ, ROOT=tmp))
                self.assertEqual("admitted" in r.stdout, wanted is gone, (wanted, r))

    def test_a_machine_of_a_user_without_a_login(self):
        with patch.object(subprocess, "check_output", return_value=b'["head", {}]') as run:
            self.assertEqual(workers.observed({"host": "far", "user": "its-user", "embedded": {}}), ["head", {}])
            self.assertEqual(run.call_args.args[0][-5:], ["far", "cd / && sudo -n -u its-user env XDG_RUNTIME_DIR=/run/user/$(id -u its-user)",
                                                          "python3", "-IB", "-"])
            for user in ("a b", "$(x)", "-u"):
                with self.assertRaisesRegex(ValueError, "invalid user"):
                    workers.observe("far", None, user)

    def test_host_off_only_removes(self):
        kit = Path(__file__).resolve().parent / "kit"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "setting.sh").write_bytes((kit / "setting.sh").read_bytes())
            (root / "common.sh").write_text(
                (kit / "common.sh").read_text()
                + """
E=$ROOT H=$ROOT MARK=$ROOT/mark
lock() { :; }
page_pending() { return 1; }
id() { echo 0; }
stat() { echo 600:0; }
check_places() { echo admitted; exit 0; }
"""
            )
            old = root / "service.json"
            old.write_text('{"page":"p","x":true,"y":1}')
            sha = hashlib.sha256(old.read_bytes()).hexdigest()
            for obj, ok in [
                ({"page": "p", "y": 1}, True),
                ({"page": "p", "y": True}, False),
                ({"page": "new"}, False),
                ({"page": "p", "new": 1}, False),
            ]:
                f = root / "service.set-off-1.json"
                f.write_text(json.dumps(obj))
                f.chmod(0o600)
                r = subprocess.run(
                    ["bash", root / "setting.sh", "off-1", sha, "--busy"],
                    text=True,
                    input="",
                    capture_output=True,
                    env=dict(os.environ, ROOT=tmp),
                )
                self.assertEqual("admitted" in r.stdout, ok, r)
                if ok:
                    self.assertIn("WARNING", r.stderr)

    def test_host_undo_of_accounts_restores_only_what_was_there(self):
        kit = Path(__file__).resolve().parent / "kit"
        before = {"page": "p", "accounts": {"a": 1}, "provider_kinds": {"old": "k"}}
        live = {"page": "p", "accounts": {}, "provider_kinds": {"old": "k", "new": "k"}}
        undone = dict(before, provider_kinds=live["provider_kinds"])
        # With a service that answers, work is accepted. Without one there is no copy to ask.
        for wanted, up, said in ((undone, 1, "QUIET --busy"), (undone, 0, "no fresh copy"), (live, 1, "only restore")):
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                (root / "setting.sh").write_bytes((kit / "setting.sh").read_bytes())
                (root / "common.sh").write_text((kit / "common.sh").read_text() + """
E=$ROOT H=$ROOT MARK=$ROOT/mark
lock() { :; }
page_pending() { return 1; }
id() { echo 0; }
stat() { echo 600:0; }
preflight() { echo "MODE $4"; }
health() { return $((1-UP)); }
answers() { return $((1-UP)); }
quiet() { echo "QUIET $1"; }
window() { echo ADMITTED; exit 9; }
""")
                for name, obj in (("service.json", live), ("service.set-undo-accounts-1.json", wanted), ("service.before-accounts-1.json", before)):
                    (root / name).write_text(json.dumps(obj))
                sha = hashlib.sha256((root / "service.json").read_bytes()).hexdigest()
                r = subprocess.run(["bash", root / "setting.sh", "undo-accounts-1", sha, "--busy"], text=True, input="",
                                   capture_output=True, env=dict(os.environ, ROOT=tmp, UP=str(up)))
                self.assertIn(said, r.stdout)
                self.assertEqual("MODE return" in r.stdout and "ADMITTED" in r.stdout, wanted is undone, r)
                # Refused for the upload, it can be tried again under the same name.
                self.assertFalse((root / "service.before-undo-accounts-1.json").exists())

    def test_unknown_and_missing_candidate(self):
        with patch.object(workers, "observe", side_effect=lambda host, *_: (host, {"fallback": PROGRAM})):
            with self.assertRaises(ValueError):
                workers.machine_change(ROUTES, REQUESTS, {"one": {"fallback": PROGRAM}})
        import resident_probe

        with tempfile.TemporaryDirectory() as tmp:
            proc = Path(tmp)
            (proc / "exe").symlink_to("/unknown")
            with self.assertRaisesRegex(ValueError, "unknown"):
                resident_probe.registrations(proc, "fallback", PROGRAM, {"/different": {}})

    def test_a_setting_that_closes_the_way_back_needs_it_in_the_release_before(self):
        name = "cache_renewal"
        for known in (False, True):
            for how in ("on", "live"):
                live = dict(page="/page", plugins=[], other=1)
                if how == "live":
                    live[name] = False
                state = dict(kind="service", commit="base", old="before", new="now", before="b", added=["other"])
                stored, commands = {}, []

                def remote(command, *_):
                    commands.append(command)
                    if "check_config" in command:
                        self.assertIn(" before " if how == "on" else " now ", command)
                        config = next(c for n, c in stored.items() if n in command)
                        self.assertIs(config[name], True)
                        self.assertEqual("other" in config, how == "live")
                        return (0, "") if known else (2, "candidate configuration rejected")
                    if "setting.sh" in command or "test -d" in command:
                        raise StopIteration
                    return 0, ""

                with tempfile.TemporaryDirectory() as tmp, patch.multiple(
                    service.page,
                    released=lambda: state,
                    before_change=Mock(),
                    worker_proof=lambda *_: "",
                    when_quiet=lambda change, _: change(),
                ), patch.multiple(
                    service,
                    KEEP=Path(tmp),
                    tested=lambda *_: None,
                    current=lambda: "now",
                    manifest=lambda label: dict(service="/" + label),
                    live_config=lambda: dict(live),
                    asked=lambda *_: "sha",
                    remote=remote,
                    put=lambda config, file: stored.update({file: config}),
                ), self.subTest(how=how, known=known):
                    (Path(tmp) / "next").mkdir()
                    (Path(tmp) / "next/from.json").write_text(json.dumps(dict(commit="c", base="base", old="now")))
                    with self.assertRaises(StopIteration if known else SystemExit) as end:
                        if how == "on":
                            service.turn_on({name: True}, 1)
                        else:
                            service.live("next", 1, values={name: True})
                    self.assertTrue(any("check_config" in c for c in commands))
                    if not known:
                        self.assertIn("way back", str(end.exception))

    def test_the_release_before_is_asked_without_a_provider_it_does_not_know(self):
        row = dict(provider="matrix-pi-deepseek", one_sign_in="pi", provider_policy="/opt/matrix-next/provider/pi/grant.json")
        live = dict(page="/page", plugins=[dict(directory="/opt/matrix-next/provider/pi/pack", digest="pi")],
                    provider_kinds=dict(pi="deepseek"), accounts={"pi": row, "pi-far": row})
        state, stored = dict(kind="service", commit="base", old="before", new="now", before="b"), []
        with patch.object(service.page, "released", lambda: state), patch.multiple(
            service, manifest=lambda label: dict(service="/" + label), live_config=lambda: live,
            host_source=lambda *_: '("grok", "xai-account")', put=lambda config, _: stored.append(config),
            remote=lambda command, *_: (2, "asked") if "check_config" in command else (0, ""),
        ), self.assertRaisesRegex(SystemExit, "asked"):
            service.turn_on({"cache_renewal": True}, 1)
        self.assertEqual(stored, [dict(page="/page", plugins=[], provider_kinds=dict(pi="deepseek"), accounts={}, cache_renewal=True)])

    def test_slow_copy_precedes_rehearsal_evidence(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "new"
            out.mkdir()
            (out / "from.json").write_text(json.dumps(dict(commit="new", base="base", old="old")))
            clock = [0]

            def counts():
                clock[0] += 186
                return {}

            def asked(command, proof=None):
                if "rehearse.py" in command:
                    self.assertEqual(proof, 186)
                    raise StopIteration
                return ""

            with (
                patch.multiple(
                    service.page,
                    released=lambda: dict(commit="base"),
                    counts=counts,
                    asked=lambda _: "5000",
                    told=dict(blocked=False).copy,
                    log=lambda _: [],
                    worker_proof=lambda *_: clock[0],
                ),
                patch.multiple(
                    service,
                    KEEP=Path(tmp),
                    tested=lambda *_: None,
                    current=lambda: "old",
                    live_config=lambda: dict(plugins=[]),
                    remote=lambda *_: (0, ""),
                    asked=asked,
                    put=lambda *_: None,
                    recheck=lambda *_: None,
                    manifest=lambda _: dict(service="s"),
                ),
                self.assertRaises(StopIteration),
            ):
                service.live("new", 1)

    def test_unknown_build_and_two_outages_cannot_be_overridden(self):
        with tempfile.TemporaryDirectory() as tmp:
            for code in (1, 75, 255):
                with patch.object(
                    workers, "observe", side_effect=subprocess.CalledProcessError(code, ["probe"])
                ):
                    with self.assertRaises((subprocess.CalledProcessError, ValueError)):
                        workers.machine_change(
                            ROUTES, REQUESTS, {"one": GOOD}, override="one=gen", keep=Path(tmp)
                        )
                self.assertFalse((Path(tmp) / "worker-overrides.jsonl").exists())

    def test_named_machine_repair_override(self):
        for away in ("one", "two"):

            def probe(host, *_):
                if host == away:
                    raise subprocess.CalledProcessError(75 if host == "one" else 255, ["probe"])
                return host, GOOD

            with tempfile.TemporaryDirectory() as tmp, patch.object(workers, "observe", probe):

                def run(name, candidate=GOOD):
                    return workers.machine_change(
                        ROUTES, REQUESTS, {"one": candidate}, override=name, keep=Path(tmp)
                    )

                for name in (None, away + "=wrong", ("one" if away == "two" else "two") + "=gen"):
                    with self.assertRaises(ValueError):
                        run(name)
                with self.assertRaises(ValueError):
                    run(away + "=gen", {"wrong": PROGRAM})
                self.assertFalse((Path(tmp) / "worker-overrides.jsonl").exists())
                proof = run(away + "=gen")
                self.assertNotIn("running", proof["machines"][away])
                entry = json.loads((Path(tmp) / "worker-overrides.jsonl").read_text())
                self.assertEqual(entry["override"], away + "=gen")
