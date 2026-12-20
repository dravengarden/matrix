import { test } from "bun:test";
import { assertEquals, assert } from "../../../tools/test-assert";
import worker, { handleRequest } from "./index";
import { DEFAULT_HOME_ORIGINS, type Send } from "./routing";

const base = "https://matrix.example";
const request = (path: string, init?: RequestInit) => new Request(base + path, init);

function assertBaseline(response: Response) {
  assertEquals(response.headers.get("x-frame-options"), "DENY");
  assertEquals(response.headers.get("x-content-type-options"), "nosniff");
  assertEquals(response.headers.get("referrer-policy"), "no-referrer");
  assertEquals(
    response.headers.get("strict-transport-security"),
    "max-age=31536000; includeSubDomains",
  );
}

async function rejected(input: Request, status: number, binding?: unknown) {
  let calls = 0;
  const send = async () => {
    calls++;
    return new Response();
  };
  const response = await handleRequest(
    input,
    { HOME_ORIGINS: binding, ASSETS: { fetch: send } },
    send,
  );
  assertEquals(calls, 0, input.url);
  assertEquals(response.status, status, input.url);
  assertBaseline(response);
  assertEquals(response.headers.get("cache-control"), "no-store");
  return response;
}

async function capture(input: Request, reply = new Response("ok")) {
  const sent: Request[] = [];
  const response = await handleRequest(input, {}, async (outbound) => {
    sent.push(outbound);
    return reply;
  });
  assertEquals(sent.length, 1);
  assertEquals(response.headers.get("cache-control"), "no-store");
  if (response.status !== 101) assertBaseline(response);
  return { response, outbound: sent[0] };
}

for (const id of ["hawk", "falcon"]) {
  test(`${id} forwards HTTPS with exact path, query and body`, async () => {
    const rest = "/api/a%20b?q=a%2Fb&q=+&empty=";
    const { response, outbound } = await capture(
      request(`/homes/${id}${rest}`, { method: "POST", body: "payload" }),
      new Response("result", { status: 201, headers: { "cache-control": "public" } }),
    );
    assertEquals(outbound.url, `https://${id}-edge.stormbird.xyz${rest}`);
    assertEquals(outbound.redirect, "manual");
    assertEquals(outbound.cache, "no-store");
    assertEquals(outbound.method, "POST");
    assertEquals(await outbound.text(), "payload");
    assertEquals(response.status, 201);
    assertEquals(await response.text(), "result");
  });

  test(`${id} preserves WebSocket handshakes and proof subprotocol`, async () => {
    for (const rest of ["/ws?x=1", "/peer/stream?x=2", "/"]) {
      const { outbound, response } = await capture(
        request(`/homes/${id}${rest}`, {
          headers: {
            Upgrade: "WebSocket",
            Connection: "keep-alive, Upgrade, X-Remove",
            "X-Remove": "discard",
            "Sec-WebSocket-Protocol": "proof",
            "Sec-WebSocket-Version": "13",
            "Sec-WebSocket-Key": "test",
          },
        }),
        new Response(null, { status: 101, headers: { "Sec-WebSocket-Protocol": "proof" } }),
      );
      assertEquals(outbound.url, `https://${id}-edge.stormbird.xyz${rest}`);
      assertEquals(outbound.headers.get("connection"), "Upgrade");
      assertEquals(outbound.headers.get("upgrade"), "websocket");
      assertEquals(outbound.headers.get("sec-websocket-protocol"), "proof");
      assertEquals(outbound.headers.get("sec-websocket-key"), "test");
      assertEquals(outbound.headers.get("sec-websocket-version"), "13");
      assertEquals(outbound.headers.has("x-remove"), false);
      assertEquals(response.status, 101);
      assertEquals(response.headers.get("sec-websocket-protocol"), "proof");
    }
  });
}

test("strips proxy claims and connection options while retaining Home credentials", async () => {
  const remove = [
    "Host",
    "X-Forwarded-For",
    "X-Forwarded-Host",
    "X-Forwarded-Proto",
    "X-Forwarded-Port",
    "X-Real-IP",
    "Forwarded",
    "X-Peer-Node-Id",
    "X-Home-Origin",
    "X-Original-URL",
    "X-Rewrite-URL",
    "CF-Connecting-IP",
    "True-Client-IP",
    "Keep-Alive",
    "Proxy-Authenticate",
    "Proxy-Authorization",
    "Proxy-Connection",
    "TE",
    "Trailer",
    "Transfer-Encoding",
    "Upgrade",
    "Sec-WebSocket-Key",
    "X-Hop",
  ];
  const keep = {
    Authorization: "Bearer sample",
    "X-Client-Cert": "client",
    "X-MTLS-Proof": "proof",
    Cookie: "session=sample",
    Origin: base,
  };
  const headers = new Headers(keep);
  for (const name of remove) headers.set(name, "untrusted");
  headers.set("Connection", "keep-alive, x-hop");
  headers.set("X-Matrix-Edge-Leg", "trusted");
  const { outbound } = await capture(request("/homes/hawk/api", { headers }));
  for (const name of [...remove, "Connection"])
    assertEquals(outbound.headers.has(name), false, name);
  for (const [name, value] of Object.entries(keep)) assertEquals(outbound.headers.get(name), value);
  assertEquals(outbound.headers.get("x-matrix-edge-leg"), "cloudflare_edge");
});

test("only the exact pinned pairs can form a nonempty binding", async () => {
  const { hawk, falcon } = DEFAULT_HOME_ORIGINS;
  for (const origin of [
    "https://example.org",
    "https://*.stormbird.xyz",
    "https://127.0.0.1",
    "https://[::1]",
    "http://hawk-edge.stormbird.xyz",
    hawk.toUpperCase(),
    hawk + "/",
    hawk + "/path",
    hawk + "?query",
    hawk + "#fragment",
    hawk + ":443",
    hawk + ":8443",
    "https://u:p@hawk-edge.stormbird.xyz",
    falcon,
    false,
    null,
  ]) {
    await rejected(request("/homes/falcon/api"), 503, { hawk: origin, falcon });
  }
  for (const binding of [null, {}, [], "hawk", { other: hawk }, { constructor: hawk }])
    await rejected(request("/edge/healthz"), 503, binding);
  await rejected(request("/homes/falcon/ws"), 404, { hawk });
  const health = await worker.fetch(request("/edge/healthz"), { HOME_ORIGINS: { hawk } });
  assertEquals(await health.json(), { ok: true, stateless: true, homes: ["hawk"] });
});

test("raw traversal and ambiguous paths are rejected before URL normalization", async () => {
  for (const part of [
    "..",
    "%2e%2E",
    ".%2e",
    "%252e%252e",
    "%2f",
    "%2F",
    "%252f",
    "\\",
    "\0",
    "%00",
    "%5c",
    "\t",
    "%1f",
    "%7F",
    "%zz",
    "%c0%af",
    "/host",
    "https://example.org",
  ]) {
    const input = request("/");
    // Fetch constructors can erase the original spelling before the handler sees it.
    Object.defineProperty(input, "url", { value: base + "/homes/hawk/" + part + "/api" });
    await rejected(input, 400);
  }
  await rejected(request("/homes/hawk/a%2fb"), 400);
});

test("unknown, recursive and internal paths never reach assets or a tunnel", async () => {
  for (const path of [
    "/homes",
    "/homes/hawk",
    "/homes/other/ws",
    "/homes/constructor/ws",
    "/homes/HAWK/api",
    "/edge/unknown",
    "/homes/hawk/%68omes/falcon/ws",
    "/homes/falcon/metrics",
    "/homes/hawk/api/machine/private",
    "/homes/hawk/api/auth/device/refresh",
  ]) {
    await rejected(request(path), 404);
  }
});

test("rejects plaintext and unsupported schemes before dispatch", async () => {
  for (const path of ["/homes/hawk/api", "/edge/healthz", "/"]) {
    await rejected(
      new Request("http://matrix.example" + path, { headers: { "X-Forwarded-Proto": "https" } }),
      426,
    );
  }
  await rejected(new Request("ftp://matrix.example/homes/hawk/ws"), 400);
});

test("tunnel hostnames cannot recursively route to either Home", async () => {
  for (const origin of Object.values(DEFAULT_HOME_ORIGINS)) {
    await rejected(new Request(origin + "/homes/hawk/ws"), 404);
    await rejected(new Request(origin + "./homes/hawk/ws"), 404);
    await rejected(new Request(origin + "../homes/falcon/ws"), 404);
    await rejected(new Request(origin + "/homes/falcon/ws"), 404);
  }
});

test("method allowlists apply before dispatch", async () => {
  for (const method of ["GET", "HEAD", "POST", "PUT", "DELETE", "OPTIONS"]) {
    const { outbound } = await capture(request("/homes/hawk/api", { method }));
    assertEquals(outbound.method, method);
  }
  const { outbound } = await capture(
    request("/homes/hawk/api/agents/123", {
      method: "PATCH",
      body: '{"name":"updated"}',
      headers: { "content-type": "application/json" },
    }),
  );
  assertEquals(outbound.url, "https://hawk-edge.stormbird.xyz/api/agents/123");
  assertEquals(outbound.method, "PATCH");
  assertEquals(await outbound.json(), { name: "updated" });
  for (const method of ["TRACE", "CONNECT"]) {
    // Fetch constructors may reject these methods before the Worker sees them.
    const input = request("/homes/hawk/api");
    Object.defineProperty(input, "method", { value: method });
    const response = await rejected(input, 405);
    assertEquals(response.headers.get("allow"), "GET, HEAD, POST, PUT, PATCH, DELETE, OPTIONS");
  }
  await rejected(request("/edge/healthz", { method: "POST" }), 405);
  await rejected(request("/", { method: "DELETE" }), 405);
});

test("redirects and upstream errors fail closed without reflecting details", async () => {
  const failure: Send = async () => {
    throw new Error("private");
  };
  for (const send of [failure, async () => Response.redirect("https://example.org")]) {
    const response = await handleRequest(request("/homes/hawk/api"), {}, send);
    assertEquals(response.status, 502);
    assertBaseline(response);
    assertEquals(response.headers.get("location"), null);
    assertEquals(await response.text(), "");
  }
});

test("health reports only sorted Home names and statelessness", async () => {
  const response = await worker.fetch(request("/edge/healthz"), {});
  assertEquals(response.status, 200);
  assertEquals(response.headers.get("cache-control"), "no-store");
  assertBaseline(response);
  assertEquals(await response.json(), { ok: true, stateless: true, homes: ["falcon", "hawk"] });
});

test("built SPA documents match Controller CSP for GET and HEAD", async () => {
  const html =
    '<script>boot()</script><script src="/app.js"></script><script type="application/json">{"ready":true}</script>';
  const fetch: Send = async (input) => {
    assertEquals(input.method, "GET");
    assert(!input.headers.has("authorization"));
    return new Response(html, { headers: { "content-type": "text/html; charset=utf-8" } });
  };
  for (const method of ["GET", "HEAD"]) {
    const response = await worker.fetch(
      new Request("https://app.example:8443/session", {
        method,
        headers: { Authorization: "private" },
      }),
      { ASSETS: { fetch } },
    );
    assertBaseline(response);
    assertEquals(
      response.headers.get("content-security-policy"),
      [
        "default-src 'self'",
        "script-src 'self' 'wasm-unsafe-eval' 'sha256-MeZS89WlF0u+o0hCvHTBt4q1WHU+U+sJKgbdRUc36mY=' 'sha256-s0L8KG0CFswhLg17ojSJTi5yg93xT5Wa3w/n/VkkMIo='",
        "style-src 'self' 'unsafe-inline'",
        "img-src 'self' data: blob:",
        "font-src 'self' data:",
        "media-src 'self' data: blob:",
        "connect-src 'self' wss://app.example:8443 ipc: http://ipc.localhost",
        "worker-src 'self' blob:",
        "object-src 'none'",
        "base-uri 'none'",
        "form-action 'self'",
        "frame-ancestors 'none'",
      ].join("; "),
    );
    assertEquals(await response.text(), method === "HEAD" ? "" : html);
  }
});

test("non-HTML assets and offline shells retain strict CSP for GET and HEAD", async () => {
  const fetch: Send = async (input) => {
    assertEquals(input.url, base + "/session");
    assert(!input.headers.has("authorization"));
    return new Response("asset", { headers: { "x-frame-options": "SAMEORIGIN" } });
  };
  for (const ASSETS of [undefined, { fetch }]) {
    for (const method of ["GET", "HEAD"]) {
      const response = await worker.fetch(
        request("/session", { method, headers: { Authorization: "private" } }),
        { ASSETS },
      );
      assertEquals(response.status, 200);
      assertEquals(
        response.headers.get("content-security-policy"),
        "default-src 'self'; script-src 'self'; style-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'",
      );
      assertBaseline(response);
      const body = await response.text();
      if (method === "HEAD") assertEquals(body, "");
      else if (ASSETS) assertEquals(body, "asset");
      else assert(body.includes("offline"));
    }
  }
});
