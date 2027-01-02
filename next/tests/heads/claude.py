"""Claude with a sign-in of its own on a head, as its owner uses it.

Only what differs from the other agents: nobody but the owner opens the
account, and no prompt leaves twice. All programs are fakes.
"""
import http.client
import json
import sys
import time
from pathlib import Path

sys.path.insert(0, "/etc")
from heads import (FAR, HEAD, ONE, TWO, NAME, Heads, cut, done, install, leave, marks, paths, root, settle,  # noqa: E402
                   stop, still_works, tree, until, user)

from driver import directory, write  # noqa: E402

# The Machine puts a sign-in into a group of processes of its own, which needs
# the place that a real Machine has below the manager of its user.
BELOW = """d=/sys/fs/cgroup/user.slice/user-1000.slice/user@1000.service/app.slice/$1
mkdir -p $d && chown 1000:100 $d $d/cgroup.procs $d/cgroup.threads $d/cgroup.subtree_control && echo $$ > $d/cgroup.procs
shift; exec "$@" """


class Claude(Heads):
    def spawn(self, name, args, **more):
        if name.startswith("machine-"):
            args = ["sh", "-c", BELOW, "sh", name, *args]
        return super().spawn(name, args, **more)

    def account_on(self, machine, account):
        row = super().account_on(machine, account)
        place = row["place"]
        policy = json.loads(open("/etc/policy.json").read())
        policy["places"] = [place]
        return row | dict(policy=policy, plugin=json.loads(open("/etc/account.json").read()), fresh_subscription=True)

    def configure(self):
        super().configure()
        digest = self.config["plugins"][1]["digest"]
        self.config["provider_kinds"] = {digest: "claude"}
        self.config["floors"][HEAD]["anthropic"] = True
        for name in ("settings_providers", "settings_login", "session_login", "session_options"):
            self.config[name] = True
        self.save()

    def owner(self, **body):
        """What the page sends for the account, with the headers of its own."""
        account = self.config["accounts"]["far"]
        line = http.client.HTTPConnection("127.0.0.1", 8081, timeout=15)
        headers = {"Host": NAME, "Content-Type": "application/json", "Origin": "https://" + NAME,
                   "Cookie": "__Host-session=synthetic", "x-matrix-account": "far"}
        if "login" in body["tag"]:
            headers |= {"x-matrix-provider-digest": account["provider_generation_digest"], "x-matrix-login-machine": HEAD}
        line.request("POST", "/v1/account/far", json.dumps(body), headers)
        answer = line.getresponse()
        data = answer.read()
        assert answer.status == 200, (body, answer.status, data)
        return json.loads(data)

    def row(self):
        row, = self.request("/v1/settings/providers")["providers"]
        return row

    def sign_in(self, name):
        assert until(lambda: self.row()["can_login"], 20, self.row)
        self.owner(tag="begin_login", operation=name)
        look = lambda: self.owner(tag="login_status", request_id=name)["login"]
        address = until(lambda: look().get("verification_url"), 30, look)
        assert address == "https://claude.ai/oauth/authorize?fixture-of-one-piece", address
        self.owner(tag="submit_login_code", request_id=name, code="synthetic-code#synthetic-state")
        until(lambda: look()["state"] == "completed", 40, look)
        until(lambda: self.row()["signed_in"] and not self.row()["holds"], 20, self.row)


def signed(w):
    """No step of an operator and no restart before the first session."""
    # The first check of the network takes a moment.
    until(lambda: w.row()["can_login"], 40, w.row)
    assert not w.row()["signed_in"], w.row()
    account, = [a for a in w.request("/v1/projects")["accounts"] if a["scope"] == "far"]
    assert [m["value"] for m in account["models"]][0] == "opus" and account["fresh_subscription"], account
    w.sign_in("login-one")
    done("the owner signed in through a link, and the account is open")


def sessions(w):
    w.ask("/accounts/far/v1/commands", w.command(
        "create", "n-alpha", provider="claude-code", project="alpha", model="opus", effort="high", first="append proof-a"))
    w.begin("n-beta", "beta", "append proof-b")
    w.heard("n-alpha", "proof-a=x")
    w.heard("n-beta", "proof-b=x")
    assert marks(ONE, "proof-a") == ["x"] and marks(TWO, "proof-b") == ["x"] and not marks(HEAD, "proof-*")
    chosen = (root / "options").read_text()
    assert '"effort"' in chosen and '"high"' in chosen, chosen
    done("two sessions at once, files on two Machines, with the chosen model and effort")
    # The queue sends what waits after the turn, each once.
    w.do("prompt", "n-alpha", text="slow first")
    for name in ("queued-1", "queued-2"):
        w.do("prompt", "n-alpha", text="append " + name)
    for name in ("queued-1", "queued-2"):
        w.heard("n-alpha", name + "=x", 60)
        assert marks(ONE, name) == ["x"] and w.turns().count("append " + name) == 1
    done("waiting prompts run one after another")


def again(w):
    """Signed out and in again by the owner alone."""
    for session in ("n-alpha", "n-beta"):
        leave(w, session)
    until(lambda: w.row()["can_logout"], 30, w.row)
    w.owner(tag="logout", operation="logout-one", generation=w.row()["generation"])
    until(lambda: not w.row()["signed_in"], 30, w.row)
    before = len(w.turns())
    refused = w.ask("/v1/commands", w.command("prompt", "n-beta", text="append proof-closed"))
    assert refused[0] == 409 and len(w.turns()) == before, refused
    w.sign_in("login-two")
    # Its conversations belong to the profile of the sign-in that ended.
    refused = w.ask("/v1/commands", w.command("prompt", "n-beta", text="append proof-closed"))
    assert refused[0] == 409 and b"Start a new session" in refused[1], refused
    w.begin("n-gamma", "beta", "append proof-later")
    w.heard("n-gamma", "proof-later=x", 60)
    assert w.turns().count("append proof-later") == 1 and "append proof-closed" not in w.turns()
    done("signed out and in again on the page, new sessions work and old ones stay readable")


def empty(w):
    """The worker may not repeat a prompt whose answer stayed empty."""
    w.do("prompt", "n-beta", text="empty once")
    w.answer("n-beta", "empty once", 60)
    time.sleep(20)
    assert w.turns().count("empty once") == 1, w.turns()
    settle(w, "n-beta")
    print("after an empty answer:", w.issue("n-beta"), w.row()["holds"], flush=True)
    for hold in w.row()["release"]:
        print("released:", w.owner(tag="release", id=hold["id"], reason=hold["reason"])["holds"], flush=True)
    until(lambda: not w.row()["holds"], 10, w.row)
    done("an empty answer is never asked again, and the owner releases the account")


def back(w):
    """The release before never runs it, keeps the sessions, and the way forward is open."""
    w.stop()
    kept = json.loads(json.dumps(w.config))
    for name in ("heads", "accounts"):
        w.config.pop(name)
    w.config["floors"][HEAD].pop("anthropic")
    # The live service always has Codex beside it.
    codex = root / "codex"
    directory(codex)
    manifest = json.loads(Path("/etc/manifest.json").read_bytes())
    write(codex / "manifest.json", json.dumps(dict(manifest, id="codex")).encode())
    digest = tree(codex)
    w.config["provider_kinds"] = {digest: "codex"}
    w.config["plugins"][1] |= dict(directory=str(codex), digest=digest)
    w.save()
    w.start(paths["previous"] + "/bin/service")
    assert "proof-a=x" in w.raw("n-alpha")
    before = len(w.turns())
    print("previous release:", w.ask("/v1/commands", w.command("prompt", "n-alpha", text="append proof-old")), flush=True)
    time.sleep(8)
    assert len(w.turns()) == before, "ran in the release before"
    w.stop()
    w.config = kept
    w.save()
    w.start()
    w.connected()
    assert w.row()["signed_in"], w.row()
    w.ask("/v1/commands", w.command("resume", "n-gamma"))
    still_works(w, "n-gamma", "proof-forward", TWO)
    done("the release before reads the sessions and runs nothing, and the same sign-in works afterwards")


def main():
    w = Claude()
    w.configure()
    w.package(HEAD)
    user(install / "bin/service", "--init", root / "service.json")
    w.start()
    try:
        for name in w.lines:
            w.machine(name)
        w.connected()
        signed(w)
        sessions(w)
        cut(w, "line of the head cut", "cut-head", lambda: w.lines[HEAD].cut())
        still_works(w, "n-alpha", "after-head", ONE)
        cut(w, "service killed", "cut-service", lambda: w.restart(hard=True))
        still_works(w, "n-alpha", "after-service", ONE)
        stop(w)
        empty(w)
        again(w)
        back(w)
        print("PASS heads", flush=True)
    except BaseException:
        w.explain()
        print(w.row())
        raise


main()
