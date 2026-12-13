// Browser-only idle, identity and transport ports. Dataset admission is
// performed by the caller before the immutable body reaches this transport.
export function defaultIdentity(): {
  platform: "ios" | "macos" | "web";
  surface: "mobile" | "tablet" | "desktop";
  build: string;
} {
  const ua = globalThis.navigator?.userAgent ?? "";
  const platform: "ios" | "macos" | "web" =
    /iPad|iPhone|iPod/.test(ua) ||
    (/Macintosh/.test(ua) && (globalThis.navigator?.maxTouchPoints ?? 0) > 1)
      ? "ios"
      : /Macintosh/.test(ua)
        ? "macos"
        : "web";
  const coarse = globalThis.matchMedia?.("(pointer: coarse)").matches === true;
  const width = globalThis.innerWidth ?? 0;
  const surface: "mobile" | "tablet" | "desktop" = !coarse
    ? "desktop"
    : width >= 768
      ? "tablet"
      : "mobile";
  const build =
    globalThis.document
      ?.querySelector<HTMLScriptElement>('script[type="module"][src]')
      ?.src.split("/")
      .pop()
      ?.slice(0, 128) ?? "development";
  return { platform, surface, build };
}

export function defaultScheduleIdle(cb: () => void): () => void {
  const ric = (
    globalThis as typeof globalThis & {
      requestIdleCallback?: (callback: () => void, options?: { timeout?: number }) => number;
      cancelIdleCallback?: (id: number) => void;
    }
  ).requestIdleCallback;
  const cic = (
    globalThis as typeof globalThis & {
      cancelIdleCallback?: (id: number) => void;
    }
  ).cancelIdleCallback;
  if (typeof ric === "function") {
    const id = ric(cb, { timeout: 2_000 });
    return () => {
      if (typeof cic === "function") cic(id);
    };
  }
  const timer = globalThis.setTimeout(cb, 200);
  return () => globalThis.clearTimeout(timer);
}

export async function defaultSend(
  url: string,
  body: string,
  keepalive: boolean,
  signal?: AbortSignal,
  datasetId?: string,
): Promise<number> {
  const timeout = AbortSignal.timeout(6000);
  const init: RequestInit & { priority?: "low" } = {
    method: "POST",
    credentials: "same-origin",
    redirect: "error",
    headers: {
      "content-type": "application/json",
      ...(datasetId ? { "x-cowboy-dataset": datasetId } : {}),
    },
    body,
    keepalive,
    priority: "low",
    signal: signal ? AbortSignal.any([signal, timeout]) : timeout,
  };
  const response = await globalThis.fetch(url, init);
  return response.status;
}

const meta = import.meta;
if (import.meta.env?.NODE_ENV === "test" && "require" in meta && typeof meta.require === "function") {
  const { test } = meta.require("bun:test");
  const { assertEquals } = meta.require("../../tools/test-assert.ts");
  test("[ci-count] empty 15s signal tick schedules no idle work or IDB transactions", async () => {
    const { UiTelemetryClient } = await import("./uiTelemetry");
    const interval = globalThis.setInterval;
    let tick = () => {};
    let idle = () => {};
    let scheduled = 0, opens = 0, transactions = 0, now = 0;
    const client = new UiTelemetryClient({
      now: () => now,
      scheduleIdle: (run) => { scheduled++; idle = run; return () => {}; },
      online: () => false,
      openSpool: async () => {
        opens++;
        return { key: "fixture", cache: {
          load: async () => null, discard: async () => {},
          update: async (merge) => { transactions++; merge(null); },
        } };
      },
    });
    try {
      globalThis.setInterval = ((run: () => void, delay: number) => {
        assertEquals(delay, 15_000);
        tick = run;
        return 0;
      }) as typeof setInterval;
      client.start();
      tick();
      assertEquals([scheduled, opens, transactions], [0, 0, 0]);
      client.noteTyping();
      client.record("network", "warn", "network.anomaly.ws_error", "failure");
      tick();
      assertEquals(scheduled, 0);
      now += 15_000;
      tick();
      assertEquals(scheduled, 1);
      idle();
      await client.flush();
      assertEquals([opens, transactions], [1, 1]);
    } finally {
      globalThis.setInterval = interval;
      client.stop();
    }
  });
}
