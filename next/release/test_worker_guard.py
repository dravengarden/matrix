import copy
import json
import subprocess
import tempfile
import time
import sys
import unittest
from pathlib import Path
from unittest.mock import patch
sys.path.insert(0, str(Path(__file__).parent))
import service


class ServiceGuard(unittest.TestCase):
    def test_confirmed_pair_across_machine_then_service(self):
        import workers
        from kit.worker_guard import required, verify
        now = self.proof()["machines"]
        routes = {m: dict(host=m, approved=row["approved"]) for m, row in now.items()}
        both = dict(now["m"]["running"], alternate=self.program.replace("b"*32, "c"*32))
        routes["m"]["approved"] = both
        changed = copy.deepcopy(self.config)
        changed["account"]["generation"] = "alternate"
        def read(machine, embedded):
            return machine, now[machine]["running"]
        with patch.object(workers, "observe", read):
            workers.machine_change(routes, required(self.config), {"m": both})
            with self.assertRaisesRegex(ValueError, "alternate"):
                verify(workers.collect(routes), self.config, changed)
            now["m"]["running"] = both
            verify(workers.collect(routes), self.config, changed)
            verify(workers.collect(routes), changed, self.config)
            with self.assertRaisesRegex(ValueError, "worker-old"):
                workers.machine_change(routes, required(self.config), {"m": {"alternate": both["alternate"]}})

    def test_build_slot_belongs_to_exact_program_and_cli_wins(self):
        import resident_probe
        with tempfile.TemporaryDirectory() as tmp, patch("os.access", return_value=True):
            proc = Path(tmp)
            binary = "/nix/store/" + "a"*32 + "-resident/bin/.wrapped"
            other = self.program.replace("b"*32, "c"*32)
            (proc / "exe").symlink_to(binary)
            records = {binary: {"old": self.program}}
            slots = resident_probe.registrations(proc, "new", other, records)
            self.assertEqual(slots, {"old": self.program, "new": other})
            self.assertEqual(resident_probe.registrations(proc, "old", other, records), {"old": other})
            (proc / "exe").unlink()
            (proc / "exe").symlink_to(binary + ".new")
            with self.assertRaisesRegex(ValueError, "unknown"):
                resident_probe.registrations(proc, "new", other, records)
            records[binary + ".new"] = {}
            self.assertEqual(resident_probe.registrations(proc, "new", other, records), {"new": other})

    def test_host_return_warns_even_without_evidence(self):
        kit = Path(__file__).resolve().parent / "kit"
        result = subprocess.run(["bash", "-ec", 'source "$1/common.sh"; HERE=$1; warn_workers absent; echo returned',
                                 "fixture", kit], input="", text=True, capture_output=True)
        self.assertIn("returned", result.stdout)
        self.assertIn("WARNING", result.stderr)

    def test_page_missing_worker_proof_leaves_no_staged_setting(self):
        with patch.object(service.page, "worker_proof", side_effect=ValueError("offline")), \
                patch.object(service.page, "asked") as stage:
            with self.assertRaisesRegex(ValueError, "offline"):
                service.page.switch("/page", "test")
            stage.assert_not_called()

    def test_setting_refuses_unregistered_generation_before_staging(self):
        live = {"account": {"place": {"machine": "m"}, "generation": "worker-old"}}
        with patch.object(service, "live_config", return_value=live), patch.object(
                service, "asked", return_value="digest"), patch.object(service, "put") as put, patch.object(
                service, "remote", return_value=(0, "")) as remote, patch.object(
                service.page, "worker_proof", create=True, side_effect=ValueError("unregistered")):
            with self.assertRaisesRegex(ValueError, "unregistered"):
                service.setting("fixture", lambda _: {"account": dict(live["account"], generation="worker-new")}, 1, True)
            put.assert_not_called()
            remote.assert_not_called()

    def test_live_and_proposed_service_on_every_machine(self):
        from kit.worker_guard import verify
        for side in ("running", "candidate", "approved"):
            for m in ("m", "other"):
                for wrong in ({}, {"worker-old": self.program + ".wrong"}):
                    proof = self.proof()
                    proof["machines"][m][side] = wrong
                    with self.subTest(side=side, machine=m), self.assertRaisesRegex(ValueError, m):
                        verify(proof, self.config)
        verify(self.proof(), self.config)
        for field in ("policy", "plugin"):
            bad = dict(account=dict(self.config["account"], **{field: {"places": [{"machine": "missing"}]}}))
            with self.assertRaisesRegex(ValueError, "missing"):
                verify(self.proof(), bad)

    def test_rehearsal_refuses_new_shortfall_before_touching_copies(self):
        import io
        from kit import rehearse
        kit = Path(__file__).resolve().parent / "kit"
        with tempfile.TemporaryDirectory() as tmp, patch.object(sys, "path", [str(kit), *sys.path]), \
                patch.object(sys, "stdin", io.StringIO(json.dumps(self.proof()))), \
                patch("snapshot.latest", side_effect=AssertionError("attempted a rehearsal")):
            candidate, old = Path(tmp) / "new", Path(tmp) / "old"
            old.write_text(json.dumps(self.config))
            self.config["account"]["generation"] = "worker-missing"
            candidate.write_text(json.dumps(self.config))
            with self.assertRaisesRegex(ValueError, "worker-missing"):
                rehearse.main("new", "old", candidate, old)

    def test_failed_live_registration_precedes_staging(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "release"
            path.mkdir()
            (path / "from.json").write_text(json.dumps(dict(commit="next", base="base", old="old")))
            with patch.multiple(service, KEEP=Path(folder), tested=lambda *args: None,
                                current=lambda: "old", live_config=lambda: self.config), \
                    patch.object(service.page, "released", return_value={"commit":"base"}), \
                    patch.object(service.page, "worker_proof", create=True, side_effect=ValueError("generation")), \
                    patch.object(service, "remote", side_effect=AssertionError("staged")):
                with self.assertRaisesRegex(ValueError, "generation"):
                    service.live("release", 1)

    def test_back_goes_ahead_with_missing_generation_or_offline_host(self):
        cfg = dict(self.config, page="/page", plugins=[])
        state = dict(new="new", old="old", before="base", values={"account.generation": "worker-gone"})
        from kit.worker_guard import verify
        with patch.multiple(service, current=lambda:"new", live_config=lambda:cfg,
                            manifest=lambda name: {"service":"/"+name}), \
                patch.object(service.page, "released", return_value={"kind":"service"}), \
                patch.object(service.page, "worker_proof", side_effect=OSError("offline")), \
                patch.object(service.page, "remember"), patch.object(service, "put"), \
                patch.object(service, "remote", side_effect=[(1, ""), (0, "")]) as remote:
            service.back(state)
            self.assertIn("back.sh", remote.call_args.args[0])

    def test_today_install_and_repair(self):
        from kit.worker_guard import transition, required
        wanted = required(self.config)
        m = self.proof()["machines"]
        old = {"fallback": "/fallback"}
        # 04:40. The earlier resident also has the requested built-in slot.
        m["m"]["running"].update(old)
        m["m"]["candidate"] = old
        with self.assertRaisesRegex(ValueError, "worker-old"):
            transition(wanted, wanted, m)
        # 07:04. Swap the bad and good registrations.
        m["m"]["candidate"], m["m"]["running"] = m["m"]["running"], old
        transition(wanted, wanted, m)
        m["m"]["candidate"] = old
        transition(wanted, wanted, m)
        m["other"]["candidate"] = {}
        with self.assertRaisesRegex(ValueError, "other"):
            transition(wanted, wanted, m)

    def test_settings_repair_and_dual_registration(self):
        from kit.worker_guard import verify
        new = copy.deepcopy(self.config)
        new["account"]["generation"] = "worker-new"
        verify(self.proof(), new, self.config)
        with self.assertRaisesRegex(ValueError, "worker-new"):
            verify(self.proof(), self.config, new)
        proof = self.proof()
        for side in proof["machines"]["m"].values():
            side["worker-new"] = self.program.replace("b"*32, "c"*32)
        verify(proof, self.config, new)
        verify(proof, new, self.config)

    def test_cli_missing_pins_before_transport(self):
        import os
        with tempfile.TemporaryDirectory() as tmp:
            result = subprocess.run([sys.executable, "-IB", service.__file__, "workers"],
                                    env=dict(os.environ, HOME=tmp, PATH=tmp), text=True, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("worker-pins.json", result.stderr)
            self.assertNotIn("Traceback", result.stderr)

    def test_missing_file_and_logged_override(self):
        import workers
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with self.assertRaisesRegex(ValueError, "worker-pins.json"):
                workers.check(root, self.config)
            (root / "worker-pins.json").write_text("{}")
            bad = copy.deepcopy(self.config)
            bad["account"]["generation"] = "worker-new"
            with patch.object(workers, "collect", return_value=self.proof()):
                with self.assertRaisesRegex(ValueError, "worker-new"):
                    workers.check(root, self.config, bad, override="other=worker-new")
                workers.check(root, self.config, bad, override="m=worker-new", label="example")
            record = json.loads((root / "worker-overrides.jsonl").read_text())
            self.assertEqual((record["release"], record["override"]), ("example", "m=worker-new"))

    def test_page_auto_return_with_offline_machine(self):
        page = service.page
        with patch.multiple(page, healthy=lambda *a, **kw: ["failed"], released=lambda:dict(kind="page"),
                            live_page=lambda:"old", beside=lambda *a:"old", remember=lambda _:None,
                            worker_proof=lambda *a: (_ for _ in ()).throw(TimeoutError("away")),
                            asked=lambda *a:"digest"), patch.object(page, "remote", return_value=(0,"")) as remote:
            with self.assertRaises(SystemExit):
                page.check_or_back(None, {})
            self.assertIn("setting.sh", remote.call_args.args[0])

    def setUp(self):
        self.config = dict(account=dict(place=dict(machine="m"), generation="worker-old"),
                           accounts=dict(second=dict(place=dict(machine="other"), generation="worker-old")))
        self.program = "/nix/store/" + "b"*32 + "-worker/bin/matrix-acp-worker"

    def proof(self):
        return dict(observed=time.time(), machines={
            m: {side: {"worker-old": self.program} for side in ("running", "candidate", "approved")}
            for m in ("m", "other")})

    def test_host_rechecks_actual_files_before_stop(self):
        kit = Path(__file__).resolve().parent / "kit"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for bad in ("service.json", "candidate", "missing", "expired", "valid"):
                for name in ("service.json", "candidate"):
                    cfg = copy.deepcopy(self.config)
                    if bad == name:
                        cfg["accounts"]["second"]["generation"] = "worker-changed"
                    (root / name).write_text(json.dumps(cfg))
                proof = self.proof()
                if bad == "expired":
                    proof["observed"] -= 120
                result = subprocess.run(["bash", "-ec", """
                    source "$1/common.sh"
                    HERE=$1 E=$2
                    check_workers "$E/candidate"
                    echo passed
                """, "fixture", kit, root], text=True, capture_output=True,
                    input="" if bad == "missing" else json.dumps(proof))
                self.assertEqual(result.returncode, 0 if bad in ("valid", "service.json") else 2, (bad, result))
                self.assertEqual("passed" in result.stdout, bad in ("valid", "service.json"))

    def test_operator_fails_closed_for_missing_or_wrong_host(self):
        import workers
        route = {"m": {"host": "local", "approved": {"worker-old": self.program}}}
        with patch.object(workers, "observe", return_value=("wrong", {})):
            with self.assertRaisesRegex(ValueError, "wrong Machine"):
                workers.collect(route)
        with patch.object(workers, "observe", return_value=("m", {"worker-old": self.program})):
            from kit.worker_guard import verify
            with self.assertRaisesRegex(ValueError, "other"):
                verify(workers.collect(route), self.config)
            with self.assertRaisesRegex(ValueError, "candidate"):
                verify(workers.collect(route, {"m": {}}), self.config)

    def test_stopped_machine_can_prove_its_return_pin_but_not_a_service_change(self):
        import resident_probe
        from kit.worker_guard import compare, required, verify
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "config").mkdir()
            (root / "pins").mkdir()
            executable = root / "worker/bin/matrix-acp-worker"
            executable.parent.mkdir(parents=True)
            executable.touch(mode=0o700)
            (root / "pins/worker").symlink_to(root / "worker")
            env = root / "config/resident.env"
            env.write_text(f"NEXT_WORKER={executable}\nNEXT_GENERATION=worker-old\nNEXT_MACHINE_ID=m\n")
            alias = root / "unit-root"
            alias.symlink_to(root)

            def unit(pid, state):
                return f"MainPID={pid}\nActiveState={state}\nWorkingDirectory={alias}\nNeedDaemonReload=no"
            with patch.object(subprocess, "check_output", return_value=unit(0, "inactive")) as show:
                self.assertEqual(resident_probe.stopped(root), ("m", {"worker-old": str(executable)}))
                with self.assertRaises(ValueError):
                    resident_probe.observe()
                show.return_value = unit(10, "active")
                with self.assertRaises(ValueError):
                    resident_probe.stopped(root)
                show.side_effect = [unit(0, "inactive"), unit(1, "active")]
                with self.assertRaises(ValueError):
                    resident_probe.stopped(root)
        proof = self.proof()
        entry = proof["machines"]["m"]
        entry["stopped"] = entry.pop("running")
        with self.assertRaisesRegex(ValueError, "running"):
            verify(proof, self.config)
        compare(required(self.config), proof["machines"], stopped="m")
        entry["candidate"] = {}
        with self.assertRaisesRegex(ValueError, "candidate"):
            compare(required(self.config), proof["machines"], stopped="m")

    def test_observation_requires_unique_flags_and_the_same_invocation(self):
        import resident_probe
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "config").mkdir()
            (root / "config/resident.env").write_text(
                f"NEXT_MACHINE_ID=m\nNEXT_GENERATION=worker-old\nNEXT_WORKER={self.program}\n")
            state = ("10", "invocation", root)
            cmd = f"program\0--machine-id=m\0--desired-generation=worker-old\0--worker-command={self.program}\0"
            with patch.object(resident_probe, "state", return_value=state) as read, \
                    patch.object(Path, "read_bytes", return_value=cmd.encode()) as proc, \
                    patch.object(resident_probe, "check_pin"), \
                    patch.object(Path, "readlink", return_value=Path("/nix/store/program")), \
                    patch.object(resident_probe, "EMBEDDED", {"/nix/store/program": {}}, create=True):
                self.assertEqual(resident_probe.observe(), ("m", {"worker-old": self.program}))
                for bad in [cmd + "--desired-generation=other", cmd.replace("worker-old", "other"),
                            cmd.replace(self.program, "/different")]:
                    proc.return_value = bad.encode()
                    with self.assertRaises(ValueError):
                        resident_probe.observe()
                proc.return_value = cmd.encode()
                read.side_effect = [state, ("11", "other", root)]
                with self.assertRaisesRegex(ValueError, "changed"):
                    resident_probe.observe()


if __name__ == "__main__":
    unittest.main()
