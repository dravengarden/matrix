import { useEffect, useState } from "react";
import { apiFetch, apiFetchJson } from "./api/httpClient";
import { productSyncPrincipal } from "./productSyncIdentity";
import { productSessionSignal } from "./productSessionEnd";

const retryAt = new WeakMap<AbortSignal, number>();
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
  if (response.status === 429) {
    const seconds = Number(response.headers.get("retry-after")) || 60;
    retryAt.set(owner, Date.now() + seconds * 1000);
    throw new Error("Retry in " + seconds + " s");
  }
  if (
    (response.status === 404 || response.status === 405) &&
    !response.headers.has("matrix-agent-placement")
  )
    return null;
  if (!response.ok) throw new Error("Resource access unavailable");
  const result = await apiFetchJson<T & { error?: string }>(response);
  if (result.error) throw new Error(result.error.replaceAll("_", " "));
  return { result, placement: response.headers.get("matrix-agent-placement") === "1" };
}

export function useCardAccess(enabled: boolean, owner = productSyncPrincipal() ?? "") {
  const [access, set] = useState<{
    owner: string;
    mode: "legacy" | "ready" | "denied";
    domains: string[];
  }>();
  useEffect(() => {
    if (!enabled) {
      set(undefined);
      return;
    }
    const controller = new AbortController();
    const clear = () => set({ owner, mode: "denied", domains: [] });
    const lifetime = productSessionSignal();
    lifetime.addEventListener("abort", clear);
    void cardQuery<string>({ describe: "domains" }, controller.signal).then(
      (reply) => {
        if (controller.signal.aborted || lifetime.aborted) return;
        const domains = typeof reply?.result === "string" ? reply.result.split(" ") : [];
        set({
          owner,
          domains,
          mode: !reply?.placement ? "legacy" : domains.includes("agent") ? "ready" : "denied",
        });
      },
      () => {
        if (!controller.signal.aborted) clear();
      },
    );
    return () => {
      controller.abort();
      lifetime.removeEventListener("abort", clear);
    };
  }, [enabled, owner]);
  return enabled && owner === access?.owner ? access : undefined;
}
