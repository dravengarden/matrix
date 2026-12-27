import { useEffect, useState } from "react";
import { apiFetch, apiFetchJson } from "./api/httpClient";
import { productSyncPrincipal } from "./productSyncIdentity";
import { productSessionSignal } from "./productSessionEnd";
import { newServiceOnly } from "./service/serviceFunctions";

const retryAt = new WeakMap<AbortSignal, number>();
export class CardDenied extends Error {}
export function cardRetryDelay() {
  return Math.max(0, (retryAt.get(productSessionSignal()) ?? 0) - Date.now());
}
function check(response: Response) {
  if (response.status === 429) {
    const raw = response.headers.get("retry-after");
    const seconds =
      raw && Number.isFinite(Number(raw))
        ? Number(raw)
        : (Date.parse(raw ?? "") - Date.now()) / 1000 || 60;
    retryAt.set(productSessionSignal(), Date.now() + Math.max(0, seconds) * 1000);
    throw new Error("Retry in " + Math.ceil(seconds) + " s");
  }
  if (response.status >= 400 && response.status < 500)
    throw new CardDenied("Resource access unavailable");
  if (!response.ok) throw new Error("Resource service unavailable");
}
export async function cardQuery<T>(query: object, signal: AbortSignal) {
  const owner = productSessionSignal();
  const wait = (retryAt.get(owner) ?? 0) - Date.now();
  if (wait > 0) throw new Error("Retry in " + Math.ceil(wait / 1000) + " s");
  const response = await apiFetch("/api/cards/query", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(query),
    signal: AbortSignal.any([signal, owner]),
  });
  check(response);
  const result = await apiFetchJson<T & { error?: string }>(response);
  if (result.error === "not_found" || result.error === "permission_denied")
    throw new CardDenied("Resource unavailable");
  if (result.error) throw new Error(result.error.replaceAll("_", " "));
  return { result };
}

type Access = { owner: string; mode: "legacy" | "ready" | "denied"; domains: string[] };
export async function discoverCardAccess(owner: string, signal: AbortSignal): Promise<Access> {
  // This endpoint predates Cards. An unknown POST may require an admin
  // cookie on older Controllers, so never probe it to detect support.
  const response = await apiFetch("/api/auth/status", { signal, cache: "no-store" });
  check(response);
  const status = await apiFetchJson<{
    me?: { user_id?: string; account: string };
    product_capabilities?: string[];
  }>(response);
  if (!status.me || (owner && (status.me.user_id ?? status.me.account) !== owner))
    throw new CardDenied();
  const caps = status.product_capabilities;
  if (caps !== undefined && !Array.isArray(caps)) throw new CardDenied();
  if (!caps?.includes("cards_query_v1") || !caps.includes("agent_placement_v1"))
    return { owner, mode: "legacy", domains: [] };
  const { result } = await cardQuery<string>({ describe: "domains" }, signal);
  const domains = typeof result === "string" ? result.split(" ") : [];
  return { owner, domains, mode: domains.includes("agent") ? "ready" : "denied" };
}
export function useCardAccess(enabled: boolean, owner = productSyncPrincipal() ?? "") {
  const [access, set] = useState<Access>();
  useEffect(() => {
    if (!enabled) {
      set(undefined);
      return;
    }
    const lifetime = productSessionSignal();
    const c = new AbortController();
    const signal = AbortSignal.any([lifetime, c.signal]);
    const clear = () => set({ owner, mode: "denied", domains: [] });
    let timer: ReturnType<typeof setTimeout> | undefined;
    function probe() {
      if (signal.aborted) return;
      const wait = (retryAt.get(lifetime) ?? 0) - Date.now();
      if (wait > 0) {
        timer = setTimeout(probe, wait);
        return;
      }
      void discoverCardAccess(owner, signal).then(
        (result) => {
          if (!signal.aborted) set(result);
        },
        (error) => {
          if (signal.aborted) return;
          if (error instanceof CardDenied) clear();
          else timer = setTimeout(probe, Math.max(1000, (retryAt.get(lifetime) ?? 0) - Date.now()));
        },
      );
    }
    lifetime.addEventListener("abort", clear);
    probe();
    return () => {
      c.abort();
      clearTimeout(timer);
      lifetime.removeEventListener("abort", clear);
    };
  }, [enabled, owner]);
  return enabled && owner === access?.owner ? access : undefined;
}

/** The new Matrix has no resource service yet. Settings then keeps every
 * entry of the present directory without asking for it. */
export function useSettingsCardAccess(enabled: boolean, owner?: string) {
  const alone = newServiceOnly();
  const access = useCardAccess(enabled && !alone, owner);
  const [all] = useState<Access>({ owner: "", mode: "ready", domains: [] });
  return alone ? (enabled ? all : undefined) : access;
}
