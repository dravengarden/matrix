// Dual-read helpers for native shell window globals and events.
//
// Reads canonical `__matrix*` properties first and falls back to legacy
// properties when canonical ones are absent, so new Web works seamlessly with
// both old and new native shells.

export function readNativeGlobal<T>(
  canonicalKey: string,
  legacyKey: string,
  root: Record<string, unknown> = globalThis as Record<string, unknown>,
): T | undefined {
  if (root[canonicalKey] !== undefined) return root[canonicalKey] as T;
  return root[legacyKey] as T | undefined;
}

export function readNativeFunction<T extends (...args: never[]) => unknown>(
  canonicalKey: string,
  legacyKey: string,
  root: Record<string, unknown> = globalThis as Record<string, unknown>,
): T | undefined {
  const canonical = root[canonicalKey];
  if (typeof canonical === "function") return canonical as T;
  const legacy = root[legacyKey];
  if (typeof legacy === "function") return legacy as T;
  return undefined;
}

export function readVersionedNativeFunction<T extends (...args: never[]) => unknown>(
  canonicalVersionKey: string,
  canonicalFnKey: string,
  legacyVersionKey: string,
  legacyFnKey: string,
  acceptVersion: (version: unknown) => boolean,
  root: Record<string, unknown> = globalThis as Record<string, unknown>,
): T | undefined {
  if (acceptVersion(root[canonicalVersionKey]) && typeof root[canonicalFnKey] === "function") {
    return root[canonicalFnKey] as T;
  }
  if (acceptVersion(root[legacyVersionKey]) && typeof root[legacyFnKey] === "function") {
    return root[legacyFnKey] as T;
  }
  return undefined;
}

export function addDualEventListener(
  target: Pick<EventTarget, "addEventListener" | "removeEventListener">,
  canonicalEvent: string,
  legacyEvent: string,
  listener: EventListenerOrEventListenerObject,
  options?: boolean | AddEventListenerOptions,
): () => void {
  target.addEventListener(canonicalEvent, listener, options);
  if (legacyEvent !== canonicalEvent) {
    target.addEventListener(legacyEvent, listener, options);
  }
  return () => {
    target.removeEventListener(canonicalEvent, listener, options);
    if (legacyEvent !== canonicalEvent) {
      target.removeEventListener(legacyEvent, listener, options);
    }
  };
}
