// Interactive WebSocket client identity helpers shared by store.ts.
import { isAppleTouchWebView } from "./connectionRecovery";
import { readDualStorage, writeDualStorage } from "./storageCompat";
import { newUuid } from "./uuid";

const INTERACTIVE_CLIENT_ID_KEY = "matrix:interactive-client-id";
const LEGACY_INTERACTIVE_CLIENT_ID_KEY = "cowboy:interactive-client-id";

export function stableInteractiveClientId(): string {
  try {
    const existing = readDualStorage(INTERACTIVE_CLIENT_ID_KEY, LEGACY_INTERACTIVE_CLIENT_ID_KEY);
    if (existing !== null && existing.length >= 16 && existing.length <= 128) {
      return existing;
    }
    const created = newUuid();
    writeDualStorage(INTERACTIVE_CLIENT_ID_KEY, created);
    return created;
  } catch {
    // Storage may be unavailable in a private or transient WebView. The server
    // still namespaces this ephemeral id to the authenticated account.
    return `ephemeral-${newUuid()}`;
  }
}

export function interactiveClientKind(): "browser" | "native_shell" {
  const runtime = globalThis as typeof globalThis & { __TAURI_INTERNALS__?: unknown };
  const navigator = globalThis.navigator;
  return isAppleTouchWebView(
      navigator?.userAgent ?? "",
      navigator?.platform ?? "",
      navigator?.maxTouchPoints ?? 0,
    ) || runtime.__TAURI_INTERNALS__ !== undefined
    ? "native_shell"
    : "browser";
}
