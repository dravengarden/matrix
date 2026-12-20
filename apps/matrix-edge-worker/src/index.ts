import {
  errorResponse,
  forwardHome,
  homeOrigins,
  requestTarget,
  secureResponse,
  type Send,
} from "./routing";

interface Env {
  HOME_ORIGINS?: unknown;
  ASSETS?: { fetch: Send };
}

const strictCsp =
  "default-src 'self'; script-src 'self'; style-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";
const methods = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];

// Mirror web_security.rs::app_document_csp. Hash the actual release's inline
// scripts, including data blocks inherited by the editor sandbox.
async function appDocumentCsp(html: string, host: string) {
  const encoder = new TextEncoder();
  const hashes: string[] = [];
  for (const [, attributes, body] of html.matchAll(/<script\b([^>]*)>(.*?)<\/script\s*>/gis)) {
    if (/\ssrc\s*=/i.test(attributes)) continue;
    const digest = await crypto.subtle.digest("SHA-256", encoder.encode(body));
    hashes.push(`'sha256-${btoa(String.fromCharCode(...new Uint8Array(digest)))}'`);
  }
  const socket = /^[a-z0-9.:[\]-]+$/i.test(host) ? ` wss://${host}` : "";
  return [
    "default-src 'self'",
    ["script-src 'self' 'wasm-unsafe-eval'", ...hashes].join(" "),
    "style-src 'self' 'unsafe-inline'",
    "img-src 'self' data: blob:",
    "font-src 'self' data:",
    "media-src 'self' data: blob:",
    `connect-src 'self'${socket} ipc: http://ipc.localhost`,
    "worker-src 'self' blob:",
    "object-src 'none'",
    "base-uri 'none'",
    "form-action 'self'",
    "frame-ancestors 'none'",
  ].join("; ");
}

async function shell(request: Request, assets: Env["ASSETS"]) {
  const head = request.method === "HEAD";
  // Fetch the document for HEAD too so the policy matches GET's boot hashes.
  const asset = assets
    ? await assets.fetch(new Request(request.url))
    : new Response("<!doctype html><title>Matrix</title><main>Matrix is offline.</main>", {
        headers: { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" },
      });
  let csp = strictCsp;
  let body: BodyInit | null = asset.body;
  if (
    assets &&
    asset.status === 200 &&
    /^text\/html(?:\s*;|$)/i.test(asset.headers.get("content-type") ?? "")
  ) {
    body = await asset.arrayBuffer();
    csp = await appDocumentCsp(new TextDecoder().decode(body), new URL(request.url).host);
  } else if (head) {
    await asset.body?.cancel();
  }
  const response = new Response(head ? null : body, asset);
  response.headers.set("Content-Security-Policy", csp);
  return secureResponse(response);
}

export async function handleRequest(request: Request, env: Env, send: Send): Promise<Response> {
  if (request.url.startsWith("http://")) return errorResponse(426);
  if (!request.url.startsWith("https://")) return errorResponse(400);
  if (!methods.includes(request.method)) return errorResponse(405, methods.join(", "));
  const homes = homeOrigins(env.HOME_ORIGINS);
  if (!homes) return errorResponse(503);
  const target = requestTarget(request.url);
  if (!target) return errorResponse(400);
  if (/^\/homes(?:\/|$)/.test(target.decoded)) return forwardHome(request, target, homes, send);
  if (target.path === "/edge/healthz") {
    if (request.method !== "GET") return errorResponse(405, "GET");
    return secureResponse(
      Response.json(
        { ok: true, stateless: true, homes: [...homes.keys()].sort() },
        { headers: { "cache-control": "no-store" } },
      ),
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
