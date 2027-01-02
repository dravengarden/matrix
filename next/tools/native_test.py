"""Selection, receipts, build history. Run from next/ with python3 -B tools/native_test.py."""
import hashlib
import json
import os
from contextlib import contextmanager
from pathlib import Path
import re
import select
import shutil
import subprocess
import sys
import tempfile
import unittest
from threading import Event
import time
from unittest.mock import patch

import build_log
import native
import warm


def package(name, *dependencies):
    return dict(name=name, manifest_path=str(Path.cwd() / "crates" / name / "Cargo.toml"),
                dependencies=[dict(name=d) for d in dependencies])


class Native(unittest.TestCase):
    packages = [package("bottom"), package("service", "bottom", "matrix-config"),
                package("cli", "service"), package("other")]

    @contextmanager
    def ram(self, free=2**40, **change):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, TMPDIR="/disk"), \
                patch.multiple(native, **{"PLAIN": False, **change}), \
                patch.object(native.shutil, "disk_usage") as usage:
            usage.return_value.free = free
            yield Path(tmp) / "ram"
            self.assertEqual(os.environ["TMPDIR"], "/disk")

    def test_scratch_ends_with_its_run(self):
        with self.ram() as root:
            with self.assertRaises(SystemExit), native.scratch(root) as kind:
                if kind != "ram":
                    self.skipTest("too little memory")
                self.assertEqual([str(p) for p in root.iterdir()], [os.environ["TMPDIR"]])
                raise SystemExit(1)
            self.assertEqual(list(root.iterdir()), [])
        with self.ram(free=2**30) as root, self.assertRaisesRegex(OSError, "of the check"), native.scratch(root):
            raise OSError("of the check")

    def test_scratch_gives_memory_back_first(self):
        # A killed run keeps its directory. What decides against RAM comes later.
        for free, plain, kind in [(2**40, True, "disk"), (2**30, False, "disk"), (2**40, False, "ram")]:
            with self.subTest(free=free, plain=plain), self.ram(free, PLAIN=plain) as root:
                (root / "killed/ledger").mkdir(parents=True)
                (root / str(os.getpid())).mkdir()  # a number says nothing
                with native.scratch(root) as got:
                    if kind == "ram" and got != kind:
                        self.skipTest("too little memory")
                    self.assertEqual(got, kind)
                    self.assertEqual(len(list(root.iterdir())), got == "ram")

    def test_scratch_of_a_live_run_survives_any_pid_namespace(self):
        other = ("import sys; sys.path.insert(0, 'tools'); import native; from pathlib import Path\n"
                 "with native.scratch(Path(sys.argv[1])) as kind: print(kind)")
        hidden = ["unshare", "--user", "--map-root-user", "--pid", "--fork", "--mount-proc"]
        if subprocess.run([*hidden, "true"], capture_output=True).returncode:
            hidden = []  # then at least another process
        with self.ram() as root, native.scratch(root) as kind:
            if kind != "ram":
                self.skipTest("too little memory")
            own = Path(os.environ["TMPDIR"])
            (own / "ledger").touch()
            said = subprocess.run([*hidden, sys.executable, "-B", "-c", other, root], check=True,
                                  capture_output=True, text=True)
            self.assertIn(said.stdout, ("ram\n", "disk\n"))
            self.assertTrue((own / "ledger").exists())
            self.assertEqual(list(root.iterdir()), [own])

    def test_warm_build_is_copied_once_and_never_taken_from_a_user(self):
        with tempfile.TemporaryDirectory() as tmp:
            home, top = Path(tmp) / "home", Path(tmp) / "tree"
            for name in ("golden", "trees", "mount"):
                (home / name).mkdir(parents=True)
            (top / "next").mkdir(parents=True)
            subprocess.run("git init -q . && git -c user.name=t -c user.email=t@t commit -q --allow-empty -m t",
                           shell=True, cwd=top, check=True)

            def golden(time):
                made = home / "golden" / f"{time}-{warm.git(top, 'rev-parse', 'HEAD')}"
                made.mkdir()
                (made / "warm.json").write_text("{}")
                (made / "unit").write_text(time)
            golden("1")
            unit = warm.build(top) / "unit"
            try:
                used = warm.prepare(home, top)
                if not unit.exists():
                    self.skipTest("no reflink here")
                unit.write_text("own")
                with patch.object(warm, "OWN", -1):
                    warm.sweep(home)
                    golden("2")
                    os.close(warm.prepare(home, top))
                    self.assertEqual(unit.read_text(), "own")
                    os.close(used)
                    os.close(warm.prepare(home, top))
                    self.assertEqual(unit.read_text(), "2")
                    warm.sweep(home)
                self.assertFalse(unit.exists())
            finally:
                shutil.rmtree(top)

    def test_a_program_outside_the_mount_gives_its_code_and_ends_with_its_caller(self):
        with tempfile.TemporaryDirectory() as tmp:
            home, top = Path(tmp) / "home", Path(tmp) / "tree"
            home.mkdir()
            top.mkdir()
            way = warm.helper(home, top)
            outside = [sys.executable, "-B", warm.__file__, "outside", "sh", "-c"]
            env = {**os.environ, "NEXT_OUTSIDE": str(way), "SEEN": f"{home}/mount/x"}
            done = subprocess.run([*outside, 'echo "$SEEN"; exit 7'], env=env, capture_output=True, text=True)
            self.assertEqual((done.returncode, done.stdout), (7, f"{top}/x\n"))
            with subprocess.Popen([*outside, "echo $$; exec sleep 600"], env=env, stdout=subprocess.PIPE, text=True) as client:
                running = os.pidfd_open(int(client.stdout.readline()))
                client.kill()
                self.assertTrue(select.select([running], [], [], 30)[0])
                os.close(running)

    def test_reach(self):
        def pick(path, desk=False):
            return native.select(self.packages, [path], desk)[1]

        self.assertEqual(pick("next/crates/bottom/src/lib.rs", True), {"bottom"})
        self.assertEqual(pick("next/crates/bottom/src/lib.rs"), {"bottom", "service", "cli"})
        self.assertEqual(pick("components/config/src/lib.rs"), {"service", "cli"})
        self.assertEqual(pick("next/gui/page.ts"), set())
        for path in ["next/crates/gone/src/lib.rs", "next/crates/service/Cargo.toml",
                     "next/Cargo.lock", "rust-toolchain.toml", "next/contract/contract.tsp"]:
            self.assertEqual(len(pick(path)), 4)

    def test_areas(self):
        core, mcp = "next/crates/service-core/src/", "next/crates/service-mcp/src/"
        for file, area in [
                (core + "join/calls.rs", "calls"), (core + "join/calls/images.rs", "calls"),
                (core + "join/calls.sql", "calls"), (core + "join/calls_notice.rs", "calls"),
                (mcp + "host/mcp/calls/mod.rs", "calls"), (mcp + "host/mcp/help.rs", "mcp"),
                (core + "host/login/tests.rs", "accounts"), (core + "join/mod.rs", None),
                ("next/crates/service/tests/join/pausing.rs", "pausing"),
                ("next/crates/service/tests/join/waits.rs", None)]:
            self.assertEqual((native.area_of(file) or [None])[0], area, file)
        reached, kernel = native.areas({core + "join/calls.rs", core + "lib.rs", "next/gui/a.ts"})
        self.assertEqual((reached, kernel), ({"calls": {"join/calls"}}, [core + "lib.rs"]))

    def test_a_landing_runs_the_fixed_set_alone(self):
        packages = [package("service-core"), package("service-mcp", "service-core"),
                    package("service", "service-core", "service-mcp")]
        calls = "next/crates/service-core/src/join/calls.rs"
        for mode, named, ran in [("related", (), "fixed"), ("desk", (), None), ("desk", ("calls",), "calls")]:
            with patch.object(native, "git", return_value=calls), \
                    patch.object(native, "output", return_value=json.dumps(dict(packages=packages))), \
                    patch.object(native, "clean_tree", return_value=None), patch.object(native, "run"), \
                    patch.dict(os.environ, NEXT_CANDIDATE=""), \
                    patch.object(native, "staged_pack"), patch.object(native, "service_tests") as service, \
                    patch.object(native, "test_and_lint") as run:
                native.check(mode, "base", {}, [], named)
                then = run.call_args.args[4]
                if ran is None:
                    self.assertIsNone(then)
                    continue
                then()
                chosen = service.call_args.args[3]
                self.assertEqual("dispatch_across_kill" in chosen, ran == "fixed")
                self.assertEqual("binary(=joined) & test(/" in chosen, ran == "calls")
                for name in ("aside::recovery_check", "aside::recovery_interrupt", "sandboxed_program_of_an_agent"):
                    self.assertIn(name, chosen.split(" & not (")[1])

    def test_a_landing_of_recorded_texts_compares_them(self):
        """Only a landing of skills or control, which the recording holds."""
        recorded = "answers_are_those_of_the_old_matrix"
        for file, compared in [("join/skills.rs", True), ("join/skills/review.md", True),
                               ("join/control.rs", True), ("join/calls.rs", False)]:
            reached, _ = native.areas({"next/crates/service-core/src/" + file})
            self.assertEqual(recorded in native.through_service((), True, reached), compared, file)

    def test_too_many_through_the_service_are_refused(self):
        def listed(count):
            cases = {str(n): {"filter-match": {"status": "matches"}} for n in range(count)}
            cases["other"] = {"filter-match": {"status": "mismatch"}}
            return "note\n" + json.dumps({"rust-suites": {"host": {"testcases": cases}}}) + "Cache hits  0\n"

        for count in (native.MOST, native.MOST + 1):
            with patch.object(native, "output", return_value=listed(count)), patch.object(native, "staged_pack"), \
                    patch.object(native, "run") as run:
                if count > native.MOST:
                    with self.assertRaises(SystemExit):
                        native.service_tests([], [], [], "all()", ())
                    run.assert_not_called()
                else:
                    native.service_tests([], [], [], "all()", ())
                    run.assert_called_once()

    def test_table_names_what_exists(self):
        """A renamed file or test must not leave its area silently."""
        home = Path(native.__file__).parent.parent / "crates"
        roots = [(home / r.removeprefix("next/crates/"), p) for r, p in native.ROOTS.items()]
        named = [f"{p}{f.relative_to(root)}" for root, p in roots for f in root.rglob("*") if f.is_file()]
        for area, row in native.TABLE["area"].items():
            for path in row["source"]:
                self.assertTrue(any(n.startswith((path + ".", path + "/")) for n in named), (area, path))
        text = "".join(f.read_text() for f in (home / "service/tests").rglob("*.rs"))
        table = native.TABLE
        rows = [*table["area"].values(), table["fixed"], table["late"], table["way_back"]]
        for name in [n for r in rows for key in ("host", "joined", "rollback", "landing") for n in r.get(key, [])]:
            last = name.removesuffix("::*").split("::")[-1]
            self.assertTrue(last == "*" or re.search(rf"\b(fn|mod) {last}\b", text), name)
        fixed = table["fixed"]
        self.assertLessEqual(len(fixed["host"]) + len(fixed["rollback"]), 40)
        self.assertFalse(set(fixed["host"]) & set(table["late"]["host"]))

    def test_full_run_belongs_to_the_release(self):
        import fcntl
        with tempfile.TemporaryDirectory() as tmp, patch.object(native, "git", return_value="one"):
            lock = Path(tmp) / "lock"
            lock.touch()
            with patch.object(native, "RELEASE", lock):
                with lock.open() as held:
                    fcntl.flock(held, fcntl.LOCK_EX)
                    with patch.dict(os.environ, NEXT_CANDIDATE="one"):
                        native.release_only("staged")
                    with patch.dict(os.environ, NEXT_CANDIDATE="two"), self.assertRaises(SystemExit):
                        native.release_only("staged")
                with patch.dict(os.environ, NEXT_CANDIDATE="one"), self.assertRaises(SystemExit):
                    native.release_only("staged")

    def test_split_keeps_the_whole_service_suite(self):
        packages = [package("service-core"), package("service-mcp", "service-core"),
                    package("service", "service-core", "service-mcp"), package("cli", "service")]
        for file in [native.MCP + "mcp/help.rs", native.HOST + "mcp/cards.rs",
                     native.HOST + "files.rs", "next/crates/service-core/src/join/search.rs"]:
            for mode in ["desk", "related"]:
                with patch.object(native, "git", return_value=file), \
                        patch.object(native, "output", return_value=json.dumps(dict(packages=packages))), \
                        patch.object(native, "clean_tree", return_value=None), patch.object(native, "run"), \
                        patch.object(native, "staged_pack"), patch.object(native, "test_and_lint") as run:
                    record = {}
                    native.check(mode, "base", record, [])
                    selected = set(record["selected"])
                    test = run.call_args.args[2]
                    if mode == "desk":
                        self.assertEqual(selected, native.SERVICE_LIBS)
                        self.assertIn("--lib", test)
                    else:
                        self.assertEqual(selected, native.SERVICE_LIBS | {"service", "cli"})
                        self.assertNotIn("--lib", test)

    def test_receipt(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, XDG_CACHE_HOME=tmp), \
                patch.object(native, "output", return_value="pinned"):
            key = native.key("one", ["service"])
            self.assertFalse(native.green(key))
            native.green(key, save=True)
            self.assertTrue(native.green(key))
            self.assertFalse(native.green(native.key("two", ["service"])))
            self.assertFalse(native.green(native.key("one", ["cli"])))
            (Path(tmp) / "next-green" / key).write_text("partial")
            self.assertFalse(native.green(key))

    def test_never_reuse_a_dirty_tree(self):
        with patch.object(native, "git", return_value="?? untracked.rs"):
            self.assertIsNone(native.clean_tree())

    def test_source_readers_on_hit_and_empty_selection(self):
        for files in ["next/crates/service/src/lib.rs", "notes.md"]:
            with patch.object(native, "git", return_value=files), \
                    patch.object(native, "output", return_value=json.dumps(dict(packages=self.packages))), \
                    patch.object(native, "clean_tree", return_value="same"), \
                    patch.object(native, "green", side_effect=bool), patch.object(native, "run") as run:
                native.check("related", "base", {}, [])
                run.assert_called_once()
                if files.startswith("next/crates/"):
                    self.assertIn("cli", run.call_args.args)
                    self.assertNotIn("--lib", run.call_args.args)
                for name in native.SOURCE:
                    self.assertIn(name, run.call_args.args)

    def test_rehearsal_settings_on_config_or_fixture_change(self):
        for path in [native.HOST + "config.rs", "tests/all-on-2/choice.json",
                     "tests/all-on-2/rehearsal.test.js", native.HOST + "files.rs"]:
            with patch.object(native, "git", return_value=path), \
                    patch.object(native, "output", return_value=json.dumps(dict(packages=[]))), \
                    patch.object(native, "clean_tree", return_value=None), patch.object(native, "run") as run:
                native.check("related", "base", {}, [])
                selected = [c for c in run.call_args_list if "./tests/all-on-2/rehearsal.test.js" in c.args]
                self.assertEqual(len(selected), int(not path.endswith("files.rs")), path)

    def test_feedback_before_lint_and_both_failures_propagate(self):
        for failure in ["clippy", "nextest", "fmt", None]:
            started, reported = Event(), Event()

            def fake(lines, cargo, command, *args, on_start=None):
                if command == "nextest":
                    on_start()
                    self.assertTrue(started.wait(3))
                if command == "clippy":
                    started.set()
                    self.assertTrue(reported.wait(3))
                if command == failure:
                    raise SystemExit(7)

            def report(line, flush):
                reported.set()
                self.assertTrue(flush)
                self.assertIn("FAILED" if failure == "nextest" else "passed", line)

            with patch.object(native, "run", fake), patch("builtins.print", report):
                record = dict(start=time.monotonic())
                args = ([], record, ["cargo", "nextest"], [])
                if failure:
                    with self.assertRaises(SystemExit) as error:
                        native.test_and_lint(*args)
                    self.assertEqual(error.exception.code, 7)
                else:
                    native.test_and_lint(*args)
                self.assertTrue(reported.is_set())
                self.assertLessEqual(record["build_s"], record["feedback_s"])

    def test_service_case_cost_without_names(self):
        values = build_log.totals([
            " PASS [ 0.035s] (1/3) service::host private_case\n",
            " FAIL [ 1.250s] (2/3) service-core host::private_case",
            " PASS [ 0.000s] (3/3) service-mcp host::private_case"])
        def key(name):
            return hashlib.sha256(name.encode()).hexdigest()[:24]
        self.assertEqual(values["case_ms"], {
            key("service::host private_case"): 35,
            key("service-core host::private_case"): 1250,
            key("service-mcp host::private_case"): 0})
        self.assertNotIn("private", json.dumps(values))

    def test_only_numbers_and_names(self):
        values = build_log.totals([
            "   Compiling cli v0.1 (/private/token)", "secret source text",
            " PASS [ 0.250s] (1/2) cli::transport private_test",
            " FAIL [ 1.250s] (2/2) cli something_private",
            "Cache hits (Rust)   42", "Cache hits (Rust)   1"])
        self.assertEqual(values["compiled_s"], {"cli": None})
        self.assertEqual(values["test_s"], {"cli": 1.5})
        self.assertEqual(values["cache"]["rust_hits"], 43)
        self.assertNotIn("private", json.dumps(values))
        with tempfile.TemporaryDirectory() as tmp:
            expired = Path(tmp) / "2000-01-01.ndjson"
            expired.touch()
            os.utime(expired, (0, 0))
            build_log.append(dict(time="2026-12-31", **values), Path(tmp))
            self.assertFalse(expired.exists())
            self.assertEqual(len(list(Path(tmp).iterdir())), 1)


if __name__ == "__main__":
    unittest.main()
