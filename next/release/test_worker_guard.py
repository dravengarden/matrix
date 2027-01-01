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

    def test_rehearsal_checks_the_second_config_before_touching_copies(self):
        import io
        from kit import rehearse
        kit = Path(__file__).resolve().parent / "kit"
        with tempfile.TemporaryDirectory() as tmp, patch.object(sys, "path", [str(kit), *sys.path]), \
                patch.object(sys, "stdin", io.StringIO(json.dumps(self.proof()))), \
                patch("snapshot.latest", side_effect=AssertionError("attempted a rehearsal")):
            candidate, old = Path(tmp) / "new", Path(tmp) / "old"
            candidate.write_text(json.dumps(self.config))
            self.config["account"]["generation"] = "worker-missing"
            old.write_text(json.dumps(self.config))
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

    def test_back_refuses_a_predecessor_requiring_another_generation(self):
        cfg = dict(self.config, page="/page", plugins=[])
        state = dict(new="new", old="old", before="base", values={"account.generation": "worker-gone"})
        from kit.worker_guard import verify
        with patch.multiple(service, current=lambda:"new", live_config=lambda:cfg,
                            manifest=lambda name: {"service":"/"+name}), \
                patch.object(service.page, "released", return_value={"kind":"service"}), \
                patch.object(service.page, "worker_proof", create=True, side_effect=lambda *cfg: verify(self.proof(), *cfg)), \
                patch.object(service, "put", side_effect=AssertionError("changed return file")), \
                patch.object(service, "remote", return_value=(1, "")):
            with self.assertRaisesRegex(ValueError, "worker-gone"):
                service.back(state)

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
                self.assertEqual(result.returncode, 0 if bad == "valid" else 2, (bad, result))
                self.assertEqual("passed" in result.stdout, bad == "valid")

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
                    patch.object(resident_probe, "check_pin"):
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
