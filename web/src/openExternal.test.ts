import { test } from "bun:test";
import { assertEquals, assertRejects } from "../../tools/test-assert.ts";
import {
  closeAuthenticationBrowser,
  hasNativeAuthenticationBrowser,
  hasNativeExternalOpener,
  hasNativePasskeyAuthenticationBrowser,
  NATIVE_AUTHENTICATION_BROWSER_OPEN_FAILED_EVENT,
  NATIVE_AUTHENTICATION_BROWSER_OPENED_EVENT,
  NativeAuthenticationBrowserOpenError,
  openAuthenticationUrl,
  openAuthenticationUrlConfirmed,
  openExternalUrl,
  openPasskeyAuthenticationUrl,
  safeAuthenticationUrl,
  safeExternalUrl,
  shouldRouteAuthenticationClick,
  shouldRouteExternalClick,
} from "./openExternal";

test("external links allow explicit network and contact protocols", () => {
  for (
    const url of [
      "https://example.com/docs?q=1",
      "http://127.0.0.1:4160/health",
      "mailto:reader@example.com",
      "tel:+15551234567",
    ]
  ) {
    if (safeExternalUrl(url) !== new URL(url).href) {
      throw new Error(`expected allowed external URL: ${url}`);
    }
  }
});

test("native Passkey browser returns its terminal callback without a suspended WebSocket", async () => {
  let opened = "";
  const root = globalThis as typeof globalThis & {
    __cowboyOpenPasskeyBrowser?: (url: string) => Promise<unknown>;
    __cowboyPasskeyBrowserBridgeVersion?: number;
  };
  root.__cowboyPasskeyBrowserBridgeVersion = 1;
  root.__cowboyOpenPasskeyBrowser = (url) => {
    opened = url;
    return Promise.resolve({ ok: true, status: "complete" });
  };
  try {
    if (!hasNativePasskeyAuthenticationBrowser()) {
      throw new Error("expected native Passkey browser detection");
    }
    assertEquals(
      await openPasskeyAuthenticationUrl("https://example.com/passkey.html"),
      "complete",
    );
    assertEquals(opened, "https://example.com/passkey.html");
  } finally {
    delete root.__cowboyOpenPasskeyBrowser;
    delete root.__cowboyPasskeyBrowserBridgeVersion;
  }
});

test("missing native Passkey browser falls back without opening a page", async () => {
  assertEquals(
    await openPasskeyAuthenticationUrl("https://example.com/passkey.html"),
    "unavailable",
  );
});

test("aborting a native Passkey browser closes the system session", async () => {
  let closes = 0;
  const root = globalThis as typeof globalThis & {
    __cowboyOpenPasskeyBrowser?: () => Promise<unknown>;
    __cowboyClosePasskeyBrowser?: () => void;
    __cowboyPasskeyBrowserBridgeVersion?: number;
  };
  root.__cowboyPasskeyBrowserBridgeVersion = 1;
  root.__cowboyOpenPasskeyBrowser = () => new Promise(() => undefined);
  root.__cowboyClosePasskeyBrowser = () => closes += 1;
  const controller = new AbortController();
  try {
    const pending = openPasskeyAuthenticationUrl(
      "https://example.com/passkey.html",
      controller.signal,
    );
    controller.abort(new DOMException("Cancelled", "AbortError"));
    await assertRejects(() => pending, DOMException, "Cancelled");
    assertEquals(closes, 1);
  } finally {
    delete root.__cowboyOpenPasskeyBrowser;
    delete root.__cowboyClosePasskeyBrowser;
    delete root.__cowboyPasskeyBrowserBridgeVersion;
  }
});

test("returning to Matrix settles a suspended native Passkey browser reply", async () => {
  const root = globalThis as typeof globalThis & {
    __cowboyOpenPasskeyBrowser?: () => Promise<unknown>;
    __cowboyPasskeyBrowserBridgeVersion?: number;
  };
  root.__cowboyPasskeyBrowserBridgeVersion = 1;
  root.__cowboyOpenPasskeyBrowser = () => new Promise(() => undefined);
  try {
    const pending = openPasskeyAuthenticationUrl(
      "https://example.com/passkey.html",
    );
    globalThis.dispatchEvent(new Event("focus"));
    assertEquals(await pending, "dismissed");
  } finally {
    delete root.__cowboyOpenPasskeyBrowser;
    delete root.__cowboyPasskeyBrowserBridgeVersion;
  }
});

test("external links reject executable and local protocols", () => {
  for (
    const url of [
      "javascript:alert(1)",
      "data:text/html,<script>alert(1)</script>",
      "file:///etc/passwd",
      "custom-handler:payload",
    ]
  ) {
    if (safeExternalUrl(url) !== null) {
      throw new Error(`expected rejected external URL: ${url}`);
    }
  }
});

test("external links reject relative and malformed values", () => {
  for (const url of ["/relative", "notes/chapter-1", "not a URL", "http://["]) {
    if (safeExternalUrl(url) !== null) {
      throw new Error(`expected invalid external URL: ${url}`);
    }
  }
});

test("Provider authentication accepts web URLs only", () => {
  if (safeAuthenticationUrl("https://example.com/login") === null) {
    throw new Error("expected HTTPS authentication URL");
  }
  for (const url of ["mailto:user@example.com", "tel:+15551234567"]) {
    if (safeAuthenticationUrl(url) !== null) {
      throw new Error(`expected rejected authentication URL: ${url}`);
    }
  }
});

test("Provider authentication prefers and closes the native Safari sheet", () => {
  let opened = "";
  let closes = 0;
  const root = globalThis as typeof globalThis & {
    __cowboyOpenAuthenticationBrowser?: (url: string) => boolean;
    __cowboyCloseAuthenticationBrowser?: () => void;
  };
  root.__cowboyOpenAuthenticationBrowser = (url) => {
    opened = url;
    return true;
  };
  root.__cowboyCloseAuthenticationBrowser = () => closes += 1;
  try {
    openAuthenticationUrl("https://example.com/authorize?code=123");
    closeAuthenticationBrowser();
    if (opened !== "https://example.com/authorize?code=123") {
      throw new Error(`unexpected native authentication URL: ${opened}`);
    }
    if (closes !== 1) {
      throw new Error(`expected one native close, got ${closes}`);
    }
  } finally {
    delete root.__cowboyOpenAuthenticationBrowser;
    delete root.__cowboyCloseAuthenticationBrowser;
  }
});

test("bridge v2 confirms that UIKit presented the authentication sheet", async () => {
  let opened = "";
  const root = globalThis as typeof globalThis & {
    __cowboyOpenAuthenticationBrowser?: (url: string) => boolean;
    __cowboyAuthenticationBrowserBridgeVersion?: number;
  };
  root.__cowboyAuthenticationBrowserBridgeVersion = 2;
  root.__cowboyOpenAuthenticationBrowser = (url) => {
    opened = url;
    queueMicrotask(() =>
      globalThis.dispatchEvent(
        new Event(NATIVE_AUTHENTICATION_BROWSER_OPENED_EVENT),
      )
    );
    return true;
  };
  try {
    await openAuthenticationUrlConfirmed("https://example.com/authorize");
    assertEquals(opened, "https://example.com/authorize");
  } finally {
    delete root.__cowboyOpenAuthenticationBrowser;
    delete root.__cowboyAuthenticationBrowserBridgeVersion;
  }
});

test("bridge v2 rejects a silently failed UIKit presentation", async () => {
  const root = globalThis as typeof globalThis & {
    __cowboyOpenAuthenticationBrowser?: (url: string) => boolean;
    __cowboyAuthenticationBrowserBridgeVersion?: number;
  };
  root.__cowboyAuthenticationBrowserBridgeVersion = 2;
  root.__cowboyOpenAuthenticationBrowser = () => {
    queueMicrotask(() =>
      globalThis.dispatchEvent(
        new Event(NATIVE_AUTHENTICATION_BROWSER_OPEN_FAILED_EVENT),
      )
    );
    return true;
  };
  try {
    await assertRejects(
      () => openAuthenticationUrlConfirmed("https://example.com/authorize"),
      Error,
      "could not open",
    );
  } finally {
    delete root.__cowboyOpenAuthenticationBrowser;
    delete root.__cowboyAuthenticationBrowserBridgeVersion;
  }
});

for (const bridge of ["opener", "core", "internals"] as const) {
  test(`Desktop authentication awaits ${bridge} and propagates launch failures`, async () => {
    const root = globalThis as typeof globalThis & {
      __TAURI__?: {
        opener?: { openUrl: (url: string) => Promise<void> };
        core?: {
          invoke: (
            command: string,
            args: Record<string, unknown>,
          ) => Promise<void>;
        };
      };
      __TAURI_INTERNALS__?: {
        invoke: (
          command: string,
          args: Record<string, unknown>,
        ) => Promise<void>;
      };
    };
    const urls: string[] = [];
    let rejectLaunch!: (reason: unknown) => void;
    let launch = new Promise<void>((_resolve, reject) => {
      rejectLaunch = reject;
    });
    const openUrl = (url: string): Promise<void> => {
      urls.push(url);
      return launch;
    };
    const invoke = (
      command: string,
      args: Record<string, unknown>,
    ): Promise<void> => {
      assertEquals(command, "plugin:opener|open_url");
      return openUrl(String(args.url));
    };
    if (bridge === "internals") {
      root.__TAURI_INTERNALS__ = { invoke };
    } else {
      root.__TAURI__ = bridge === "opener"
        ? { opener: { openUrl } }
        : { core: { invoke } };
    }
    try {
      let settled = false;
      const pending = openAuthenticationUrlConfirmed(
        "https://example.com/authorize",
      );
      void pending.then(() => {
        settled = true;
      }, () => {
        settled = true;
      });
      await Promise.resolve();
      assertEquals(settled, false);
      const nativeFailure =
        "opener.open_url not allowed: https://private.example";
      rejectLaunch(nativeFailure);
      const failure = await assertRejects(
        () => pending,
        NativeAuthenticationBrowserOpenError,
        "Continue in this window",
      );
      assertEquals(failure.cause, nativeFailure);
      assertEquals(failure.message.includes("private.example"), false);
      assertEquals(urls, ["https://example.com/authorize"]);

      launch = Promise.resolve();
      await openAuthenticationUrlConfirmed("https://example.com/retry");
      const abort = new AbortController();
      abort.abort();
      await assertRejects(
        () =>
          openAuthenticationUrlConfirmed(
            "https://example.com/cancelled",
            abort.signal,
          ),
        DOMException,
      );
      assertEquals(urls, [
        "https://example.com/authorize",
        "https://example.com/retry",
      ]);
    } finally {
      delete root.__TAURI__;
      delete root.__TAURI_INTERNALS__;
    }
  });
}

test("Tauri fallback passes open_url its url argument", () => {
  let command = "";
  let args: Record<string, unknown> = {};
  const root = globalThis as typeof globalThis & {
    __TAURI__?: {
      core: {
        invoke: (
          nextCommand: string,
          nextArgs: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
  };
  root.__TAURI__ = {
    core: {
      invoke: (nextCommand, nextArgs) => {
        command = nextCommand;
        args = nextArgs;
        return Promise.resolve();
      },
    },
  };
  try {
    openExternalUrl("https://example.com/authorize?code=123");
    if (command !== "plugin:opener|open_url") {
      throw new Error(`unexpected Tauri command: ${command}`);
    }
    if (args.url !== "https://example.com/authorize?code=123") {
      throw new Error(`expected url argument, got ${JSON.stringify(args)}`);
    }
    if ("path" in args) {
      throw new Error("open_url must not receive a path argument");
    }
  } finally {
    delete root.__TAURI__;
  }
});

test("Tauri v2 internals open native-shell links with the URL argument", () => {
  let command = "";
  let args: Record<string, unknown> = {};
  const root = globalThis as typeof globalThis & {
    __TAURI_INTERNALS__?: {
      invoke: (
        nextCommand: string,
        nextArgs: Record<string, unknown>,
      ) => Promise<unknown>;
    };
  };
  root.__TAURI_INTERNALS__ = {
    invoke: (nextCommand, nextArgs) => {
      command = nextCommand;
      args = nextArgs;
      return Promise.resolve();
    },
  };
  try {
    if (!hasNativeExternalOpener()) {
      throw new Error("expected native opener detection");
    }
    openExternalUrl("https://example.com/native");
    if (command !== "plugin:opener|open_url") {
      throw new Error(`unexpected command: ${command}`);
    }
    if (args.url !== "https://example.com/native") {
      throw new Error(
        `expected native URL argument, got ${JSON.stringify(args)}`,
      );
    }
  } finally {
    delete root.__TAURI_INTERNALS__;
  }
});

test("native primary and modified clicks use the OS browser; browser anchors stay native", () => {
  const root = globalThis as typeof globalThis & {
    __TAURI_INTERNALS__?: { invoke: () => Promise<unknown> };
  };
  const click = {
    button: 0,
    defaultPrevented: false,
    altKey: false,
    ctrlKey: false,
    metaKey: false,
    shiftKey: false,
  };
  if (shouldRouteExternalClick(click)) {
    throw new Error("browser anchor must remain native");
  }
  root.__TAURI_INTERNALS__ = { invoke: () => Promise.resolve() };
  try {
    if (!shouldRouteExternalClick(click)) {
      throw new Error("native primary click must use opener");
    }
    for (const modifier of ["metaKey", "ctrlKey", "shiftKey"]) {
      assertEquals(shouldRouteExternalClick({ ...click, [modifier]: true }), true);
    }
    assertEquals(shouldRouteExternalClick({ ...click, button: 2 }), false);
    assertEquals(shouldRouteExternalClick({ ...click, defaultPrevented: true }), false);
  } finally {
    delete root.__TAURI_INTERNALS__;
  }
});

test("authentication links route through an iOS sheet when available", () => {
  const root = globalThis as typeof globalThis & {
    __cowboyOpenAuthenticationBrowser?: (url: string) => boolean;
  };
  const click = {
    button: 0,
    defaultPrevented: false,
    altKey: false,
    ctrlKey: false,
    metaKey: false,
    shiftKey: false,
  };
  if (shouldRouteAuthenticationClick(click)) {
    throw new Error("browser authentication anchor must retain target=_blank");
  }
  root.__cowboyOpenAuthenticationBrowser = () => true;
  try {
    if (!hasNativeAuthenticationBrowser()) {
      throw new Error("expected native authentication browser detection");
    }
    if (!shouldRouteAuthenticationClick(click)) {
      throw new Error("native authentication must use the Safari sheet");
    }
    if (shouldRouteAuthenticationClick({ ...click, shiftKey: true })) {
      throw new Error("modified authentication clicks retain anchor semantics");
    }
  } finally {
    delete root.__cowboyOpenAuthenticationBrowser;
  }
  if (hasNativeAuthenticationBrowser()) {
    throw new Error("native authentication browser must clear with the bridge");
  }
});

test("canonical __matrix native Passkey and authentication browser globals work natively", async () => {
  let opened = "";
  const root = globalThis as typeof globalThis & {
    __matrixOpenPasskeyBrowser?: (url: string) => Promise<unknown>;
    __matrixPasskeyBrowserBridgeVersion?: number;
    __matrixOpenAuthenticationBrowser?: (url: string) => boolean;
  };
  root.__matrixPasskeyBrowserBridgeVersion = 1;
  root.__matrixOpenPasskeyBrowser = (url) => {
    opened = url;
    return Promise.resolve({ ok: true, status: "complete" });
  };
  root.__matrixOpenAuthenticationBrowser = () => true;
  try {
    assertEquals(hasNativePasskeyAuthenticationBrowser(), true);
    assertEquals(hasNativeAuthenticationBrowser(), true);
    assertEquals(
      await openPasskeyAuthenticationUrl("https://example.com/passkey.html"),
      "complete",
    );
    assertEquals(opened, "https://example.com/passkey.html");
  } finally {
    delete root.__matrixOpenPasskeyBrowser;
    delete root.__matrixPasskeyBrowserBridgeVersion;
    delete root.__matrixOpenAuthenticationBrowser;
  }
});
