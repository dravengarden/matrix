/** Replace and Fork sends switch the reader to a successor session. Samples
 * every painted frame of the real App against a delayed Controller, because
 * the defect this guards (a blank or shifted frame) is invisible to a check
 * that only inspects the settled page. */
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { CssBaseline } from "@mui/material";
import { App } from "./App";
import { ProductAuthGate } from "./auth/ProductAuthGate";
import { BrowserProductTheme } from "./browserProductTheme";
import { DesktopWorkspaceProvider } from "./desktop/DesktopWorkspaceController";
import {
  fixtureDataset,
  fixtureSocketProtocol,
  fixtureThemeMode,
  openAtSession,
} from "./desktopViewportBrowserConformance";
import { DesktopCommandProvider } from "./desktop/commands/DesktopCommandProvider";
import { bindProductSyncPrincipal } from "./productSyncIdentity";
import { managementEntryFixture } from "./providerManagement.fixture";
import { loadProviderCatalog, resetProviderCatalog } from "./providerCatalogRegistry";
import type { Envelope, SessionMeta } from "./protocol";
import { loadSessionContext } from "./sessionContext";
import { requestPickSession } from "./sessionPickRequest";
import { submitPrompt } from "./store";
import { SurfaceScope } from "./surface/SurfaceProfile";

const delay = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
const PROMPT = "Continue this work with the other agent";
const MARKER = "Closing answer of the source conversation";

async function waitFor<T>(read: () => T | null | false | undefined, label: string): Promise<T> {
  for (let i = 0; i < 200; i++) {
    const value = read();
    if (value) return value;
    await delay(25);
  }
  throw new Error(`Timed out: ${label}`);
}

type Update = Extract<Envelope, { kind: "update" }>["update"];

function sourceTimeline(sessionId: string): Envelope[] {
  const updates: Update[] = [];
  for (let turn = 0; turn < 8; turn++) {
    updates.push({
      sessionUpdate: "user_message_chunk",
      content: { type: "text", text: `Source question ${turn}` },
    });
    for (let tool = 0; tool < 3; tool++) {
      updates.push({
        sessionUpdate: "tool_call",
        toolCallId: `source-tool-${turn}-${tool}`,
        kind: "execute",
        status: "completed",
        title: `Source tool ${turn}.${tool}`,
      });
    }
    updates.push({
      sessionUpdate: "agent_message_chunk",
      messageId: `answer-${turn}`,
      content: {
        type: "text",
        text: turn === 7 ? MARKER : `Source answer ${turn}\n\nSecond paragraph of answer ${turn}.`,
      },
    });
  }
  return updates.map((update, index) => ({
    seq: index + 1,
    kind: "update",
    session_id: sessionId,
    update,
  }));
}

interface Frame {
  at: number;
  session: string | null;
  markerTop: number | null;
  questionTop: number | null;
  markerOpacity: number;
  bubbles: number;
  priorAnswers: number;
  skeleton: boolean;
  strip: boolean;
  composer: boolean;
  /** Where the keyboard is: the Prompt, or what took it. */
  focus: string;
  /** Rows below the inherited history, newest first. */
  tail: string[];
}

/** Product opacity as painted, including every ancestor. */
function paintedOpacity(element: Element | null): number {
  let opacity = 1;
  for (let node = element; node; node = node.parentElement) {
    opacity *= Number(getComputedStyle(node).opacity);
  }
  return opacity;
}

function deepestWith(scroller: Element, text: string): HTMLElement[] {
  const found: HTMLElement[] = [];
  const walker = document.createTreeWalker(scroller, NodeFilter.SHOW_TEXT);
  while (walker.nextNode()) {
    if (walker.currentNode.textContent?.includes(text) && walker.currentNode.parentElement) {
      found.push(walker.currentNode.parentElement);
    }
  }
  return found;
}

function readFrame(container: HTMLElement, started: number): Frame {
  const scroller = container.querySelector<HTMLElement>("[data-transcript-session]");
  const marker = scroller ? (deepestWith(scroller, MARKER)[0] ?? null) : null;
  const question = scroller ? (deepestWith(scroller, "Source question 7")[0] ?? null) : null;
  return {
    at: Math.round(performance.now() - started),
    session: scroller?.dataset["transcriptSession"] ?? null,
    markerTop: marker ? Math.round(marker.getBoundingClientRect().top * 2) / 2 : null,
    questionTop: question ? Math.round(question.getBoundingClientRect().top * 2) / 2 : null,
    markerOpacity: paintedOpacity(marker),
    bubbles: scroller ? deepestWith(scroller, PROMPT).length : 0,
    priorAnswers: scroller ? deepestWith(scroller, "Source answer 4").length : 0,
    skeleton: Boolean(
      container.querySelector(
        "[data-ancestor-loading-skeleton], [data-transcript-skeleton], [data-skeleton-turn]",
      ),
    ),
    strip: Boolean(container.querySelector("[data-handoff-status-strip]")),
    composer:
      !container.querySelector("[data-session-handed-off]") &&
      Boolean(
        container.querySelector(
          "[data-desktop-region='prompt.composer'] [contenteditable='true'], [data-mobile-primary-composer]",
        ),
      ),
    focus: document.activeElement?.closest("[data-desktop-region='prompt.composer']")
      ? "prompt"
      : (document.activeElement?.outerHTML.slice(0, 160) ?? "none"),
    tail: [...(scroller?.children ?? [])]
      .filter((row) => !row.querySelector(`[data-key], [data-ancestor-item]`))
      .map(
        (row) =>
          `${Math.round(row.getBoundingClientRect().height)}:${row.textContent?.slice(0, 40) ?? ""}`,
      )
      .concat(
        `h${scroller?.clientHeight ?? 0}/p${scroller ? getComputedStyle(scroller).paddingBottom : ""}`,
      ),
  };
}

type Presentation = Frame & { heldMs: number };

/** Consecutive equal presentations collapse to one row with its hold time. */
function presentations(frames: readonly Frame[]): Presentation[] {
  const rows: Presentation[] = [];
  for (const frame of frames) {
    const last = rows.at(-1);
    const { at: _at, ...shape } = frame;
    if (last) {
      const { at, heldMs: _heldMs, ...previous } = last;
      if (JSON.stringify(previous) === JSON.stringify(shape)) {
        last.heldMs = frame.at - at;
        continue;
      }
    }
    rows.push({ ...frame, heldMs: 0 });
  }
  return rows;
}

interface Scenario {
  name: string;
  /** The trash broadcast overtakes the send receipt. */
  trashFirst?: boolean;
  successorStatus: "starting" | "busy";
  /** A fork from the settings after this many source events, with no message. */
  forkAfter?: number;
}

const SCENARIOS: readonly Scenario[] = [
  { name: "receipt-first", successorStatus: "busy" },
  { name: "trash-first", successorStatus: "busy", trashFirst: true },
  { name: "still-starting", successorStatus: "starting" },
  { name: "earlier-turn-fork", successorStatus: "busy", forkAfter: 25 },
];

const sourceId = (scenario: Scenario): string => `source-${scenario.name}`;
const successorId = (scenario: Scenario): string => `successor-${scenario.name}`;

function sourceSession(scenario: Scenario): SessionMeta {
  return {
    id: sourceId(scenario),
    title: `Source ${scenario.name}`,
    provider: "example",
    cwd: "/fixture",
    machine_id: "hawk",
    workspace_id: "project",
    workspace_name: "Matrix",
    status: "running",
    origin: "web",
  } as SessionMeta;
}

function successorSession(scenario: Scenario, status: SessionMeta["status"]): SessionMeta {
  return {
    ...sourceSession(scenario),
    id: successorId(scenario),
    title: `Successor ${scenario.name}`,
    status,
    ...(scenario.forkAfter === undefined
      ? { continued_from: sourceId(scenario) }
      : { forked_from: sourceId(scenario) }),
  };
}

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
      this.publish({ type: "sessions", sessions: SCENARIOS.map(sourceSession) });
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

const sent = new Map<string, { cmid: string; text: string }>();
const publish = (message: unknown): void => FixtureSocket.current.publish(message);

async function acceptSend(scenario: Scenario, init: RequestInit | undefined): Promise<Response> {
  const body = JSON.parse(String(init?.body)) as { operation: string; text: string };
  sent.set(successorId(scenario), { cmid: `context-${body.operation}`, text: body.text });
  const settled = successorSession(scenario, scenario.successorStatus);
  const settle = (): void => {
    publish({ type: "session_updated", session: settled });
    publish({
      type: "session_updated",
      session: { ...sourceSession(scenario), status: "exited", trashed_at_ms: Date.now() },
    });
  };
  publish({ type: "session_updated", session: successorSession(scenario, "starting") });
  await delay(250);
  if (scenario.trashFirst) {
    settle();
    await delay(60);
  } else setTimeout(settle, 30);
  return Response.json({
    operation: body.operation,
    session_id: successorId(scenario),
    state: "accepted",
    source_trashed: true,
    session: settled,
  });
}

/** The successor's own endpoints answer late enough to expose every wait. */
async function answerSession(
  scenario: Scenario,
  path: string,
  init: RequestInit | undefined,
): Promise<Response | null> {
  const source = sourceId(scenario);
  const successor = successorId(scenario);
  const fork = scenario.forkAfter !== undefined;
  const timeline = sourceTimeline(source);
  const beforeSeq = (scenario.forkAfter ?? timeline.length) + 1;
  if (path === `/api/sessions/${source}/context/send`) return acceptSend(scenario, init);
  if (path.startsWith(`/api/sessions/${source}/context`)) {
    const done = sent.has(successor);
    return Response.json({
      revision: 2,
      applied_revision: done ? 2 : 1,
      sources: [],
      next_agent: done ? null : { provider: "example", provider_account_id: "default" },
      source_sessions: [],
      links: [],
      delivery: null,
      max_sources: 32,
    });
  }
  if (path.startsWith(`/api/sessions/${successor}/lineage/`)) {
    await delay(140);
    return Response.json({
      session_id: source,
      events: timeline.filter((event) => event.seq < beforeSeq),
      next_before_seq: null,
      reached_start: true,
      edge_version: 1,
      is_sealed: true,
    });
  }
  if (path === `/api/sessions/${successor}/lineage`) {
    await delay(160);
    return Response.json({
      session_id: successor,
      hops: [
        {
          depth: 1,
          session_id: source,
          child_session_id: successor,
          kind: fork ? "linked_fork" : "replace",
          before_seq: beforeSeq,
          title: sourceSession(scenario).title,
          provider: "example",
          parent_state: fork ? "live" : "trashed",
          history_state: "live",
          edge_version: 1,
          segment_id: null,
          created_at_ms: Date.now(),
        },
      ],
      branches: [],
    });
  }
  if (!path.includes("/bootstrap")) return null;
  const own = path.includes(successor);
  if (!own && !path.includes(source)) return null;
  if (own) await delay(240);
  const message = sent.get(successor);
  const echo = message
    ? [
        {
          seq: 1,
          kind: "update",
          session_id: successor,
          cmid: message.cmid,
          update: {
            sessionUpdate: "user_message_chunk",
            content: { type: "text", text: message.text },
          },
        },
      ]
    : [];
  return Response.json({
    messages: [
      {
        type: "snapshot",
        session_id: own ? successor : source,
        events: own ? echo : timeline,
        reached_start: true,
      },
    ],
  });
}

function installFetch(originalFetch: typeof fetch): void {
  const entry = managementEntryFixture("example");
  entry.publisher = entry.manifest.publisher;
  entry.manifest.authentication.required = false;
  entry.manifest.authentication.methods = [];
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input);
    if (!path.startsWith("/api/")) return originalFetch(input, init);
    if (path === "/api/auth/status") {
      return Response.json({
        setup_required: false,
        registration: { enabled: false, mode: "disabled", accepts_registration: false },
        providers: [],
        host_plugins: [],
        me: { account: "Successor fixture", user_id: "successor-fixture", role: "owner" },
      });
    }
    if (path === "/api/sync/dataset") {
      return Response.json(fixtureDataset("successor-fixture"));
    }
    if (path === "/api/plugins") {
      return Response.json({
        providers: [entry],
        authentications: [],
        authentication_executors: [],
      });
    }
    if (path === "/api/usage") {
      return Response.json({ providers: [], observed_at_ms: Date.now() });
    }
    for (const scenario of SCENARIOS) {
      const answer = await answerSession(scenario, path, init);
      if (answer) return answer;
    }
    return new Response("Isolated fixture", { status: 404 });
  }) as typeof fetch;
}

function verifyReplace(scenario: Scenario, rows: readonly Presentation[], mobile: boolean): string {
  const successor = successorId(scenario);
  const fail = (reason: string): never => {
    throw new Error(`${reason}; ${scenario.name}: ${JSON.stringify(rows)}`);
  };
  if (rows.at(-1)?.session !== successor) fail("Never switched");
  if (rows.some((row) => row.markerTop === null)) fail("The inherited answer left the screen");
  if (rows.some((row) => row.skeleton)) fail("A skeleton covered history already on screen");
  if (rows.some((row) => row.markerOpacity < 0.99)) fail("Inherited history changed opacity");
  if (rows.some((row) => !row.composer)) fail("The Composer left the screen");
  if (!mobile && rows.some((row) => row.focus !== "prompt")) fail("The Prompt lost focus");
  const own = rows.filter((row) => row.session === successor);
  if (own.some((row) => row.bubbles !== 1)) fail("The sent message was missing or duplicated");
  // The continuation ribbon and the sent message push history up once.
  const tops = rows.map((row) => row.markerTop!).filter((top, i, all) => top !== all[i - 1]);
  if (tops.length > 2) fail("Inherited history moved more than once");
  if (tops.length === 2 && tops[1]! > tops[0]!) fail("Inherited history moved down");
  // Half a pixel is the sampled positions' own rounding.
  const gaps = rows.map((row) => row.markerTop! - row.questionTop!);
  if (Math.max(...gaps) - Math.min(...gaps) > 0.5) fail("Inherited rows changed their layout");
  return `${scenario.name}: one continuous transcript from send to the successor's first echo`;
}

/** A fork from an earlier turn shows that turn's history at once, and never a
 * row past the cutoff. */
function verifyFork(scenario: Scenario, rows: readonly Presentation[]): string {
  const own = rows.filter((row) => row.session === successorId(scenario));
  const fail = (reason: string): never => {
    throw new Error(`${reason}; ${scenario.name}: ${JSON.stringify(rows)}`);
  };
  if (own.length === 0) fail("Never switched");
  if (own.some((row) => row.skeleton || row.priorAnswers === 0)) {
    fail("The forked history was not on screen at once");
  }
  if (own.some((row) => row.markerTop !== null)) fail("The fork showed a turn past its cutoff");
  return `${scenario.name}: the inherited turn is on screen at once and stays within its cutoff`;
}

async function runScenario(
  container: HTMLElement,
  scenario: Scenario,
  mobile: boolean,
): Promise<string> {
  const source = sourceId(scenario);
  requestPickSession(source);
  await waitFor(() => {
    const scroller = container.querySelector(`[data-transcript-session="${source}"]`);
    return scroller && deepestWith(scroller, MARKER).length > 0;
  }, `${source} history`);
  await loadSessionContext(source);
  // Let row recycling and idle hydration settle before measuring.
  await delay(900);
  if (!mobile) {
    container
      .querySelector<HTMLElement>(
        "[data-desktop-region='prompt.composer'] [contenteditable='true']",
      )
      ?.focus();
  }
  const frames: Frame[] = [];
  const started = performance.now();
  let sampling = true;
  const sample = (): void => {
    if (!sampling) return;
    frames.push(readFrame(container, started));
    // Sampling after the frame's own callbacks observes what it will paint.
    requestAnimationFrame(() => queueMicrotask(sample));
  };
  sample();
  if (scenario.forkAfter === undefined) await submitPrompt(source, PROMPT);
  else {
    const child = successorSession(scenario, "running");
    requestPickSession(child.id, child, { beforeSeq: scenario.forkAfter + 1 });
  }
  await delay(1600);
  sampling = false;
  const rows = presentations(frames);
  return scenario.forkAfter === undefined
    ? verifyReplace(scenario, rows, mobile)
    : verifyFork(scenario, rows);
}

export async function runSuccessorSwitchBrowserConformance(mobile = false): Promise<string[]> {
  const originalFetch = globalThis.fetch;
  const originalSocket = globalThis.WebSocket;
  globalThis.WebSocket = FixtureSocket as unknown as typeof WebSocket;
  bindProductSyncPrincipal("successor-fixture");
  openAtSession(sourceId(SCENARIOS[0]!));
  installFetch(originalFetch);
  resetProviderCatalog();
  await loadProviderCatalog();
  const container = document.createElement("div");
  container.style.cssText = "height:100vh;width:100vw;overflow:hidden";
  document.body.append(container);
  const root = createRoot(container);
  const results: string[] = [];
  const failures: string[] = [];
  try {
    flushSync(() =>
      root.render(
        <BrowserProductTheme>
          <CssBaseline />
          <SurfaceScope
            profile={{
              kind: mobile ? "mobile" : "desktop",
              input: mobile ? "touch" : "keyboard-pointer",
              touchCapable: mobile,
              finePointer: !mobile,
              hover: !mobile,
            }}
          >
            <ProductAuthGate>
              <DesktopWorkspaceProvider>
                <DesktopCommandProvider>
                  <App
                    themeMode={fixtureThemeMode()}
                    onSetThemeMode={() => {}}
                    surface={mobile ? "touch" : "desktop"}
                  />
                </DesktopCommandProvider>
              </DesktopWorkspaceProvider>
            </ProductAuthGate>
          </SurfaceScope>
        </BrowserProductTheme>,
      ),
    );
    await waitFor(() => container.querySelector("[data-transcript-session]"), "the App");
    for (const scenario of SCENARIOS) {
      try {
        results.push(await runScenario(container, scenario, mobile));
      } catch (error) {
        failures.push(String(error));
      }
    }
  } finally {
    flushSync(() => root.unmount());
    container.remove();
    globalThis.fetch = originalFetch;
    globalThis.WebSocket = originalSocket;
  }
  if (failures.length > 0) throw new Error(failures.join("\n"));
  return results;
}

export function runMobileSuccessorSwitchBrowserConformance(): Promise<string[]> {
  return runSuccessorSwitchBrowserConformance(true);
}
