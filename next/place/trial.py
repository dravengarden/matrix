#!/usr/bin/env python3
"""Watches a step of the release from Hawk, and takes the gateway away at a limit.

trial.py look                one look, exit 1 at a limit
trial.py watch [MINUTES]     a look every 15 s, 15 minutes without a number
trial.py watch --only-hosts  before there is a gateway: the other hosts alone

Everything it asks is read-only. At a limit `watch` runs the way back: the gateway
is stopped for good, so phones are refused and take the service's own address."""
import argparse
import json
import shlex
import socket
import ssl
import subprocess
import sys
import time
import urllib.error
import urllib.request

NAME = "next.stormbird.xyz"
LEGACY = "https://matrix.stormbird.xyz/healthz"
HERE = "100.64.0.9"
PLACE = ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10"]
# The overlay must never restart on these.
OTHERS = {"hawk": [], "falcon": [*PLACE, "falcon"], "ovh-us": [*PLACE, "ovh-us"]}
# It names the start of the program and that of the engine in it.
OVERLAY = "curl -sS -m 8 http://127.0.0.1:8790/api/v1/status"
EVERY, TRIES = 15, 3
LEAST = 200  # MiB available at the place

# One request that reached the service twice has the same span there twice.
TWICE = ("SELECT count(*) AS n FROM (SELECT span_id FROM logs WHERE event_name = 'http.server.request' AND span_id IS NOT NULL"
         " AND attributes ->> 'way' = 'gz' AND attributes ->> 'http.request.method' IN ('POST', 'PUT', 'PATCH', 'DELETE')"
         " GROUP BY span_id HAVING count(*) > 1)")
FAILED = ("SELECT count(*) AS n, count(*) FILTER (WHERE attributes ->> 'outcome' = 'failed') AS bad"
          " FROM logs WHERE event_name = 'gateway.request' AND ts_ms >= {since}")


def said(command, limit=30):
    done = subprocess.run(command, check=False, capture_output=True, text=True, timeout=limit)
    if done.returncode:
        raise OSError(f"{shlex.join(command)[:60]}: {done.stderr.strip()[-200:]}")
    return done.stdout


def fields(text):
    return dict(line.split("=", 1) for line in text.splitlines() if "=" in line)


def asked(host, query):
    lines = [line for line in said([*host, shlex.join(["sudo", "-n", "python3", "/opt/matrix-timings/timings.py", "sql", "--from", "1h", query])], 60).splitlines()
             if line and not line.startswith("#")]
    return [int(cell or 0) for cell in lines[1].split("\t")]


def healthy(address):
    try:
        with urllib.request.urlopen(address, timeout=10) as reply:
            return reply.status == 200
    except (OSError, urllib.error.URLError):
        return False


def front(place):
    """Milliseconds until the gateway answers as a phone sees it, over the forward
    of SSH, so from the place's own address. It is a call that goes to the service,
    which refuses it for want of a sign-in."""
    near, far = socket.socketpair()
    with near, far, subprocess.Popen([*place[:-1], "-W", f"{HERE}:443", place[-1]], stdin=far, stdout=far, stderr=subprocess.DEVNULL) as line:
        far.close()
        try:
            near.settimeout(15)
            with ssl.create_default_context().wrap_socket(near, server_hostname=NAME) as phone:
                began = time.monotonic()
                phone.sendall(f"GET /v1/me HTTP/1.1\r\nHost: {NAME}\r\nConnection: close\r\n\r\n".encode())
                text = b""
                while part := phone.recv(65536):
                    text += part
                head = text.split(b"\r\n\r\n")[0].lower()
                if not head.startswith(b"http/1.1 401") or b"matrix-place: gz" not in head:
                    raise OSError("an answer, but not the one of the service")
                return round((time.monotonic() - began) * 1000), phone.getpeercert()["notAfter"]
        finally:
            line.kill()


class Look:
    def __init__(self, place, only_hosts):
        self.place, self.only_hosts = place, only_hosts
        self.first, self.misses, self.began = {}, {}, round(time.time() * 1000)

    def missed(self, what, good, tries=TRIES):
        """A limit that counts only when it is broken several times in a row."""
        self.misses[what] = 0 if good else self.misses.get(what, 0) + 1
        return [what] if self.misses[what] >= tries else []

    def same(self, what, value, allowed=0):
        before = self.first.setdefault(what, value)
        if isinstance(value, int):
            return [f"{what}: {value - before} more"] if value - before > allowed else []
        return [f"{what}: {before} became {value}"] if before != value else []

    def look(self):
        red, seen = [], {}
        for host, line in OTHERS.items():
            try:
                now = json.loads(said([*line, *shlex.split(OVERLAY)]))
                started = [now["startedAt"], now["activity"]["runtimeStartedAt"]]
            except (OSError, KeyError, ValueError, subprocess.TimeoutExpired):
                red += self.missed(f"{host} does not answer", False)
                continue
            self.missed(f"{host} does not answer", True)
            red += self.same(f"overlay restarted on {host}", " ".join(started))
        seen["legacy"] = healthy(LEGACY) or healthy(LEGACY)
        if not seen["legacy"]:
            red.append("the legacy Matrix is not healthy")
        seen["service"] = healthy(f"https://{NAME}/healthz")
        red += self.missed("the service is not healthy", seen["service"])
        if self.only_hosts:
            return red, seen
        try:
            seen["front_ms"], seen["certificate"] = front(self.place)
            self.missed("the gateway does not answer", True)
        except (OSError, subprocess.TimeoutExpired) as error:
            seen["front"] = str(error)
            red += self.missed("the gateway does not answer", False)
        try:
            text = said([*self.place, "systemctl show matrix-place-gateway -p NRestarts; grep MemAvailable /proc/meminfo | tr ' ' '=' | tr -s '=' ;"
                         " echo overlay=$(sudo -n journalctl -q -u stormbird-device --since '-24h' -o cat | grep -c 'sing-box started')"])
            now = fields(text.replace("MemAvailable:=", "MemAvailable="))
            seen["free_mib"] = int(now["MemAvailable"].split("=")[0]) // 1024
            # Each new list of the proxy provider can cause one. Counted, not a limit.
            seen["overlay_starts_24h"] = int(now["overlay"])
            red += self.same("restarts of the gateway", int(now["NRestarts"]), 1)
            red += self.missed(f"less than {LEAST} MiB are free", seen["free_mib"] >= LEAST)
            self.missed("the place does not answer", True)
        except (OSError, KeyError, ValueError, subprocess.TimeoutExpired):
            red += self.missed("the place does not answer", False)
        try:
            seen["requests"], seen["failed"] = asked(self.place, FAILED.format(since=self.began))
            if seen["requests"] >= 20 and seen["failed"] * 20 > seen["requests"]:
                red.append(f"{seen['failed']} of {seen['requests']} requests failed")
            [twice] = asked(OTHERS["ovh-us"], TWICE)
            if twice:
                red.append(f"{twice} writes reached the service twice")
            self.missed("the timings do not answer", True)
        except (OSError, IndexError, ValueError, subprocess.TimeoutExpired) as error:
            seen["timings"] = str(error)[:120]
            red += self.missed("the timings do not answer", False, 8)
        return red, seen


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("what", choices=("look", "watch"))
    parser.add_argument("minutes", nargs="?", type=float, default=15)
    parser.add_argument("--only-hosts", action="store_true")
    parser.add_argument("--place", default="tencent", help="SSH target of the place, with options if it needs some")
    args = parser.parse_args()
    place = [*PLACE, *shlex.split(args.place)]
    watch, end = Look(place, args.only_hosts), time.monotonic() + args.minutes * 60
    while True:
        red, seen = watch.look()
        print(time.strftime("%H:%M:%S"), json.dumps(seen), *(f"LIMIT {one}" for one in red), flush=True)
        if red and args.what == "watch" and not args.only_hosts:
            try:
                said([*place, "sudo -n systemctl disable --now matrix-place-gateway"])
                print("The gateway is stopped. Phones take the service's own address for new connections.", flush=True)
            except (OSError, subprocess.TimeoutExpired):
                print("THE GATEWAY COULD NOT BE STOPPED. Take the rule off the phone now.", flush=True)
        if red:
            sys.exit(1)
        if args.what == "look" or time.monotonic() > end:
            return
        time.sleep(EVERY)


if __name__ == "__main__":
    main()
