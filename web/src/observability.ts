import { apiFetch, apiFetchJson, apiFetchText } from "./api/httpClient";
import { startWebKitStallProbe } from "./webkitStallProbe";
import { networkDiagnostic } from "./networkUiTelemetry";
import {
  longTaskEntriesSupported, STALL_TICK_MS, stallDetector, routeObservedStalls,
  startMainThreadStallCapture, type MainThreadStallCapture,
} from "./mainThreadStalls";
import { hasMainThreadStallCapability, subscribePerformanceCapabilities } from "./auth/authTypes";
import {
  frontendPerformanceAllowed, frontendPerformanceIdentity, frontendPerformancePilotScope,
  frontendPerformancePilotUser, subscribeFrontendPerformancePilot,
} from "./frontendPerformancePolicy";
import { classifySurface } from "./surface/profile";
import { readNativeFunction, readNativeGlobal } from "./nativeBridge";
import {
  clearDualStorage,
  readDualStorage,
  safeSessionStorage,
  writeDualStorage,
} from "./storageCompat";
import { newUuid } from "./uuid";
import { cleanTelemetryAttributes, cleanTelemetryMessage, retryTelemetryStatus, TelemetryQueue } from "./telemetryQueue.ts";
import { type ClientSpan, createClientOtel } from "./otel.ts";
import { OtlpTransport } from "./otelTransport.ts";
import { type OtlpSignalCode, SignalCodes } from "./signalCodes.generated";
import { installUiTelemetry, isUiTelemetryBusy } from "./uiTelemetry.ts";

type LogLevel = "debug" | "info" | "warn" | "error";
type Scalar = string | number | boolean | null;

interface PendingIncident {
  id: string;
  occurred_at_ms: number;
  classification: string;
  severity: "warning" | "error" | "critical";
  summary: string;
  detail: Record<string, Scalar>;
}

export const CRASH_INCIDENT_SEVERITY = "critical" as const;

const queue = new TelemetryQueue();
let installed = false;
let signedOut = false;
let otel: ReturnType<typeof createClientOtel> | undefined;
let flushing = false;
let activeRequest: AbortController | null = null;
let context: { session_id?: string; machine_id?: string; trace_id?: string } = {};
const RELOAD_INTENT_KEY = "matrix:observability-reload-intent";
const LEGACY_RELOAD_INTENT_KEY = "cowboy:observability-reload-intent";
const CLIENT_ID_KEY = "matrix:observability-client-id";
const LEGACY_CLIENT_ID_KEY = "cowboy:observability-client-id";

function newId(): string {
  return newUuid();
}

function stableClientId(): string {
  try {
    const existing = readDualStorage(CLIENT_ID_KEY, LEGACY_CLIENT_ID_KEY);
    if (existing && /^[a-zA-Z0-9_.:-]{1,128}$/.test(existing)) return existing;
    const created = newId();
    writeDualStorage(CLIENT_ID_KEY, created);
    return created;
  } catch {
    return `ephemeral-${newId()}`;
  }
}

const clientId = stableClientId();

function telemetry() {
  if (signedOut || typeof globalThis.document === "undefined") return;
  const ua = globalThis.navigator?.userAgent ?? "";
  try {
    return otel ??= createClientOtel(new OtlpTransport(), {
      platform: /iPad|iPhone|iPod/.test(ua) ? "ios" : /Macintosh/.test(ua) ? "macos" : "web",
      surface: globalThis.matchMedia?.("(pointer: coarse)").matches ? "mobile" : "desktop",
    });
  } catch { return undefined; } // Diagnostics cannot break application startup.
}

export function startClientSpan(name: "connect" | "command" | "first_output", attributes: Record<string, string> = {}, parent?: ClientSpan): ClientSpan | undefined {
  return telemetry()?.start(name, attributes, parent);
}

export function reportClientDuration(name: "command" | "first_output", milliseconds: number, dimensions: Record<string, string> = {}): void {
  telemetry()?.duration(name, milliseconds, dimensions);
}

function buildIdentity(): string {
  return globalThis.document?.querySelector<HTMLScriptElement>('script[type="module"][src]')
    ?.src.split("/").pop()?.slice(0, 128) ?? "development";
}

function cleanMessage(value: unknown): string {
  return cleanTelemetryMessage(value);
}

export function setObservabilityContext(next: typeof context): void {
  context = Object.fromEntries(Object.entries(next).filter(([key, value]) => ["session_id", "machine_id", "trace_id"].includes(key) && typeof value === "string" && /^[a-zA-Z0-9_.:-]{1,128}$/.test(value)));
}

export function markClientReloadIntent(reason: string, targetBuild?: string): void {
  writeDualStorage(
    RELOAD_INTENT_KEY,
    JSON.stringify({
      reason,
      from_build: buildIdentity(),
      target_build: targetBuild ?? "unknown",
      marked_at_ms: Date.now(),
    }),
    safeSessionStorage(),
  );
  reportClientLog("info", SignalCodes.ClientClientReloadPlanned, "Matrix client reload planned", {
    reason,
    target_build: targetBuild ?? "unknown",
  });
  void flushObservability();
}

export function reportClientLog(
  level: LogLevel,
  eventName: OtlpSignalCode,
  message: unknown,
  attributes: Record<string, Scalar> = {},
  operation?: ClientSpan,
): void {
  if (!/^[a-zA-Z0-9_.:-]{1,64}$/.test(eventName)) return;
  telemetry()?.log(level, eventName, message, { build: buildIdentity(), ...attributes }, operation);
  if (level === "error") {
    void flushObservability();
  }
}

export function reportClientMetric(
  name: string,
  value: number,
  dimensions: Record<string, string> = {},
): void {
  if (!Number.isFinite(value) || !/^[a-zA-Z0-9_]{1,64}$/.test(name)) return;
  telemetry()?.metric(name, value, dimensions);
}

export function reportClientIncident(
  classification: string,
  severity: PendingIncident["severity"],
  summary: unknown,
  detail: Record<string, Scalar> = {},
): void {
  if (!/^[a-zA-Z0-9_.:-]{1,64}$/.test(classification)) return;
  if (signedOut) return;
  telemetry()?.log(severity === "warning" ? "warn" : "error", SignalCodes.RuntimeIncident, summary, { ...detail, classification, severity });
  queue.capture("incidents", {
    id: newId(),
    occurred_at_ms: Date.now(),
    classification,
    severity,
    summary: cleanMessage(summary),
    detail: cleanTelemetryAttributes(detail),
  } satisfies PendingIncident, context);
  void flushObservability();
}

function takeBatch() {
  const ua = globalThis.navigator?.userAgent ?? "";
  return queue.take({
      id: clientId,
      platform: /iPad|iPhone|iPod/.test(ua) ? "ios" : /Macintosh/.test(ua) ? "macos" : "web",
      app_version: buildIdentity(),
      surface: globalThis.matchMedia?.("(pointer: coarse)").matches ? "mobile" : "desktop",
  }, newId);
}

export async function flushObservability(): Promise<void> {
  await Promise.allSettled([flushOtel(), flushIncidents()]);
}

async function flushOtel(): Promise<void> {
  if (!otel || signedOut) return;
  await otel.collect();
  await otel.transport.flush();
}

async function flushIncidents(keepalive = false): Promise<void> {
  if (flushing) return;
  const batch = takeBatch();
  if (!batch) return;
  flushing = true;
  const controller = new AbortController();
  activeRequest = controller;
  const timeout = globalThis.setTimeout(() => controller.abort(), 8000);
  try {
    const response = await globalThis.fetch("/api/observability/batches", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: batch.body,
      signal: controller.signal,
      keepalive,
    });
    queue.settle(batch, !response.ok && retryTelemetryStatus(response.status));
  } catch {
    queue.settle(batch, true);
  } finally {
    flushing = false;
    activeRequest = null;
    globalThis.clearTimeout(timeout);
  }
}

function beaconFlush(): void {
  otel?.transport.beacon();
  // visibilitychange normally collects before pagehide. This final async
  // collection is best effort; WebKit may freeze before it resolves.
  if (otel && !signedOut) void otel.collect().then(() => otel?.transport.beacon());
  // fetch permits the mandatory device proof; sendBeacon has no headers.
  void flushIncidents(true);
}

/** The live pilot remains the authority; an absent capability on an older
 * Controller leaves the pre-existing legacy long-task signals untouched. */
function installPerformanceObservers(): void {
  const identity = frontendPerformanceIdentity(navigator.userAgent, navigator.maxTouchPoints);
  const media = ["(pointer: fine)", "(hover: hover)", "(any-pointer: coarse)", "(min-width: 600px)"]
    .map((query) => globalThis.matchMedia?.(query));
  const nativeHost = (globalThis as typeof globalThis & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ !== undefined;
  const desktopHost = nativeHost || (/Mac|Win|Linux/i.test(navigator.platform) &&
    !(/Mac/i.test(navigator.platform) && navigator.maxTouchPoints > 1));
  const admission = () => {
    const user = frontendPerformancePilotUser();
    if (signedOut || !hasMainThreadStallCapability(user)) return null;
    const [fine, hover, coarse, tablet] = media;
    if (!fine || !hover || !coarse || !tablet) return null;
    const surface = classifySurface({
      finePointer: fine.matches, hover: hover.matches, tabletWidth: tablet.matches,
      touchCapable: navigator.maxTouchPoints > 0 || coarse.matches, desktopHost,
    });
    return user && frontendPerformanceAllowed(surface.kind, identity, frontendPerformancePilotScope()) ? { user, surface: surface.kind } : null;
  };
  let capture: MainThreadStallCapture | undefined;
  let stopProbe: (() => void) | undefined;
  let legacyTimer: ReturnType<typeof setInterval> | undefined;
  let fallbackReady = false;
  const stopLegacy = () => { if (legacyTimer !== undefined) clearInterval(legacyTimer); legacyTimer = undefined; };
  const startLegacy = () => {
    if (!fallbackReady || legacyTimer !== undefined || signedOut) return;
    const tick = stallDetector({ now: () => performance.now(), visible: () => document.visibilityState === "visible" });
    legacyTimer = setInterval(() => {
      const stall = tick();
      if (stall !== null) routeObservedStalls([{ startTime: performance.now() - stall, duration: stall }], record, reportClientMetric);
    }, STALL_TICK_MS);
  };
  let activeUser: string | null = null;
  let activeSurface: import("./services/performanceMonitor").PerformanceSurface | undefined;
  let activeSince = Infinity;
  let refused = false;
  const update = (): void => {
    const grant = admission();
    const user = grant?.user ?? null;
    if (user === activeUser && grant?.surface === activeSurface) return;
    capture?.stop();
    stopProbe?.();
    stopProbe = undefined;
    capture = undefined;
    activeUser = user;
    activeSurface = grant?.surface;
    activeSince = user === null ? Infinity : performance.now();
    refused = false;
    if (grant) {
      try {
        capture = startMainThreadStallCapture({
          ...identity,
          surface: grant.surface,
          admitted: () => !refused && activeUser === user && !signedOut &&
            frontendPerformancePilotUser() === user && hasMainThreadStallCapability(user),
          onRefused: () => { refused = true; capture = undefined; stopProbe?.(); stopProbe = undefined; startLegacy(); },
        });
        if (identity.engine === "webkit" && !longTaskEntriesSupported()) {
          stopLegacy();
          stopProbe = startWebKitStallProbe((start, duration, context) => capture?.record(start, duration, context));
        }
      } catch {
        // An unavailable scheduler/transport must leave legacy telemetry intact.
        refused = true;
        capture?.stop();
        capture = undefined;
      }
    }
    if (!stopProbe) startLegacy();
  };
  const stopPolicy = subscribeFrontendPerformancePilot(update);
  const stopCapabilities = subscribePerformanceCapabilities(update);
  for (const query of media) query?.addEventListener?.("change", update);
  globalThis.addEventListener("cowboy:product-sign-out", () => {
    capture?.stop();
    stopProbe?.();
    stopLegacy();
    capture = undefined;
    stopPolicy();
    stopCapabilities();
    for (const query of media) query?.removeEventListener?.("change", update);
  }, { once: true });
  update();
  const record = (startedMs: number, durationMs: number): boolean => {
    if (!capture || startedMs < activeSince || !hasMainThreadStallCapability(activeUser) ||
      frontendPerformancePilotUser() !== activeUser) return false;
    capture.record(startedMs, durationMs);
    return true;
  };
  if (longTaskEntriesSupported()) {
    try {
      const observer = new PerformanceObserver((list) => {
        routeObservedStalls(list.getEntries(), record, reportClientMetric);
      });
      observer.observe({ type: "longtask", buffered: true });
      globalThis.addEventListener("cowboy:product-sign-out", () => observer.disconnect(), { once: true });
      return;
    } catch {
      // Some browser versions advertise a type they cannot observe.
    }
  }
  fallbackReady = true;
  if (!stopProbe) startLegacy();
}

function reportReloadCompletion(): void {
  try {
    const session = safeSessionStorage();
    const raw = readDualStorage(RELOAD_INTENT_KEY, LEGACY_RELOAD_INTENT_KEY, session);
    if (!raw) return;
    clearDualStorage(RELOAD_INTENT_KEY, LEGACY_RELOAD_INTENT_KEY, session);
    const value = JSON.parse(raw) as Record<string, unknown>;
    const markedAt = typeof value.marked_at_ms === "number" ? value.marked_at_ms : Date.now();
    reportClientLog("info", "client_reload_completed", "Matrix client reload completed", {
      reason: typeof value.reason === "string" ? value.reason : "unknown",
      from_build: typeof value.from_build === "string" ? value.from_build : "unknown",
      target_build: typeof value.target_build === "string" ? value.target_build : "unknown",
      reload_duration_ms: Math.max(0, Date.now() - markedAt),
    });
  } catch {
    // Storage can itself throw; diagnostics must never break startup.
  }
}

async function reportRuntimeIdentity(): Promise<void> {
  const navigation = performance.getEntriesByType("navigation")[0] as PerformanceNavigationTiming | undefined;
  const attributes: Record<string, Scalar> = {
    navigation_type: navigation?.type ?? "unknown",
    native_shell: readNativeGlobal<boolean>("__matrixNativeShell", "__cowboyNativeShell") === true,
    native_text_read_bridge: readNativeFunction("__matrixReadClipboard", "__cowboyReadClipboard") !== undefined,
    native_image_status_bridge:
      readNativeFunction("__matrixClipboardImageStatus", "__cowboyClipboardImageStatus") !== undefined,
    native_image_read_bridge:
      readNativeFunction("__matrixReadClipboardImages", "__cowboyReadClipboardImages") !== undefined,
  };
  try {
    const [versionResponse, workerResponse] = await Promise.all([
      apiFetch("/version", { cache: "no-store", signal: AbortSignal.timeout(8000) }),
      apiFetch("/sw.js", { cache: "no-store", signal: AbortSignal.timeout(8000) }),
    ]);
    if (versionResponse.ok) {
      const value = await apiFetchJson(versionResponse) as { version?: unknown };
      if (typeof value.version === "string") attributes.server_version = value.version.slice(0, 128);
    }
    if (workerResponse.ok) {
      const version = /const VERSION = ["']([^"']+)/.exec(await apiFetchText(workerResponse))?.[1];
      if (version) attributes.service_worker_version = version.slice(0, 128);
    }
  } catch {
    attributes.identity_probe = "unavailable";
  }
  reportClientLog("info", "client_runtime_identity", "Matrix client runtime identity", attributes);
}

export function installObservability(): void {
  if (installed) return;
  installed = true;
  installUiTelemetry();
  globalThis.addEventListener("cowboy:product-sign-out", () => {
    signedOut = true;
    void otel?.stop();
    otel = undefined;
    activeRequest?.abort();
    queue.clear();
    context = {};
  });
  reportReloadCompletion();
  void reportRuntimeIdentity();
  globalThis.addEventListener("error", (event) => {
    const detail = {
      filename: event.filename?.split("/").pop() ?? "",
      line: event.lineno,
      column: event.colno,
    };
    reportClientLog("error", "window_error", event.error ?? event.message, detail);
    reportClientIncident(
      "client_window_error",
      CRASH_INCIDENT_SEVERITY,
      event.error ?? event.message,
      detail,
    );
  });
  globalThis.addEventListener("unhandledrejection", (event) => {
    reportClientLog("error", "unhandled_rejection", event.reason);
    reportClientIncident("client_unhandled_rejection", CRASH_INCIDENT_SEVERITY, event.reason);
  });
  let offlineSince = navigator.onLine === false ? performance.now() : undefined;
  globalThis.addEventListener("online", () => {
    networkDiagnostic(undefined, "connectivity", { action: "online", offline_duration_ms: offlineSince === undefined ? undefined : performance.now() - offlineSince });
    offlineSince = undefined;
    reportClientLog("info", "network_online", "Browser network became available");
    void flushObservability();
  });
  globalThis.addEventListener("offline", () => {
    offlineSince ??= performance.now();
    networkDiagnostic(undefined, "connectivity", { action: "offline", offline_duration_ms: 0 });
    reportClientLog("warn", "network_offline", "Browser network became unavailable");
  });
  globalThis.addEventListener("pagehide", beaconFlush);
  globalThis.document.addEventListener("visibilitychange", () => {
    if (globalThis.document.visibilityState === "hidden") beaconFlush();
  });
  globalThis.addEventListener("load", () => {
    const navigation = performance.getEntriesByType("navigation")[0] as PerformanceNavigationTiming | undefined;
    if (navigation) reportClientMetric("navigation_duration_ms", navigation.duration);
  }, { once: true });
  globalThis.setInterval(() => {
    if (!isUiTelemetryBusy()) {
      flushObservability().catch((error: unknown) => console.warn("Periodic observability flush failed", error));
    }
  }, 30_000);
  installPerformanceObservers();
}
