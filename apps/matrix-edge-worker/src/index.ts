import { errorResponse, forwardHome, homeOrigins, requestTarget, type Send } from "./routing";

interface Env {
  HOME_ORIGINS?: unknown;
  ASSETS?: { fetch: Send };
}

const security = {
  "Content-Security-Policy":
    "default-src 'self'; script-src 'self'; style-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'",
  "X-Content-Type-Options": "nosniff",
  "X-Frame-Options": "DENY",
  "Referrer-Policy": "no-referrer",
  "Strict-Transport-Security": "max-age=31536000; includeSubDomains",
};
const methods = ["GET", "HEAD", "POST", "PUT", "DELETE", "OPTIONS"];

async function shell(request: Request, assets: Env["ASSETS"]) {
  const head = request.method === "HEAD";
  const asset = assets
    ? await assets.fetch(new Request(request.url, { method: request.method }))
    : new Response("<!doctype html><title>Matrix</title><main>Matrix is offline.</main>", {
        headers: { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" },
      });
  const response = new Response(head ? null : asset.body, asset);
  for (const [name, value] of Object.entries(security)) response.headers.set(name, value);
  return response;
}

export async function handleRequest(request: Request, env: Env, send: Send): Promise<Response> {
  if (!methods.includes(request.method)) return errorResponse(405, methods.join(", "));
  const homes = homeOrigins(env.HOME_ORIGINS);
  if (!homes) return errorResponse(503);
  const target = requestTarget(request.url);
  if (!target) return errorResponse(400);
  if (/^\/homes(?:\/|$)/.test(target.decoded)) return forwardHome(request, target, homes, send);
  if (target.path === "/edge/healthz") {
    if (request.method !== "GET") return errorResponse(405, "GET");
    return Response.json(
      { ok: true, stateless: true, homes: [...homes.keys()].sort() },
      { headers: { "cache-control": "no-store" } },
    );
  }
  if (/^\/edge(?:\/|$)/.test(target.decoded)) return errorResponse(404);
  if (request.method !== "GET" && request.method !== "HEAD") return errorResponse(405, "GET, HEAD");
  return shell(request, env.ASSETS);
}

export default {
  fetch(request: Request, env: Env) {
    return handleRequest(request, env, fetch);
  },
};
