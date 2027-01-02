#!/usr/bin/env python3
"""Timings of the gateway on their way to the collector on this host.

The gateway and `prefer.py` send datagrams here and never wait for them. This
keeps at most KEEP rows in memory and drops the oldest while the collector is
away. Once a minute it adds how the kernel sees the connections to the proxy
exits; the phones' side is the work of the collector's own `lines.py`. A row
holds a route, numbers, short words and the two IDs of a trace, no address."""
import collections
import json
import os
from pathlib import Path
import re
import secrets
import socket
import struct
import threading
import time

KEEP, BATCH, GATHER, ANSWER, AWAY = 3000, 200, 2.0, 3.0, 10.0
PARENT = re.compile(r"00-([0-9a-f]{32})-([0-9a-f]{16})-[0-9a-f]{2}")
ROUTE = re.compile(r"(/v1)?[a-z/._-]{0,48}")
DEVICES = {"iphone", "ipad", "mac", "android", "other"}
ESTABLISHED = 1


def number(value):
    try:
        return round(max(0.0, float(value)), 1)
    except (TypeError, ValueError):
        return None


def request(raw, lines):
    """One line of the gateway's log as a row."""
    status, whole = int(raw.get("status", 0)), float(raw.get("duration", 0)) * 1000
    proxy, upstream = number(raw.get("proxy")), number(raw.get("upstream"))
    found = PARENT.fullmatch(str(raw.get("parent", "")))
    route = str(raw.get("route", "other"))
    line = lines.get(str(raw.get("line", "")))
    fields = {
        "http.route": route if ROUTE.fullmatch(route) else "other",
        "device": raw["device"] if raw.get("device") in DEVICES else "other",
        "http.response.status_code": status,
        # 499: the phone left. The service's own refusals are answers.
        "outcome": "aborted" if status in (0, 499) else "failed" if line and status in (502, 503, 504) else "ok",
        "duration_ms": round(whole, 1),
        "bytes": int(raw.get("size", 0)), "sent_bytes": int(raw.get("bytes_read", 0)),
        "line": line or ("none" if proxy is not None else "here"),
    }
    if line:
        fields["way_out"] = line[0]
    if proxy is not None:
        # Until the whole question is here, and how long a line was looked for.
        fields["phone_ms"] = round(max(0.0, whole - proxy), 1)
        if upstream is not None:
            fields["line_wait_ms"] = round(max(0.0, proxy - upstream), 1)
    first, retries = number(raw.get("first")), number(raw.get("retries"))
    if first is not None:
        fields["first_byte_ms"] = first
    if retries:
        fields["retries"] = int(retries)
    return {"event": "gateway.request", "at": round((float(raw["ts"]) - whole / 1000) * 1000),
            **({"trace": found[1], "span": found[2]} if found else {}), "fields": fields}


def sockets():
    """Every standing TCP connection: both ends and the kernel's counters."""
    with socket.socket(socket.AF_NETLINK, socket.SOCK_RAW, 4) as line:
        line.settimeout(1)
        for family in (socket.AF_INET, socket.AF_INET6):
            body = struct.pack("=BBBBI", family, socket.IPPROTO_TCP, 2, 0, 1 << ESTABLISHED) + bytes(48)
            line.send(struct.pack("=IHHII", 16 + len(body), 20, 0x301, 1, 0) + body)
            more = True
            while more:
                data = line.recv(1 << 17)
                while len(data) >= 16:
                    length, kind = struct.unpack_from("=IH", data)
                    if kind in (2, 3) or length < 16:
                        more = False
                        break
                    one = told(data[16:length])
                    if one:
                        yield one
                    data = data[(length + 3) & ~3:]


def told(message):
    family, info, at = message[0], b"", 72
    size = 4 if family == socket.AF_INET else 16
    own, other = (socket.inet_ntop(family, message[start:start + size]) for start in (8, 24))
    while at + 4 <= len(message):
        length, kind = struct.unpack_from("=HH", message, at)
        if length < 4:
            break
        if kind == 2:
            info = message[at + 4:at + length]
        at += (length + 3) & ~3
    if len(info) < 216 or own == other:
        return None
    return {"cookie": message[44:52], "peer": other.removeprefix("::ffff:"), "rtt": struct.unpack_from("=I", info, 68)[0] / 1000,
            "acked": struct.unpack_from("=Q", info, 120)[0], "resent": struct.unpack_from("=Q", info, 208)[0]}


def names():
    """Addresses of the proxy exits, if the host tells them."""
    try:
        found = json.loads((Path(os.environ["CREDENTIALS_DIRECTORY"]) / "exits.json").read_text())
        return {str(address): re.sub(r"[^a-z0-9-]", "", str(name).lower())[:24] for address, name in found.items()}
    except (KeyError, OSError, ValueError, AttributeError):
        return {}


class Exits:
    """The connections to each proxy exit, and what was sent again since the last look."""

    def __init__(self, known):
        self.known, self.last = known, {}

    def look(self, found):
        peers, last = {}, {}
        for one in found:
            name = self.known.get(one["peer"])
            if name is None:
                continue
            before = self.last.get(one["cookie"], (0, 0))
            last[one["cookie"]] = (one["acked"], one["resent"])
            row = peers.setdefault(name, [[], 0, 0])
            row[0].append(one["rtt"])
            row[1] += max(0, one["acked"] - before[0])
            row[2] += max(0, one["resent"] - before[1])
        self.last = last
        return [{"event": "gateway.exit", "fields": {
            "peer": name, "count": len(rtt), "rtt_ms": round(sorted(rtt)[len(rtt) // 2], 1),
            "acked_bytes": acked, "resent_bytes": resent}} for name, (rtt, acked, resent) in sorted(peers.items())]


class Rows:
    def __init__(self):
        self.start, self.count, self.dropped = secrets.token_hex(8), 0, 0
        self.queue, self.lock = collections.deque(), threading.Lock()

    def put(self, row):
        with self.lock:
            self.count += 1
            # A batch that is sent twice replaces itself at the collector.
            self.queue.append({"at": round(time.time() * 1000), **row, "key": f"{self.start}.{self.count}"})
            if len(self.queue) > KEEP:
                self.queue.popleft()
                self.dropped += 1

    def take(self):
        with self.lock:
            return [self.queue.popleft() for _ in range(min(BATCH, len(self.queue)))]

    def back(self, rows):
        with self.lock:
            self.queue.extendleft(reversed(rows[max(0, len(rows) + len(self.queue) - KEEP):]))


def value(item):
    if isinstance(item, int):
        return {"intValue": str(item)}
    return {"doubleValue": item} if isinstance(item, float) else {"stringValue": str(item)[:64]}


def report(rows):
    return json.dumps({"resourceLogs": [{
        "resource": {"attributes": [{"key": "service.name", "value": {"stringValue": "matrix-next-place"}}]},
        "scopeLogs": [{"scope": {"name": "matrix.timings", "version": "1"}, "logRecords": [
            {"timeUnixNano": f"{row['at']}000000", "severityNumber": 9, "eventName": row["event"],
             **({"traceId": row["trace"], "spanId": row["span"]} if "trace" in row else {}),
             "attributes": [{"key": key, "value": value(item)} for key, item in {**row["fields"], "vela.key": row["key"]}.items()]}
            for row in rows]}]}]}).encode()


def send(rows, path):
    body = report(rows)
    try:
        with socket.socket(socket.AF_UNIX) as out:
            out.settimeout(ANSWER)
            out.connect(path)
            out.sendall(b"POST /v1/logs HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n"
                        b"Content-Type: application/json\r\nContent-Length: %d\r\n\r\n" % len(body) + body)
            status = out.recv(12)
    except OSError:
        return False
    if status.startswith(b"HTTP/1.1 4"):
        print("the collector does not take these rows", flush=True)
        return True
    return status == b"HTTP/1.1 200"


def deliver(rows, path):
    while True:
        batch = rows.take()
        if not batch:
            time.sleep(GATHER)
        elif not send(batch, path):
            rows.back(batch)
            time.sleep(AWAY)


def main():
    pair = lambda text: (text.rsplit(":", 1)[0], int(text.rsplit(":", 1)[1]))  # noqa: E731
    lines = {os.environ[name]: name.lower() for name in ("A_CALLS", "A_LONG", "B_CALLS", "B_LONG")}
    rows, exits = Rows(), Exits(names())
    threading.Thread(target=deliver, args=(rows, os.environ["PLACE_COLLECTOR"]), daemon=True).start()
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as ear:
        ear.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 1 << 20)
        ear.bind(pair(os.environ["PLACE_WATCH"]))
        ear.settimeout(5)
        looked = time.monotonic() - 50
        while True:
            try:
                for text in ear.recv(1 << 16).splitlines():
                    raw = json.loads(text)
                    event = raw.pop("event", None)
                    rows.put({"event": event, "fields": raw} if event else request(raw, lines))
            except TimeoutError:
                pass
            except (ValueError, KeyError, TypeError, AttributeError):
                rows.dropped += 1
            if time.monotonic() - looked >= 60:
                looked = time.monotonic()
                try:
                    for row in exits.look(sockets()):
                        rows.put(row)
                except OSError:
                    pass
                if rows.dropped:
                    count, rows.dropped = rows.dropped, 0
                    rows.put({"event": "gateway.dropped", "fields": {"records": count}})


if __name__ == "__main__":
    main()
