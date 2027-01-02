"""Selection, receipts, build history. Run from next/ with python3 -B tools/native_test.py."""
import hashlib
import json
import os
from contextlib import contextmanager
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
from threading import Event
import time
from unittest.mock import patch

import build_log
import native


def package(name, *dependencies):
    return dict(name=name, manifest_path=str(Path.cwd() / "crates" / name / "Cargo.toml"),
                dependencies=[dict(name=d) for d in dependencies])


class Native(unittest.TestCase):
    packages = [package("bottom"), package("service", "bottom", "matrix-config"),
                package("cli", "service"), package("other")]

    def test_share_only_fresh_related(self):
        with patch.object(native, "THREADS", "24"), patch.object(native, "CODEGEN", "cranelift"), \
                patch.object(native.shutil, "which", return_value="bwrap"), \
                patch.dict(os.environ, CARGO_TARGET_DIR=""), patch.object(Path, "is_dir", return_value=False) as warm:
            self.assertTrue(native.use_shared("related"))
            for mode in ("desk", "staged", "full"):
                self.assertFalse(native.use_shared(mode))
            warm.return_value = True
            self.assertFalse(native.use_shared("related"))
            warm.return_value = False
            os.environ["CARGO_TARGET_DIR"] = "custom"
            self.assertFalse(native.use_shared("related"))

    def test_kept_builds_use_one_registry(self):
        with patch.dict(os.environ, CARGO_HOME="/private"), patch.object(native.os, "access", return_value=True):
            native.one_registry(Path("/srv/storage/fast0/worktrees/own/next"))
            self.assertEqual(os.environ["CARGO_HOME"], "/private")
            kept = []
            for home in ["/private", "/other"]:
                os.environ["CARGO_HOME"] = home
                native.one_registry(native.KEPT / "land/new/next")
                kept.append(os.environ["CARGO_HOME"])
            self.assertEqual(len(set(kept)), 1)
            self.assertNotIn(kept[0], ["/private", "/other"])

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

    def test_mirror_ignores_checkout_times_but_never_changed_bytes(self):
        with tempfile.TemporaryDirectory() as tmp:
            source, dest = Path(tmp) / "source", Path(tmp) / "copy"
            source.mkdir()
            path = source / "lib.rs"
            path.write_bytes(b"pass")
            self.assertTrue(native.mirror(source, dest, 0))
            copy = dest / path.name
            os.utime(copy, (1, 1))
            self.assertFalse(native.mirror(source, dest, 0))
            self.assertEqual(copy.stat().st_mtime, 1)
            path.write_bytes(b"fail")
            os.utime(path, (1, 1))
            with self.assertRaises(SystemExit):
                native.mirror(source, dest, 10**9, verify=True)
            self.assertFalse(native.mirror(source, dest, 10**9))
            self.assertEqual(copy.read_bytes(), b"fail")
            self.assertGreater(copy.stat().st_mtime, 1)
            path.write_bytes(b"late")
            self.assertTrue(native.mirror(source, dest, 2**63))
            path.unlink()
            self.assertTrue(native.mirror(source, dest, 0))
            self.assertFalse(copy.exists())
            path.symlink_to(source)
            with self.assertRaises(OSError):
                native.mirror(source, dest, 0)

    def test_slot_busy_interrupted_and_over_budget(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(native, "mirror", return_value=False), \
                patch.object(native.subprocess, "call", return_value=1) as child:
            root = Path(tmp)
            (root / "inputs/next").mkdir(parents=True)
            target = root / "target"
            target.mkdir()
            (target / "stale").touch()
            with self.assertRaises(SystemExit) as result:
                native.shared("HEAD", root)
            self.assertEqual(result.exception.code, 1)
            self.assertFalse((target / "stale").exists())
            self.assertFalse((root / "complete").exists())
            child.return_value = 0
            with self.assertRaises(SystemExit) as result:
                native.shared("HEAD", root)
            self.assertEqual(result.exception.code, 0)
            self.assertTrue((root / "complete").exists())
            if home := native.account_registry():
                args = child.call_args.args[0]
                self.assertEqual(args[args.index("CARGO_HOME") - 1:][:3], ["--setenv", "CARGO_HOME", home])
            import fcntl
            with (root / "lock").open("a") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                # The caller goes on in its own target, so with its own registry.
                with patch.dict(os.environ, CARGO_HOME="/private"), \
                        patch.object(native.os, "access", return_value=True):
                    with self.assertRaises(BlockingIOError):
                        native.shared("HEAD", root)
                    self.assertEqual(os.environ["CARGO_HOME"], "/private")
            self.assertTrue((root / "complete").exists())
            (target / "artifact").write_bytes(b"over budget")
            native.trim(target, 0)
            self.assertFalse(target.exists())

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
