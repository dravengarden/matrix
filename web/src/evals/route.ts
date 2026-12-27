// The Evals workspace's eager entry points: its singleton Desktop tab key and
// `#evals` route, the boot-time `?evals=` deep link and the availability
// learned from its reads. Everything else under `evals/` is a lazy chunk.
import { heldReason } from "../service/serviceFunctions";
import { useSyncExternalStore } from "react";
import { consumeEvalsDeepLink, type EvalsViewState } from "./deepLink";

/** The singleton workspace tab key. Never a Session id or `draft:` key. */
export const EVALS_TAB_KEY = "evals";
const HASH = "#evals";

export function isEvalsTabKey(key: string | null | undefined): boolean {
  return key === EVALS_TAB_KEY;
}

export function isEvalsHash(hash: string): boolean {
  return hash === HASH;
}

const readHash = () => (heldReason("page.evals") ? "" : (globalThis.location?.hash ?? ""));
function subscribeHash(listener: () => void) {
  globalThis.addEventListener("hashchange", listener);
  return () => globalThis.removeEventListener("hashchange", listener);
}

export function useEvalsRoute(): boolean {
  return isEvalsHash(useSyncExternalStore(subscribeHash, readHash, () => ""));
}

// A deep link (or a "Copy link" opened here) is consumed once at boot and
// handed to the next workspace that mounts.
let pending: EvalsViewState | null = null;
let pendingOpen = false;

function consumeBootLink(): void {
  try {
    const location = globalThis.location;
    if (!location?.href) return;
    const link = consumeEvalsDeepLink(location.href);
    if (!link.present) return;
    globalThis.history?.replaceState(globalThis.history.state, "", link.cleaned);
    pending = link.state;
    pendingOpen = true;
  } catch {
    // An unreadable URL is not a reason to fail boot.
    return;
  }
}
consumeBootLink();

/** True once per boot when a link asked for the workspace. */
export function takeEvalsOpenRequest(): boolean {
  const open = pendingOpen;
  pendingOpen = false;
  return open;
}

export function takePendingEvalsState(): EvalsViewState | null {
  const state = pending;
  pending = null;
  return state;
}

export function openEvalsWorkspace(state?: EvalsViewState): void {
  if (heldReason("page.evals")) return;
  if (state) pending = state;
  if (!isEvalsHash(readHash())) globalThis.location.hash = HASH.slice(1);
}

export function leaveEvalsWorkspace(): void {
  if (isEvalsHash(readHash())) globalThis.location.hash = "";
}

// What the reads taught this page: `off` (409 evals_off or mode off) and
// `forbidden` (403) hide the entry points until a later read succeeds.
export type EvalsAvailability = "unknown" | "available" | "off" | "forbidden";
let availability: EvalsAvailability = "unknown";
const availabilityListeners = new Set<() => void>();

export function evalsAvailability(): EvalsAvailability {
  return availability;
}

export function setEvalsAvailability(next: EvalsAvailability): void {
  if (next === availability) return;
  availability = next;
  for (const listener of availabilityListeners) listener();
}

export function useEvalsAvailability(): EvalsAvailability {
  return useSyncExternalStore(
    (listener) => {
      availabilityListeners.add(listener);
      return () => availabilityListeners.delete(listener);
    },
    evalsAvailability,
    evalsAvailability,
  );
}

export function evalsEntryHidden(value: EvalsAvailability): boolean {
  return value === "off" || value === "forbidden";
}

let probe: Promise<void> | null = null;
/** One health read per page, started from an entry point (never at boot),
 * so a Controller with Evals off hides the entry points. */
export function probeEvalsAvailability(): void {
  if (probe || availability !== "unknown") return;
  probe = import("./availabilityProbe").then(
    (module) => module.probeAvailability(setEvalsAvailability),
    () => undefined,
  );
}
