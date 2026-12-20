export const DEFAULT_HOME_ORIGINS = Object.freeze({
  hawk: "https://hawk-edge.stormbird.xyz",
  falcon: "https://falcon-edge.stormbird.xyz",
});

export function homeOrigins(binding: unknown = DEFAULT_HOME_ORIGINS) {
  if (!binding || typeof binding !== "object" || Array.isArray(binding)) return null;
  const homes = new Map<string, string>();
  for (const [id, origin] of Object.entries(binding)) {
    if (id !== "hawk" && id !== "falcon") return null;
    if (origin !== DEFAULT_HOME_ORIGINS[id]) return null;
    homes.set(id, DEFAULT_HOME_ORIGINS[id]);
  }
  return homes.size ? homes : null;
}

// Validate before WHATWG URL parsing can collapse dot segments or translate backslashes.
export function requestTarget(url: string) {
  const match = /^https:\/\/[^/?#\\]+(\/[^?#]*)(\?[^#]*)?$/.exec(url);
  if (!match) return null;
  const [, path, query = ""] = match;
  try {
    const decoded = decodeURIComponent(path);
    if (/%2f/i.test(path) || /[\\\p{Cc}]|%[\da-f]{2}|\/\.{1,2}(?:\/|$)|\/\//iu.test(decoded))
      return null;
    return { path, query, decoded };
  } catch {
    return null;
  }
}

const stripped = new Set([
  "host",
  "forwarded",
  "x-real-ip",
  "x-peer-node-id",
  "x-home-origin",
  "x-original-url",
  "x-rewrite-url",
  "cf-connecting-ip",
  "cf-connecting-ipv6",
  "true-client-ip",
  "connection",
  "keep-alive",
  "proxy-authenticate",
  "proxy-authorization",
  "proxy-connection",
  "te",
  "trailer",
  "transfer-encoding",
  "upgrade",
  "content-length",
]);

function tunnelHeaders(request: Request) {
  const headers = new Headers(request.headers);
  const websocket =
    request.method === "GET" && headers.get("upgrade")?.toLowerCase() === "websocket";
  const connection = headers.get("connection")?.toLowerCase().split(",") ?? [];
  for (const token of connection) {
    const name = token.trim();
    if (/^[!#$%&'*+.^_`|~0-9a-z-]+$/.test(name)) headers.delete(name);
  }
  for (const key of Array.from(headers.keys())) {
    const name = key.toLowerCase();
    if (
      stripped.has(name) ||
      name.startsWith("x-forwarded-") ||
      (!websocket && name.startsWith("sec-websocket-"))
    )
      headers.delete(name);
  }
  if (websocket) {
    headers.set("upgrade", "websocket");
    headers.set("connection", "Upgrade");
  }
  headers.set("x-matrix-edge-leg", "cloudflare_edge");
  return headers;
}

export type Send = (request: Request) => Promise<Response>;

export function secureResponse(response: Response) {
  response.headers.set("X-Content-Type-Options", "nosniff");
  response.headers.set("X-Frame-Options", "DENY");
  response.headers.set("Referrer-Policy", "no-referrer");
  response.headers.set("Strict-Transport-Security", "max-age=31536000; includeSubDomains");
  return response;
}

export function errorResponse(status: number, allow?: string) {
  const headers = new Headers({ "cache-control": "no-store" });
  if (allow) headers.set("allow", allow);
  return secureResponse(new Response(null, { status, headers }));
}

export async function forwardHome(
  request: Request,
  target: NonNullable<ReturnType<typeof requestTarget>>,
  homes: ReadonlyMap<string, string>,
  send: Send,
): Promise<Response> {
  const match = /^\/homes\/([^/]+)(\/.*)$/s.exec(target.path);
  if (!match) return errorResponse(404);
  const [, id, rest] = match;
  const origin = homes.get(id);
  if (!origin) return errorResponse(404);

  // Keep recursive, absolute-form and local-only routes outside the connector.
  const incoming = new URL(request.url).hostname.replace(/\.+$/, "");
  if (Object.values(DEFAULT_HOME_ORIGINS).some((pin) => new URL(pin).hostname === incoming)) {
    return errorResponse(404);
  }
  const local = target.decoded.slice("/homes/".length + id.length);
  if (/^\/[a-z][a-z\d+.-]*:/i.test(local)) return errorResponse(400);
  if (
    /^\/(?:homes|edge|healthz|version|metrics|api\/(?:machine|auth\/(?:status|device)))(?:\/|$)/.test(
      local,
    )
  )
    return errorResponse(404);

  try {
    const outbound = new Request(origin + rest + target.query, {
      method: request.method,
      headers: tunnelHeaders(request),
      body: request.body,
      redirect: "manual",
      cache: "no-store",
    });
    const upstream = await send(outbound);
    if (upstream.status >= 300 && upstream.status < 400 && upstream.status !== 304) {
      await upstream.body?.cancel();
      return errorResponse(502);
    }
    // Workers' ResponseInit also carries the WebSocket on a 101. Never accept
    // or inspect the inner peer stream here.
    const response = new Response(upstream.body, upstream);
    response.headers.set("cache-control", "no-store");
    return response.status === 101 ? response : secureResponse(response);
  } catch {
    return errorResponse(502);
  }
}
