"""Run inside the isolated guest. All identities and cookie values are synthetic."""
import asyncio
import json
import re
import ssl
import sys
import subprocess
from pathlib import Path

from aiohttp import ClientSession, DummyCookieJar, TCPConnector, web

ORIGIN = "https://service.invalid"
OLD = ["cowboy_user=first", "__Host-cowboy_cardea_passkey=proof", "cowboy_admin=admin",
       "cowboy_oidc=pending", "__Host-session-extra=unrelated"]
NEW = ["__Host-session=second", "__Host-sign-in=start"]
MIXED = [NEW[1], OLD[0], NEW[0], *OLD[1:]]
SCOPED = "/accounts/demo_2-B/v1/commands"
CREATE = {"tag": "create", "session": "n-one", "operation": "one", "provider": "codex"}
received = asyncio.Event()


async def listen(side, port):
    async def handle(request):
        cookies = [pair.strip() for header in request.headers.getall("Cookie", [])
                   for pair in header.split(";") if pair.strip()]
        evidence = [side, request.raw_path, cookies, request.headers.get("Origin"), request.host]
        if request.path == SCOPED and request.method == "POST":
            return web.json_response([*evidence, await request.json()])
        if request.path == "/ws" and side == "old":
            ws = web.WebSocketResponse()
            await ws.prepare(request)
            await ws.send_json(evidence)
            await ws.send_str(await ws.receive_str())
            await ws.close()
            return ws
        if request.path == "/v1/watch" and side == "new":
            stream = web.StreamResponse(headers={"Content-Type": "application/x-ndjson"})
            await stream.prepare(request)
            await stream.write(b"{}\n")
            await asyncio.wait_for(received.wait(), 5)
            await stream.write(b'{"session":"n-one"}\n')
            await stream.write_eof()
            return stream
        return web.json_response(evidence)

    app = web.Application()
    app.router.add_route("*", "/{path:.*}", handle)
    runner = web.AppRunner(app, access_log=None)
    await runner.setup()
    await web.TCPSite(runner, "127.0.0.1", port).start()
    return runner


def headers(pairs=MIXED, origin=ORIGIN):
    return {"Origin": origin, "Cookie": "; ".join(pairs)}


async def routing(client):
    routes = json.loads(Path(sys.argv[1]).read_text())
    assert "/ws" in routes and len(routes) >= 400
    for pattern in routes:
        if pattern == "/ws":
            continue  # Exercised as a real WebSocket below.
        path = re.sub(r"\{[^}]+\}", "example", pattern)
        async with client.get(ORIGIN + path, allow_redirects=False) as reply:
            assert (await reply.json())[:2] == ["old", path], pattern
    print(len(routes), "legacy route patterns including /ws")
    for side, paths in [
        ("new", ["/v1/", "/v1/commands", "/v1/me", "/v1/projects", "/v1/unknown?x=1", "/auth/sign-in",
                 "/accounts/a/v1/account", "/accounts/" + "a" * 48 + "/v1/account?q=1",
                 "/auth/callback?code=fixture&state=test", "/auth/sign-out"]),
        ("old", ["/", "/sw.js", "/api/sessions", "/api/machine/enroll", "/healthz",
                 "/v1", "/v10/list", "/V1/list", "/auth/sign-in/", "/auth/callback/x",
                 "/accounts/demo/v1/commands/", "/accounts/demo/v1/account/x",
                 "/accounts/demo/v1/accounts", "/accounts/demo/v1/me", "/accounts/demo/v1/other", "/accounts//v1/commands",
                 "/accounts/a.b/v1/commands", "/accounts/" + "a" * 49 + "/v1/commands",
                 "/auth/sign-outside", "/auth/other?next=/auth/sign-in"]),
    ]:
        for path in paths:
            async with client.get(ORIGIN + path, headers=headers()) as reply:
                seen = await reply.json()
                assert seen[:2] == [side, path], (path, seen)
                assert seen[3:] == [ORIGIN, "service.invalid"]
    async with client.post(ORIGIN + SCOPED, json=CREATE, headers=headers()) as reply:
        seen = await reply.json()
        assert seen == ["new", SCOPED, [NEW[1], NEW[0]], ORIGIN, "service.invalid", CREATE], seen
    print("exact routes, query, origin and host passed")


async def cookies(client):
    for pairs in [MIXED, MIXED[::-1], NEW, OLD, [*NEW, *NEW, *OLD, *OLD]]:
        for path, allowed in [("/api/sessions", OLD), ("/v1/commands", NEW),
                              ("/accounts/demo/v1/account", NEW)]:
            async with client.post(ORIGIN + path, headers=headers(pairs)) as reply:
                seen = (await reply.json())[2]
                assert seen == [item for item in pairs if item in allowed], (path, seen)
    print("cookie separation passed")


async def socket(client):
    async with client.ws_connect(ORIGIN + "/ws?resume=1", headers=headers()) as ws:
        assert await ws.receive_json() == ["old", "/ws?resume=1", OLD, ORIGIN, "service.invalid"]
        await ws.send_str("fixture")
        assert await ws.receive_str() == "fixture"
    print("legacy WebSocket passed")


async def watch(client):
    async with client.post(ORIGIN + "/v1/watch", headers=headers()) as reply:
        assert await asyncio.wait_for(reply.content.readline(), 3) == b"{}\n"
        received.set()
        assert await reply.content.readline() == b'{"session":"n-one"}\n'
    print("first watch notice delivered before second was sent")


async def service(client):
    async with client.post(ORIGIN + "/v1/commands", json={"tag": "list"}, headers=headers(OLD)) as r:
        assert r.status == 401 and "sign-in required" in await r.text()
    auth = headers(OLD)
    auth["Authorization"] = "Bearer " + Path("/run/matrix-guest/guest-only").read_text().strip()
    async with client.post(ORIGIN + "/v1/commands", json={"tag": "list"}, headers=auth) as r:
        assert r.status == 200, r.status
        assert (await r.json())["sessions"] == []
    async with client.get(ORIGIN + "/auth/sign-in", allow_redirects=False) as r:
        assert r.status == 503  # No issuer in the guest.
    async with client.get(ORIGIN + "/auth/callback?code=x&state=y", headers=headers()) as r:
        assert r.status == 401
    async with client.post(ORIGIN + "/auth/sign-out", headers=headers(origin="https://other.invalid")) as r:
        assert r.status == 403
    async with client.post(ORIGIN + "/auth/sign-out", headers=headers()) as r:
        assert r.status == 204 and set(r.cookies) == {"__Host-session"}
        assert r.cookies["__Host-session"]["max-age"] == "0"
    print("service API, offline sign-in, callback, origin refusal and sign-out passed")


async def main():
    old = await listen("old", 8080)
    new = await listen("new", 8081)
    tls = ssl.create_default_context(cafile="/run/guest.crt")
    async with ClientSession(connector=TCPConnector(ssl=tls), cookie_jar=DummyCookieJar()) as client:
        await routing(client)
        await cookies(client)
        await socket(client)
        await watch(client)
        await new.cleanup()
        for path in ["/v1/commands", SCOPED]:
            async with client.post(ORIGIN + path, json=CREATE) as reply:
                assert reply.status == 502
        await socket(client)
        subprocess.run(["systemctl", "start", "matrix-next.service"], check=True)
        for _ in range(100):
            try:
                _, writer = await asyncio.open_connection("127.0.0.1", 8081)
                writer.close()
                break
            except ConnectionRefusedError:
                await asyncio.sleep(0.1)
        await service(client)
        await socket(client)
        await old.cleanup()
        async with client.get(ORIGIN + "/api/sessions") as reply:
            assert reply.status == 502
        await service(client)
        print("independent outages passed")


asyncio.run(asyncio.wait_for(main(), 45))
