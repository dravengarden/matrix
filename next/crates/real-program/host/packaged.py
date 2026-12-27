"""Exercise the unmodified package and systemd unit in a disposable guest."""
import base64
import contextlib
import hashlib
import sqlite3
import json
import os
from pathlib import Path
import pwd
import shutil
import socket
import stat
import subprocess
import sys
import threading
import time

sys.path.insert(0, "/etc")
from guest import BASE, Host, NAME, SERVICE_ID, guest_only
from login import CODE, MARKER, URL, package

SERVICE = "matrix-next"
BIN = Path("/opt/matrix-next/current/service/bin")
SHIPPED = Path("/run/guest-shipped-unit").exists()
BASE_STATE = Path("/var/lib/matrix-next")
STATE = BASE_STATE/"store" if SHIPPED else BASE_STATE
AUTH = BASE_STATE/"signin" if SHIPPED else Path("/var/lib/matrix-next-signin")
SOCKET = AUTH/"account.sock"
ROOT = BASE/"codex"
CONTENT = ROOT/"package"
PORT = 18456
TOKEN = "synthetic-one-use-token"
ACCOUNT = "11111111-1111-4111-8111-111111111111"


def stage(source):
    guest_only()
    BASE.mkdir()
    (BASE/"workspace").mkdir()
    ROOT.mkdir()
    package(Path(source), CONTENT)
    release = json.loads((CONTENT/"plugin-release.json").read_bytes())
    plugins = ROOT/"state/plugins/codex"
    generation = Path("generations")/release["artifact_digest"].removeprefix("sha256:")
    (plugins/generation).mkdir(parents=True)
    (plugins/generation/"content").symlink_to(CONTENT)
    (plugins/"active").symlink_to(generation)


def machine(binary):
    guest_only()
    # Preserve the public Host header required by the service. All login
    # frames pass unchanged, with no login client in the guest relay.
    relay = Relay(ROOT, None, False)
    relay.provider = "codex"
    relay.local = False
    relay.port = PORT
    relay.error = None
    relay.ready = threading.Event()
    relay.killed = threading.Event()
    relay.ready.set()
    sys.argv = [sys.argv[0], binary, "/etc/release-worker"]
    with contextlib.ExitStack() as relay.stack:
        relay.launch()
        assert relay.machine.wait() == 0


def sha(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def plugin(directory, effects):
    # pack-host/src/plugins.rs Directory::read hashes length-prefixed entries.
    digest = hashlib.sha256()
    for entry in sorted(directory.iterdir()):
        for data in (entry.name.encode(), entry.read_bytes()):
            digest.update(len(data).to_bytes(8, "big"))
            digest.update(data)
    return dict(directory=str(directory), digest=digest.hexdigest(), effects=effects)


def as_service(*args):
    return subprocess.check_output(["runuser", "-u", SERVICE, "--", *args], timeout=30)


def configure():
    # Matches service/tests/host.rs and tests/join/websocket.rs, without
    # seeding a login, person, authority or ledger row.
    if SHIPPED:
        BASE_STATE.mkdir(mode=0o700, exist_ok=True)
        shutil.chown(BASE_STATE, SERVICE, SERVICE)
    witness = BASE_STATE/"witness" if SHIPPED else Path("/var/lib/matrix-next-witness")
    for directory in (STATE, AUTH, witness):
        directory.mkdir(mode=0o700, exist_ok=True, parents=True)
        shutil.chown(directory, SERVICE, SERVICE)
    config = Path("/etc/matrix-next")
    config.mkdir(mode=0o700)
    admin = STATE/"config"
    admin.mkdir()
    provider = admin/"provider"
    provider.mkdir()
    page = admin/"page"
    page.mkdir()
    for name in ("index.html", "app.css", "app.js"):
        (page/name).write_text("fixture")
    shutil.copyfile("/etc/fixture-client", admin/"client")
    shutil.copytree("/etc/fixture-pack", admin/"session")
    shutil.copyfile("/etc/fixture-replay", admin/"replay")
    shutil.copyfile("/etc/fixture-manifest", provider/"manifest.json")
    shutil.copyfile("/etc/fixture-manifest", admin/"manifest.json")
    shutil.copyfile("/etc/fixture-program", admin/"program.json")
    release = json.loads((CONTENT/"plugin-release.json").read_bytes())
    key = " ".join((CONTENT/"publisher.pub").read_text().split()[:2])
    desired = dict(release=release, publisher_public_key=key,
                   package_base64=base64.b64encode((CONTENT/"package.cowboy-plugin").read_bytes()).decode(),
                   host_bundle_base64=base64.b64encode((CONTENT/"plugin-hostbundle.json").read_bytes()).decode())
    (admin/"release.json").write_text(json.dumps(desired))
    grant = dict(id="codex", publisher=release["publisher"], public_key=key, rights=["start_worker","login"])
    for name in ("manifest", "program", "release"):
        grant[name+"_sha256"] = sha((admin/(name+".json")).read_bytes())
    (admin/"grant").write_text(json.dumps(grant))
    session = plugin(admin/"session", dict(start_worker="lookup", write_prompt="lookup",
                     stop="never_repeat", answer_permission="never_repeat", notify="never_repeat"))
    session["replay"] = str(admin/"replay")
    program = plugin(provider, dict(start_worker="lookup", login="never_repeat"))
    place = dict(machine="fixture", exit="exit", network="network")
    policy = json.loads(Path("/etc/fixture-policy").read_bytes())
    policy.update(places=[place], own_login_allowed=True)
    manifest = json.loads((CONTENT/"package.cowboy-provider").read_bytes())["manifest"]
    account = dict(policy=policy, plugin={}, place=place, admitted=True, provider="codex",
                   provider_account_id=ACCOUNT, provider_version=release["plugin_version"],
                   provider_generation_digest=release["artifact_digest"], generation="fixture",
                   auth_contract_fingerprint=manifest["compatibility"]["auth_contract_fingerprint"],
                   provider_directory=str(admin), provider_policy=str(admin/"grant"), cwd="/")
    signin = dict(issuer="https://issuer.test/oauth2/v4", client_id="AQEBAQEBAQEBAQEBAQEBAQ",
                  owner="person", account_epoch=5, key_generation=3, capability_generation=2,
                  public_origin="https://"+NAME, client_secret_file=str(admin/"client"),
                  session_seconds=600, state_dir=str(AUTH))
    cfg = dict(listen=f"127.0.0.1:{PORT}", public_name=NAME, service_id=SERVICE_ID, scope="fixture", signin=signin,
               ledger=str(STATE/"ledger"), witness="/var/lib/matrix-next-witness/head",
               backup=str(STATE/"copies"), page=str(page), account=account, plugins=[session,program],
               provider_kinds={program["digest"]:"codex"}, machines={"fixture":sha(TOKEN.encode())[7:]})
    if SHIPPED:
        shutil.copyfile(admin/"client", config/"signin-key.json")
        (admin/"client").unlink()
        signin["client_secret_file"] = "/run/credentials/matrix-next.service/signin-key.json"
        cfg.update(witness=str(witness/"generation"), backup=str(BASE_STATE/"backups"))
    else:
        (STATE/"copies").mkdir()
        shutil.chown(STATE/"copies", SERVICE, SERVICE)
    for path in [admin, *admin.rglob("*")]:
        shutil.chown(path, SERVICE, SERVICE)
    settings = config/"service.json"
    settings.write_text(json.dumps(cfg))
    if SHIPPED:
        return  # The unit initializes with its own credentials and init.conf.
    initial = STATE/"init.json"
    shutil.copyfile(settings, initial)
    shutil.chown(initial, SERVICE, SERVICE)
    as_service(BIN/"service", "--init", initial)
    initial.unlink()


def record(tag):
    with (ROOT/"events").open("a") as log:
        print(tag, file=log)


class Relay(Host):
    def send(self, body):
        packet = json.loads(body)
        if packet.get("type") == "welcome":
            record("welcome")
        assert packet.get("frame", {}).get("type") != "core_command"
        if packet.get("command", {}).get("command") == "begin_native_login":
            record("begin")
        self.ws.send(body)

    def machine_only(self, packet):
        kind = packet.get("event", {}).get("event")
        if kind in ("login_challenge", "native_profile_completed", "plugin_inventory"):
            record(kind)
        return False


def foreign():
    guest_only()
    with socket.socket(socket.AF_UNIX) as sock:
        try:
            sock.connect(str(SOCKET))
        except PermissionError as error:
            assert error.errno == 13
            return
        raise AssertionError("foreign user connected")


def denied():
    subprocess.run(["runuser", "-u", "fixture", "--", sys.executable, __file__, "foreign"],
                   check=True, timeout=5)


def account(*args):
    return json.loads(as_service(BIN/"cli", "account", SOCKET, *args))


def events():
    log = ROOT/"events"
    return log.read_text().splitlines() if log.exists() else []


def private_ledger():
    files = list((STATE/"ledger").glob("ledger.sqlite*"))
    assert files
    for path in files:
        data = path.read_bytes()
        assert not any(word.encode() in data for word in (URL, CODE, MARKER))


def verify():
    uid = pwd.getpwnam(SERVICE).pw_uid
    assert uid not in (0, 1000)
    pid = int(subprocess.check_output(["systemctl", "show", "-p", "MainPID",
                                      "--value", "matrix-next.service"]))
    assert Path(f"/proc/{pid}").stat().st_uid == uid
    assert SOCKET.is_socket()
    for path, mode in ((SOCKET, 0o600), (AUTH, 0o700)):
        assert path.stat().st_uid == uid and stat.S_IMODE(path.stat().st_mode) == mode
    denied()
    assert not account("status")["login_confirmed"]
    deadline = time.monotonic() + 30
    while "welcome" not in events():
        assert time.monotonic() < deadline, "no authenticated welcome"
        time.sleep(.05)
    assert account("open", "1", "fixture")["owner"] == "new"
    assert account("login", "login-1")["login"]["state"] == "sent"
    seen = False
    while True:
        view = account("login-status", "login-1")
        login = view["login"]
        assert login["request_id"] == "login-1" and login["generation"] == 1
        if login["state"] == "completed":
            assert seen and view["login_confirmed"]
            assert not login.get("verification_url") and not login.get("user_code")
            break
        assert login["state"] == "sent" and time.monotonic() < deadline
        if login.get("user_code") and not seen:
            assert login["verification_url"] == URL and login["user_code"] == CODE
            # The login process must be outside the service account even
            # while it is waiting for the synthetic device authorization.
            began, = (ROOT/"state").rglob("began")
            assert began.stat().st_uid == 1000
            for process in Path("/proc").glob("[0-9]*"):
                try:
                    if process.stat().st_uid == uid:
                        assert "matrix-next.service" in (process/"cgroup").read_text()
                except ProcessLookupError:
                    continue
                except FileNotFoundError:
                    continue
            denied()
            assert account("login-status", "login-1")["login"]["user_code"] == CODE
            private_ledger()
            seen = True
        time.sleep(.05)
    assert account("status")["login_confirmed"]
    began, = (ROOT/"state").rglob("began")
    assert began.stat().st_uid == 1000 and began.parent.name == ".codex"
    for kind in ("begin", "login_challenge", "native_profile_completed"):
        assert events().count(kind) == 1, kind


def privacy():
    ledger = STATE/"ledger"
    journal = subprocess.check_output(["journalctl", "-b", "--no-pager", "-o", "cat"])
    assert journal and not any(word.encode() in journal for word in (URL, CODE, MARKER))
    private_ledger()
    with sqlite3.connect((ledger/"ledger.sqlite").as_uri()+"?mode=ro", uri=True) as db:
        assert db.execute("SELECT generation,state FROM native_logins").fetchall() == [(1,"completed")]


if __name__ == "__main__":
    if not __debug__ or not Path("/run/real-program-guest").is_file():
        raise SystemExit("requires disposable test guest")
    subprocess.run(["systemd-detect-virt", "--vm"], check=True, stdout=subprocess.DEVNULL)
    os.umask(0o077)
    {"stage":stage, "configure":configure, "machine":machine, "verify":verify,
     "foreign":foreign, "privacy":privacy}[sys.argv[1]](*sys.argv[2:])
