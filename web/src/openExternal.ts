import { addDualEventListener } from "./nativeBridge";
// Route rendered markdown links through the native Tauri opener when present;
// the browser/PWA path keeps normal window.open semantics. This adapter stays
// outside mdlive so the vendored engine remains framework-agnostic.
type TauriGlobal = {
  opener?: { openUrl?: (url: string) => Promise<void> };
  core?: {
    invoke?: (
      command: string,
      args: Record<string, unknown>,
    ) => Promise<unknown>;
  };
};

type TauriInternals = {
  invoke?: (command: string, args: Record<string, unknown>) => Promise<unknown>;
};

type NativeGlobals = {
  __TAURI__?: TauriGlobal;
  __TAURI_INTERNALS__?: TauriInternals;
  __matrixOpenAuthenticationBrowser?: (url: string) => boolean;
  __matrixCloseAuthenticationBrowser?: () => void;
  __matrixAuthenticationBrowserBridgeVersion?: number;
  __matrixOpenPasskeyBrowser?: (url: string) => Promise<unknown>;
  __matrixClosePasskeyBrowser?: () => void;
  __matrixPasskeyBrowserBridgeVersion?: number;
  __cowboyOpenAuthenticationBrowser?: (url: string) => boolean;
  __cowboyCloseAuthenticationBrowser?: () => void;
  __cowboyAuthenticationBrowserBridgeVersion?: number;
  __cowboyOpenPasskeyBrowser?: (url: string) => Promise<unknown>;
  __cowboyClosePasskeyBrowser?: () => void;
  __cowboyPasskeyBrowserBridgeVersion?: number;
};

export type NativePasskeyBrowserStatus =
  | "complete"
  | "cancelled"
  | "dismissed"
  | "failed"
  | "unavailable";

export const NATIVE_AUTHENTICATION_BROWSER_CLOSED_EVENT =
  "cowboy:native-authentication-browser-closed";
export const MATRIX_NATIVE_AUTHENTICATION_BROWSER_CLOSED_EVENT =
  "matrix:native-authentication-browser-closed";
export const NATIVE_AUTHENTICATION_BROWSER_OPENED_EVENT =
  "cowboy:native-authentication-browser-opened";
export const MATRIX_NATIVE_AUTHENTICATION_BROWSER_OPENED_EVENT =
  "matrix:native-authentication-browser-opened";
export const NATIVE_AUTHENTICATION_BROWSER_OPEN_FAILED_EVENT =
  "cowboy:native-authentication-browser-open-failed";
export const MATRIX_NATIVE_AUTHENTICATION_BROWSER_OPEN_FAILED_EVENT =
  "matrix:native-authentication-browser-open-failed";
export const NATIVE_APP_RESUMED_EVENT = "cowboy:native-resume";
export const MATRIX_NATIVE_APP_RESUMED_EVENT = "matrix:native-resume";
const NATIVE_AUTHENTICATION_BROWSER_OPEN_TIMEOUT_MS = 5_000;

function nativeRoot(): typeof globalThis & NativeGlobals {
  return globalThis as typeof globalThis & NativeGlobals;
}

function openAuthBrowserFn(): ((url: string) => boolean) | undefined {
  const root = nativeRoot();
  if (typeof root.__matrixOpenAuthenticationBrowser === "function") {
    return root.__matrixOpenAuthenticationBrowser;
  }
  return typeof root.__cowboyOpenAuthenticationBrowser === "function"
    ? root.__cowboyOpenAuthenticationBrowser
    : undefined;
}

function closeAuthBrowserFn(): (() => void) | undefined {
  const root = nativeRoot();
  if (typeof root.__matrixCloseAuthenticationBrowser === "function") {
    return root.__matrixCloseAuthenticationBrowser;
  }
  const legacy = root.__cowboyCloseAuthenticationBrowser;
  return typeof legacy === "function" ? legacy : undefined;
}

function authBrowserBridgeVersion(): number {
  const root = nativeRoot();
  return root.__matrixAuthenticationBrowserBridgeVersion ??
    root.__cowboyAuthenticationBrowserBridgeVersion ?? 0;
}

function openPasskeyBrowserFn(): ((url: string) => Promise<unknown>) | undefined {
  const root = nativeRoot();
  if (typeof root.__matrixOpenPasskeyBrowser === "function") {
    return root.__matrixOpenPasskeyBrowser;
  }
  return typeof root.__cowboyOpenPasskeyBrowser === "function"
    ? root.__cowboyOpenPasskeyBrowser
    : undefined;
}

function closePasskeyBrowserFn(): (() => void) | undefined {
  const root = nativeRoot();
  if (typeof root.__matrixClosePasskeyBrowser === "function") {
    return root.__matrixClosePasskeyBrowser;
  }
  const legacy = root.__cowboyClosePasskeyBrowser;
  return typeof legacy === "function" ? legacy : undefined;
}

function passkeyBrowserBridgeVersion(): number {
  const root = nativeRoot();
  return root.__matrixPasskeyBrowserBridgeVersion ??
    root.__cowboyPasskeyBrowserBridgeVersion ?? 0;
}

export class NativeAuthenticationBrowserOpenError extends Error {
  constructor(cause: unknown) {
    super(
      "Matrix could not open the system browser. Continue in this window to sign in.",
      { cause },
    );
    this.name = "NativeAuthenticationBrowserOpenError";
  }
}

/** True only for a native shell that can hand an URL to the operating system.
 * Browser/PWA links must retain native anchor navigation instead of being
 * cancelled and recreated with window.open. */
export function hasNativeExternalOpener(): boolean {
  const root = globalThis as typeof globalThis & NativeGlobals;
  return typeof root.__TAURI__?.opener?.openUrl === "function" ||
    typeof root.__TAURI__?.core?.invoke === "function" ||
    typeof root.__TAURI_INTERNALS__?.invoke === "function";
}

export function shouldRouteExternalClick(event: {
  button: number;
  defaultPrevented: boolean;
  altKey: boolean;
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
}): boolean {
  return hasNativeExternalOpener() && event.button === 0 &&
    !event.defaultPrevented && !event.altKey;
}

export function openExternalUrl(url: string): void {
  const resolved = safeExternalUrl(url);
  if (!resolved) return;
  const root = globalThis as typeof globalThis & NativeGlobals;
  const tauri = root.__TAURI__;

  if (tauri?.opener?.openUrl) {
    void tauri.opener.openUrl(resolved).catch(() => openInBrowser(resolved));
    return;
  }
  if (tauri?.core?.invoke) {
    void tauri.core.invoke("plugin:opener|open_url", { url: resolved })
      .catch(() => openInBrowser(resolved));
    return;
  }
  if (root.__TAURI_INTERNALS__?.invoke) {
    void root.__TAURI_INTERNALS__.invoke("plugin:opener|open_url", {
      url: resolved,
    })
      .catch(() => openInBrowser(resolved));
    return;
  }
  openInBrowser(resolved);
}

/** Open an interactive Provider sign-in without replacing Matrix's main view.
 * The iOS shell presents SFSafariViewController, Desktop uses the Tauri opener,
 * and browser/PWA callers open a new tab from the originating user gesture. */
export function openAuthenticationUrl(url: string): void {
  const resolved = safeAuthenticationUrl(url);
  if (!resolved) return;
  const openAuth = openAuthBrowserFn();
  try {
    if (openAuth && openAuth(resolved) !== false) return;
  } catch {
    // An older or partially initialized shell can still use the Tauri opener.
  }
  openExternalUrl(resolved);
}

/** Open an authentication sheet and, on bridge v2+, wait until UIKit confirms
 * that it is actually presented. Older shells keep their existing immediate
 * handoff behavior and receive the web lifecycle recovery path. */
export async function openAuthenticationUrlConfirmed(
  url: string,
  signal?: AbortSignal,
): Promise<void> {
  const resolved = safeAuthenticationUrl(url);
  if (!resolved) throw new Error("Authentication URL is invalid");
  const root = globalThis as typeof globalThis & NativeGlobals;
  const openAuth = openAuthBrowserFn();
  if (signal?.aborted) {
    throw signal.reason ?? new DOMException("Cancelled", "AbortError");
  }
  // Desktop has the OS opener, not the mobile authentication-sheet bridge.
  // Await its result: a rejected launch must reach the sign-in UI, never fall
  // back to window.open (the Desktop WebView cannot create that popup).
  if (!openAuth) {
    try {
      if (root.__TAURI__?.opener?.openUrl) {
        await root.__TAURI__.opener.openUrl(resolved);
        return;
      }
      if (root.__TAURI__?.core?.invoke) {
        await root.__TAURI__.core.invoke("plugin:opener|open_url", {
          url: resolved,
        });
        return;
      }
      if (root.__TAURI_INTERNALS__?.invoke) {
        await root.__TAURI_INTERNALS__.invoke("plugin:opener|open_url", {
          url: resolved,
        });
        return;
      }
    } catch (reason) {
      // Tauri can reject with a string (including a URL), not an Error. Keep
      // native details out of the UI and let callers offer ordinary navigation.
      throw new NativeAuthenticationBrowserOpenError(reason);
    }
  }
  if (!openAuth || authBrowserBridgeVersion() < 2) {
    openAuthenticationUrl(resolved);
    return;
  }
  await new Promise<void>((resolve, reject) => {
    let settled = false;
    let offOpened: (() => void) | undefined;
    let offFailed: (() => void) | undefined;
    const finish = (reason?: unknown): void => {
      if (settled) return;
      settled = true;
      clearTimeout(timeout);
      signal?.removeEventListener("abort", onAbort);
      offOpened?.();
      offFailed?.();
      if (reason === undefined) resolve();
      else reject(reason);
    };
    const onOpened = (): void => finish();
    const onFailed = (): void =>
      finish(new Error("Matrix could not open the authentication browser"));
    const onAbort = (): void =>
      finish(signal?.reason ?? new DOMException("Cancelled", "AbortError"));
    const timeout = setTimeout(
      () =>
        finish(new Error("Matrix could not open the authentication browser")),
      NATIVE_AUTHENTICATION_BROWSER_OPEN_TIMEOUT_MS,
    );
    signal?.addEventListener("abort", onAbort, { once: true });
    offOpened = addDualEventListener(
      globalThis,
      MATRIX_NATIVE_AUTHENTICATION_BROWSER_OPENED_EVENT,
      NATIVE_AUTHENTICATION_BROWSER_OPENED_EVENT,
      onOpened,
      { once: true },
    );
    offFailed = addDualEventListener(
      globalThis,
      MATRIX_NATIVE_AUTHENTICATION_BROWSER_OPEN_FAILED_EVENT,
      NATIVE_AUTHENTICATION_BROWSER_OPEN_FAILED_EVENT,
      onFailed,
      { once: true },
    );
    try {
      if (openAuth(resolved) === false) {
        finish();
        openExternalUrl(resolved);
      }
    } catch {
      finish();
      openExternalUrl(resolved);
    }
  });
}

export function closeAuthenticationBrowser(): void {
  try {
    closeAuthBrowserFn()?.();
  } catch {
    // Closing the Matrix dialog must never depend on the optional native sheet.
  }
}

export function hasNativePasskeyAuthenticationBrowser(): boolean {
  return passkeyBrowserBridgeVersion() >= 1 &&
    openPasskeyBrowserFn() !== undefined;
}

/** Run Matrix's fixed-origin external Passkey page in an iOS web
 * authentication session. Its callback closes the system sheet even while the
 * underlying WKWebView is suspended. An unavailable or partial bridge falls
 * back to the existing Safari-sheet transport; cancellation never does. */
export async function openPasskeyAuthenticationUrl(
  url: string,
  signal?: AbortSignal,
): Promise<NativePasskeyBrowserStatus> {
  const resolved = safeAuthenticationUrl(url);
  if (!resolved) throw new Error("Passkey URL is invalid");
  const open = openPasskeyBrowserFn();
  if (!hasNativePasskeyAuthenticationBrowser() || typeof open !== "function") {
    return "unavailable";
  }
  if (signal?.aborted) {
    throw signal.reason ?? new DOMException("Cancelled", "AbortError");
  }

  let request: Promise<unknown>;
  try {
    request = open(resolved);
  } catch {
    return "unavailable";
  }

  const raw = await new Promise<unknown>((resolve, reject) => {
    let settled = false;
    let offClosed: (() => void) | undefined;
    let offResumed: (() => void) | undefined;
    const finish = (result: { value: unknown } | { error: unknown }): void => {
      if (settled) return;
      settled = true;
      signal?.removeEventListener("abort", onAbort);
      offClosed?.();
      offResumed?.();
      globalThis.removeEventListener("focus", onBrowserDismissed);
      globalThis.removeEventListener("pageshow", onBrowserDismissed);
      globalThis.removeEventListener("visibilitychange", onVisibilityChange);
      if ("value" in result) resolve(result.value);
      else reject(result.error);
    };
    const onAbort = (): void => {
      try {
        closePasskeyBrowserFn()?.();
      } catch {
        // The AbortSignal remains authoritative if the optional close fails.
      }
      finish({
        error: signal?.reason ?? new DOMException("Cancelled", "AbortError"),
      });
    };
    // Some WKWebView versions suspend the JavaScript reply while the system
    // authentication session is visible. Treat the shell/focus wake-up as a
    // dismissal signal and let the PKCE-bound finalize decide whether the
    // Passkey completed or the user cancelled it.
    const onBrowserDismissed = (): void =>
      finish({ value: { ok: true, status: "dismissed" } });
    const onVisibilityChange = (): void => {
      if (document.visibilityState === "visible") onBrowserDismissed();
    };
    signal?.addEventListener("abort", onAbort, { once: true });
    offClosed = addDualEventListener(
      globalThis,
      MATRIX_NATIVE_AUTHENTICATION_BROWSER_CLOSED_EVENT,
      NATIVE_AUTHENTICATION_BROWSER_CLOSED_EVENT,
      onBrowserDismissed,
      { once: true },
    );
    offResumed = addDualEventListener(
      globalThis,
      MATRIX_NATIVE_APP_RESUMED_EVENT,
      NATIVE_APP_RESUMED_EVENT,
      onBrowserDismissed,
      { once: true },
    );
    globalThis.addEventListener("focus", onBrowserDismissed, { once: true });
    globalThis.addEventListener("pageshow", onBrowserDismissed, { once: true });
    globalThis.addEventListener("visibilitychange", onVisibilityChange);
    void Promise.resolve(request).then(
      (value) => finish({ value }),
      () => finish({ value: { ok: false } }),
    );
  });

  if (raw == null || typeof raw !== "object") return "unavailable";
  const reply = raw as { ok?: unknown; status?: unknown };
  if (reply.ok !== true) return "unavailable";
  if (
    reply.status === "complete" || reply.status === "cancelled" ||
    reply.status === "dismissed" ||
    reply.status === "failed"
  ) {
    return reply.status;
  }
  return "unavailable";
}

export function hasNativeAuthenticationBrowser(): boolean {
  return openAuthBrowserFn() !== undefined;
}

export function shouldRouteAuthenticationClick(event: {
  button: number;
  defaultPrevented: boolean;
  altKey: boolean;
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
}): boolean {
  return (hasNativeAuthenticationBrowser() || hasNativeExternalOpener()) &&
    event.button === 0 && !event.defaultPrevented && !event.altKey &&
    !event.ctrlKey && !event.metaKey && !event.shiftKey;
}

const EXTERNAL_PROTOCOLS = new Set(["http:", "https:", "mailto:", "tel:"]);

export function safeExternalUrl(url: string): string | null {
  try {
    const parsed = new URL(url);
    return EXTERNAL_PROTOCOLS.has(parsed.protocol) ? parsed.href : null;
  } catch {
    return null;
  }
}

export function safeAuthenticationUrl(url: string): string | null {
  const resolved = safeExternalUrl(url);
  if (!resolved) return null;
  const protocol = new URL(resolved).protocol;
  return protocol === "https:" || protocol === "http:" ? resolved : null;
}

function openInBrowser(url: string): void {
  window.open(url, "_blank", "noopener,noreferrer");
}
