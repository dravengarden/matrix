"""Stop the guest Machine and its Git child while checkout is writing files."""
import os
import signal
import sys

from cuts import calls
from projects import SOURCE, TREES, checkout, git

TOTAL = 24000


def populate():
    bulk = SOURCE/"z-bulk"
    bulk.mkdir()
    for index in range(TOTAL):
        (bulk/f"{index:05}").write_text("fixture")
    git("add", "z-bulk")


def probe(projects, choice):
    class Interrupted(projects):
        isolate_machine = True
        large_checkout = True
        returned = False
        decision = None
        fresh = None

        def workspace_request(self, sid):
            if self.decision == "fresh":
                assert sid.startswith("n-") and sid != "n-a" and "/" not in sid
                assert self.fresh is None
                self.fresh = sid
            else:
                assert sid == "n-a"

        def destination(self, sid):
            assert sid == "n-a"
            return TREES/(self.fresh or sid)

        def machine_only(self, packet):
            result = super().machine_only(packet)
            if packet.get("event", {}).get("event") == "adapter_response":
                if self.fresh:
                    self.prepared["n-a"] = self.prepared[self.fresh]
                    (self.root/"fresh-path").write_text(str(self.prepared[self.fresh]))
                self.returned = True
            return result

        def story(self):
            sid = "n-a"
            dest = TREES/sid
            bulk = dest/"z-bulk"
            self.create(sid)
            self.wait_for(lambda: (bulk/"00200").exists(), 45)
            pid = self.machine.pid
            assert os.getpgid(pid) == pid != os.getpgrp()
            os.killpg(pid, signal.SIGKILL)
            assert self.machine.wait(timeout=8) == -signal.SIGKILL
            partial = set(bulk.iterdir())
            print("checkout interrupted", len(partial), "of", TOTAL, file=sys.stderr)
            assert 0 < len(partial) < TOTAL and not self.returned
            assert list(self.requests.values()) == [sid] and not self.starts
            inode = dest.stat().st_ino
            self.requests.clear()
            self.prepared[sid] = dest
            self.restart_machine()
            self.wait_for(lambda: self.returned, 45)
            assert dest.stat().st_ino == inode and set(bulk.iterdir()) == partial
            self.choose(sid, choice)
            self.end(sid)
            self.check()
            assert self.starts == self.prompts == [sid] and not self.requests
            assert calls(self.root).count(sid) == calls(self.root).count("session/new") == 1
            assert dest.stat().st_ino == inode and set(bulk.iterdir()) == partial
            assert checkout() == self.before
            seen = int((self.root/"file-count").read_text())
            entries = set(TREES.iterdir())
            print("checkout entries", entries, "ACP file count", seen, file=sys.stderr)
            if choice == "fresh":
                assert self.fresh and seen == TOTAL and not (dest/"draft").exists()
                assert entries == {TREES/".locks", dest, TREES/self.fresh}
            else:
                assert not self.fresh and seen == len(partial) and entries == {TREES/".locks", dest}
            print("after decision", choice, self.destination(sid), seen, calls(self.root), file=sys.stderr)

    return Interrupted
