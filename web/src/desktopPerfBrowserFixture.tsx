import { checkBackgroundStatus } from "./desktop/statusRenderGuard";
import { authStatusFromJson } from "./auth/authTypes";
/** Desktop performance fixture: the real Desktop App, store and Transcript
 * under a production-sized workload (hundreds of sessions, several busy,
 * long tool-heavy transcripts, a live token stream and status churn).
 * No account, server or agent: fetch and the WebSocket are in-page fakes.
 *
 * `tools/desktop-perf-profile.ts` drives it over CDP and records CPU profiles
 * and frame/long-task measurements per scenario. An optional `/perf-data.json`
 * (`{ bootstraps: { [sessionId]: messages } }`) replaces the synthetic
 * transcripts with exported ones for local investigation only.
 */
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { CssBaseline } from "@mui/material";
import { App } from "./App";
import { ProductAuthGate } from "./auth/ProductAuthGate";
import { FrontendPerformancePilot } from "./FrontendPerformancePilot";
import { rememberLiveFrontendPerformancePolicy } from "./frontendPerformancePolicy";
import { BrowserProductTheme } from "./browserProductTheme";
import { SurfaceScope, type SurfaceProfile } from "./surface/SurfaceProfile";
import { DesktopWorkspaceProvider } from "./desktop/DesktopWorkspaceController";
import { DesktopCommandProvider } from "./desktop/commands/DesktopCommandProvider";
import { managementEntryFixture } from "./providerManagement.fixture";
import {
  loadProviderCatalog,
  resetProviderCatalog,
} from "./providerCatalogRegistry";
import type { Envelope, SessionMeta, Status } from "./protocol";
import { createPerformanceMonitor } from "./services/performanceMonitor";
import { ServicesProvider } from "./services/context";
import { saveTranscriptViewport } from "./transcriptViewportStore";
import { newFromFetch, newFromMachine, openNewFrom } from "./desktopPerfNewFrom";

const params = new URLSearchParams(location.search);
const JANK = params.get("jank") === "1";
const SESSIONS = params.get("sessions") === "1000" ? 1000 : params.get("sessions") === "500" ? 500 : 250;
const BUSY = JANK ? 32 : 8;
// Headless Chrome may report no fine pointer, which selects the touch editor.
const desktopProfile: SurfaceProfile = {
  kind: "desktop",
  input: "keyboard-pointer",
  touchCapable: false,
  finePointer: true,
  hover: true,
};

const delay = (ms: number) =>
  new Promise<void>((resolve) => setTimeout(resolve, ms));
async function until(
  predicate: () => boolean,
  label: string,
  ms = 10_000,
): Promise<void> {
  const began = performance.now();
  while (!predicate()) {
    if (performance.now() - began > ms) throw new Error(`Timed out: ${label}`);
    await delay(10);
  }
}

const CODE = Array.from(
  { length: 40 },
  (_, i) =>
    `    let value_${i} = compute(${i}, &state).await?; // keep the borrow short`,
).join("\n");
const PROSE =
  "The transcript keeps every tool call, diff and message so a reviewer can follow the " +
  "agent's reasoning. **Bold**, `inline code`, [a link](https://example.invalid) and a list:\n\n" +
  "- first item\n- second item with `code`\n- third item\n\n";

/** A tool-heavy turn shaped like an exported production transcript. */
function syntheticTimeline(
  sessionId: string,
  events: number,
  start = 1,
): Envelope[] {
  const out: Envelope[] = [];
  let seq = start;
  for (let i = 0; out.length < events; i++) {
    out.push({
      seq: seq++,
      kind: "update",
      session_id: sessionId,
      update: {
        sessionUpdate: "agent_thought_chunk",
        content: { type: "text", text: `Thinking about step ${i}. ${PROSE}` },
      },
    } as unknown as Envelope);
    out.push({
      seq: seq++,
      kind: "update",
      session_id: sessionId,
      update: {
        sessionUpdate: "tool_call",
        toolCallId: `${sessionId}-tool-${i}`,
        title: i % 3 === 0 ? "Editing files" : "Run command",
        kind: i % 3 === 0 ? "edit" : "execute",
        status: "completed",
        content: i % 3 === 0
          ? [{
            type: "diff",
            path: `/fixture/src/module_${i}.rs`,
            oldText: CODE,
            newText: CODE.replaceAll("short", "tight"),
          }]
          : [{
            type: "content",
            content: {
              type: "text",
              text: `$ cargo test -p fixture_${i}\n${CODE}\n`,
            },
          }],
      },
    } as unknown as Envelope);
    if (i % 4 === 3) {
      out.push({
        seq: seq++,
        kind: "update",
        session_id: sessionId,
        update: {
          sessionUpdate: "agent_message_chunk",
          content: {
            type: "text",
            text: `## Result ${i}\n\n${PROSE}\`\`\`rust\n${CODE}\n\`\`\`\n`,
          },
        },
      } as unknown as Envelope);
    }
  }
  return out;
}

interface PerfApi {
  ready: Promise<void>;
  sessions: SessionMeta[];
  /** Live token stream into the opened session plus status churn elsewhere. */
  stream(
    ms: number,
    opts?: { chunkMs?: number; churnMs?: number; scope?: "active" | "background" | "mixed" },
  ): Promise<void>;
  /** Only `sessions` broadcasts: busy rows change activity every `everyMs`. */
  churn(ms: number, everyMs: number): Promise<number>;
  /** Activate `count` different session rows one after another. */
  switchSessions(count: number): Promise<number[]>;
  setPilot(enabled: boolean): void;
  checkCapture(): void;
  uploads(): number;
  observeUploadInstruments(): void;
  uploadInstruments(): string[];
  /** Open Replace or fork (the Sessions `f` action) `count` times. */
  openNewFrom(count: number): Promise<{ openMs: number; menuMs: number }[]>;
  measure<T>(
    run: () => Promise<T>,
  ): Promise<
    {
      result: T;
      frames: number;
      longTasks: number;
      longTaskMs: number;
      maxFrameMs: number;
      p95FrameMs: number;
      missedVsyncs: number;
      durationMs: number;
    }
  >;
}

function perfProviderEntry() {
  const entry = managementEntryFixture("example");
  entry.publisher = entry.manifest.publisher;
  entry.manifest.authentication.required = false;
  entry.manifest.authentication.methods = [];
  return entry;
}

/** Idle sessions on Hawk: a busy one waits for its turn before a fork. */
function idleHawkSessions(sessions: readonly SessionMeta[], count: number): string[] {
  return Array.from({ length: count }, (_, i) => sessions[BUSY + 20 + 2 * i]!.id);
}

function sessionRows(container: HTMLElement): HTMLElement[] {
  return [...container.querySelectorAll<HTMLElement>("[data-desktop-session-row]")];
}

function hasTranscript(container: HTMLElement, sessionId: string): boolean {
  return container.querySelector(
    `[data-desktop-transcript-scroller][data-transcript-session="${CSS.escape(sessionId)}"] [data-key]`,
  ) !== null;
}

async function switchSessions(container: HTMLElement, count: number): Promise<number[]> {
  const timings: number[] = [];
  const targets = sessionRows(container)
    .filter((row) => row.getAttribute("data-desktop-current") !== "true")
    .slice(0, count)
    .map((row) => row.getAttribute("data-desktop-item")!);
  if (targets.length !== count) throw new Error("not enough sessions to switch");
  for (const id of targets) {
    const target = sessionRows(container).find((row) => row.getAttribute("data-desktop-item") === id);
    if (!target) throw new Error(`missing session row: ${id}`);
    const began = performance.now();
    target.click();
    await until(() => hasTranscript(container, id), `transcript for ${id}`);
    await new Promise((resolve) =>
      requestAnimationFrame(() => setTimeout(resolve, 0))
    );
    timings.push(performance.now() - began);
    await delay(200);
  }
  return timings;
}

function fixtureCapturePolicy() {
  let pilot = false;
  let pilotUploads = 0;
  let inspectUploads = false;
  const instruments = new Set<string>();
  let checkCapture: (() => void) | undefined;
  const scheduleCheck = (check: () => void): (() => void) => {
    checkCapture = check;
    return () => { if (checkCapture === check) checkCapture = undefined; };
  };
  const fixtureStatus = () => ({
    setup_required: false,
    registration: { enabled: false, mode: "disabled", accepts_registration: false } as const,
    providers: [],
    host_plugins: [],
    me: { account: "Performance fixture", user_id: "perf-fixture", role: "owner" as const },
    frontend_performance_capabilities: ["ui_response_v1", "performance_aggregation_v1"],
    frontend_performance_scope: pilot ? "desktop-blink" as const : "off" as const,
  });
  return {
    fixtureStatus,
    scheduleCheck,
    uploads: () => pilotUploads,
    upload(body?: BodyInit | null) {
      pilotUploads++;
      if (!inspectUploads || !(body instanceof Uint8Array)) return;
      const wire = new TextDecoder().decode(body);
      const metric = /cowboy\.client\.performance\.[a-z_]+\.duration/.exec(wire);
      if (metric) instruments.add(metric[0]);
    },
    observeUploadInstruments() { inspectUploads = true; },
    uploadInstruments: () => [...instruments].sort(),
    checkCapture: () => checkCapture?.(),
    setPilot(enabled: boolean) {
      pilot = enabled;
      flushSync(() => { rememberLiveFrontendPerformancePolicy(authStatusFromJson(fixtureStatus())); });
    },
  };
}

async function loadFixtureBootstraps(): Promise<Record<string, unknown[]>> {
  let realBootstraps: Record<string, unknown[]> = {};
  try {
    const response = await fetch("/perf-data.json");
    if (response.ok) {
      realBootstraps =
        ((await response.json()) as { bootstraps: Record<string, unknown[]> })
          .bootstraps;
    }
  } catch {
    // Synthetic data only.
  }
  return realBootstraps;
}

async function activateFixtureRow(container: HTMLElement, target: HTMLElement) {
  target.click();
  await until(() => hasTranscript(container, target.dataset.desktopItem!), "switch transcript");
  await delay(200);
}

async function warmSwitches(container: HTMLElement) {
  for (const target of sessionRows(container).slice(0, 4)) {
    await activateFixtureRow(container, target);
  }
}

async function switchCohorts(
  container: HTMLElement,
  monitor: ReturnType<typeof createPerformanceMonitor>,
  trial: number,
) {
  const rows = sessionRows(container);
  const warm = rows.slice(0, 4);
  const network = rows.slice(20 + trial * 4, 24 + trial * 4);
  monitor.drain();
  for (const target of [...warm, ...network]) {
    await activateFixtureRow(container, target);
  }
  return monitor.drain().samples
    .filter((sample) => sample.operation === "session.switch" && sample.outcome === "completed")
    .map((sample) => ({
      source: sample.source,
      shell: sample.milestones.transcript_shell_committed,
      first_screen: sample.milestones.first_screen_rows_committed === undefined
        ? undefined
        : Math.max(0, sample.milestones.first_screen_rows_committed - (sample.source === "network" ? 30 : 0)),
    }));
}

async function restoreDeadlock(container: HTMLElement, trial: number) {
  const target = sessionRows(container).at(-1 - trial)!;
  const sessionId = target.dataset.desktopItem!;
  saveTranscriptViewport({
    sessionId, mode: "history", pageId: null,
    anchorKey: "missing-fixture-anchor", anchorOffset: 0,
    scrollOffset: -100000, following: false,
  });
  const began = performance.now();
  target.click();
  await until(() => hasTranscript(container, sessionId), "restored transcript");
  await until(() => !container.querySelector('[aria-label="Restoring conversation position"]'), "restore mask", 3000);
  const maskClearMs = performance.now() - began;
  const scroller = container.querySelector<HTMLElement>("[data-desktop-transcript-scroller]");
  if (!scroller) throw new Error("missing restored scroller");
  const clamped = -Math.max(0, scroller.scrollHeight - scroller.clientHeight);
  return { maskClearMs, driftPx: Math.abs(scroller.scrollTop - Math.max(clamped, -100000)) };
}

function fixtureFolders(sessions: SessionMeta[]) {
  const folders = ["one", "two", "three"].map((id, position) => ({
    id, name: id, position, parent: null, project: null,
  }));
  const placement = Object.fromEntries(sessions.slice(0, 280).map(
    (session, i) => [session.id, folders[i < 120 ? 0 : i < 200 ? 1 : 2]!.id],
  ));
  return { folders, placement };
}

function fixtureSessions(realIds: string[]): SessionMeta[] {
  const now = Date.now();
  return Array.from({ length: SESSIONS }, (_, i) => {
    const id = realIds[i] ?? `perf-${String(i).padStart(3, "0")}`;
    const status: Status = i < BUSY
      ? "busy"
      : i < BUSY + 15
      ? "running"
      : "exited";
    return {
      id,
      title: `Perf session ${i} ${i < BUSY ? "busy" : ""}`.trim(),
      provider: "example",
      cwd: `/fixture/project-${i % 12}`,
      machine_id: i % 2 ? "ovh" : "hawk",
      status,
      origin: "web",
      workspace_id: `project-${i % 12}`,
      workspace_name: `project-${i % 12}`,
      created_at_ms: now - (SESSIONS - i) * 60_000,
      updated_at_ms: now - (SESSIONS - i) * 1000,
      context_used: 40_000 + i,
      context_size: 200_000,
    } as SessionMeta;
  });
}

function fixtureTraffic(
  sessions: SessionMeta[],
  getOpened: () => string,
  publish: (message: unknown) => void,
): Pick<PerfApi, "stream" | "churn"> {
  let liveSeq = 10_000_000;
  const stream: PerfApi["stream"] = async (ms, opts = {}) => {
    const chunkMs = opts.chunkMs ?? 30;
    const churnMs = opts.churnMs ?? 1000;
    const opened = getOpened();
    const words = PROSE.split(/(?<= )/);
    const end = performance.now() + ms;
    let nextChurn = performance.now() + churnMs;
    let word = 0;
    let broadcasts = 0;
    const background = sessions.filter((s) => s.id !== opened).slice(0, BUSY - 1);
    const targets = opts.scope === "active" ? [opened] : opts.scope === "background"
      ? background.map((s) => s.id) : [opened, ...background.map((s) => s.id)];
    while (performance.now() < end) {
      for (const [i, sessionId] of targets.entries()) {
        if (JANK && sessionId !== opened && i % 4 !== word % 4) continue;
        publish({
          type: "event",
          envelope: {
            seq: ++liveSeq,
            kind: "update",
            session_id: sessionId,
            update: {
              sessionUpdate: "agent_message_chunk",
              content: { type: "text", text: words[word % words.length] },
            },
          },
        });
      }
      word++;
      if (word % 40 === 0 && opts.scope !== "background") {
        publish({
          type: "event",
          envelope: {
            seq: ++liveSeq,
            kind: "update",
            session_id: opened,
            update: {
              sessionUpdate: "tool_call",
              toolCallId: `live-${liveSeq}`,
              title: "Run command",
              kind: "execute",
              status: "completed",
              content: [{
                type: "content",
                content: { type: "text", text: CODE },
              }],
            },
          },
        });
      }
      if ((!opts.scope || opts.scope === "mixed") && performance.now() >= nextChurn) {
        nextChurn += churnMs;
        broadcasts++;
        const stamp = Date.now();
        publish({
          type: "sessions",
          sessions: sessions.map((s, i) =>
            i < BUSY
              ? {
                ...s,
                updated_at_ms: stamp,
                context_used: (s.context_used ?? 0) + word,
                status: JANK && i > 0 && i % 7 === 0 && broadcasts % 2 === 0 ? "running" : s.status,
              }
              : s
          ),
        });
      }
      await delay(chunkMs);
    }
  };

  const churn: PerfApi["churn"] = async (ms, everyMs) => {
    const end = performance.now() + ms;
    let broadcasts = 0;
    while (performance.now() < end) {
      const stamp = Date.now();
      publish({
        type: "sessions",
        sessions: sessions.map((s, i) =>
          i < BUSY
            ? {
              ...s,
              updated_at_ms: stamp,
              context_used: (s.context_used ?? 0) + broadcasts,
              status: JANK && i > 0 && i % 7 === 0 && broadcasts % 2 === 0 ? "running" : s.status,
            }
            : s
        ),
      });
      broadcasts++;
      await delay(everyMs);
    }
    return broadcasts;
  };

  return { stream, churn };
}

export async function runDesktopPerfFixture(): Promise<string[]> {
  const realBootstraps = await loadFixtureBootstraps();
  const realIds = Object.keys(realBootstraps);
  const sessions = fixtureSessions(realIds);
  const timelines = new Map<string, Envelope[]>();
  const timelineOf = (id: string): Envelope[] => {
    let timeline = timelines.get(id);
    if (!timeline) {
      timeline = syntheticTimeline(id, JANK ? 600 : 160);
      timelines.set(id, timeline);
    }
    return timeline;
  };

  const entry = perfProviderEntry();
  const monitor = createPerformanceMonitor();
  const folderState = fixtureFolders(sessions);

  let streamingSession = sessions[0]!.id;
  let traffic: Record<string, { count: number; handlerMs: number }> = {};
  class FixtureSocket {
    static current: FixtureSocket;
    static OPEN = 1;
    static CONNECTING = 0;
    static CLOSED = 3;
    readyState = 1;
    protocol = "cowboy-sync-v1";
    bufferedAmount = 0;
    onopen: (() => void) | null = null;
    onmessage: ((event: { data: string }) => void) | null = null;
    onclose = null;
    onerror = null;
    constructor() {
      FixtureSocket.current = this;
      setTimeout(() => {
        this.onopen?.();
        this.publish({ type: "sessions", sessions });
        this.publish({ type: "machines", machines: [newFromMachine(entry, BUSY)] });
        if (SESSIONS >= 500) this.publish({ type: "sync_patch", state: "folders", version: 1, confirmed: [], resync: true, value: folderState });
        this.publish({ type: "bootstrap_complete" });
      }, 20);
    }
    publish(message: unknown) {
      const began = JANK ? performance.now() : 0;
      this.onmessage?.({ data: JSON.stringify(message) });
      if (!JANK) return;
      const msg = message as { type: string; envelope?: Envelope };
      const name = msg.type === "event"
        ? (msg.envelope?.session_id === streamingSession ? "active" : "background")
        : msg.type;
      const row = traffic[name] ??= { count: 0, handlerMs: 0 };
      row.count++;
      row.handlerMs += performance.now() - began;
    }
    send() {}
    close() {
      this.readyState = 3;
    }
  }
  globalThis.WebSocket = FixtureSocket as unknown as typeof WebSocket;
  localStorage.setItem("cowboy:active", sessions[0]!.id);
  const originalFetch = globalThis.fetch;
  const fetchCounts = new Map<string, number>();
  const capture = fixtureCapturePolicy();
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input instanceof Request ? input.url : input);
    const url = new URL(path, location.href);
    if (!url.pathname.startsWith("/api/")) return originalFetch(input, init);
    fetchCounts.set(url.pathname, (fetchCounts.get(url.pathname) ?? 0) + 1);
    if (url.pathname === "/api/auth/status") {
      return Response.json(capture.fixtureStatus());
    }
    if (url.pathname === "/api/telemetry/v1/metrics" && init?.priority === "low") {
      capture.upload(init.body);
      return originalFetch(input, init);
    }
    if (url.pathname === "/api/sync/dataset") {
      return Response.json({
        schema: "dravengarden.cowboy.product-sync-dataset/v1",
        dataset_id: `dataset-${"a".repeat(64)}`,
        user_id: "perf-fixture",
        database_version: 2,
        outbox_contract: "atomic-delta-v1",
      });
    }
    if (url.pathname === "/api/plugins") {
      return Response.json({
        providers: [entry],
        authentications: [],
        authentication_executors: [],
      });
    }
    const bootstrap = /^\/api\/sessions\/([^/]+)\/bootstrap$/.exec(
      url.pathname,
    );
    if (bootstrap) {
      const id = decodeURIComponent(bootstrap[1]!);
      await delay(30);
      const real = realBootstraps[id];
      if (real) return Response.json({ messages: real });
      return Response.json({
        messages: [{
          type: "snapshot",
          session_id: id,
          events: timelineOf(id),
          reached_start: true,
        }],
      });
    }
    if (url.pathname === "/api/usage") {
      return Response.json({ providers: [], observed_at_ms: Date.now() });
    }
    return (await newFromFetch(url.pathname)) ?? new Response("Isolated fixture", { status: 404 });
  }) as typeof fetch;
  resetProviderCatalog();
  await loadProviderCatalog();

  document.documentElement.style.setProperty("--cowboy-desktop-size-unit", "1rem");
  const container = document.createElement("div");
  container.style.cssText = "height:100vh;width:100vw;overflow:hidden";
  document.body.append(container);
  const root = createRoot(container);
  flushSync(() =>
    root.render(
      <BrowserProductTheme>
        <CssBaseline />
        <SurfaceScope profile={desktopProfile}>
          <ProductAuthGate>
            <FrontendPerformancePilot surface="desktop" scheduleCheck={capture.scheduleCheck}>
              <ServicesProvider services={SESSIONS >= 500 ? { performanceMonitor: monitor } : {}}>
              <DesktopWorkspaceProvider>
              <DesktopCommandProvider>
                <App
                  themeMode={localStorage.getItem("cowboy-theme-mode") === "dark"
                    ? "dark"
                    : "light"}
                  onSetThemeMode={() => {}}
                  surface="desktop"
                />
              </DesktopCommandProvider>
              </DesktopWorkspaceProvider>
              </ServicesProvider>
            </FrontendPerformancePilot>
          </ProductAuthGate>
        </SurfaceScope>
      </BrowserProductTheme>,
    )
  );
  const ready = (async () => {
    await until(() => sessionRows(container).length > 0, "session rows");
    const first = (JANK ? sessionRows(container).find((row) => row.dataset.desktopItem === sessions[0]!.id) : sessionRows(container)[0])!;
    first.click();
    await until(() => hasTranscript(container, first.getAttribute("data-desktop-item")!), "transcript rows");
  })();
  await ready;

  let longTasks: PerformanceEntry[] = [];
  new PerformanceObserver((list) => {
    longTasks = longTasks.concat(list.getEntries());
  }).observe({ type: "longtask" });

  const measure: PerfApi["measure"] = async (run) => {
    longTasks = [];
    traffic = {};
    const frames: number[] = [];
    let last = performance.now();
    let running = true;
    const tick = (time: number) => {
      frames.push(time - last);
      last = time;
      if (running) requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
    const began = performance.now();
    const result = await run();
    const durationMs = performance.now() - began;
    running = false;
    await delay(50);
    const sorted = [...frames].sort((a, b) => a - b);
    return {
      result,
      frames: frames.length,
      durationMs,
      traffic,
      mountedElements: document.getElementsByTagName("*").length,
      longTaskEntries: longTasks.map((task) => ({ start: task.startTime, duration: task.duration })),
      longTasks: longTasks.length,
      longTaskMs: longTasks.reduce((sum, task) => sum + task.duration, 0),
      maxFrameMs: sorted.at(-1) ?? 0,
      p95FrameMs: sorted[Math.floor(sorted.length * 0.95)] ?? 0,
      missedVsyncs: frames.reduce((sum, gap) => sum + Math.max(0, Math.round(gap / 16.67) - 1), 0),
    };
  };

  const { stream, churn } = fixtureTraffic(
    sessions,
    () => {
      streamingSession = container.querySelector<HTMLElement>("[data-desktop-transcript-scroller][data-transcript-session]")
        ?.dataset.transcriptSession ?? sessions[0]!.id;
      return streamingSession;
    },
    (message) => FixtureSocket.current.publish(message),
  );

  const api: PerfApi = {
    ready,
    sessions,
    stream,
    churn,
    switchSessions: (count) => switchSessions(container, count),
    setPilot: capture.setPilot,
    checkCapture: capture.checkCapture,
    uploads: capture.uploads,
    observeUploadInstruments: capture.observeUploadInstruments,
    uploadInstruments: capture.uploadInstruments,
    openNewFrom: (count) => openNewFrom(idleHawkSessions(sessions, count), sessions, until),
    measure,
  };
  Object.assign(globalThis, {
    cowboyPerf: {
      ...api,
      checkBackgroundStatus: () =>
        checkBackgroundStatus(sessions, (message) => FixtureSocket.current.publish(message)),
      warmSwitches: () => warmSwitches(container),
      switchCohorts: (trial: number) => switchCohorts(container, monitor, trial),
      restoreDeadlock: (trial: number) => restoreDeadlock(container, trial),
    },
    cowboyPerfFetches: fetchCounts,
  });
  return ["Desktop perf fixture mounted"];
}
