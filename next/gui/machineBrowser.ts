// The browser of an account on its Machine. The page, its paths and its texts
// are the old ones. Only the addresses of the service differ.
import { array, record } from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";
import type { Json } from "./wire.ts";

const ROUTE = /^\/api\/provider-accounts\/bound-([\w-]{1,48})\/browser(?:\/(open|navigate|snapshot|hibernate|reset|stream))?$/;
// The page ends each request itself. This only outlasts the longest one.
const LONGEST_MS = 180_000;

function scopes(raw: unknown): string[] {
  const accounts = record(raw) ? raw["accounts"] : undefined;
  return !array(accounts) ? [] : accounts.flatMap(a =>
    record(a) && a["machine_browser"] === true && typeof a["scope"] === "string" ? [a["scope"]] : []);
}
/** Whether any account of this service opens its browser on its Machine. */
export const browsersOffered = (raw: unknown): boolean => scopes(raw).length > 0;

const LEFT = "/v1/machine-browser/left";

/** Saved profiles whose account has left the configuration. */
async function leftBrowsers(raw: unknown, call: Call): Promise<readonly unknown[]> {
  if (!record(raw) || raw["machine_browser_left"] !== true) return [];
  const reply = await call(LEFT, { cache: "no-store", redirect: "error", signal: AbortSignal.timeout(10_000) });
  const data: unknown = reply.ok ? await reply.json() : undefined;
  return record(data) && array(data["profiles"]) ? data["profiles"] : [];
}

/** Marks these accounts in the inventory of the page. */
export async function withBrowsers(raw: unknown, reply: Response, call: Call): Promise<Response> {
  const open = scopes(raw);
  if (!reply.ok) return reply;
  const left = await leftBrowsers(raw, call).catch(() => []);
  if (open.length === 0 && left.length === 0) return reply;
  const data: unknown = await reply.json();
  if (!record(data) || !record(data["registry"]) || !array(data["registry"]["accounts"]))
    throw new Error("Invalid inventory");
  const accounts = data["registry"]["accounts"].map(a =>
    record(a) && open.some(scope => a["id"] === "bound-" + scope) ? { ...a, browser_enabled: true } : a);
  return Response.json({ ...data, ...(open.length > 0 ? { machine_browser: "enabled" } : {}),
    ...(left.length > 0 ? { left_browsers: left } : {}), registry: { ...data["registry"], accounts } },
    { headers: { "cache-control": "no-store" } });
}

const refuse = (code: string) => Response.json({ error: { code } }, { status: 409 });

export async function browserRequest(req: Request, path: string, raw: unknown, dataset: Json, call: Call): Promise<Response | undefined> {
  const init: RequestInit = { cache: "no-store", redirect: "error",
    signal: AbortSignal.any([req.signal, AbortSignal.timeout(LONGEST_MS)]) };
  if (path === "/api/provider-accounts/left-browsers/reset")
    return req.method === "POST" ? send(req, LEFT + "/reset", dataset, init, call) : undefined;
  const [, scope, action] = ROUTE.exec(path) ?? [];
  if (scope === undefined || action === "stream") return undefined;
  if (!scopes(raw).includes(scope)) return refuse("browser_not_enabled");
  const target = "/v1/machine-browser/bound-" + scope;
  if (action === undefined) return req.method === "GET" ? call(target, init) : undefined;
  return req.method === "POST" ? send(req, `${target}/${action}`, dataset, init, call) : undefined;
}

async function send(req: Request, target: string, dataset: Json, init: RequestInit, call: Call): Promise<Response> {
  const body: unknown = await req.json();
  if (!record(body)) return refuse("invalid_argument");
  const { dataset: shown, ...rest } = body;
  if (shown !== dataset["dataset_id"]) return refuse("dataset_changed");
  return call(target, { ...init, method: "POST",
    headers: { "content-type": "application/json" }, body: JSON.stringify(rest) });
}

/** Where the picture of such a browser comes from. */
export function browserStream(address: URL, raw: unknown): string | undefined {
  const [, scope, action] = ROUTE.exec(address.pathname) ?? [];
  if (scope === undefined || action !== "stream" || !scopes(raw).includes(scope)) return undefined;
  const target = new URL(address);
  target.pathname = `/v1/machine-browser/bound-${scope}/stream`;
  return target.href;
}
