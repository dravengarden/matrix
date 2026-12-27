import { heldReason } from "../service/serviceFunctions";
import { useSyncExternalStore } from "react";
import type { ReadingMode } from "../desktop/docReview/annotations";

export function isPinnedDocHash(hash: string) {
  return !heldReason("page.documents") && /^#pinned-docs\/[A-Za-z0-9_-]{1,160}$/.test(hash);
}

const readHash = () => globalThis.location?.hash ?? "";
function subscribeHash(listener: () => void) {
  globalThis.addEventListener("hashchange", listener);
  return () => globalThis.removeEventListener("hashchange", listener);
}

export function usePinnedDocRoute(): string | null {
  const hash = useSyncExternalStore(subscribeHash, readHash, () => "");
  return isPinnedDocHash(hash) ? hash.slice("#pinned-docs/".length) : null;
}

// Keep the last explicit reading request with the doc's identity, not in its
// hash. Tab picks and Back/Forward can revisit that request; a fresh
// transcript activation explicitly requests its default EN or Bilingual.
const standaloneReadings = new Map<string, ReadingMode>();

export function standalonePinnedDocMode(id: string) {
  return standaloneReadings.get(id);
}

export function openStandalonePinnedDoc(id: string, mode?: ReadingMode) {
  if (mode === "en") standaloneReadings.delete(id);
  else if (mode) standaloneReadings.set(id, mode);
  globalThis.location.hash = `pinned-docs/${id}`;
}

export type MobileDocRequest =
  | { kind: "pinned_doc"; id: string; mode?: ReadingMode }
  | { kind: "file"; sessionId: string; path: string };
let mobileRequest: MobileDocRequest | null = null;
const listeners = new Set<() => void>();

export function openMobileDoc(request: MobileDocRequest | null) {
  mobileRequest = request;
  for (const listener of listeners) listener();
}

function subscribeMobile(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
export function useMobileDocRequest() {
  return useSyncExternalStore(
    subscribeMobile,
    () => mobileRequest,
    () => null,
  );
}
