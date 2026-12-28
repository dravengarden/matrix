import { newServiceOnly } from "../service/serviceFunctions";
import { addDualEventListener } from "../nativeBridge";
import {
  closeAuthenticationBrowser,
  hasNativeAuthenticationBrowser,
  hasNativeExternalOpener,
  MATRIX_NATIVE_AUTHENTICATION_BROWSER_CLOSED_EVENT,
  NATIVE_AUTHENTICATION_BROWSER_CLOSED_EVENT,
  openAuthenticationUrlConfirmed,
} from "../openExternal";
import {
  authApi,
  AuthApiError,
  nativeOidcEventsPath,
  type ProductMe,
  type ProductOidcProvider,
} from "./authApi";
import { newPkceBinding } from "./pkce";

const RECONNECT_INITIAL_MS = 250;
const RECONNECT_MAX_MS = 4_000;
const START_RACE_GRACE_MS = 10_000;
const AUTHORIZATION_TIMEOUT_MS = 5 * 60 * 1_000;
const WINDOW_CLOSE_GRACE_MS = 400;

type NativeOidcEventStatus = "ready" | "failed" | "unavailable";

/** The native flow needs a shell authentication browser or Desktop OS opener. The
 * keyboard-oriented `__cowboyNativeShell` flag is iOS-specific: the Android
 * shell installs this bridge without adopting the iOS keyboard, clipboard, and
 * passkey contracts that flag also selects. */
export function nativeOidcFlowSupported(): boolean {
  return hasNativeAuthenticationBrowser() || hasNativeExternalOpener();
}

export function browserOidcFlowSupported(): boolean {
  // The new Matrix signs in by a redirect of this window alone.
  return !newServiceOnly() && typeof window !== "undefined" && typeof window.open === "function";
}

export function nativeOidcStartUrl(
  origin: string,
  provider: ProductOidcProvider,
  codeChallenge: string,
  handoffChallenge: string,
): string {
  const expectedOrigin = new URL(origin).origin;
  const url = new URL(provider.start_url, expectedOrigin);
  if (url.origin !== expectedOrigin) {
    throw new Error("External sign-in must start on this Matrix server");
  }
  url.search = new URLSearchParams({
    client: "browser-shell",
    code_challenge: codeChallenge,
    handoff_challenge: handoffChallenge,
  }).toString();
  return url.href;
}

export function nativeOidcEventsUrl(
  origin: string,
  provider: ProductOidcProvider,
): string {
  const url = new URL(nativeOidcEventsPath(provider), new URL(origin).origin);
  url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
  return url.href;
}

function retryablePollError(reason: unknown, startedAt: number): boolean {
  return reason instanceof TypeError ||
    reason instanceof AuthApiError &&
      (reason.status >= 500 ||
        reason.status === 401 && Date.now() - startedAt < START_RACE_GRACE_MS);
}

async function waitForDelay(
  delayMs: number,
  signal?: AbortSignal,
): Promise<void> {
  if (signal?.aborted) throw new DOMException("Cancelled", "AbortError");
  await new Promise<void>((resolve, reject) => {
    const onAbort = (): void => {
      clearTimeout(timeout);
      reject(new DOMException("Cancelled", "AbortError"));
    };
    const timeout = setTimeout(() => {
      signal?.removeEventListener("abort", onAbort);
      resolve();
    }, delayMs);
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}

async function waitForNativeOidcEvent(
  provider: ProductOidcProvider,
  handoffToken: string,
  codeVerifier: string,
  signal?: AbortSignal,
): Promise<NativeOidcEventStatus> {
  if (signal?.aborted) throw new DOMException("Cancelled", "AbortError");
  return await new Promise<NativeOidcEventStatus>((resolve, reject) => {
    const socket = new WebSocket(
      nativeOidcEventsUrl(globalThis.location.origin, provider),
    );
    let settled = false;
    const finish = (
      result: { status: NativeOidcEventStatus } | { error: unknown },
    ): void => {
      if (settled) return;
      settled = true;
      signal?.removeEventListener("abort", onAbort);
      socket.close();
      if ("status" in result) resolve(result.status);
      else reject(result.error);
    };
    const onAbort = (): void =>
      finish({ error: new DOMException("Cancelled", "AbortError") });
    signal?.addEventListener("abort", onAbort, { once: true });
    socket.addEventListener("open", () => {
      socket.send(JSON.stringify({
        handoff_token: handoffToken,
        code_verifier: codeVerifier,
      }));
    }, { once: true });
    socket.addEventListener("message", (event) => {
      try {
        const parsed = JSON.parse(String(event.data)) as { status?: unknown };
        if (
          parsed.status === "ready" || parsed.status === "failed" ||
          parsed.status === "unavailable"
        ) {
          finish({ status: parsed.status });
          return;
        }
      } catch {
        // A malformed public handoff event is a transport failure, never auth.
      }
      finish({ error: new TypeError("Invalid native authorization event") });
    });
    socket.addEventListener("error", () => {
      finish({ error: new TypeError("Native authorization socket failed") });
    }, { once: true });
    socket.addEventListener("close", () => {
      finish({ error: new TypeError("Native authorization socket closed") });
    }, { once: true });
  });
}

async function waitForNativeOidc(
  provider: ProductOidcProvider,
  handoffToken: string,
  codeVerifier: string,
  signal?: AbortSignal,
  onReady?: () => void,
): Promise<ProductMe> {
  const startedAt = Date.now();
  const deadline = startedAt + AUTHORIZATION_TIMEOUT_MS;
  let reconnectDelay = RECONNECT_INITIAL_MS;
  while (Date.now() < deadline) {
    if (signal?.aborted) throw new DOMException("Cancelled", "AbortError");
    try {
      const status = await waitForNativeOidcEvent(
        provider,
        handoffToken,
        codeVerifier,
        signal,
      );
      if (status === "failed") {
        throw new AuthApiError("External authorization was denied.", 410);
      }
      if (
        status === "unavailable" &&
        Date.now() - startedAt >= START_RACE_GRACE_MS
      ) {
        throw new AuthApiError(
          "External authorization is no longer active.",
          401,
        );
      }
      if (status === "ready") {
        onReady?.();
        const result = await authApi.pollNativeOidc(
          provider,
          handoffToken,
          codeVerifier,
        );
        if (!("status" in result)) return result;
      }
      reconnectDelay = RECONNECT_INITIAL_MS;
    } catch (reason) {
      if (signal?.aborted) throw new DOMException("Cancelled", "AbortError");
      if (!retryablePollError(reason, startedAt)) throw reason;
    }
    await waitForDelay(reconnectDelay, signal);
    reconnectDelay = Math.min(reconnectDelay * 2, RECONNECT_MAX_MS);
  }
  throw new AuthApiError("External sign-in timed out. Please try again.", 408);
}

export async function runNativeOidc(
  provider: ProductOidcProvider,
  signal?: AbortSignal,
): Promise<ProductMe> {
  if (!nativeOidcFlowSupported()) {
    throw new Error("Native authentication browser is unavailable");
  }
  const [codeBinding, handoffBinding] = await Promise.all([
    newPkceBinding(),
    newPkceBinding(),
  ]);
  const flow = new AbortController();
  const cancel = (): void => flow.abort();
  if (signal?.aborted) cancel();
  signal?.addEventListener("abort", cancel, { once: true });
  const offClosed = addDualEventListener(
    globalThis,
    MATRIX_NATIVE_AUTHENTICATION_BROWSER_CLOSED_EVENT,
    NATIVE_AUTHENTICATION_BROWSER_CLOSED_EVENT,
    cancel,
  );
  let browserCompleted = false;
  const completeBrowser = (): void => {
    if (browserCompleted) return;
    browserCompleted = true;
    // A PKCE-bound ready event means the Provider callback has completed.
    // Dismiss before the cookie exchange: iPad can suspend the covered
    // WKWebView again while that request finishes and lose a later one-shot
    // native message. Older shells may report programmatic dismissal as a
    // user close, so detach that cancellation signal before asking UIKit to
    // close the sheet.
    offClosed();
    closeAuthenticationBrowser();
  };
  try {
    if (flow.signal.aborted) throw new DOMException("Cancelled", "AbortError");
    await openAuthenticationUrlConfirmed(
      nativeOidcStartUrl(
        location.origin,
        provider,
        codeBinding.challenge,
        handoffBinding.challenge,
      ),
      flow.signal,
    );
    return await waitForNativeOidc(
      provider,
      handoffBinding.verifier,
      codeBinding.verifier,
      flow.signal,
      completeBrowser,
    );
  } catch (reason) {
    void authApi.cancelNativeOidc(
      provider,
      handoffBinding.verifier,
      codeBinding.verifier,
    ).catch(() => undefined);
    throw reason;
  } finally {
    signal?.removeEventListener("abort", cancel);
    offClosed();
    closeAuthenticationBrowser();
  }
}

/**
 * Return the separate sign-in window to Matrix once the flow is over.
 *
 * Matrix cannot count on reaching this window at all. Cardea serves
 * `Cross-Origin-Opener-Policy: same-origin`, so the authorization request
 * moves the window into a new browsing context group and severs this handle:
 * `closed` answers `true` while the window is still on screen, and `close()`
 * and navigation through the handle are dropped silently. The completion page
 * closes itself for exactly that reason, and every `closed` check below reads
 * that `true` and returns. What is left here still matters for a
 * window that never reached a Provider: a cancelled or failed flow leaves it
 * on a Matrix page, where this handle is intact.
 *
 * `close()` is the preferred ending, but it is not guaranteed: iOS Safari
 * silently refuses to close a script-opened window that has since navigated.
 * A refused close used to strand the reader on the fixed completion page,
 * which carries no Matrix navigation and — in a PWA window or a hidden Safari
 * toolbar — no browser navigation either. Falling back to a same-origin
 * navigation lands them back in Matrix. The browser itself keeps that fallback
 * honest: a window still showing the Provider is cross-origin, so the
 * navigation is refused rather than interrupting a sign-in in progress.
 */
function returnFromBrowserOidcWindow(popup: Window): void {
  try {
    popup.close();
  } catch {
    // A window the engine will not close is recovered by the fallback below.
  }
  if (popup.closed) return;
  const destination = globalThis.location.href;
  setTimeout(() => {
    if (popup.closed) return;
    try {
      popup.location.replace(destination);
    } catch {
      // A severed or cross-origin window cannot be recovered from here.
    }
  }, WINDOW_CLOSE_GRACE_MS);
}

/**
 * The engine refused the sign-in window even though a real tap asked for it.
 *
 * A synchronous `window.open` from the gesture is necessary but not sufficient:
 * iPadOS Safari with Block Pop-ups on, and a standalone PWA that has no tab to
 * put `about:blank` in, both answer `null`. Nothing has reached the server at
 * that point, so the caller can still fall back to the plain full-page redirect
 * the login page already uses on every browser without a native shell. This
 * distinct type is what lets the caller offer that instead of a dead end.
 */
export class SignInWindowBlockedError extends AuthApiError {
  constructor() {
    super(
      "Matrix could not open the secure sign-in window. Allow pop-ups, or continue in this window.",
      400,
    );
    this.name = "SignInWindowBlockedError";
  }
}

/**
 * Keep browser/PWA state alive while an external Provider verifies the user.
 * The blank window is opened synchronously from the click before PKCE work so
 * iOS does not block it. Its opener is severed before any Provider navigation;
 * Matrix retains only the capability to close the window after the PKCE-bound
 * WebSocket handoff completes.
 */
export async function runBrowserOidc(
  provider: ProductOidcProvider,
  signal?: AbortSignal,
): Promise<ProductMe> {
  if (!browserOidcFlowSupported()) {
    throw new Error("Browser authentication window is unavailable");
  }
  const popup = window.open("about:blank", "_blank");
  if (!popup) throw new SignInWindowBlockedError();
  try {
    popup.opener = null;
    if (popup.opener !== null) {
      throw new Error("Matrix could not isolate the secure sign-in window");
    }
  } catch (reason) {
    popup.close();
    throw reason;
  }

  const flow = new AbortController();
  const cancel = (): void => flow.abort();
  if (signal?.aborted) cancel();
  signal?.addEventListener("abort", cancel, { once: true });
  let codeBinding: Awaited<ReturnType<typeof newPkceBinding>> | undefined;
  let handoffBinding: Awaited<ReturnType<typeof newPkceBinding>> | undefined;
  try {
    [codeBinding, handoffBinding] = await Promise.all([
      newPkceBinding(),
      newPkceBinding(),
    ]);
    if (flow.signal.aborted) {
      throw new DOMException("Cancelled", "AbortError");
    }
    if (popup.closed) {
      throw new DOMException("Cancelled", "AbortError");
    }
    popup.location.replace(
      nativeOidcStartUrl(
        location.origin,
        provider,
        codeBinding.challenge,
        handoffBinding.challenge,
      ),
    );
    return await waitForNativeOidc(
      provider,
      handoffBinding.verifier,
      codeBinding.verifier,
      flow.signal,
    );
  } catch (reason) {
    if (codeBinding && handoffBinding) {
      void authApi.cancelNativeOidc(
        provider,
        handoffBinding.verifier,
        codeBinding.verifier,
      ).catch(() => undefined);
    }
    throw reason;
  } finally {
    signal?.removeEventListener("abort", cancel);
    returnFromBrowserOidcWindow(popup);
  }
}
