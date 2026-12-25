import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { CssBaseline } from "@mui/material";
import { App } from "./App";
import { FrontendPerformancePilot } from "./FrontendPerformancePilot";
import { disableFrontendPerformancePilot, frontendPerformancePilotUser } from "./frontendPerformancePolicy";
import { hasMainThreadStallCapability } from "./auth/authTypes";
import { recordMainThreadStall, startMainThreadStallCapture } from "./mainThreadStalls";
import { OtlpTransport } from "./otelTransport";
import { startPerformanceCapture } from "./performanceCapture";
import { setUiTelemetryBusy } from "./uiTelemetry";
import { ProductAuthGate } from "./auth/ProductAuthGate";
import { BrowserProductTheme } from "./browserProductTheme";
import { ServicesProvider, createPerformanceMonitor, useServices } from "./services";
import { requestPickSession } from "./sessionPickRequest";
import { SurfaceScope } from "./surface/SurfaceProfile";
import { DesktopWorkspaceProvider } from "./desktop/DesktopWorkspaceController";
import { DesktopCommandProvider } from "./desktop/commands/DesktopCommandProvider";
import { setTranscriptProjection } from "./explore/exploreStore";
import { bindProductSyncPrincipal } from "./productSyncIdentity";
import { managementEntryFixture } from "./providerManagement.fixture";
import {
  loadProviderCatalog,
  resetProviderCatalog,
} from "./providerCatalogRegistry";
import type { Envelope, SessionMeta } from "./protocol";
import { requestStickToBottom } from "./stickyStore";
import { requestSessionReveal } from "./sessionReveal";
import { TRANSCRIPT_LIVE_MOUNTED_ROWS } from "./transcriptLiveWindow";
import { getTranscriptViewport, saveTranscriptViewport } from "./transcriptViewportStore";

const delay = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
const olderPrompt = "Older fixture prompt";

// Product storage and wire names shared by the fixtures that mount the App.
export const fixtureSocketProtocol = "cowboy-sync-v1";
export const openAtSession = (id: string): void => localStorage.setItem("cowboy:active", id);
export const fixtureThemeMode = (): "dark" | "light" =>
  localStorage.getItem("cowboy-theme-mode") === "dark" ? "dark" : "light";
export const fixtureDataset = (userId: string) => ({
  schema: "dravengarden.cowboy.product-sync-dataset/v1",
  dataset_id: `dataset-${"a".repeat(64)}`,
  user_id: userId,
  database_version: 2,
  outbox_contract: "atomic-delta-v1",
});

async function waitFor<T>(read: () => T | null | false, label: string): Promise<T> {
  for (let i = 0; i < 200; i++) {
    const value = read();
    if (value) return value;
    await delay(25);
  }
  throw new Error(`Timed out: ${label}`);
}

async function verifyStreamingLinkLayout(
  scroller: HTMLElement,
  append: (text: string) => void,
): Promise<string> {
  const prose = "[data-md-p]";
  const previousParagraph = Array.from(scroller.querySelectorAll<HTMLElement>(prose)).at(-1);
  if (!previousParagraph) throw new Error("Missing previously rendered Markdown");
  const target = `https://example.invalid/${"investigation-notes/".repeat(18)}`;
  append(`\n\n[Resolution notes](${target}`);
  await waitFor(
    () => [...scroller.querySelectorAll(prose)].find((node) => node.textContent === "Resolution notes") ?? null,
    "noninteractive link label before closure",
  );
  const before = previousParagraph.getBoundingClientRect().top;
  append(")");
  await waitFor(
    () => scroller.querySelector(`a[href="${target}"]`),
    "closed link",
  );
  if (!previousParagraph.isConnected || Math.abs(previousParagraph.getBoundingClientRect().top - before) > 0.5) {
    throw new Error("Closing a streamed link displaced an already-rendered paragraph");
  }
  return "Closing a streamed link preserves the earlier paragraph's position";
}

async function verifyDetachedScroll(
  scroller: HTMLElement,
  sessionId: string,
  selectOther: () => void,
  selectOriginal: () => void,
  otherId: string,
): Promise<string[]> {
  const scrollTo = async (offset: number): Promise<void> => {
    let delivered = false;
    scroller.addEventListener("scroll", () => { delivered = true; }, { once: true });
    scroller.dispatchEvent(new WheelEvent("wheel", { bubbles: true, deltaY: -40 }));
    scroller.scrollTop = offset;
    await waitFor(() => delivered, "reader-owned scroll");
  };
  const readSaved = () => sessionStorage.getItem("cowboy:transcript-viewports:v1");
  const previous = readSaved();
  await scrollTo(-200);
  if (readSaved() !== previous) throw new Error("Scroll sample persisted before settle");
  await waitFor(() => {
    const saved = getTranscriptViewport(sessionId, "history");
    return saved?.scrollOffset === -200 && !saved.following && saved.anchorKey !== null;
  }, "precise scroll checkpoint after settle");

  await scrollTo(-340);
  const query = `[data-transcript-session="${otherId}"]`;
  let firstRows = 0;
  const observer = new MutationObserver(() => {
    firstRows ||= document.querySelector(query)?.querySelectorAll("[data-key]").length ?? 0;
  });
  observer.observe(document.body, { childList: true, subtree: true });
  selectOther();
  try {
    await waitFor(
      () => document.querySelector(query)?.textContent
        ?.includes("Second transcript marker") ?? false,
      "incoming session's own transcript",
    );
  } finally {
    observer.disconnect();
  }
  if (firstRows !== TRANSCRIPT_LIVE_MOUNTED_ROWS) {
    throw new Error(`Incoming session first painted ${firstRows} rows`);
  }
  await delay(300);
  if (getTranscriptViewport(sessionId, "history")?.scrollOffset !== -340) {
    throw new Error("Switching sessions lost the outgoing reader's position");
  }
  if (getTranscriptViewport(otherId, "history")?.following === false) {
    throw new Error("An outgoing settle wrote to the incoming session");
  }
  selectOriginal();
  await waitFor(() => {
    const restored = document.querySelector<HTMLElement>(
      `[data-transcript-session="${sessionId}"]`,
    );
    return restored && !document.querySelector("[data-transcript-viewport-restore]") &&
      Math.abs(restored.scrollTop + 340) <= 1;
  }, "restored detached position");
  return [
    "Reader-owned scroll persists an exact anchor only on settle",
    "Switching sessions mid-scroll restores the outgoing reading position",
  ];
}

async function verifyDetachedBoundaryRestore(
  sessionId: string,
  selectOther: () => void,
  selectOriginal: () => void,
): Promise<string> {
  const currentScroller = () => document.querySelector<HTMLElement>(
    `[data-transcript-session="${sessionId}"]`,
  );
  const original = currentScroller();
  const anchor = Array.from(original?.querySelectorAll<HTMLElement>("[data-key]") ?? []).at(-1);
  const anchorKey = anchor?.dataset.key;
  if (!original || !anchor || !anchorKey) throw new Error("Missing the old viewport anchor");
  const oldest = original.clientHeight - original.scrollHeight;
  // Simulate retaining the anchor after the rows above it were trimmed. The
  // row still exists, but would need another 120px past the oldest edge.
  const oldAnchorOffset = anchor.getBoundingClientRect().top -
    original.getBoundingClientRect().top + original.scrollTop - oldest + 120;
  selectOther();
  await waitFor(() => currentScroller() === null, "old viewport unmounted");
  saveTranscriptViewport({
    sessionId,
    mode: "history",
    pageId: null,
    anchorKey,
    anchorOffset: oldAnchorOffset,
    scrollOffset: oldest - 120,
    following: false,
  });
  selectOriginal();
  const restored = await waitFor(() => {
    const scroller = currentScroller();
    if (!scroller || document.querySelector("[data-transcript-viewport-restore]")) return null;
    return Math.abs(scroller.scrollTop - (scroller.clientHeight - scroller.scrollHeight)) <= 1
      ? scroller
      : null;
  }, "clamped reading anchor revealed at the oldest edge");
  const atBoundary = restored.scrollTop;
  let delivered = false;
  restored.addEventListener("scroll", () => { delivered = true; }, { once: true });
  restored.dispatchEvent(new WheelEvent("wheel", { bubbles: true, deltaY: 120 }));
  restored.scrollTop = atBoundary + 120;
  await waitFor(
    () => delivered && Math.abs(restored.scrollTop - (atBoundary + 120)) <= 1,
    "reader scroll after restore",
  );
  return "A mounted anchor outside the scroll range reveals History at the boundary and permits scrolling";
}

async function verifyScrollbackPerformance(
  sessionId: string,
  monitor: ReturnType<typeof createPerformanceMonitor>,
  surface: "desktop" | "mobile",
): Promise<string> {
  const scroller = await waitFor(() => {
    const el = document.querySelector<HTMLElement>(`[data-transcript-session="${sessionId}"]`);
    return el && el.scrollHeight > el.clientHeight ? el : null;
  }, "scrollable history boundary");
  scroller.scrollTop = scroller.clientHeight - scroller.scrollHeight;
  const existing = scroller.querySelector<HTMLElement>('[data-message-copy-role="assistant"]');
  const originalTop = existing?.getBoundingClientRect().top;
  scroller.dispatchEvent(new WheelEvent("wheel", { bubbles: true, deltaY: -120 }));
  const sample = await waitFor(
    () => monitor.drain().samples.find((item) => item.operation === "transcript.scrollback") ?? null,
    "older page performance sample",
  );
  const applied = sample.milestones.scrollback_page_applied;
  if (sample.outcome !== "completed" || sample.surface !== surface || applied === undefined ||
      applied < 100 || sample.durationMs <= applied || !scroller.textContent?.includes(olderPrompt)) {
    throw new Error(`Unexpected scrollback performance sample: ${JSON.stringify(sample)}`);
  }
  if (surface === "mobile" && existing && originalTop !== undefined &&
      Math.abs(existing.getBoundingClientRect().top - originalTop) > 0.5) {
    throw new Error("Final scrollback boundary displaced the existing message");
  }
  requestStickToBottom(sessionId);
  await waitFor(() => Math.abs(scroller.scrollTop) < 1, "follow live restored after scrollback");
  return "Scrollback records page application before older rows mount";
}

async function verifyIdlePerformanceCapture(surface: "desktop" | "mobile"): Promise<string> {
  const monitor = createPerformanceMonitor();
  const requests: { url: string; keepalive: boolean | undefined }[] = [];
  const requestCount = (): number => requests.length;
  const pendingSamples = (): number => monitor.pending;
  const transport = new OtlpTransport((url, init) => {
    requests.push({ url: String(url), keepalive: init?.keepalive });
    return Promise.resolve(new Response(null, {
      headers: { "content-type": "application/x-protobuf" },
    }));
  });
  let check: (() => void) | undefined;
  const capture = startPerformanceCapture({
    monitor,
    surface,
    platform: "web",
    engine: "blink",
    transport,
    scheduleCheck(callback) {
      check = callback;
      return () => { check = undefined; };
    },
  });
  try {
    if (!check) throw new Error("Idle scheduling is unavailable in the Chrome fixture");
    const pick = monitor.begin("session.switch", surface)!;
    monitor.end(pick, "completed");
    setUiTelemetryBusy("ime", true);
    check();
    setUiTelemetryBusy("scroll", true);
    setUiTelemetryBusy("ime", false);
    check();
    await delay(50);
    if (requestCount() !== 0 || pendingSamples() !== 1) {
      throw new Error("Performance telemetry ran during IME or scroll");
    }
    setUiTelemetryBusy("scroll", false);
    window.dispatchEvent(new Event("pagehide"));
    check();
    await delay(50);
    if (requestCount() !== 0 || pendingSamples() !== 1) {
      throw new Error("Performance telemetry attempted a page-exit upload");
    }
    window.dispatchEvent(new Event("pageshow"));
    await waitFor(() => {
      check?.();
      return requestCount() > 0;
    }, "idle OTLP upload");
    if (requestCount() !== 1 || !requests[0]?.url.includes("/api/telemetry/v1/metrics?") ||
      requests[0].keepalive !== false) {
      throw new Error("The capture must send one ordinary OTLP metrics request");
    }
    const abandoned = monitor.begin("session.switch", surface)!;
    monitor.end(abandoned, "completed");
    capture.stop();
    if (pendingSamples() !== 0 || check !== undefined || transport.pendingItems !== 0) {
      throw new Error("Stopping the collector left samples or a scheduled check");
    }
    return "Performance upload yields to IME and scrolling and clears its queue on stop";
  } finally {
    capture.stop();
    setUiTelemetryBusy("ime", false);
    setUiTelemetryBusy("scroll", false);
  }
}

export async function verifyMainThreadStallCapture(): Promise<string> {
  const monitor = createPerformanceMonitor();
  recordMainThreadStall(monitor, 1_000, 75);
  recordMainThreadStall(monitor, 10_000, 501);
  const samples = monitor.drain().samples;
  if (samples.length !== 2 || samples[0]?.operation !== "main_thread_stall" ||
    samples[0].milestones.boot !== 75 || samples[1]?.milestones.active !== 501 ||
    samples[1].durationMs !== 501 || samples.some((sample) => sample.outcome !== "completed")) {
    throw new Error("Stall durations must preserve the boot/active phase and end");
  }
  let admitted = false;
  let check: (() => void) | undefined;
  const requests: { url: string; keepalive: boolean | undefined }[] = [];
  const capture = startMainThreadStallCapture({
    platform: "web", engine: "blink", admitted: () => admitted,
    onRefused: () => { throw new Error("Fixture request was refused"); },
    transport: new OtlpTransport((url, init) => {
      requests.push({ url: String(url), keepalive: init?.keepalive });
      return Promise.resolve(new Response(null, { headers: { "content-type": "application/x-protobuf" } }));
    }),
    scheduleCheck(callback) { check = callback; return () => { check = undefined; }; },
  });
  try {
    capture.record(20_000, 501);
    check?.();
    await delay(50);
    if (requests.length !== 0) throw new Error("Stall capture ran without admission");
    admitted = true;
    capture.record(20_000, 501);
    setUiTelemetryBusy("scroll", true);
    check?.();
    await delay(50);
    if (requests.length !== 0) throw new Error("Stall capture competed with scrolling");
    setUiTelemetryBusy("scroll", false);
    await waitFor(() => { check?.(); return requests.length > 0; }, "idle stall histogram upload");
    if (requests[0]?.keepalive !== false || !requests[0].url.includes("/api/telemetry/v1/metrics?")) {
      throw new Error("Stall histogram must use the idle local OTLP route");
    }
    return "main_thread_stall captures measured boot/active durations and uploads only while admitted and idle";
  } finally {
    capture.stop();
    setUiTelemetryBusy("scroll", false);
  }
}

function PerformancePilotProbe(): React.JSX.Element {
  const { performanceMonitor } = useServices();
  return <span hidden data-performance-pilot={String(performanceMonitor.enabled)} />;
}

const HISTORY_TOOL_ROWS = 45;

function windowedTimeline(sessionId: string): Envelope[] {
  const tools: Envelope[] = Array.from({ length: HISTORY_TOOL_ROWS }, (_, index) => ({
    seq: index + 1,
    kind: "update",
    session_id: sessionId,
    update: {
      sessionUpdate: "tool_call",
      toolCallId: `viewport-tool-${index}`,
      kind: "execute",
      status: "completed",
      title: `Viewport tool ${index}`,
    },
  }));
  return [...tools, {
    seq: HISTORY_TOOL_ROWS + 1,
    kind: "update",
    session_id: sessionId,
    update: {
      sessionUpdate: "agent_message_chunk",
      content: { type: "text", text: "Second transcript marker" },
    },
  }];
}

function rowVisible(scroller: HTMLElement, key: string): boolean {
  const target = scroller.querySelector<HTMLElement>(`[data-key="${key}"]`);
  if (!target) return false;
  const bounds = scroller.getBoundingClientRect();
  const row = target.getBoundingClientRect();
  return row.top < bounds.bottom && row.bottom > bounds.top;
}

async function verifyUnderfilledHistory(session: SessionMeta, select: () => void): Promise<string> {
  const selector = `[data-desktop-transcript-scroller][data-transcript-session="${session.id}"]`;
  const style = document.createElement("style");
  // Make the complete loaded page shorter than this reader, so it needs to
  // expand the suffix and then page beyond the in-memory history.
  style.textContent = `${selector} { flex: 0 0 5120px !important; }`;
  document.head.append(style);
  try {
    select();
    await waitFor(() => {
      const scroller = document.querySelector(selector);
      return scroller && !scroller.querySelector("[data-transcript-recycled-spacer]") &&
        scroller.textContent?.includes("Older page loaded");
    }, "short rows release the spacer and fetch older history");
  } finally {
    style.remove();
  }
  return "An underfilled History window grows and requests its next page";
}

async function verifyWindowNavigation(sessionId: string, select: () => void): Promise<string[]> {
  select();
  const scroller = await waitFor(
    () => document.querySelector<HTMLElement>(`[data-transcript-session="${sessionId}"]`),
    "windowed session",
  );
  const recycled = () => scroller.querySelector("[data-transcript-recycled-spacer]");
  const nav = (action: string): void => {
    scroller.dispatchEvent(new CustomEvent("cowboy:desktop-transcript-nav", { detail: { action } }));
  };
  await waitFor(recycled, "recycled rows on a warm switch");
  nav("half-page-up");
  await waitFor(() => scroller.scrollTop < -20, "first keyboard navigation from the live window");
  nav("latest");
  await waitFor(() => recycled() && Math.abs(scroller.scrollTop) < 1, "follow after keyboard navigation");
  requestSessionReveal(sessionId, undefined, 6);
  await waitFor(() => rowVisible(scroller, "5"), "link to a recycled row");

  nav("latest");
  await waitFor(() => recycled() && Math.abs(scroller.scrollTop) < 1, "back at the live edge");
  nav("oldest");
  await waitFor(() => !recycled() && scroller.querySelector('[data-key="1"]') &&
    Math.abs(scroller.scrollHeight - scroller.clientHeight + scroller.scrollTop) <= 1,
  "oldest navigation uses the expanded extent");
  nav("latest");
  await waitFor(() => recycled() && Math.abs(scroller.scrollTop) < 1, "live edge before projection switch");
  setTranscriptProjection(sessionId, "explore");
  await waitFor(() => !scroller.isConnected, "Explore projection");
  setTranscriptProjection(sessionId, "history", "5");
  await waitFor(() => {
    const history = document.querySelector<HTMLElement>(
      `[data-desktop-transcript-scroller][data-transcript-session="${sessionId}"]`,
    );
    return history && rowVisible(history, "5");
  }, "History projection restores an older anchor");
  return [
    "First keyboard navigation scrolls out of the live window",
    "A linked row outside the live window is mounted and visible",
    "Oldest navigation lands at the expanded history start",
    "Returning to History restores a projection anchor outside the live window",
  ];
}

export async function runDesktopViewportBrowserConformance(
  keepFixture = false,
  mobile = false,
): Promise<string[]> {
  const originalFetch = globalThis.fetch;
  const originalSocket = globalThis.WebSocket;
  const originalFont = document.documentElement.style.fontSize;
  const session: SessionMeta = {
    id: "desktop-viewport",
    title: "cowboy improve gyjp",
    provider: "example",
    cwd: "/fixture",
    machine_id: "ovh",
    status: "busy",
    origin: "web",
    execution_binding: {
      schema: 1,
      runtime: { machine_id: "ovh", cwd: "/fixture" },
      environment: { protocol: 1, machine_id: "hawk" },
      workspace: { cwd: "/fixture" },
    },
  };
  const otherSession: SessionMeta = {
    ...session,
    id: "desktop-viewport-other",
    title: "Second viewport session",
    status: "running",
  };
  const windowedSession: SessionMeta = {
    ...otherSession,
    id: "desktop-viewport-windowed",
    title: "Windowed viewport history",
  };
  const shortSession: SessionMeta = {
    ...otherSession,
    id: "desktop-viewport-short",
    title: "Short viewport history",
  };
  const entry = managementEntryFixture("example");
  entry.publisher = entry.manifest.publisher;
  entry.manifest.authentication.required = false;
  entry.manifest.authentication.methods = [];
  const timeline = Array.from({ length: 80 }, (_, i): Extract<Envelope, { kind: "update" }> => ({
    seq: i + 1,
    kind: "update",
    session_id: session.id,
    update: {
      sessionUpdate: "agent_message_chunk",
      content: { type: "text", text: `Paragraph ${i}: gyjp 中文末行\n\n` },
    },
  }));
  const scrollbackTimeline: Envelope[] = timeline.map((event, index) => ({
    ...event,
    seq: event.seq + 100,
    session_id: otherSession.id,
    update: index === 0 ? {
      sessionUpdate: "agent_message_chunk",
      content: { type: "text", text: "Second transcript marker\n\n" },
    } : event.update,
  }));
  class FixtureSocket {
    static current: FixtureSocket;
    static OPEN = 1;
    static CONNECTING = 0;
    readyState = 1;
    protocol = fixtureSocketProtocol;
    onopen: (() => void) | null = null;
    onmessage: ((event: { data: string }) => void) | null = null;
    onclose = null;
    onerror = null;
    constructor() {
      FixtureSocket.current = this;
      setTimeout(() => {
        this.onopen?.();
        this.publish({ type: "sessions", sessions: [session, otherSession, windowedSession, shortSession] });
        this.publish({ type: "bootstrap_complete" });
      }, 20);
    }
    publish(message: unknown) {
      this.onmessage?.({ data: JSON.stringify(message) });
    }
    send() {}
    close() {
      this.readyState = 3;
    }
  }
  globalThis.WebSocket = FixtureSocket as unknown as typeof WebSocket;
  bindProductSyncPrincipal("viewport-fixture");
  openAtSession(session.id);
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input);
    if (!path.startsWith("/api/")) return originalFetch(input, init);
    if (path === "/api/auth/status") {
      return Response.json({
        setup_required: false,
        frontend_performance_scope: "desktop-blink",
        frontend_performance_capabilities: ["main_thread_stall_v1"],
        registration: { enabled: false, mode: "disabled", accepts_registration: false },
        providers: [],
        host_plugins: [],
        me: { account: "Viewport fixture", user_id: "viewport-fixture", role: "owner" },
      });
    }
    if (path === "/api/sync/dataset") {
      return Response.json(fixtureDataset("viewport-fixture"));
    }
    if (path === "/api/plugins") {
      return Response.json({
        providers: [entry],
        authentications: [],
        authentication_executors: [],
      });
    }
    if (path.startsWith(`/api/history/${shortSession.id}?`)) {
      return Response.json({
        reached_start: true,
        next_before_seq: null,
        events: [{
          seq: 1,
          kind: "update",
          session_id: shortSession.id,
          update: {
            sessionUpdate: "agent_message_chunk",
            content: { type: "text", text: "Older page loaded" },
          },
        }],
      });
    }
    if (path.endsWith("/bootstrap")) {
      const short = path.includes(shortSession.id);
      const other = path.includes(otherSession.id);
      const windowed = path.includes(windowedSession.id);
      const id = short ? shortSession.id : windowed ? windowedSession.id : other ? otherSession.id : session.id;
      return Response.json({
        messages: [{
          type: "snapshot",
          session_id: id,
          events: short
            ? windowedTimeline(id).map((envelope) => ({ ...envelope, seq: envelope.seq + 100 }))
            : windowed ? windowedTimeline(id) : other ? scrollbackTimeline : timeline,
          reached_start: !short && !other,
        }],
      });
    }
    if (path.startsWith(`/api/history/${otherSession.id}?`)) {
      await delay(120);
      return Response.json({
        events: [{
          seq: 90,
          kind: "update",
          session_id: otherSession.id,
          update: {
            sessionUpdate: "user_message_chunk",
            content: { type: "text", text: olderPrompt },
          },
        }],
        reached_start: true,
        next_before_seq: null,
      });
    }
    if (path === "/api/usage") {
      return Response.json({ providers: [], observed_at_ms: Date.now() });
    }
    return new Response("Isolated fixture", { status: 404 });
  }) as typeof fetch;
  resetProviderCatalog();
  await loadProviderCatalog();
  const container = document.createElement("div");
  container.style.cssText = "height:100vh;width:100vw;overflow:hidden";
  document.body.append(container);
  const root = createRoot(container);
  const results: string[] = [];
  const monitor = createPerformanceMonitor();
  try {
    flushSync(() =>
      root.render(
        <BrowserProductTheme>
          <CssBaseline />
          <SurfaceScope profile={mobile
            ? { kind: "mobile", input: "touch", touchCapable: true, finePointer: false, hover: false }
            : { kind: "desktop", input: "keyboard-pointer", touchCapable: false, finePointer: true, hover: true }}>
            <ProductAuthGate>
              <FrontendPerformancePilot surface={mobile ? "mobile" : "desktop"}>
                <PerformancePilotProbe />
              </FrontendPerformancePilot>
              <ServicesProvider services={{ performanceMonitor: monitor }}>
                <DesktopWorkspaceProvider>
                  <DesktopCommandProvider>
                    <App
                      themeMode={fixtureThemeMode()}
                      onSetThemeMode={() => {}}
                      surface={mobile ? "touch" : "desktop"}
                    />
                  </DesktopCommandProvider>
                </DesktopWorkspaceProvider>
              </ServicesProvider>
            </ProductAuthGate>
          </SurfaceScope>
        </BrowserProductTheme>,
      )
    );
    await waitFor(
      () => container.querySelector(`[data-transcript-session="${session.id}"] [data-key]`),
      "initial history",
    );
    requestPickSession(otherSession.id);
    await waitFor(
      () => container.querySelector(`[data-transcript-session="${otherSession.id}"] [data-key]`),
      "switched history",
    );
    const batch = monitor.drain();
    const sample = batch.samples[0];
    if (batch.samples.length !== 1 || !sample || sample.outcome !== "completed" ||
      sample.surface !== (mobile ? "mobile" : "desktop") ||
      sample.milestones.transcript_shell_committed === undefined ||
      sample.milestones.history_committed === undefined ||
      sample.milestones.first_screen_rows_committed === undefined) {
      throw new Error(`Unexpected session switch samples: ${JSON.stringify(batch)}`);
    }
    const probe = await waitFor(
      () => container.querySelector<HTMLElement>(`[data-performance-pilot="${!mobile}"]`),
      "verified desktop policy enables Desktop only",
    );
    if (!hasMainThreadStallCapability(frontendPerformancePilotUser())) {
      throw new Error("Live auth status did not advertise main_thread_stall_v1");
    }
    disableFrontendPerformancePilot();
    await waitFor(
      () => probe.isConnected && probe.dataset.performancePilot === "false",
      "disabling the pilot keeps its children mounted",
    );
    const monitoringResult = "Session selection records exactly one completed performance sample";
    const idleCaptureResult = await verifyIdlePerformanceCapture(mobile ? "mobile" : "desktop");
    const captureResult = mobile
      ? idleCaptureResult
      : `${idleCaptureResult}; ${await verifyMainThreadStallCapture()}`;
    if (!mobile) {
      await waitFor(() => [...container.querySelectorAll(
        `[data-transcript-session="${otherSession.id}"] [data-message-copy-role="assistant"]`,
      )].some((row) => row.querySelectorAll('[data-message-copy="rich"]').length === 2),
      "tall completed message has both Copy buttons");
      results.push("Initial layout supplies the top Copy button for a tall message");
    }
    const scrollbackResult = await verifyScrollbackPerformance(otherSession.id, monitor, mobile ? "mobile" : "desktop");
    if (mobile) return [monitoringResult, captureResult, scrollbackResult];
    results.push(monitoringResult, captureResult, scrollbackResult);
    for (
      let i = 0;
      i < 200 && !container.querySelector("[data-desktop-session-row]");
      i++
    ) await new Promise((r) => setTimeout(r, 25));
    const select = (title: string): void => {
      const row = [...container.querySelectorAll<HTMLElement>("[data-desktop-session-row]")]
        .find((element) => element.textContent?.includes(title));
      if (!row) throw new Error(`Missing session row: ${title}`);
      row.click();
    };
    select(session.title ?? "");
    const scroller = await waitFor(() => {
      const element = container.querySelector<HTMLElement>(
        `[data-desktop-transcript-scroller][data-transcript-session="${session.id}"]`,
      );
      return element?.querySelector("[data-key]") ? element : null;
    }, "Desktop transcript for the original session");
    let seq = timeline.length;
    for (const scale of [1, 1.25, 0.8]) {
      document.documentElement.style.fontSize = `${16 * scale}px`;
      await new Promise((r) => setTimeout(r, 100));
      FixtureSocket.current.publish({
        type: "event",
        envelope: {
          ...timeline[0],
          seq: ++seq,
          update: {
            sessionUpdate: "agent_message_chunk",
            content: {
              type: "text",
              text: `Latest ${scale}: gyjp 中文末行\n\n`,
            },
          },
        },
      });
      await new Promise((r) => setTimeout(r, 150));
      const bounds = scroller.getBoundingClientRect();
      const row = scroller.querySelector<HTMLElement>("[data-key]")!;
      if (!row?.textContent?.includes(`Latest ${scale}:`)) {
        throw new Error(`Live transcript did not advance at ${scale}`);
      }
      if (
        !row || row.getBoundingClientRect().bottom > bounds.bottom + 0.5 ||
        bounds.bottom > innerHeight + 0.5
      ) throw new Error(`Transcript bottom clipped at ${scale}`);
      results.push(
        `Latest transcript row stays inside the viewport at ${scale}`,
      );
      const title = container.querySelector<HTMLElement>(
        "[data-desktop-active-session]",
      )!;
      const glyph = title.querySelector("svg")!.getBoundingClientRect();
      const box = title.getBoundingClientRect();
      if (glyph.top < box.top - 0.5 || glyph.bottom > box.bottom + 0.5) {
        throw new Error(`Title glyph clipped at ${scale}`);
      }
      results.push(`Active session glyph fits at ${scale}`);
      const sidebar = [...container.querySelectorAll<HTMLElement>("[data-desktop-session-row]")]
        .find((row) => row.textContent?.includes(session.title ?? ""))!;
      const badge = sidebar.querySelector<HTMLElement>(".MuiChip-root")!;
      const label = badge.querySelector(".MuiChip-label")!;
      const range = document.createRange();
      range.selectNodeContents(label);
      const text = range.getBoundingClientRect();
      const badgeBounds = badge.getBoundingClientRect();
      if (
        text.top < badgeBounds.top - 0.5 ||
        text.bottom > badgeBounds.bottom + 0.5
      ) {
        throw new Error(`Machine badge text clipped at ${scale}`);
      }
      results.push(`Machine badge text fits at ${scale}`);
    }
    results.push(await verifyStreamingLinkLayout(scroller, (text) => {
      FixtureSocket.current.publish({
        type: "event",
        envelope: {
          ...timeline[0],
          seq: ++seq,
          update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text } },
        },
      });
    }));
    results.push(...await verifyDetachedScroll(
      scroller,
      session.id,
      () => select(windowedSession.title ?? ""),
      () => select(session.title ?? ""),
      windowedSession.id,
    ));
    results.push(await verifyDetachedBoundaryRestore(
      session.id,
      () => select(windowedSession.title ?? ""),
      () => select(session.title ?? ""),
    ));
    results.push(...await verifyWindowNavigation(windowedSession.id, () => select(windowedSession.title ?? "")));
    results.push(await verifyUnderfilledHistory(shortSession, () => select(shortSession.title ?? "")));
    return results;
  } finally {
    if (!keepFixture) {
      flushSync(() => root.unmount());
      container.remove();
      document.documentElement.style.fontSize = originalFont;
    }
    globalThis.fetch = originalFetch;
    globalThis.WebSocket = originalSocket;
  }
}

export function runMobileSessionSwitchBrowserConformance(): Promise<string[]> {
  return runDesktopViewportBrowserConformance(false, true);
}

export { runStreamedMessageBrowserConformance } from "./transcript/streamedMessageBrowserConformance";
export { runContinuityFollowupsBrowserConformance } from "./continuityFollowupsBrowserConformance";
export { runTranscriptRestoreDeadlineBrowserConformance, runTranscriptLongTouchBrowserConformance, runTranscriptExpansionHandoffBrowserConformance } from "./transcript/transcriptAnomalyBrowserConformance";
export { runMobileSuccessorSwitchBrowserConformance, runSuccessorSwitchBrowserConformance } from "./successorSwitchBrowserConformance";
export { mountReaderDockFixture, runReaderDockBrowserConformance } from "./desktop/reader/readerDockBrowserConformance";
