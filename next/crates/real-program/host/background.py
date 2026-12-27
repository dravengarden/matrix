"""BX 3. The installed adapter discovers a terminal at the end of a cancelled turn."""
from pathlib import Path
import sys


def exercise(installed, base, source):
    class Background(installed):
        def native(self):
            log = self.root/"native-calls"
            return log.read_text().splitlines() if log.exists() else []

        def issue(self):
            return self.state["sessions"][0].get("issue") or {}

        def order_seen(self):
            order = []
            for event in self.state["events"]:
                update = event.get("update", {})
                if update.get("sessionUpdate") == "cowboy_background_tasks":
                    order.append(("count",update["count"]))
                elif event["event"] in ("turn_started","turn_ended"):
                    order.append(event["event"])
            return order

        def story(self):
            (self.root/"real-adapter").touch()
            self.order = ["start","first","stop","second"]
            self.call("create","one",first="one",provider="codex")
            self.wait_for(lambda: (self.root/"terminal").exists() or self.refusal, 45)
            self.until(lambda: (self.root/"terminal").exists() and "turn_started" in self.events())
            terminal = Path("/proc")/(self.root/"terminal").read_text()
            assert (terminal/"exe").samefile("/run/current-system/sw/bin/cat")
            assert self.order_seen() == [("count",0),"turn_started"]
            self.call("end_worker","end",attempt_id=self.writes[1].split()[1])
            self.until(lambda: ("count",1) in self.order_seen() and "turn_ended" in self.events())
            print("BX3 worker order", self.order_seen(),file=sys.stderr)
            assert "inventory 1" in self.native()
            assert self.order_seen() == [("count",0),"turn_started",("count",1),"turn_ended"]
            self.until(lambda: self.issue().get("input_id","").startswith("sleep:cancel:end:"))
            issue = self.issue()
            assert "withdraw" in issue["reason"]
            self.call("prompt","two",text="two")
            self.pump(1)
            assert [i["text"] for i in self.state["items"]] == ["one","two"]
            assert len(self.writes) == 3 and "prompt two" not in self.native()
            self.call("dismiss","withdraw",input_id=issue["input_id"])
            self.until(lambda: self.events().count("turn_ended") == 2)
            self.pump(1)
            self.check()
            endings = [e for e in self.state["events"] if e["event"] == "turn_ended"]
            assert [e["stop_reason"] for e in endings] == ["Cancelled", "EndTurn"], endings
            assert self.answers() == ["answer two"]
            assert self.state["items"][1]["state"]["tag"] == "delivered"
            assert [e["state"] for e in self.state["events"] if e["event"] == "status"][-1] == "running"
            assert not self.issue() and not (self.root/"overlap").exists()
            assert [w.split()[0] for w in self.writes] == self.order
            assert [e["command_id"] for e in self.state["events"] if e["event"]=="turn_started"] == [
                self.writes[i].split()[1] for i in (1,3)]
            assert [s for s in self.native() if s.startswith("prompt ")] == ["prompt one","prompt two"]
            # The existing worker can issue a late second ACP cancellation.
            # The service must still have sent exactly one cancel_turn.
            assert self.native().count("turn/interrupt") in (1,2)
            pid, = (self.root/"worker-pids").read_text().splitlines()
            assert (Path("/proc")/pid/"exe").samefile("/etc/release-worker")
            assert (terminal/"exe").samefile("/run/current-system/sw/bin/cat")

    trial = Background(base/"codex",None,False)
    trial.provider, trial.account, trial.content = "codex", "11111111-1111-4111-8111-111111111111", source
    try:
        trial.run()
    finally:
        print("BX3 native",trial.native(),file=sys.stderr)
        if trial.state:
            print("BX3 worker", trial.order_seen(), file=sys.stderr)
