import { apiFetch, apiFetchJson, apiFetchStatus } from "./api/httpClient";
import { networkLoad } from "./networkUiTelemetry";
import { useEffect, useState } from "react";
import type { DeliveryTarget } from "./currentTurnDelivery";

export type DeliveryMode = "steer" | "tool_boundary" | "next_turn";
export interface DeliveryPolicy {
  mode: DeliveryMode;
  revision: number;
}
export interface HeldPrompts {
  /** `account`: those of all sessions on the account wait, not only this one's. */
  holds: { id: number; since_ms: number; account: boolean }[];
  claude: boolean;
}
export interface DeliveryOptions {
  target: DeliveryTarget | null;
  steer: boolean;
  wrap_up_steering?: boolean;
  wrap_up_queued_supported?: boolean;
  wrap_up_draft_supported?: boolean;
  editing?: boolean;
  editing_id?: string | null;
  editing_token?: string | null;
  controls: { version: number; next_checkpoint: boolean };
  status: string;
  paused: boolean;
  hold: string | null;
  /** Automatic prompts wait until the owner lets them go on. */
  automatic_prompts?: HeldPrompts | null;
  policy: DeliveryPolicy;
}

export function sameDeliveryTarget(a: DeliveryTarget, b: DeliveryTarget): boolean {
  return a.worker_epoch === b.worker_epoch && a.turn_id === b.turn_id;
}

async function fetchDeliveryOptions(
  session: string,
  signal?: AbortSignal,
  attempt = 1,
): Promise<DeliveryOptions> {
  const started = performance.now();
  const response = await apiFetch(
    `/api/sessions/${encodeURIComponent(session)}/delivery-options`,
    {
      signal: signal
        ? AbortSignal.any([signal, AbortSignal.timeout(5000)])
        : AbortSignal.timeout(5000),
      cache: "no-store",
    },
  ).catch(error => { if (!signal?.aborted) networkLoad(session, "delivery_options", started, false, { op: "read", attempt }); throw error; });
  if (!response.ok) { networkLoad(session, "delivery_options", started, false, { op: "read", attempt, status: response.status }); throw new Error("Delivery options are unavailable."); }
  const options = await apiFetchJson(response).catch(error => { networkLoad(session, "delivery_options", started, false, { op: "read", attempt, status: response.status }); throw error; }) as DeliveryOptions;
  networkLoad(session, "delivery_options", started, true, { op: "read", attempt, status: response.status });
  optionsCache.set(session, options);
  successfulReads.set(session, Date.now());
  return options;
}

// Only share reads with compatible cancellation ownership.
const inFlight = new Map<string, Promise<DeliveryOptions>>();

export function readDeliveryOptions(
  session: string,
  signal?: AbortSignal,
  attempt = 1,
): Promise<DeliveryOptions> {
  if (signal) return fetchDeliveryOptions(session, signal, attempt);
  const pending = inFlight.get(session);
  if (pending) return pending;
  const read = fetchDeliveryOptions(session, undefined, attempt).finally(() => {
    if (inFlight.get(session) === read) inFlight.delete(session);
  });
  inFlight.set(session, read);
  return read;
}

const successfulReads = new Map<string, number>();

export function deliveryOptionsReadIsFresh(session: string, now = Date.now()): boolean {
  const last = successfulReads.get(session);
  return last !== undefined && now - last < 2_000;
}

/** The last options read for each session: the picker opens on them at once
 *  (policy, checkpoint support) while a fresh read confirms the live turn. */
const optionsCache = new Map<string, DeliveryOptions>();

export function cachedDeliveryOptions(session: string): DeliveryOptions | null {
  return optionsCache.get(session) ?? null;
}

export function clearDeliveryOptionsCache(): void {
  optionsCache.clear();
  successfulReads.clear();
  inFlight.clear();
}

/** A transient failure (a cold connection over a remote link, a brief
 *  reconnect) must not read as "unavailable": retry before giving up. */
const RETRY_DELAYS_MS = [0, 400, 1200] as const;

export async function readDeliveryOptionsRetrying(
  session: string,
  signal?: AbortSignal,
): Promise<DeliveryOptions> {
  let failure: unknown;
  for (const [index, delay] of RETRY_DELAYS_MS.entries()) {
    if (delay > 0) await new Promise((resolve) => setTimeout(resolve, delay));
    if (signal?.aborted) throw signal.reason;
    try {
      return await readDeliveryOptions(session, signal, index + 1);
    } catch (error) {
      if (signal?.aborted) throw error;
      failure = error;
    }
  }
  throw failure;
}

/** Warm the cache when a turn starts, so the busy Send opens on real data. */
export function prefetchDeliveryOptions(session: string): void {
  void readDeliveryOptionsRetrying(session).catch(() => undefined);
}

const changed = "cowboy:delivery-policy";

export async function saveDeliveryPolicy(
  session: string,
  policy: DeliveryPolicy,
): Promise<void> {
  const started = performance.now();
  let response: Response;
  try {
    response = await apiFetchStatus(
      `/api/sessions/${encodeURIComponent(session)}/delivery-policy`,
      {
        method: "PUT",
        expectedStatuses: [409],
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(policy),
        signal: AbortSignal.timeout(5000),
      },
    );
    // A conflict or lost acknowledgement requires a fresh authoritative read.
  } catch (error) { networkLoad(session, "delivery_options", started, false, { op: "save" }); throw error; } finally {
    inFlight.delete(session);
    successfulReads.delete(session);
    globalThis.dispatchEvent(new Event(changed));
  }
  networkLoad(session, "delivery_options", started, response.ok || response.status === 409, { op: "save", status: response.status, conflict: response.status === 409 });
  if (response.status === 409) {
    throw new Error(
      "Queue policy changed elsewhere. Review the current value.",
    );
  }
  if (!response.ok) throw new Error("Could not save queue policy.");
}

/** Let the automatic prompts go on that these holds stop. A second time changes
 *  nothing. */
export async function releaseHeldPrompts(session: string, holds: readonly number[]): Promise<void> {
  try {
    const response = await apiFetchStatus(
      `/api/sessions/${encodeURIComponent(session)}/delivery-hold/release`,
      {
        method: "POST",
        expectedStatuses: [403],
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ automatic_prompts: holds }),
        signal: AbortSignal.timeout(5000),
      },
    );
    if (response.status === 403) throw new Error("Only the signed-in owner of this session can do this.");
    if (!response.ok) throw new Error("The prompts still wait. Try again shortly.");
  } finally {
    inFlight.delete(session);
    successfulReads.delete(session);
    globalThis.dispatchEvent(new Event(changed));
  }
}

export async function releaseDeliveryHold(
  session: string,
  operation: string,
): Promise<void> {
  try {
    const response = await apiFetchStatus(
      `/api/sessions/${encodeURIComponent(session)}/delivery-hold/release`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ operation }),
        signal: AbortSignal.timeout(5000),
      },
    );
    if (!response.ok) {
      throw new Error(
        "Wait for the worker to become idle before releasing this hold.",
      );
    }
  } finally {
    inFlight.delete(session);
    successfulReads.delete(session);
    globalThis.dispatchEvent(new Event(changed));
  }
}

/** `when`: read again as soon as this changes. */
export function useDeliveryOptions(session: string, enabled = true, when = ""): {
  options: DeliveryOptions | null;
  error: string | null;
} {
  const [value, setValue] = useState<
    { session: string; options: DeliveryOptions | null; error: string | null }
  >({
    session,
    options: null,
    error: null,
  });
  useEffect(() => {
    if (!enabled) return;
    let controller: AbortController | undefined;
    const refresh = (): void => {
      controller?.abort();
      controller = new AbortController();
      const signal = controller.signal;
      void readDeliveryOptions(session, signal).then((options) => {
        if (!signal.aborted) setValue({ session, options, error: null });
      }).catch((error: unknown) => {
        if (!signal.aborted) {
          setValue({ session, options: null, error: String(error) });
        }
      });
    };
    const refreshOnFocus = (): void => {
      if (!deliveryOptionsReadIsFresh(session)) refresh();
    };
    refresh();
    globalThis.addEventListener(changed, refresh);
    globalThis.addEventListener("focus", refreshOnFocus);
    return () => {
      controller?.abort();
      globalThis.removeEventListener(changed, refresh);
      globalThis.removeEventListener("focus", refreshOnFocus);
    };
  }, [session, enabled, when]);
  return value.session === session ? value : { options: null, error: null };
}
