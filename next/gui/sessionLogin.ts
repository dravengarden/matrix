import { isTruthy } from "./truth.ts";
// A session always names the immutable scope pinned at creation, even when
// that placement can no longer take new work. No fallback to a default.
import { array, record } from "../crates/service/contract.generated.ts";
import { decodeAccountCommand, decodeAccountView, decodeSettingsSnapshot, Refusal, type T_LoginView } from "../crates/service/account/contract.generated.ts";
import { challenge } from "./accounts.ts";
import { accountName } from "./names.ts";
import { NO_SERVICE_ACCOUNT } from "./providerMarks.ts";
import type { Call } from "./service.ts";
import type { Json } from "./wire.ts";

interface Placement {
  provider: "codex" | "antigravity" | "grok" | "claude-code";
  scope: string;
  parent: string;
  machine: string;
  version: string;
  digest: string;
  browser: boolean;
}
function placements(raw: unknown, all = false): Placement[] {
  if (!record(raw) || raw["session_login"] !== true || !array(raw["accounts"])) return [];
  const result: Placement[] = [];
  for (const item of raw["accounts"]) {
    if (!record(item)) return [];
    if (!all && item["account"] !== undefined && item["account"] !== item["scope"]) continue;
    const { provider, scope, machine, version, digest } = item;
    if (provider !== "codex" && provider !== "antigravity" && provider !== "grok" &&
      !(provider === "claude-code" && item["fresh_subscription"] === true &&
        item["machine_browser"] === true && item["account"] === undefined)) continue;
    if (typeof scope !== "string" || !/^[A-Za-z0-9_-]{1,48}$/.test(scope) ||
      result.some(p => p.scope === scope) || typeof machine !== "string" ||
      typeof version !== "string" || typeof digest !== "string") return [];
    result.push({ provider, scope, parent: typeof item["account"] === "string" ? item["account"] : scope, machine, version, digest, browser: item["machine_browser"] === true });
  }
  return result;
}
const account = (p: Placement) => "bound-" + p.parent;
const refusal = () => new Response("Sign-in unconfirmed. Check the same request.", { status: 503 });
const json = (data: unknown) => Response.json(data, { headers: { "cache-control": "no-store" } });
const method = (p: Placement) => ({
  codex: "chatgpt-subscription",
  antigravity: "google-subscription",
  grok: "xai-subscription",
  "claude-code": "claude-subscription",
})[p.provider];

type Receipt = T_LoginView & { machine: string; confirmed?: string[] };
function observation(p: Placement, login: Receipt, cancelling = false) {
  const status = login.state === "sent" || login.state === "sending" ? "active" :
    login.state === "failed" ? "inactive" :
    login.state === "completed" || login.state === "cancelled" ? login.state : "unknown";
  return { account_id: account(p), provider_id: p.provider, machine_id: login.machine, confirmed:login.confirmed,
    request_id: login.request_id, status,
    // DELETE on a failed (including expired) Machine receipt is a confirmed
    // no-op. Release the page's pointer without relabelling the failure on GET.
    cancel_requested: login.state === "cancelled" || (cancelling && login.state === "failed") };
}

async function send(call: Call, p: Placement, raw: unknown, snapshot = false): Promise<Receipt | undefined> {
  const command = decodeAccountCommand(raw);
  if (command instanceof Refusal) throw new Error("Invalid account command");
  const reply = await call("/v1/account/" + p.scope, {
    method: "POST", headers: { "content-type":"application/json", "x-matrix-account":p.scope,
      "x-matrix-provider-digest":p.digest, ...(command.tag === "begin_login" ? {"x-matrix-login-machine":p.machine} : {}), ...(snapshot ? {"x-matrix-login-snapshot":"1"} : {}) },
    body: JSON.stringify(command), signal: AbortSignal.timeout(15000),
  });
  if (!reply.ok) throw new Error("Unconfirmed");
  const view = decodeAccountView(await reply.json());
  if (view instanceof Refusal) throw new Error("Unconfirmed");
  const confirmed = reply.headers.get("x-matrix-login-confirmed");
  return view.login === undefined ? undefined : {
    ...view.login, machine:reply.headers.get("x-matrix-login-machine") ?? p.machine,
    ...(confirmed === null ? {} : {confirmed:confirmed.split(",").filter(Boolean)}),
  };
}

// The signed-in project list already names each immutable binding. The
// original page can display that identity while waiting for account controls.
// This is only a first read. Never replace an existing controls snapshot.
const started = new WeakSet<Json>();
export function initialInventory(raw: unknown, dataset: Json): Response | undefined {
  if (!record(raw) || raw["settings_providers"] !== true || started.has(dataset)) return undefined;
  started.add(dataset);
  const rows = placements(raw);
  if (rows.length === 0 || !array(raw["accounts"]) || rows.length !== raw["accounts"].filter(a =>
    !record(a) || a["account"] === undefined || a["account"] === a["scope"]).length) return undefined;
  return json({
    dataset,
    session_admission: "enabled",
    retired_default_providers: NO_SERVICE_ACCOUNT,
    registry: {
      revision: 0,
      defaults: {},
      accounts: rows.map(p => ({ id: account(p), label: accountName(raw, p.scope), provider_id: p.provider, enabled: true })),
    },
    account_controls: { loaded: false, accounts: [] },
  });
}

export async function sessionLogin(req: Request, raw: unknown, dataset: Json, call: Call,
  storage: Pick<Storage, "getItem" | "setItem">, shown?: () => void): Promise<Response | undefined> {
  const url = new URL(req.url);
  const path = url.pathname;
  const rows = placements(raw);
  if (rows.length === 0) return undefined;
  if (path === "/api/provider-accounts" && req.method === "GET")
    return json({ dataset, session_admission:"named", retired_default_providers:NO_SERVICE_ACCOUNT, registry:{ revision:0, defaults:{},
      accounts:rows.map(p => ({ id:account(p), label:accountName(raw, p.scope), provider_id:p.provider, enabled:true })) } });
  const route = /^\/api\/provider-accounts\/(bound-[\w-]+)\/(login|logins)(?:\/([\w-]+))?$/.exec(path);
  const operation = /^\/api\/provider-accounts\/login-operations\/([\w-]+)$/.exec(path);
  const event = /^\/api\/providers\/(codex|antigravity|grok|claude-code)\/auth\/([\w-]+)$/.exec(path);
  if (route == null && operation == null && event == null) return undefined;
  try {
    const key = (id:string) => "matrix:login-scope:" + JSON.stringify([dataset["user_id"],dataset["dataset_id"],id]);
    const id = route?.[3] ?? operation?.[1] ?? event?.[2];
    const name = route?.[1] ?? (isTruthy(id) ? storage.getItem(key(id)) : undefined);
    const p = rows.find(r => account(r) === name);
    if (p == null || (event != null && p.provider !== event[1])) return refusal();
    const bind = (request:string) => {
      const previous = storage.getItem(key(request));
      if (previous !== null && previous !== account(p)) throw new Error("Ambiguous request");
      storage.setItem(key(request),account(p));
    };
    if (route?.[2] === "login" && (id == null || id === "")) {
      const response = await call("/v1/settings/providers", { signal:req.signal, headers:{"x-matrix-login-places":"1"}, cache:"no-store" });
      if (!response.ok) return refusal();
      const snapshot = decodeSettingsSnapshot(await response.json());
      if (snapshot instanceof Refusal) return refusal();
      const row = snapshot.providers?.find(r => r.label === p.scope && r.provider === p.provider);
      if (row == null) return refusal();
      // Service 35 reports only the home place. A runtime placement
      // without its own sign-in readiness never authorizes a start.
      const shared = row.sign_out !== undefined;
      const places = [p, ...(shared && p.provider === "codex" ? placements(raw,true).filter(other =>
        other.parent === p.scope && other.scope !== p.scope && other.provider === p.provider &&
        other.version === p.version && other.digest === p.digest &&
        snapshot.providers?.some(r => r.label === other.scope && r.provider === p.provider && r.sign_out !== undefined) === true) : [])];
      const allowed = places.filter(place => {
        const ready = snapshot.providers?.find(r => r.label === place.scope && r.provider === p.provider);
        return ready?.can_login === true && !ready.pending && !ready.uncertain;
      });
      if (req.method === "GET") {
        const machine = url.searchParams.get("machine_id");
        if (machine === "") return json({
          machines:(shared ? places : allowed).map(a => a.machine),available:allowed.map(a => a.machine),
          shared_sign_in:shared,
          // A shared vault can sign out when no request is open. The primary
          // may still report an older native profile with no vault credential.
          local_only:shared && row.signed_in && !row.pending && !row.uncertain && !row.can_logout,
        });
        const ok = allowed.some(a => a.machine === machine);
        return json({ account_id:account(p), provider_id:p.provider, machine_id:machine,
          ...(shared ? { shared_sign_in:true } : {}),
          available:ok, reason:ok ? null : "machine_not_permitted",
          release:ok ? {provider_version:p.version,generation_digest:p.digest} : null,
          methods:ok ? [{id:method(p),available:true,reason:null}] : [],
          ...(!shared && row.signed_in && row.generation > 0 && machine === p.machine ? {native_profile:{generation:row.generation}} : {}) });
      }
      if (req.method !== "POST") return refusal();
      const body:unknown = await req.json();
      if (!record(body) || body["provider_version"] !== p.version ||
        body["generation_digest"] !== p.digest || body["method"] !== method(p) ||
        typeof body["operation"] !== "string" || !/^[\w-]{1,128}$/.test(body["operation"])) return refusal();
      const selected = allowed.find(a => a.machine === body["machine_id"]);
      if (selected === undefined) {
        if (storage.getItem(key(body["operation"])) !== null) return refusal();
        return Response.json({error:{code:"login_place_unavailable",message:"This Machine cannot sign in to this account. Choose another Machine."}}, {status:409});
      }
      bind(body["operation"]);
      const login = await send(call,selected,{ tag:"begin_login",operation:body["operation"] });
      return login?.request_id === body["operation"] ? json(observation(p,login)) : refusal();
    }
    if (route?.[2] === "logins" && (id == null || id === "") && req.method === "GET") {
      const login = await send(call,p,{tag:"login_status"},true);
      if (login != null) bind(login.request_id);
      return json({ account_id:account(p), provider_id:p.provider, next_after_machine:null,
        logins:login != null ? [observation(p,login)] : [] });
    }
    if ((id == null || id === "")) return refusal();
    if (event != null && req.method === "POST") {
      const data:unknown = await req.json();
      if (!record(data) || (p.provider !== "antigravity" && p.provider !== "claude-code")) return refusal();
      const login = await send(call,p,{ tag:"submit_login_code", request_id:id, code:data["code"] });
      return login?.request_id === id ? new Response(null,{status:202}) : refusal();
    }
    if (req.method !== "GET" && (event != null || req.method !== "DELETE")) return refusal();
    const login = await send(call,p,{ tag:req.method === "DELETE" ? "cancel_login" : "login_status", request_id:id }, Boolean(event));
    if (login?.request_id !== id) return refusal();
    bind(id);
    if (event == null) return json(observation(p,login,req.method === "DELETE"));
    const c = challenge(p.provider,login,Date.now(),p.browser);
    // SubscriptionAuthorization renders user_code as text in the scoped
    // challenge. Let the page own its lifetime, including unmount and expiry.
    // Keep the device code on its own line. Never put the URL in recovery data.
    // With a Machine browser the page opens the address there itself.
    const text = p.browser ? c?.code : (c?.code != null && c?.code !== "") ? c.url + "\nDevice code " + c.code : c?.url;
    if (c != null && !p.browser) shown?.();
    return json({ request_id:id, events:c != null ? [{ event:"login_challenge",request_id:id,provider:p.provider,
      verification_url:c.url,user_code:text,input_required:login.input_required,expires_at_ms:c.until }] : [] });
  } catch {
    return refusal();
  }
}
