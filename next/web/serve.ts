// Loopback preview only. Serve the static build and one fixed fixture endpoint.
import { assets } from "./assets.ts";
const port = Number(Bun.argv[2]);
if (
  !Number.isInteger(port) ||
  port < 1 ||
  port > 65535 ||
  Bun.argv.length !== 3
)
  throw new Error("Pass the loopback fixture port");
const files = new Map<string, Blob>();
for (const [name, file] of await assets()) {
  if (name === "index.html") {
    const preview = (await file.text())
      .replace(
        "Matrix · Sessions</footer>",
        "Local fixture · Temporary data</footer>",
      )
      .replace(
        "You can edit the session ID. Keep the n- prefix.",
        "Use sample text only. This fixture forgets sessions when it exits.",
      );
    files.set("/", new Blob([preview], { type: "text/html; charset=utf-8" }));
  } else files.set("/" + name, file);
}
const server = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  maxRequestBodySize: 65536,
  async fetch(req, host) {
    const url = new URL(req.url);
    if (req.headers.get("host") !== host.url.host)
      return new Response(null, { status: 403 });
    if (req.method === "POST" && url.pathname === "/v1/account" &&
        req.headers.get("origin") === host.url.origin)
      return Response.json({ owner: "preview", login_confirmed: true, brake_unseen: false, holds: [] });
    if (
      req.method === "POST" &&
      url.pathname === "/v1/commands" &&
      req.headers.get("origin") === host.url.origin &&
      req.headers.get("content-type") === "application/json"
    ) {
      const result = await fetch("http://127.0.0.1:" + port + "/v1/commands", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: await req.arrayBuffer(),
        redirect: "error",
        signal: AbortSignal.timeout(7000),
      }).catch(() => null);
      return new Response(result?.body ?? null, {
        status: result?.status ?? 502,
        headers: {
          "content-type": "application/json",
          "cache-control": "no-store",
        },
      });
    }
    const file = files.get(url.pathname);
    if (file === undefined || req.method !== "GET")
      return new Response(null, { status: 404 });
    return new Response(file, {
      headers: {
        "content-type": file.type,
        "cache-control": "no-store",
        "content-security-policy":
          "default-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        "x-content-type-options": "nosniff",
      },
    });
  },
});
console.log(server.url.origin);
