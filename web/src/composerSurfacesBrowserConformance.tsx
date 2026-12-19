/** Composer surfaces in the real App: the pruned Prompt, the delivery
 * picker's Stop confirmation, the mobile branch switcher and the context
 * confirmation open and close through the shared slot
 * (composerSurfaces.ts). No account, server or agent: fetch and the WebSocket
 * are in-page fakes, as in desktopPerfBrowserFixture.tsx. */
import { createRoot, type Root } from "react-dom/client";
import { flushSync } from "react-dom";
import { CssBaseline } from "@mui/material";
import { App } from "./App";
import { BrowserProductTheme } from "./browserProductTheme";
import { SurfaceProvider } from "./surface/SurfaceProfile";
import { DesktopWorkspaceProvider } from "./desktop/DesktopWorkspaceController";
import { DesktopCommandProvider } from "./desktop/commands/DesktopCommandProvider";
import { bindProductSyncPrincipal } from "./productSyncIdentity";
import { managementEntryFixture } from "./providerManagement.fixture";
import { loadProviderCatalog, resetProviderCatalog } from "./providerCatalogRegistry";
import { isMac } from "./platform";
import type { ContentBlock, Envelope, SessionMeta, WireQueued } from "./protocol";
import { confirmedPending } from "./store";
import type { SessionCacheMetricsResponse } from "./cacheMetricsApi";
import { baseResponse, makeTurn } from "./sessionCacheMetrics.fixture";
import { PREFERENCES_CHANGED } from "./aboutPreferences";
import { applyDocumentFontScale, FONT_SCALE_DEFAULT, LINE_HEIGHT_DEFAULT } from "./readingSettings";
import { composePendingPrompt } from "./contextPendingPrompt";
import { draftFromBlocks } from "./refusedMessage";
import { setDraft } from "./draftStore";
import { MessageWithActions } from "./MessageActions";
import { MessageBubble } from "./TranscriptItems";
import { closeMobileMessageActions } from "./messageCopyRegistry";
import { messageDocFixtureTranscript, runMessageDocBrowserChecks } from "./desktop/tiling/messageDocBrowserChecks";

const SESSION = "surface-session";
/** The newest in-page socket, so a test can deliver a live transcript event. */
let liveSocket: { publish(message: unknown): void } | null = null;
const OTHER = "surface-destination";
const delay = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
async function until<T>(read: () => T | null | undefined | false, what: string): Promise<T> {
  for (let i = 0; i < 200; i++) {
    const value = read();
    if (value) return value;
    await delay(25);
  }
  const panes = [...document.querySelectorAll("[data-desktop-pane]")].map((node) => node.getAttribute("data-desktop-pane"));
  const editors = [...document.querySelectorAll("textarea, [contenteditable=true]")].map((node) => node.className || node.tagName);
  throw new Error(`timed out waiting for ${what}; panes=${panes.join(",")} editors=${editors.join("|")} text=${document.body.innerText.replace(/\s+/g, " ").slice(0, 600)}`);
}
async function gone(read: () => unknown, what: string): Promise<void> {
  await until(() => !read(), `${what} to close`);
}
function check(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message);
}
const byText = (selector: string, text: string) =>
  [...document.querySelectorAll<HTMLElement>(selector)].find((node) => node.textContent?.trim() === text);
const dialogTitled = (text: string) =>
  [...document.querySelectorAll<HTMLElement>("[role=dialog]")].find((node) => node.textContent?.includes(text));

/** The fixture sessions as the Controller broadcasts them; a test
 *  republishes them with another context reading. */
let fixtureSessions: SessionMeta[] = [];
let fixtureTurnId = "fixture-turn";
let fixtureDraftWrapUpSupported = true;

interface FixtureCommand {
  type: string;
  session_id?: string;
  id?: string;
  cmid?: string;
  text?: string;
  content?: ContentBlock[];
  front?: boolean;
  wrap_up?: boolean;
  wrap_up_target?: { worker_epoch: string; turn_id: string };
}

function installFakes(
  sent: FixtureCommand[],
  cachePreview?: () => SessionCacheMetricsResponse,
  initialTranscript?: readonly Envelope[],
): void {
  const now = Date.now();
  const session = {
    id: SESSION,
    title: "Surface session",
    provider: "example",
    cwd: "/fixture/project",
    machine_id: "hawk",
    status: cachePreview ? "running" : "busy",
    supports_current_turn: true,
    origin: "web",
    workspace_id: "project",
    workspace_name: "project",
    created_at_ms: now - 60_000,
    updated_at_ms: now,
    context_used: 40_000,
    context_size: 200_000,
    ...(cachePreview && reading(62_000)),
  } as SessionMeta;
  // A second session provides a child fork for the branch switcher.
  const other = { ...session, id: OTHER, title: "Destination session", status: "exited", forked_from: SESSION, updated_at_ms: now - 30_000 } as SessionMeta;
  fixtureSessions = cachePreview ? [session] : [session, other];
  let queueVersion = 0;
  let queueValue: { queue: WireQueued[]; drafts: WireQueued[] } = { queue: [], drafts: [] };
  fixtureTurnId = "fixture-turn";
  fixtureDraftWrapUpSupported = true;
  class FixtureSocket {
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
      liveSocket = { publish: (message) => this.publish(message) };
      setTimeout(() => {
        this.onopen?.();
        this.publish({ type: "sessions", sessions: fixtureSessions });
        this.publish({ type: "bootstrap_complete" });
      }, 20);
    }
    publish(message: unknown) {
      const patch = message as { type: string; state?: string; version?: number; value?: typeof queueValue };
      if (patch.type === "sync_patch" && patch.state === `queue:${SESSION}` && patch.value && patch.version !== undefined) {
        queueVersion = patch.version;
        queueValue = patch.value;
      }
      this.onmessage?.({ data: JSON.stringify(message) });
    }
    send(data: string) {
      const frame = JSON.parse(data) as FixtureCommand;
      sent.push(frame);
      // Acknowledge a saved draft the way the Controller does, so the row
      // leaves "Saving…" and offers its actions.
      if (frame.type === "add_draft" && frame.cmid) {
        setTimeout(() =>
          this.publish({
            type: "sync_patch",
            state: `queue:${frame.session_id}`,
            version: ++queueVersion,
            value: { queue: [], drafts: [{ id: frame.cmid, text: frame.text, content: frame.content, cmid: frame.cmid }] },
            confirmed: [frame.cmid],
          }), 10);
      }
      // A draft delivery activates its existing server ID; acknowledge the
      // same transition and preserve the queue order, not a new Composer send.
      if (frame.type === "activate_draft" && frame.cmid) {
        const source = queueValue.drafts.find(row => row.id === frame.id && !row.schedule);
        if (!source) return;
        const promoted = { ...source, id: `activated-${source.id}`, cmid: frame.cmid };
        setTimeout(() => this.publish({
          type: "sync_patch",
          state: `queue:${frame.session_id}`,
          version: queueVersion + 1,
          confirmed: [frame.cmid],
          value: {
            queue: frame.front ? [promoted, ...queueValue.queue] : [...queueValue.queue, promoted],
            drafts: queueValue.drafts.filter(row => row.id !== source.id),
          },
        }), 10);
      }
    }
    close() {
      this.readyState = 3;
    }
  }
  globalThis.WebSocket = FixtureSocket as unknown as typeof WebSocket;
  bindProductSyncPrincipal("surface-fixture");
  localStorage.setItem("cowboy:active", SESSION);
  const entry = managementEntryFixture("example");
  entry.publisher = entry.manifest.publisher;
  entry.manifest.authentication.required = false;
  entry.manifest.authentication.methods = [];
  const originalFetch = globalThis.fetch;
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input instanceof Request ? input.url : input), location.href);
    if (!url.pathname.startsWith("/api/")) return originalFetch(input, init);
    if (url.pathname === "/api/sync/dataset") {
      return Response.json({
        schema: "dravengarden.cowboy.product-sync-dataset/v1",
        dataset_id: `dataset-${"b".repeat(64)}`,
        user_id: "surface-fixture",
        database_version: 2,
        outbox_contract: "atomic-delta-v1",
      });
    }
    if (url.pathname === "/api/plugins") {
      return Response.json({ providers: [entry], authentications: [], authentication_executors: [] });
    }
    if (/^\/api\/sessions\/[^/]+\/bootstrap$/.test(url.pathname)) {
      const events = initialTranscript ?? (cachePreview ? promptChromeTranscript() : []);
      return Response.json({
        messages: [{ type: "snapshot", session_id: SESSION, events, reached_start: true }],
      });
    }
    if (/^\/api\/sessions\/[^/]+\/lineage$/.test(url.pathname)) {
      return Response.json({
        session_id: SESSION,
        hops: [],
        branches: cachePreview ? [] : [
          {
            session_id: OTHER,
            title: "Destination session",
            provider: "example",
            kind: "native_fork",
            relation: "child",
            trashed: false,
          },
        ],
      });
    }
    if (cachePreview && url.pathname === `/api/sessions/${SESSION}/cache-metrics`) {
      return Response.json({ ...cachePreview(), session_id: SESSION, provider: "example" });
    }
    if (cachePreview && url.pathname === `/api/sessions/${SESSION}/context`) {
      return Response.json({
        revision: 0,
        applied_revision: 0,
        sources: [],
        next_agent: null,
        source_sessions: [],
        pending_links: [],
        delivery: null,
        max_sources: 8,
      });
    }
    if (url.pathname.endsWith("/delivery-options")) {
      const session = fixtureSessions.find(session => url.pathname.includes(session.id));
      return Response.json({
        target: { worker_epoch: "fixture-worker", turn_id: fixtureTurnId },
        steer: !!session?.supports_current_turn,
        wrap_up_steering: !!session?.wrap_up_steering,
        wrap_up_queued_supported: true,
        wrap_up_draft_supported: fixtureDraftWrapUpSupported,
        controls: { version: 1, next_checkpoint: cachePreview !== undefined },
        status: session?.status ?? "busy", paused: !!session?.paused, hold: null,
        policy: { mode: "next_turn", revision: 0 },
      });
    }
    if (url.pathname === "/api/usage") return Response.json({ providers: [], observed_at_ms: Date.now() });
    return new Response("Isolated fixture", { status: 404 });
  }) as typeof fetch;
}

function promptChromeTranscript() {
  const messages = [
    "Review the prompt cache and conversation lifecycle controls.",
    "The transcript owns the conversation context. The Prompt owns delivery.",
    "Keep the new actions visible at every pane width.",
    "Done. Save will use the existing draft capture.",
    "Make the cache window legible without opening another menu.",
    "The cache glance reads the reported renewal window. The full metrics remain in Run Configuration.",
    "Check that queue priority is explicit and keyboard reachable.",
    "The Send popup handles priority and the retained draft choices.",
    "Please verify the real Desktop surface in both themes.",
  ];
  return messages.flatMap((text, index) => {
    const user = index % 2 === 0;
    const event = {
      session_id: SESSION,
      seq: index * 2 + 1,
      kind: "update",
      update: {
        sessionUpdate: user ? "user_message_chunk" : "agent_message_chunk",
        content: { type: "text", text },
      },
    };
    return user ? [event] : [event, {
      session_id: SESSION,
      seq: index * 2 + 2,
      kind: "turn_end",
      stop_reason: "end_turn",
    }];
  });
}

/** Real cockpit preview for the trusted-input Chrome footer/dock check.
 * All session and metric reads are fictitious, never provider calls. */
export async function mountPromptChromePreview() {
  applyDocumentFontScale(document.documentElement, FONT_SCALE_DEFAULT, LINE_HEIGHT_DEFAULT);
  let cache = baseResponse({
    idle_ms: 60_000,
    context_used: 62_000,
    recent_turns: [makeTurn({ turn_end_seq: 16880, cached_input_share: 0.768 })],
  });
  const sent: FixtureCommand[] = [];
  installFakes(sent, () => cache);
  resetProviderCatalog();
  await loadProviderCatalog();
  const { container } = mount("desktop", "100vw");
  (await until(
    () => [...container.querySelectorAll<HTMLElement>("[data-desktop-session-row]")].find(row => row.textContent?.includes("Surface session")),
    "Desktop session row",
  )).click();
  await typeDraft(container, "Verify the final desktop controls before sending.");
  await until(() => container.querySelector('[data-cache-glance-status="Warm"]'), "Warm cache");
  await until(() => desktopMeter(container)?.textContent?.includes("31%"), "Context reading 31%");
  return {
    sent,
    setCache: (state: "warm" | "expiring" | "cold" | "unsupported") => {
      const idle = state === "expiring" ? 56 * 60_000 : state === "cold" ? 60 * 60_000 : 60_000;
      const base = baseResponse({
        idle_ms: idle,
        context_used: 62_000,
        recent_turns: [makeTurn({ turn_end_seq: 16880, cached_input_share: 0.768 })],
      });
      cache = state === "unsupported"
        ? {
            ...base,
            idle_ms: null,
            recent_turns: [],
            capabilities: {
              ...base.capabilities,
              observed_cache_read: false,
              observed_cache_write: false,
              supports_idle_rollover: false,
            },
            strategy: {
              ...base.strategy,
              rollover: { ...base.strategy.rollover, supported: false, enabled: false, idle_minutes: null },
            },
          }
        : base;
      globalThis.dispatchEvent(new Event(PREFERENCES_CHANGED));
    },
    setBusyQueue: () => {
      check(liveSocket, "the fixture socket");
      cache = { ...cache, active_turn: true, pending_work: true };
      fixtureSessions = fixtureSessions.map(session =>
        session.id === SESSION ? { ...session, status: "busy" } : session,
      );
      liveSocket.publish({ type: "sessions", sessions: fixtureSessions });
      liveSocket.publish({
        type: "sync_patch", state: `queue:${SESSION}`, version: 1, confirmed: [], resync: true,
        value: {
          queue: [
            { id: "waiting-one", text: "Check the result", content: [{ type: "text", text: "Check the result" }] },
            { id: "waiting-two", text: "Finish verification", content: [{ type: "text", text: "Finish verification" }] },
          ],
          drafts: [],
        },
      });
    },
  };
}

function mount(surface: "desktop" | "touch", width: string): { root: Root; container: HTMLElement } {
  const container = document.createElement("div");
  container.style.cssText = `height:100vh;width:${width};overflow:hidden`;
  document.body.append(container);
  const root = createRoot(container);
  flushSync(() =>
    root.render(
      <BrowserProductTheme>
        <CssBaseline />
        <SurfaceProvider>
          <DesktopWorkspaceProvider>
            <DesktopCommandProvider>
              <App themeMode="light" onSetThemeMode={() => {}} surface={surface} />
            </DesktopCommandProvider>
          </DesktopWorkspaceProvider>
        </SurfaceProvider>
      </BrowserProductTheme>,
    )
  );
  return { root, container };
}

const editorIn = (container: HTMLElement) =>
  container.querySelector<HTMLElement>("[contenteditable=true], textarea");
const draftText = (container: HTMLElement): string => {
  const editor = editorIn(container);
  return editor instanceof HTMLTextAreaElement ? editor.value : editor?.textContent ?? "";
};
async function focusFixtureComposer(container: HTMLElement): Promise<void> {
  const editor = await until(() => {
    const current = editorIn(container);
    return current && current.getClientRects().length > 0 && current;
  }, "visible composer editor");
  editor.focus();
  if (document.activeElement?.matches("[data-vim-command-sink]")) {
    document.activeElement.dispatchEvent(
      new KeyboardEvent("keydown", { key: "i", code: "KeyI", bubbles: true, cancelable: true }),
    );
    await until(
      () => document.activeElement === editor || editor.contains(document.activeElement),
      "insert mode focus",
    );
  }
}
async function typeDraft(container: HTMLElement, text: string): Promise<void> {
  await focusFixtureComposer(container);
  document.execCommand("selectAll");
  document.execCommand("insertText", false, text);
  await until(() => draftText(container).includes(text), "typed draft");
}

// A pending question like a Codex `request_user_input` form: long option
// descriptions and a free-text "Other" answer, beside a plan, so the bottom
// stack is as tall as it gets on a phone.
const QUESTION_OPTIONS = [
  ["Stop the Machine plan (recommended)", "Record the broker tombstone review conclusion and the reason it was abandoned in the docs, matching the widgets decision. Fix only the small traps this review exposed that already exist in production and need only a Controller fix, such as Stopping and Cancelled being written in two steps."],
  ["Keep building the full protocol", "Fill in the widgets section 8.3 ideas: reader floor, receiver checklist, per-command worker logs, terminal state persisted before the ACK, per-identity dedupe. Expect several review rounds and another Machine maintenance window."],
  ["Stop here", "No code changes, only write the review conclusions into the docs."],
] as const;

function questionEvents(): unknown[] {
  const properties: Record<string, unknown> = {
    next: {
      type: "string",
      title: "Next step",
      oneOf: QUESTION_OPTIONS.map(([title, description]) => ({ const: title, title, description })),
    },
    other: {
      type: "string",
      title: "Other",
      description: "Type your own answer, or add a note to the option you chose above (optional).",
    },
  };
  return [
    {
      session_id: SESSION,
      seq: 1,
      kind: "update",
      update: {
        sessionUpdate: "plan",
        entries: [{ content: "Managed delivery broker tombstone", priority: "medium", status: "pending" }],
      },
    },
    {
      session_id: SESSION,
      seq: 2,
      kind: "permission_request",
      request_id: "question-1",
      tool_call: {
        toolCallId: "question-tool-1",
        title: "Which direction next?",
        _cowboy: {
          elicitation: {
            mode: "form",
            sessionId: SESSION,
            toolCallId: "question-tool-1",
            message: "Which direction should the remaining work take?",
            requestedSchema: { type: "object", properties, required: ["next"] },
          },
        },
      },
      options: [
        { optionId: "accept", name: "Submit", kind: "allow_once" },
        { optionId: "decline", name: "Decline", kind: "reject_once" },
      ],
    },
  ];
}

/** Pretend the software keyboard covers part of the page, the way iOS
 *  reports it through visualViewport, so the app runs its keyboard layout. */
function emulateSoftwareKeyboard(initialCoverPx: number): { cover: (px: number) => void; restore: () => void } {
  const fake = Object.assign(new EventTarget(), {
    height: globalThis.innerHeight - initialCoverPx,
    width: globalThis.innerWidth,
    offsetTop: 0,
    offsetLeft: 0,
    pageTop: 0,
    pageLeft: 0,
    scale: 1,
  });
  const original = Object.getOwnPropertyDescriptor(globalThis, "visualViewport");
  Object.defineProperty(globalThis, "visualViewport", { configurable: true, value: fake });
  // useKeyboardInset publishes the overlap in the product entry; the column
  // pads itself by it, which is what shrinks the visible area.
  const root = document.documentElement.style;
  // The status strip floats over the top edge; the product publishes its height.
  root.setProperty("--cowboy-mobile-status-material-height", "59px");
  const cover = (px: number): void => {
    fake.height = globalThis.innerHeight - px;
    root.setProperty("--kb-inset", `${String(px)}px`);
    fake.dispatchEvent(new Event("resize"));
  };
  cover(initialCoverPx);
  return {
    cover,
    restore: () => {
      root.removeProperty("--kb-inset");
      root.removeProperty("--cowboy-mobile-status-material-height");
      if (original) Object.defineProperty(globalThis, "visualViewport", original);
      else delete (globalThis as { visualViewport?: unknown }).visualViewport;
    },
  };
}

/** The Mobile app with a long question and a plan pending, the keyboard up. */
async function mountQuestionScenario(coverPx: number): Promise<{
  container: HTMLElement;
  card: HTMLElement;
  keyboard: ReturnType<typeof emulateSoftwareKeyboard>;
  teardown: () => void;
}> {
  const keyboard = emulateSoftwareKeyboard(coverPx);
  const mobile = mount("touch", "390px");
  await until(() => editorIn(mobile.container) && liveSocket, "the Mobile composer");
  await delay(100);
  for (const envelope of questionEvents()) liveSocket?.publish({ type: "event", envelope });
  const card = await until(
    () => mobile.container.querySelector<HTMLElement>("[data-permission-overlay]"),
    "the pending question card",
  );
  return {
    container: mobile.container,
    card,
    keyboard,
    teardown: () => {
      mobile.root.unmount();
      mobile.container.remove();
      keyboard.restore();
    },
  };
}

const box = (node: Element | null | undefined) => {
  check(node, "a measured element is missing");
  const rect = node.getBoundingClientRect();
  return { top: Math.round(rect.top), bottom: Math.round(rect.bottom), shown: getComputedStyle(node).display !== "none" };
};

/** Where the answer card and its neighbours sit, in page pixels. */
function questionGeometry(container: HTMLElement) {
  const slot = (name: string) => container.querySelector(`[data-composer-stack-slot="${name}"]`);
  const card = container.querySelector("[data-permission-overlay] > div");
  const submit = [...container.querySelectorAll("[data-permission-overlay] button")]
    .find((button) => button.textContent?.trim() === "Submit");
  const heading = [...container.querySelectorAll("[data-permission-overlay] *")]
    .find((node) => node.children.length === 0 && node.textContent === "Answer needed");
  const kbInset = Number.parseFloat(document.documentElement.style.getPropertyValue("--kb-inset") || "0");
  return {
    visibleBottom: globalThis.innerHeight - kbInset,
    card: box(card),
    heading: box(heading),
    submit: box(submit),
    plan: box(slot("plan")),
    primary: box(slot("primary")),
  };
}

/** Leave the keyboard-up Mobile question on screen for a visual review. */
export async function renderQuestionKeyboardPreview(coverPx = 268): Promise<unknown> {
  installFakes([]);
  resetProviderCatalog();
  await loadProviderCatalog();
  const scenario = await mountQuestionScenario(coverPx);
  const other = await until(
    () => scenario.card.querySelector<HTMLElement>("textarea:not([aria-hidden])"),
    "the Other answer field",
  );
  other.focus();
  await delay(600);
  return questionGeometry(scenario.container);
}

/** A busy session whose newest row is a running tool call. */
async function mountRunningToolScenario(surface: "touch" | "desktop" = "touch"): Promise<{ container: HTMLElement; teardown: () => void }> {
  const app = mount(surface, surface === "touch" ? "390px" : "1200px");
  await until(() => editorIn(app.container) && liveSocket, "the running session composer");
  await delay(100);
  const event = (seq: number, update: Record<string, unknown>) =>
    liveSocket?.publish({ type: "event", envelope: { session_id: SESSION, seq, kind: "update", update } });
  event(1, { sessionUpdate: "user_message_chunk", content: { type: "text", text: "run the checks" } });
  for (let i = 0; i < 10; i++) {
    event(2 + i, {
      sessionUpdate: "tool_call",
      toolCallId: `done-${i}`,
      title: `cd /srv/storage/fast0/agent/worktrees/cowboy/example && step ${i}`,
      kind: "execute",
      status: "completed",
    });
  }
  event(20, {
    sessionUpdate: "tool_call",
    toolCallId: "running",
    title: "timeout 900 nix develop -c bash -c 'for s in elicitation subagents'",
    kind: "execute",
    status: "in_progress",
  });
  await until(() => app.container.querySelector("[data-transcript-tail-row=activity]"), "the activity row under the running card");
  await delay(300);
  return {
    container: app.container,
    teardown: () => {
      app.root.unmount();
      app.container.remove();
    },
  };
}

/** The tool row's card and the row under it, measured in page pixels. */
function runningToolGeometry(container: HTMLElement) {
  const card = container.querySelector<HTMLElement>("[data-tool-status=in_progress]");
  check(card, "the running tool card is missing");
  const activity = container.querySelector("[data-transcript-tail-row=activity]");
  check(activity, "the activity row is missing");
  const glyph = activity.querySelector("[data-transcript-leading-glyph]");
  check(glyph, "the activity glyph is missing");
  const animations = card.getAnimations({ subtree: true });
  const keyframeProps = (list: Animation[]) =>
    list.flatMap((animation) =>
      (animation.effect as KeyframeEffect).getKeyframes().flatMap((frame) => Object.keys(frame))
    );
  const nonSpinnerAnimations = animations.filter((animation) => {
    const target = (animation.effect as KeyframeEffect | null)?.target;
    return !(target instanceof Element && target.closest(".MuiCircularProgress-root") !== null);
  });
  return {
    glyphGap: glyph.getBoundingClientRect().top - card.getBoundingClientRect().bottom,
    cardBottom: Math.round(card.getBoundingClientRect().bottom),
    activityTop: Math.round(activity.getBoundingClientRect().top),
    animated: animations.length > 0 ? keyframeProps(animations) : null,
    nonSpinnerAnimated: nonSpinnerAnimations.length > 0 ? keyframeProps(nonSpinnerAnimations) : null,
    opacity: getComputedStyle(card).opacity,
  };
}

function checkActivityGap(running: ReturnType<typeof runningToolGeometry>, surface: string) {
  check(running.cardBottom <= running.activityTop, `${surface} card overlaps the activity row`);
  check(running.glyphGap >= 8, `${surface} activity glyph needs 8px of clearance above it (got ${running.glyphGap}px)`);
}

/** Leave the running-tool tail on screen for a visual review. */
export async function renderTranscriptTailPreview(): Promise<unknown> {
  installFakes([]);
  resetProviderCatalog();
  await loadProviderCatalog();
  const scenario = await mountRunningToolScenario();
  return runningToolGeometry(scenario.container);
}

/** Trusted-key flow (tools/cdp-keyboard-acceptance.ts `surfaces`): the same
 *  fakes and Desktop App, with sent frames exposed for the runner. */
export async function mountComposerSurfacesKeyboardAcceptance(): Promise<void> {
  const sent: FixtureCommand[] = [];
  (globalThis as { __surfaceSent?: typeof sent }).__surfaceSent = sent;
  installFakes(sent);
  resetProviderCatalog();
  await loadProviderCatalog();
  const desktop = mount("desktop", "100vw");
  (await until(
    () => [...desktop.container.querySelectorAll<HTMLElement>("[data-desktop-session-row]")].find((row) => row.textContent?.includes("Surface session")),
    "session row",
  )).click();
  await until(() => editorIn(desktop.container), "composer editor");
}

/** Separate fixture suite: the real cockpit with three settled messages.
 * Keeping it mounted is only used by the disposable CDP screenshot runner. */
export async function runMessageDocumentBrowserConformance(keepMounted = false): Promise<string[]> {
  applyDocumentFontScale(document.documentElement, FONT_SCALE_DEFAULT, LINE_HEIGHT_DEFAULT);
  installFakes([], undefined, messageDocFixtureTranscript(SESSION));
  resetProviderCatalog();
  await loadProviderCatalog();
  const desktop = mount("desktop", "100vw");
  try {
    (await until(
      () => [...desktop.container.querySelectorAll<HTMLElement>("[data-desktop-session-row]")].find(row => row.textContent?.includes("Surface session")),
      "message document session",
    )).click();
    return await runMessageDocBrowserChecks(desktop.container, SESSION);
  } finally {
    if (!keepMounted) {
      desktop.root.unmount();
      desktop.container.remove();
    }
  }
}

const reading = (used: number, compactedAtMs?: number): Partial<SessionMeta> => ({
  context_used: used,
  context_size: 200_000,
  usage: {
    used,
    size: 200_000,
    raw: null,
    observed_at_ms: Date.now(),
    ...(compactedAtMs === undefined ? {} : { compacted_at_ms: compactedAtMs }),
  },
});

/** Republish the fixture sessions, the active one idle with this reading. */
function publishReading(used: number, compactedAtMs?: number): void {
  check(liveSocket, "the fixture socket");
  liveSocket.publish({
    type: "sessions",
    sessions: fixtureSessions.map((session) =>
      session.id === SESSION ? { ...session, status: "running", ...reading(used, compactedAtMs) } : session
    ),
  });
}

const desktopMeter = (container: HTMLElement) =>
  container.querySelector<HTMLElement>("[data-dock-action=compact] button");
const mobileMeter = (container: HTMLElement) =>
  container.querySelector<HTMLElement>("[aria-label='compact conversation']");

/** The Composer's context meter before (`stale` false) or after a compaction
 *  that left the reading as history, for a screenshot of either surface. */
export async function mountCompactionMeterPreview(
  surface: "desktop" | "touch",
  stale: boolean,
): Promise<void> {
  installFakes([]);
  resetProviderCatalog();
  await loadProviderCatalog();
  const { container } = mount(surface, surface === "desktop" ? "1280px" : "390px");
  const meter = surface === "desktop" ? desktopMeter : mobileMeter;
  await until(() => meter(container) && liveSocket, "the context meter");
  publishReading(94_000, stale ? Date.now() : undefined);
  await until(
    () => meter(container)?.textContent?.includes(stale ? "—" : "47"),
    "the published reading",
  );
}

/** A compaction that no usage report followed shows the meter as unknown on
 *  both surfaces; the next report shows the compacted context. */
async function compactionMeter(surface: "desktop" | "touch"): Promise<string> {
  const { root, container } = mount(surface, surface === "desktop" ? "1280px" : "390px");
  const meter = () => (surface === "desktop" ? desktopMeter : mobileMeter)(container);
  const hint = () =>
    surface === "desktop"
      ? meter()?.getAttribute("aria-label") ?? ""
      : meter()?.closest("[aria-label^='Compact conversation']")?.getAttribute("aria-label") ?? "";
  await until(() => meter() && liveSocket, `the ${surface} context meter`);
  publishReading(94_000);
  await until(() => meter()?.textContent?.includes("47"), `the ${surface} 47% reading`);
  publishReading(94_000, Date.now());
  await until(() => meter()?.textContent?.includes("—"), `the ${surface} unknown reading`);
  check(!meter()?.textContent?.includes("47"), `the ${surface} meter drops the old percentage`);
  check(hint().includes("Compacted · updates after the next reply"), `the ${surface} hint (${hint()})`);
  publishReading(24_000);
  await until(() => meter()?.textContent?.includes("12"), `the ${surface} fresh reading`);
  check(!meter()?.textContent?.includes("—"), `the ${surface} meter is known again`);
  liveSocket?.publish({ type: "sessions", sessions: fixtureSessions });
  root.unmount();
  container.remove();
  return `${surface === "desktop" ? "Desktop" : "Mobile"} context meter shows unknown after a compaction until the next usage report`;
}

const mobileDraftRow = (panel: HTMLElement, text: string) =>
  [...panel.querySelectorAll<HTMLElement>("[data-mobile-pending-row]")]
    .find(row => row.textContent?.includes(text));

async function openMobileDraftMenu(row: HTMLElement): Promise<HTMLElement> {
  (await until(() => row.querySelector<HTMLButtonElement>('[aria-label="draft actions"]'), "draft overflow")).click();
  return until(() => document.querySelector<HTMLElement>('[role="menu"]'), "draft overflow menu");
}

async function closeMenu(): Promise<void> {
  [...document.querySelectorAll<HTMLElement>(".MuiBackdrop-root")].at(-1)?.click();
  await gone(() => document.querySelector('[role="menu"]'), "menu");
}

async function checkScheduledMobileDraft(row: HTMLElement): Promise<void> {
  check(!row.querySelector('[data-desktop-item-action="default"], [data-desktop-item-action="edit"], [data-desktop-item-action="copy"]'),
    "Legacy schedule has no primary delivery, edit or copy action");
  check(row.querySelector('[data-pending-content-action="schedule"]')?.textContent?.includes("Scheduled"), "Legacy schedule remains readable");
  row.querySelector<HTMLElement>("[data-pending-edit-target]")?.click();
  await delay(40);
  check(!row.querySelector("[data-mobile-pending-editor]"), "Legacy schedule is read-only");
  const menu = await openMobileDraftMenu(row);
  const actions = [...menu.querySelectorAll('[role="menuitem"]')];
  check(actions.length === 1 && actions[0]?.textContent?.trim() === "Remove", "Legacy schedule offers only Remove");
  await closeMenu();
}

async function copyPendingDraft(row: HTMLElement, desktop = false): Promise<void> {
  if (desktop) {
    row.focus();
    (await until(() => row.querySelector<HTMLElement>('[data-desktop-item-action="copy"]'), "Desktop copy action")).click();
  } else {
    const menu = await openMobileDraftMenu(row);
    const actions = [...menu.querySelectorAll<HTMLElement>('[role="menuitem"]')];
    check(actions.map(action => action.textContent?.trim()).join("|") === "Edit|Copy to composer|Remove",
      "Mobile draft overflow has Edit, Copy to composer and Remove");
    actions[1]!.click();
    await gone(() => document.querySelector('[role="menu"]'), "draft overflow menu");
  }
}

async function clearFixtureComposer(container: HTMLElement): Promise<void> {
  await focusFixtureComposer(container);
  document.execCommand("selectAll");
  document.execCommand("delete");
  await until(() => draftText(container).trim() === "", "empty normal prompt");
}

/** Commit a stationary touch, including the case where WebKit drops Click. */
function tapDraftDelivery(button: HTMLElement): void {
  const rect = button.getBoundingClientRect();
  check(rect.width >= 44 && rect.height >= 44, "Mobile primary delivery retains a 44px touch target");
  for (const type of ["pointerdown", "pointerup"]) {
    button.dispatchEvent(new PointerEvent(type, {
      pointerId: 17, pointerType: "touch", isPrimary: true, bubbles: true, cancelable: true,
      clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2,
    }));
  }
}

async function checkMobileDraftDelivery(container: HTMLElement, sent: FixtureCommand[]): Promise<string> {
  check(liveSocket, "Fixture socket");
  const initialSessions = fixtureSessions;
  const wireRow = (id: string, text: string): WireQueued => ({
    id, text, content: [{ type: "text", text }], origin: { kind: "owner" },
  });
  const parked = wireRow("legacy-draft", "Recovered legacy prompt");
  const scheduled = {
    ...wireRow("legacy-schedule", "Legacy scheduled prompt"),
    schedule: { fire_at_ms: Date.now() + 3_600_000, delivery: "back" as const },
  };
  const prior = { ...wireRow("waiting", "Already queued"), cmid: "waiting-created" };
  const publish = (version: number, queue: WireQueued[], drafts: WireQueued[]) =>
    liveSocket!.publish({ type: "sync_patch", state: `queue:${SESSION}`, version, confirmed: [], resync: true, value: { queue, drafts } });
  const setSession = (update: Partial<SessionMeta>) => {
    fixtureSessions = fixtureSessions.map(session => session.id === SESSION ? { ...session, ...update } : session);
    liveSocket!.publish({ type: "sessions", sessions: fixtureSessions });
  };
  const row = async (message: WireQueued) => {
    const panel = await until(() => container.querySelector<HTMLElement>('[data-mobile-pending-panel="draft"]'), "draft panel");
    const expand = panel.querySelector<HTMLElement>('[data-mobile-pending-header] button[aria-expanded]');
    check(expand, "draft disclosure");
    if (expand.getAttribute("aria-expanded") === "false") expand.click();
    return until(() => panel.querySelector('[data-mobile-pending-scrollport]') && mobileDraftRow(panel, message.text), message.text);
  };
  const primary = (row: HTMLElement) => {
    const button = row.querySelector<HTMLButtonElement>('[data-desktop-item-action="default"]');
    check(button?.querySelector('[data-testid="SendIcon"]'), "The primary draft action is Send, not Load copy");
    return button!;
  };
  const openDelivery = async (message: WireQueued) => {
    const draft = await row(message);
    const button = await until(() => {
      const button = primary(draft);
      return !button.disabled && button;
    }, "draft delivery available");
    check(button.getAttribute("aria-haspopup") === "menu", "Busy or nonempty Queue opens delivery choices");
    tapDraftDelivery(button);
    const picker = await until(() => document.querySelector<HTMLElement>('[data-delivery-picker]'), "draft delivery picker");
    await until(() => picker.getAttribute("aria-busy") === "false", "fresh draft delivery options");
    return picker;
  };
  const choice = (picker: HTMLElement, id: string) =>
    picker.querySelector<HTMLElement>(`[data-delivery-command="${id}"]:not([aria-disabled=true])`);
  const activations = () => sent.filter(frame => frame.type === "activate_draft");
  const confirmPromotion = async (source: WireQueued, front: boolean, count: number) => {
    await until(() => activations().length === count, `activate ${source.id}`);
    const command = activations().at(-1)!;
    check(command.id === source.id && command.session_id === SESSION && Boolean(command.front) === front && command.cmid,
      "Delivery activates the original server draft ID with the chosen ordering");
    await until(() => confirmedPending(SESSION)?.queue.some(item => item.cmid === command.cmid) &&
      !confirmedPending(SESSION)?.drafts.some(item => item.id === source.id), "confirmed promotion");
    return command;
  };

  setSession({ status: "busy", supports_current_turn: true, wrap_up_steering: false, paused: false });
  publish(100, [prior], [parked, scheduled]);
  await checkScheduledMobileDraft(await row(scheduled));
  const originalText = draftText(container);
  check(originalText.trim(), "The Composer already has unsent text");
  await copyPendingDraft(await row(parked));
  await until(() => document.body.textContent?.includes("Save or clear the current Composer draft before loading this message."), "nonempty Composer protection");
  check(draftText(container) === originalText, "Copy does not overwrite a nonempty Composer");
  await clearFixtureComposer(container);
  await copyPendingDraft(await row(parked));
  await until(() => draftText(container).includes(parked.text), "copied draft in Composer");
  check(confirmedPending(SESSION)?.drafts.some(item => item.id === parked.id), "Copy leaves the original draft intact");
  await typeDraft(container, "Independent unsent prompt");
  check(activations().length === 0, "Recovery never activates the draft");

  // Busy with an existing queue: promote the original ahead of the old head.
  const picker = await openDelivery(parked);
  for (const id of ["steer", "next", "front", "pause"])
    check(choice(picker, id), `Draft picker exposes ${id}`);
  check(activations().length === 0, "Opening delivery is not itself a mutation");
  choice(picker, "front")!.click();
  await confirmPromotion(parked, true, 1);
  check(confirmedPending(SESSION)?.queue.map(item => item.text).join("|") === `${parked.text}|${prior.text}`, "Queue first places the promoted draft first");
  check(draftText(container).includes("Independent unsent prompt"), "Direct delivery never replaces Composer text");

  // The Mobile staged-draft picker must honor the draft-specific wrap-up
  // capability and the same turn fence as Desktop, not fresh-prompt policy.
  const wrap = wireRow("wrap-draft", "Wrap-up draft prompt");
  publish(200, [prior], [wrap, scheduled]);
  fixtureDraftWrapUpSupported = false;
  setSession({ supports_current_turn: false, wrap_up_steering: true });
  const unsupported = await openDelivery(wrap);
  check(!choice(unsupported, "wrap_up"), "Old Controller cannot wrap up a staged draft");
  await closeMenu();
  fixtureDraftWrapUpSupported = true;
  const stale = await openDelivery(wrap);
  check(choice(stale, "wrap_up"), "Owner draft can wrap up on a supporting worker");
  fixtureTurnId = "replacement-turn";
  choice(stale, "wrap_up")!.click();
  await until(() => document.body.textContent?.includes("The active turn changed."), "stale turn rejected");
  check(activations().length === 1 && confirmedPending(SESSION)?.drafts.some(item => item.id === wrap.id), "Stale target leaves the draft in place");
  const fresh = await openDelivery(wrap);
  choice(fresh, "wrap_up")!.click();
  const wrapped = await confirmPromotion(wrap, true, 2);
  check(wrapped.wrap_up && wrapped.wrap_up_target?.turn_id === fixtureTurnId, "Wrap-up activates with its exact validated turn");

  const idle = wireRow("idle-draft", "Idle direct draft prompt");
  setSession({ status: "running", supports_current_turn: true, wrap_up_steering: false });
  publish(300, [prior], [idle, scheduled]);
  const queuedIdle = await openDelivery(idle);
  check(choice(queuedIdle, "next") && choice(queuedIdle, "front"), "An idle session with queued messages still offers ordering");
  await closeMenu();
  setSession({ paused: true });
  publish(400, [], [idle, scheduled]);
  const pausedIdle = await openDelivery(idle);
  check(choice(pausedIdle, "next")?.textContent?.includes("Queue stays paused"), "Paused drain does not masquerade as Send now");
  await closeMenu();
  setSession({ paused: false });
  const idleRow = await row(idle);
  const direct = await until(() => {
    const button = idleRow.querySelector<HTMLButtonElement>('[data-desktop-item-action="default"]');
    return button && button.getAttribute("aria-haspopup") !== "menu" && button;
  }, "idle direct Send");
  check(direct.querySelector('[data-testid="SendIcon"]'), "Idle draft has Send primary");
  tapDraftDelivery(direct);
  // A paired compatibility click must not deliver twice.
  direct.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
  await confirmPromotion(idle, false, 3);
  check(!document.querySelector('[data-delivery-picker]'), "Idle direct Send needs no picker");
  check(draftText(container).includes("Independent unsent prompt"), "Idle Send retains Composer text");
  check(!sent.some(frame => ["move_draft", "add_draft", "schedule_draft", "remove_draft", "submit"].includes(frame.type)), "Delivery uses activation, not copy/send/delete or retired actions");

  fixtureSessions = initialSessions;
  liveSocket.publish({ type: "sessions", sessions: fixtureSessions });
  publish(500, [], []);
  return "Mobile drafts: Send promotes the original directly or via Queue first / target-fenced wrap-up; Copy protects the Composer; scheduled rows offer only Remove";
}

export async function runComposerSurfacesBrowserConformance(): Promise<string[]> {
  const sent: FixtureCommand[] = [];
  installFakes(sent);
  resetProviderCatalog();
  await loadProviderCatalog();
  const passed: string[] = [];

  // Desktop: the pruned Prompt toolbar and the delivery picker's Stop.
  const desktop = mount("desktop", "1280px");
  (await until(
    () => [...desktop.container.querySelectorAll<HTMLElement>("[data-desktop-session-row]")].find((row) => row.textContent?.includes("Surface session")),
    "session row",
  )).click();
  await typeDraft(desktop.container, "surface check");
  check(!desktop.container.querySelector("[data-composer-action=schedule], [data-composer-action=draft]"), "Desktop Prompt has no Schedule or Draft action");
  check(
    desktop.container.querySelector('[data-composer-action="save-draft"]:not(:disabled)') &&
      !desktop.container.querySelector('[data-composer-action="overflow"]'),
    "Desktop Prompt exposes direct Save to Draft and no action overflow",
  );
  passed.push("Desktop Prompt keeps direct saving, no redundant delivery menu and no scheduled sending");
  (await until(() => desktop.container.querySelector<HTMLElement>("[data-composer-action=send]:not([disabled])"), "send action")).click();
  const picker = await until(() => document.querySelector<HTMLElement>("[aria-label='Choose delivery']"), "delivery picker");
  picker.dispatchEvent(new KeyboardEvent("keydown", {
    key: ".",
    code: "Period",
    metaKey: isMac,
    ctrlKey: !isMac,
    bubbles: true,
    cancelable: true,
  }));
  const stop = await until(
    () => [...document.querySelectorAll<HTMLElement>('[data-ui-overlay="confirm"]')]
      .find((overlay) => overlay.textContent?.includes("Stop current turn?")),
    "stop confirmation",
  );
  await gone(() => document.querySelector("[aria-label='Choose delivery']"), "delivery picker");
  const confirm = [...stop.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.trim().startsWith("Stop"));
  check(confirm, "stop confirmation button");
  confirm.click();
  await gone(() => document.querySelector('[data-ui-overlay="confirm"]'), "stop confirmation");
  check(sent.some((frame) => frame.type === "cancel" && frame.session_id === SESSION), "confirming Stop cancels the turn");
  passed.push("Delivery picker Stop replaces the picker with the stop confirmation, which cancels the turn");
  desktop.root.unmount();
  desktop.container.remove();

  passed.push(await compactionMeter("desktop"));
  passed.push(await compactionMeter("touch"));

  // Mobile: clear-composer button is gone, and the fork branch switcher sits at the end with GitForkIcon.
  const mobile = mount("touch", "390px");
  const actionTrack = await until(
    () => mobile.container.querySelector<HTMLElement>("[data-mobile-scrollable-actions='true']"),
    "mobile composer action track",
  );
  check(!mobile.container.querySelector("[aria-label='clear composer']"), "Clear composer button is removed");
  const branchButton = await until(
    () => actionTrack.querySelector<HTMLElement>("[data-mobile-branch-switcher]"),
    "mobile branch switcher button",
  );
  check(!actionTrack.querySelector("[aria-label='schedule send'], [aria-label='save as draft']"), "Mobile action track omits retired actions");
  const actionButtons = [...actionTrack.querySelectorAll<HTMLElement>("button")];
  check(actionButtons.at(-1) === branchButton, "Branch switcher is the last button in the mobile composer action row");
  check(branchButton.querySelector("[data-icon='git-fork']") !== null, "Branch switcher renders the GitFork icon");
  branchButton.click();
  const branchSheet = await until(() => dialogTitled("Branches & lineage"), "branches and lineage sheet");
  const closeBranches = await until(
    () => [...branchSheet.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.getAttribute("aria-label") === "Close" || button.textContent?.trim() === "Close"),
    "branches sheet close button",
  );
  closeBranches.click();
  await gone(() => dialogTitled("Branches & lineage"), "branches and lineage sheet");
  passed.push("Mobile composer omits Clear composer and places the GitFork branch switcher last");

  (await until(() => mobile.container.querySelector<HTMLElement>("[aria-label='clear conversation']:not([disabled])"), "clear conversation button")).click();
  const context = await until(() => document.querySelector<HTMLElement>("[role=dialog]"), "context confirmation");
  const cancel = byText("[role=dialog] button", "Cancel");
  check(cancel, "context confirmation cancel");
  cancel.click();
  await gone(() => context.isConnected && document.querySelector("[role=dialog]"), "context confirmation");
  check(!sent.some((frame) => frame.type === "reset" || frame.type === "clear_context"), "cancelling sends no context action");
  passed.push("Mobile clear-conversation confirmation opens and Cancel closes it without a request");

  // Full-screen is a flag beside the slot: expanding carries the inline draft
  // in, collapsing carries the edited draft back to the inline editor.
  await typeDraft(mobile.container, "fullscreen draft");
  (await until(() => mobile.container.querySelector<HTMLElement>("[aria-label='fullscreen editor']"), "fullscreen button")).click();
  const sheet = () => document.querySelector<HTMLElement>("[aria-label='Fullscreen message editor']");
  const fullscreen = await until(sheet, "fullscreen editor");
  await until(() => draftText(fullscreen).includes("fullscreen draft"), "the draft carried into full-screen");
  check(!fullscreen.querySelector("[aria-label='Schedule send'], [aria-label='Save as draft']"), "Fullscreen editor has no removed delivery actions");
  const fullscreenEditor = editorIn(fullscreen)!;
  fullscreenEditor.focus();
  document.execCommand("insertText", false, " edited");
  (await until(() => fullscreen.querySelector<HTMLElement>("[data-testid=CloseFullscreenIcon]")?.closest<HTMLElement>("button"), "collapse button")).click();
  await gone(sheet, "fullscreen editor");
  await until(() => draftText(mobile.container).includes("edited"), "the edit carried back inline");
  passed.push("Full-screen editor: expanding carries the draft in, collapsing carries the edit back inline");

  const customize = await until(
    () => mobile.container.querySelector<HTMLElement>("[data-mobile-focus-format-row] [data-testid=TuneIcon]")?.closest<HTMLElement>("button"),
    "customize toolbar button",
  );
  customize.click();
  const toolbarSheet = () => document.querySelector<HTMLElement>("[aria-label='Toolbar options']");
  await until(toolbarSheet, "toolbar options sheet");
  const closeSheet = await until(() => toolbarSheet()?.querySelector<HTMLElement>("[aria-label=Close]"), "toolbar sheet close");
  closeSheet.click();
  await gone(toolbarSheet, "toolbar options sheet");
  passed.push("Mobile toolbar options open from the format row and Close dismisses them");

  passed.push(await checkMobileDraftDelivery(mobile.container, sent));
  mobile.root.unmount();
  mobile.container.remove();

  // A long question beside a plan, answered on the software keyboard: the
  // card owns the stack, stays whole inside the visible area, and the stack
  // returns when the keyboard leaves.
  const question = await mountQuestionScenario(300);
  const inside = (g: ReturnType<typeof questionGeometry>, label: string, minTop: number) => {
    check(g.card.top >= minTop, `${label}: the card starts below ${minTop}px (${g.card.top})`);
    check(g.card.bottom <= g.visibleBottom + 1, `${label}: the card ends above the keyboard (${g.card.bottom} > ${g.visibleBottom})`);
    check(g.heading.top >= g.card.top && g.heading.bottom <= g.card.bottom, `${label}: the heading is inside the card`);
    check(g.submit.top >= g.card.top && g.submit.bottom <= g.card.bottom, `${label}: Submit is inside the card`);
  };
  const other = await until(
    () => question.card.querySelector<HTMLElement>("textarea:not([aria-hidden])"),
    "the Other answer field",
  );
  other.focus();
  await until(() => question.card.getAttribute("data-answer-keyboard") === "true", "the answer keyboard layout");
  await delay(100);
  const typing = questionGeometry(question.container);
  inside(typing, "typing an answer", 59); // the status strip floats over the top edge
  check(!typing.plan.shown && !typing.primary.shown, "Plan and the Composer give way to the card while its answer is typed");
  question.keyboard.cover(0);
  other.blur();
  await until(() => question.card.getAttribute("data-answer-keyboard") !== "true", "the answer keyboard layout to end");
  await delay(100);
  const resting = questionGeometry(question.container);
  inside(resting, "keyboard closed", 0);
  check(resting.plan.shown && resting.primary.shown, "Plan and the Composer return when the keyboard leaves");
  question.teardown();
  passed.push("A long question stays whole above the keyboard and owns the stack only while its answer is typed");

  // A running tool card animates paint-only properties (backgroundPosition sheen
  // + strokeDashoffset ring). An opacity or transform animation makes it an iOS
  // compositor layer that was left painted one row low, over the activity row
  // beneath it, once that row changed height.
  const tail = await mountRunningToolScenario();
  const running = runningToolGeometry(tail.container);
  check(
    running.animated !== null &&
      running.animated.some((property: string) =>
        property === "backgroundPositionX" || property === "backgroundPosition" || property === "backgroundColor"
      ),
    `the running card animates paint-only sheen (${String(running.animated)})`,
  );
  check(!running.animated.some((property: string) => ["opacity", "transform", "filter", "backdropFilter"].includes(property)), `the breath stays off the compositor (${running.animated.join(",")})`);
  check(running.opacity === "1", `the card itself is never dimmed (${running.opacity})`);
  checkActivityGap(running, "touch");
  tail.teardown();
  const desktopTail = await mountRunningToolScenario("desktop");
  const desktopRunning = runningToolGeometry(desktopTail.container);
  check(
    desktopRunning.nonSpinnerAnimated !== null &&
      desktopRunning.nonSpinnerAnimated.some((property: string) =>
        property === "backgroundPositionX" || property === "backgroundPosition" || property === "backgroundColor"
      ),
    `the desktop running card animates paint-only sheen (${String(desktopRunning.nonSpinnerAnimated)})`,
  );
  check(
    !desktopRunning.nonSpinnerAnimated.some((property: string) =>
      ["opacity", "transform", "filter", "backdropFilter"].includes(property)
    ),
    `the desktop running card surface stays off the compositor (${desktopRunning.nonSpinnerAnimated.join(",")})`,
  );
  check(desktopRunning.opacity === "1", `the desktop card itself is never dimmed (${desktopRunning.opacity})`);
  checkActivityGap(desktopRunning, "desktop");
  desktopTail.teardown();
  passed.push("A running tool card breathes off the compositor on Mobile and Desktop and leaves activity clearance on both layouts");

  // Back to Prompt (refusedMessage.ts): a refused message returns to the real
  // Composer with its image as an inline thumbnail where it was sent.
  // The preceding independent fixture scenarios no longer park/consume the
  // typed prompt as a side effect. Start this recovery scenario empty.
  setDraft(SESSION, { text: "", attachments: [] });
  const putBack = mount("desktop", "1200px");
  await until(() => editorIn(putBack.container), "the Desktop composer");
  const { draft } = await draftFromBlocks([
    { type: "text", text: "put back " },
    {
      type: "image",
      mimeType: "image/png",
      data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==",
    },
    { type: "text", text: " with its image" },
  ]);
  composePendingPrompt(SESSION, draft);
  await until(
    () => putBack.container.querySelector(".cm-content img.cm-inline-image"),
    "the put-back image thumbnail",
  );
  check(
    draftText(putBack.container).startsWith("put back ") &&
      draftText(putBack.container).includes(" with its image"),
    `the put-back text is in the Composer (${draftText(putBack.container)})`,
  );
  putBack.root.unmount();
  putBack.container.remove();
  passed.push("Back to Prompt returns a refused message to the real Composer with its image inline");

  // "New session here" from a folder's menu: the menu must be gone before the
  // opener claims the keyboard, or its focus restore blurs the claim inside
  // the same tap and Create opens with a caret but no keyboard.
  const filed = mount("touch", "390px");
  await until(() => editorIn(filed.container) && liveSocket, "the Mobile composer");
  liveSocket?.publish({
    type: "sync_patch",
    state: "folders",
    version: 1,
    value: { folders: [{ id: "f1", name: "Project", parent: null, project: null, position: 0 }], placement: { [SESSION]: "f1" } },
    confirmed: [],
    resync: true,
  });
  const kebab = await until(() => filed.container.querySelector<HTMLElement>("[aria-label='folder actions Project']"), "the folder actions button");
  kebab.focus();
  kebab.click();
  const item = await until(() => byText("[role=menuitem]", "New session here"), "the New session here item");
  item.click();
  const claim = document.activeElement;
  check(
    claim instanceof HTMLInputElement && claim.getAttribute("aria-hidden") === "true" && !claim.closest("[role=dialog]"),
    `the keyboard claim keeps focus through the tap (${String(claim?.tagName)} ${claim?.getAttribute("aria-label") ?? ""})`,
  );
  const titleField = await until(() => document.querySelector<HTMLInputElement>("[role=dialog] input[type=text], [role=dialog] input:not([type])"), "the Create title field");
  await until(() => document.activeElement === titleField, "focus to transfer to the Create title");
  filed.root.unmount();
  filed.container.remove();
  passed.push("New session here from a folder menu keeps the keyboard claim until Create's title takes focus");

  // Desktop: the exterior ContextDock has no layout footprint,
  // dual-MIME Copy (HTML + clean plain),
  // verbatim Copy as Markdown, streaming exclusion, and Conversation Vim y / Y.
  {
    const writtenPlain: string[] = [];
    const writtenHtml: string[] = [];
    const writtenRaw: string[] = [];
    const origClipboard = navigator.clipboard;
    const origClipboardItem = globalThis.ClipboardItem;
    class StubClipboardItem {
      readonly map: Record<string, Blob>;
      constructor(map: Record<string, Blob>) { this.map = map; }
    }
    Object.defineProperty(globalThis, "ClipboardItem", { value: StubClipboardItem, configurable: true });
    Object.defineProperty(navigator, "clipboard", {
      value: {
        write: async (items: StubClipboardItem[]) => {
          for (const entry of items) {
            if (entry.map["text/plain"]) writtenPlain.push(await entry.map["text/plain"].text());
            if (entry.map["text/html"]) writtenHtml.push(await entry.map["text/html"].text());
          }
        },
        writeText: async (text: string) => { writtenRaw.push(text); },
      },
      configurable: true,
    });
    const tallMarkdown = [
      "### Architecture Summary",
      "",
      "- **Core**: inspect [App.tsx](file:///home/draven/App.tsx) and [Docs](https://example.com/docs)",
      "",
      "| Tool | Mechanism |",
      "| --- | --- |",
      "| **Matrix** | `MessageWithActions` |",
      "",
      ...Array.from({ length: 24 }, (_, idx) => `Paragraph line ${String(idx + 1)} with \`snake_case_${String(idx)}\` detail.`),
    ].join("\n");
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;inset:0;width:900px;height:720px;overflow:auto;z-index:1000;background:var(--cb-surface-canvas);";
    document.body.appendChild(host);
    const copyRoot = createRoot(host);
    try {
      const tallItem = { key: "m-tall", kind: "message" as const, role: "assistant" as const, chunks: [{ type: "text" as const, text: tallMarkdown }] };
      const streamItem = { key: "m-stream", kind: "message" as const, role: "assistant" as const, chunks: [{ type: "text" as const, text: "Still generating..." }] };
      const userItem = { key: "m-user", kind: "message" as const, role: "user" as const, chunks: [{ type: "text" as const, text: "Check **this** prompt" }] };
      flushSync(() => {
        copyRoot.render(
          <BrowserProductTheme>
            <SurfaceProvider>
              <DesktopWorkspaceProvider>
                <DesktopCommandProvider>
                  <div
                    data-desktop-pane="conversation"
                    data-desktop-region="conversation.transcript"
                    data-desktop-navigation="scroll"
                    style={{ height: 680, overflow: "auto", padding: 24, display: "flex", flexDirection: "column", gap: 16 }}
                  >
                    <div data-desktop-transcript-scroller="" style={{ display: "flex", flexDirection: "column", gap: 64, minHeight: 0, overflowY: "auto" }}>
                      <div data-key="m-user" data-desktop-item="m-user" tabIndex={-1} style={{ flexShrink: 0, display: "flex", flexDirection: "column" }}>
                        <MessageWithActions item={userItem} sessionId={SESSION} streaming={false} desktop>
                          <MessageBubble role="user" chunks={userItem.chunks} provider="codex" desktop />
                        </MessageWithActions>
                      </div>
                      <div data-key="m-tall" data-desktop-item="m-tall" tabIndex={-1} style={{ flexShrink: 0 }}>
                        <MessageWithActions item={tallItem} sessionId={SESSION} streaming={false} desktop>
                          <MessageBubble role="assistant" chunks={tallItem.chunks} provider="codex" desktop />
                        </MessageWithActions>
                      </div>
                      <div data-key="m-stream" data-desktop-item="m-stream" tabIndex={-1} style={{ flexShrink: 0 }}>
                        <MessageWithActions item={streamItem} sessionId={SESSION} streaming desktop>
                          <MessageBubble role="assistant" chunks={streamItem.chunks} streaming provider="codex" desktop />
                        </MessageWithActions>
                      </div>
                    </div>
                  </div>
                </DesktopCommandProvider>
              </DesktopWorkspaceProvider>
            </SurfaceProvider>
          </BrowserProductTheme>,
        );
      });
      // Streaming message never mounts a copy wrapper or action bar
      check(!host.querySelector('[data-message-copy-id$=":m-stream"]'), "streaming message omits copy wrapper");
      const tallWrap = await until(() => host.querySelector<HTMLElement>('[data-message-copy-id$=":m-tall"]'), "tall assistant copy wrapper");
      const userWrap = await until(() => host.querySelector<HTMLElement>('[data-message-copy-id$=":m-user"]'), "user copy wrapper");
      const tallRow = tallWrap.closest<HTMLElement>("[data-key]")!;
      const userRow = userWrap.closest<HTMLElement>("[data-key]")!;
      check(!document.querySelector("[data-ui-context-dock]"), "no idle Desktop action portal");
      // The real Markdown renderer is lazy; measure the settled message,
      // not the plaintext loading placeholder before its table/styles mount.
      await until(() => tallWrap.querySelector("table"), "rendered message table");
      await delay(120);
      const dockFor = (row: HTMLElement) => {
        const id = row.querySelector<HTMLElement>("[data-ui-context-dock-anchor]")?.dataset.uiContextDockId;
        const dock = document.querySelector<HTMLElement>(`[data-ui-context-dock="focus"][data-ui-context-dock-id="${id}"]`);
        return dock && getComputedStyle(dock).visibility === "visible" ? dock : null;
      };
      const focusDock = async (row: HTMLElement) => {
        flushSync(() => row.focus({ preventScroll: true }));
        return until(() => dockFor(row), `focused exterior dock ${row.dataset.key}`);
      };
      const before = tallRow.getBoundingClientRect();
      const dock = await focusDock(tallRow);
      const after = tallRow.getBoundingClientRect();
      const dockRect = dock.getBoundingClientRect();
      check(dockRect.bottom <= after.top || dockRect.top >= after.bottom, "dock must not occlude the target");
      check(Math.abs(before.height - after.height) < 0.1 && Math.abs(before.width - after.width) < 0.1, `dock changed message geometry (${before.width}×${before.height} → ${after.width}×${after.height})`);
      check(dock.querySelectorAll("button").length === 2 && [...dock.querySelectorAll("button")].every((b) => b.tabIndex === -1 && !b.hasAttribute("title")), "one action band, no nested tooltip or hidden Tab stops");
      // Wait for the actual new owner, not the still-mounted previous
      // portal during React's batched focus transfer.
      flushSync(() => userRow.focus({ preventScroll: true }));
      await until(() => document.activeElement === userRow, "sibling keyboard focus");
      await focusDock(tallRow);
      const action = (key: string) => dockFor(tallRow)?.querySelector<HTMLButtonElement>(`[data-ui-context-dock-action="${key}"]`) ?? null;

      // Click Copy -> writes dual text/html + clean text/plain and flips to Copied
      const copyBtn = await until(() => action("y"), "Copy action");
      copyBtn.click();
      await until(() => writtenPlain.length === 1 && writtenHtml.length === 1, "dual-MIME Copy write");
      check(writtenHtml[0]!.includes("<table") && writtenHtml[0]!.includes("<code>App.tsx</code>") && !writtenHtml[0]!.includes("file:///"), `clean HTML clipboard (${writtenHtml[0]!.slice(0, 120)})`);
      check(writtenPlain[0]!.includes("Matrix\tMessageWithActions") && !writtenPlain[0]!.includes("###"), `clean plain text clipboard (${writtenPlain[0]!.slice(0, 120)})`);
      await until(() => action("y")?.getAttribute("aria-label")?.includes("Copied") === true, "Copied button confirmation");

      // Click Markdown -> writes verbatim raw Markdown
      const mdBtn = await until(() => action("Y"), "Markdown action");
      mdBtn.click();
      await until(() => writtenRaw.length === 1, "raw Markdown clipboard write");
      check(writtenRaw[0] === tallMarkdown, "Copy as Markdown preserves exact raw Markdown source");

      // Conversation Vim y / Y yanks focused/viewport message without needing bottom scroll
      const convRegion = host.querySelector<HTMLElement>('[data-desktop-region="conversation.transcript"]')!;
      convRegion.tabIndex = -1;
      convRegion.focus();
      await delay(50);
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "y", code: "KeyY", bubbles: true, cancelable: true }));
      await until(() => writtenPlain.length === 2, "Vim y yank write");
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Y", code: "KeyY", shiftKey: true, bubbles: true, cancelable: true }));
      await until(() => writtenRaw.length === 2, "Vim Y Markdown yank write");
      check(writtenRaw[1] === tallMarkdown, "Vim Y yanks verbatim Markdown of viewport-anchored reply");
    } finally {
      copyRoot.unmount();
      host.remove();
      Object.defineProperty(navigator, "clipboard", { value: origClipboard, configurable: true });
      Object.defineProperty(globalThis, "ClipboardItem", { value: origClipboardItem, configurable: true });
    }
    passed.push("Desktop message ContextDock stays exterior and responds to Copy/Markdown and Vim y/Y");
  }

  // Hidden Copy + Copy as Markdown (Mobile): zero chrome at rest, no Fork chrome,
  // long-press/drag/link taps stay native, stationary prose tap pops clamped floating pill.
  {
    const writtenPlain: string[] = [];
    const writtenRaw: string[] = [];
    const origClipboard = navigator.clipboard;
    const origClipboardItem = globalThis.ClipboardItem;
    class StubClipboardItem {
      readonly map: Record<string, Blob>;
      constructor(map: Record<string, Blob>) { this.map = map; }
    }
    Object.defineProperty(globalThis, "ClipboardItem", { value: StubClipboardItem, configurable: true });
    Object.defineProperty(navigator, "clipboard", {
      value: {
        write: async (items: StubClipboardItem[]) => {
          for (const entry of items) {
            if (entry.map["text/plain"]) writtenPlain.push(await entry.map["text/plain"].text());
          }
        },
        writeText: async (text: string) => { writtenRaw.push(text); },
      },
      configurable: true,
    });
    closeMobileMessageActions();
    const host = document.createElement("div");
    host.style.cssText = "position:fixed;left:0;top:0;width:390px;height:780px;overflow:auto;z-index:2000;background:#fff;padding:16px;";
    document.body.appendChild(host);
    const mobileRoot = createRoot(host);
    try {
      const mobileItem = {
        key: "m-mob",
        kind: "message" as const,
        role: "assistant" as const,
        chunks: [{ type: "text" as const, text: "Tap **prose** or open [Example](https://example.com)" }],
      };
      flushSync(() => {
        mobileRoot.render(
          <BrowserProductTheme>
            <SurfaceProvider>
              <MessageWithActions item={mobileItem} sessionId={SESSION} streaming={false} desktop={false}>
                <MessageBubble role="assistant" chunks={mobileItem.chunks} provider="codex" desktop={false} />
              </MessageWithActions>
            </SurfaceProvider>
          </BrowserProductTheme>,
        );
      });
      const wrap = await until(() => host.querySelector<HTMLElement>('[data-message-copy-id$=":m-mob"]'), "mobile message wrapper");
      check(!document.querySelector('[data-message-action-bar]'), "Mobile keeps zero action chrome at rest");
      check(!document.querySelector('[data-fork-from-here]'), "Mobile never renders inline Fork chrome");

      // Secondary mouse/trackpad click must NOT open Mobile copy pill
      wrap.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, isPrimary: true, pointerId: 9, pointerType: "mouse", button: 2, clientX: 160, clientY: 180 }));
      wrap.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, isPrimary: true, pointerId: 9, pointerType: "mouse", button: 2, clientX: 160, clientY: 180 }));
      await delay(30);
      check(!document.querySelector('[data-message-action-bar="mobile"]'), "secondary button click never opens Mobile copy pill");

      // Drag (>10px) must NOT open pill
      wrap.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, isPrimary: true, pointerId: 1, pointerType: "touch", clientX: 120, clientY: 160 }));
      wrap.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, isPrimary: true, pointerId: 1, pointerType: "touch", clientX: 120, clientY: 195 }));
      wrap.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, isPrimary: true, pointerId: 1, pointerType: "touch", clientX: 120, clientY: 195 }));
      await delay(40);
      check(!document.querySelector('[data-message-action-bar="mobile"]'), "scroll/drag gesture does not open Mobile copy pill");

      // Long-press (>450ms) must NOT hijack native iOS text selection
      wrap.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, isPrimary: true, pointerId: 2, pointerType: "touch", clientX: 120, clientY: 160 }));
      await delay(500);
      wrap.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, isPrimary: true, pointerId: 2, pointerType: "touch", clientX: 120, clientY: 160 }));
      await delay(40);
      check(!document.querySelector('[data-message-action-bar="mobile"]'), "long-press preserves native selection without popping copy pill");

      // Stationary tap on prose opens portaled viewport-clamped Mobile pill
      wrap.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, isPrimary: true, pointerId: 3, pointerType: "touch", clientX: 160, clientY: 180 }));
      wrap.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, isPrimary: true, pointerId: 3, pointerType: "touch", clientX: 160, clientY: 180 }));
      const mobileBar = await until(() => document.querySelector<HTMLElement>('[data-message-action-bar="mobile"]'), "Mobile floating copy pill");
      const barRect = mobileBar.getBoundingClientRect();
      check(barRect.left >= 12 && barRect.right <= window.innerWidth - 12 && barRect.top >= 56, `Mobile floating pill stays clamped inside viewport (${JSON.stringify(barRect)})`);
      const parseMobileAlpha = (paint: string): number => {
        // Chrome serializes semantic color-mix paints as oklch(... / a).
        // Keep the same alpha threshold; accept CSS Color 4 serialization.
        const m = paint.match(/\/\s*([\d.]+)(%)?\)$/) ??
          paint.match(/rgba\([^,]+,[^,]+,[^,]+,\s*([\d.]+)\)/);
        return m ? Number(m[1]) / (m[2] === "%" ? 100 : 1) : 1;
      };
      const mobileDivider = mobileBar.querySelector<HTMLElement>('[data-message-action-divider]')!;
      check(
        parseMobileAlpha(getComputedStyle(mobileDivider).backgroundColor) <= 0.25 &&
          Math.round(mobileDivider.getBoundingClientRect().height) <= 18,
        `Mobile floating pill divider stays subtle centered hairline (${getComputedStyle(mobileDivider).backgroundColor}, h=${mobileDivider.getBoundingClientRect().height})`,
      );
      await delay(160);
      const settledRect = mobileBar.getBoundingClientRect();
      check(
        settledRect.left >= 12 && settledRect.right <= window.innerWidth - 12 && settledRect.top >= 56 && settledRect.height <= 44,
        `Mobile floating pill stays compact and viewport-clamped after animation (${JSON.stringify(settledRect)})`,
      );
      for (const btn of mobileBar.querySelectorAll<HTMLButtonElement>("button")) {
        const h = Math.round(btn.getBoundingClientRect().height);
        check(h >= 40, `Mobile copy pill button preserves 40px touch floor (${btn.textContent}: ${h}px)`);
      }

      // Tap Markdown -> writes exact raw Markdown and auto-dismisses
      const mdBtn = mobileBar.querySelector<HTMLButtonElement>('[data-message-copy="markdown"]')!;
      mdBtn.click();
      await until(() => writtenRaw.length === 1, "Mobile Markdown clipboard write");
      check(writtenRaw[0] === "Tap **prose** or open [Example](https://example.com)", "Mobile Copy as Markdown writes exact source");
      await gone(() => document.querySelector('[data-message-action-bar="mobile"]'), "Mobile copy pill after copy");

      // Re-open and verify horizontal swipe drag (>10px) dismisses open pill
      wrap.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, isPrimary: true, pointerId: 10, pointerType: "touch", clientX: 160, clientY: 180 }));
      wrap.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, isPrimary: true, pointerId: 10, pointerType: "touch", clientX: 160, clientY: 180 }));
      await until(() => document.querySelector<HTMLElement>('[data-message-action-bar="mobile"]'), "Mobile pill open before swipe");
      wrap.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, isPrimary: true, pointerId: 11, pointerType: "touch", clientX: 160, clientY: 180 }));
      wrap.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, isPrimary: true, pointerId: 11, pointerType: "touch", clientX: 195, clientY: 180 }));
      await gone(() => document.querySelector('[data-message-action-bar="mobile"]'), "Mobile pill dismissed on horizontal drag");

      // Re-open and verify horizontal swipe starting on a LINK inside the bubble also dismisses pill (no lingering over drawer)
      wrap.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, isPrimary: true, pointerId: 12, pointerType: "touch", clientX: 160, clientY: 180 }));
      wrap.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, isPrimary: true, pointerId: 12, pointerType: "touch", clientX: 160, clientY: 180 }));
      await until(() => document.querySelector<HTMLElement>('[data-message-action-bar="mobile"]'), "Mobile pill open before link swipe");
      const linkInBubble = wrap.querySelector<HTMLAnchorElement>("a")!;
      check(Boolean(linkInBubble), "mobile bubble contains link");
      linkInBubble.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, isPrimary: true, pointerId: 13, pointerType: "touch", clientX: 160, clientY: 180 }));
      linkInBubble.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, isPrimary: true, pointerId: 13, pointerType: "touch", clientX: 200, clientY: 180 }));
      await gone(() => document.querySelector('[data-message-action-bar="mobile"]'), "Mobile pill dismissed when swiping from link");

      // Re-open and verify Copy + Escape dismiss
      wrap.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, isPrimary: true, pointerId: 4, pointerType: "touch", clientX: 160, clientY: 180 }));
      wrap.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, isPrimary: true, pointerId: 4, pointerType: "touch", clientX: 160, clientY: 180 }));
      const mobileBar2 = await until(() => document.querySelector<HTMLElement>('[data-message-action-bar="mobile"]'), "Mobile pill reopen");
      mobileBar2.querySelector<HTMLButtonElement>('[data-message-copy="rich"]')!.click();
      await until(() => writtenPlain.length === 1, "Mobile Copy rich/plain write");
      check(writtenPlain[0]!.includes("Tap prose or open Example (https://example.com/)"), `Mobile Copy strips Markdown (${writtenPlain[0]})`);
    } finally {
      closeMobileMessageActions();
      mobileRoot.unmount();
      host.remove();
      Object.defineProperty(navigator, "clipboard", { value: origClipboard, configurable: true });
      Object.defineProperty(globalThis, "ClipboardItem", { value: origClipboardItem, configurable: true });
    }
    passed.push("Mobile hidden message Copy/Markdown keeps zero rest chrome, preserves long-press selection, and copies from stationary tap pill");
  }

  return passed;
}

/** Focused regression for delivery pruning, with the real product surfaces
 * and mock Controller data. The observer pauses at stable screenshot points. */
export async function runPrunedPromptConformance(
  surface: "desktop" | "touch",
  observe: (stage: string) => Promise<void> = async () => {},
): Promise<string[]> {
  const sent: FixtureCommand[] = [];
  installFakes(sent);
  resetProviderCatalog();
  await loadProviderCatalog();
  const { root, container } = mount(surface, surface === "desktop" ? "1280px" : "390px");
  const desktop = surface === "desktop";
  const results: string[] = [];
  const retired = /schedule send|schedule prompt|save as (session )?draft|new (session )?draft|enqueue draft|move to session|copy to session/i;
  const assertClean = (scope: ParentNode) => {
    for (const button of scope.querySelectorAll<HTMLElement>("button, [role=menuitem]")) {
      check(!retired.test(button.getAttribute("aria-label") ?? button.textContent ?? ""), "Retired action remains: " + button.outerHTML.slice(0, 200));
    }
  };
  const click = async (selector: string) =>
    (await until(() => container.querySelector<HTMLElement>(selector), selector)).click();
  try {
    if (desktop) {
      (await until(
        () => [...container.querySelectorAll<HTMLElement>("[data-desktop-session-row]")].find(row => row.textContent?.includes("Surface session")),
        "Desktop session row",
      )).click();
    }
    await typeDraft(container, "Continue with the next step.");
    const draftsChip = container.querySelector('[data-composer-action="companion-drafts"]');
    check(desktop ? draftsChip?.textContent === "0D" : !draftsChip, "Only Desktop shows the zero-count Drafts companion");
    check(!container.querySelector('[data-mobile-pending-panel="draft"]'), "Empty drafts must not have a panel");
    assertClean(container);
    await observe("prompt");
    if (desktop) {
      check(!container.querySelector('[data-composer-action="overflow"]'), "No prompt action overflow");
      check(container.querySelector('[data-composer-action="save-draft"]:not(:disabled)'), "Save to Draft is promoted");
    } else {
      await click("[aria-label='fullscreen editor']");
      const full = await until(() => document.querySelector<HTMLElement>("[aria-label='Fullscreen message editor']"), "fullscreen editor");
      assertClean(full);
      check(draftText(full).includes("Continue with the next step."), "Fullscreen keeps text");
      await observe("fullscreen");
      (await until(() => full.querySelector<HTMLElement>("[data-testid=CloseFullscreenIcon]")?.closest<HTMLElement>("button"), "collapse control")).click();
      await gone(() => document.querySelector("[aria-label='Fullscreen message editor']"), "fullscreen");
      await until(() => draftText(container).includes("Continue with the next step."), "collapsed prompt");
    }
    results.push("No retired delivery action in the normal prompt or secondary chrome");

    // Seed a live queued row to make Queue first meaningful, and legacy
    // parked/scheduled rows to exercise delivery, recovery and the read-only schedule.
    check(liveSocket, "Fixture socket");
    liveSocket.publish({
      type: "sync_patch", state: `queue:${SESSION}`, version: 1, confirmed: [], resync: true,
      value: {
        queue: [{ id: "first-queued", text: "Already queued", content: [{ type: "text", text: "Already queued" }] }],
        drafts: [
          { id: "legacy-parked", text: "Recovered legacy text", content: [{ type: "text", text: "Recovered legacy text" }] },
          { id: "legacy-scheduled", text: "Legacy scheduled text", content: [{ type: "text", text: "Legacy scheduled text" }],
            schedule: { fire_at_ms: Date.now() + 3600000, delivery: "back" } },
        ],
      },
    });
    await until(() => desktop
      ? container.querySelector('[data-composer-action="companion-drafts"]')?.textContent === "2D"
      : container.querySelector('[data-mobile-pending-panel="draft"]'), "legacy recovery");
    await click(desktop ? '[data-composer-action="send"]:not([disabled])' : '[aria-label="Choose delivery"]:not([disabled])');
    const delivery = await until(() => document.querySelector<HTMLElement>("[data-delivery-picker=true]"), "normal delivery picker");
    await until(() => delivery.querySelector('[data-delivery-command="steer"]:not([aria-disabled=true])'), "Steer available");
    for (const id of ["next", "front", "pause", "steer"]) {
      check(delivery.querySelector(`[data-delivery-command="${id}"]:not([aria-disabled=true])`), `Missing normal delivery choice ${id}`);
    }
    assertClean(delivery);
    await observe("delivery");
    [...document.querySelectorAll<HTMLElement>(".MuiBackdrop-root")].at(-1)?.click();
    await gone(() => document.querySelector("[data-delivery-picker=true]"), "delivery picker");
    check(draftText(container).includes("Continue with the next step."), "Cancel keeps the current prompt");
    results.push("Steer, Next turn, Queue first and Send & pause remain enabled in the real delivery picker");
    fixtureSessions = fixtureSessions.map(session => session.id === SESSION
      ? { ...session, supports_current_turn: false, wrap_up_steering: true }
      : session);
    liveSocket.publish({ type: "sessions", sessions: fixtureSessions });
    await delay(300);
    await click(desktop ? '[data-composer-action="send"]:not([disabled])' : '[aria-label="Choose delivery"]:not([disabled])');
    const wrap = await until(() => document.querySelector<HTMLElement>('[data-delivery-command="wrap_up"]:not([aria-disabled=true])'), "Wrap up & send next");
    check(wrap.textContent?.includes("Wrap up"), "Wrap-up remains a delivery choice");
    await observe("wrap-up");
    [...document.querySelectorAll<HTMLElement>(".MuiBackdrop-root")].at(-1)?.click();
    await gone(() => document.querySelector("[data-delivery-picker=true]"), "wrap-up picker");
    results.push("Wrap up & send next remains enabled on the non-steering Provider");


    if (desktop) {
      await click('[data-composer-action="companion-drafts"]');
    } else {
      const disclosure = await until(() => container.querySelector<HTMLButtonElement>('[data-mobile-pending-panel="draft"] [data-mobile-pending-header] button[aria-expanded]'), "legacy recovery disclosure");
      if (disclosure.getAttribute("aria-expanded") === "false") disclosure.click();
      await until(() => container.querySelector('[data-mobile-pending-panel="draft"] [data-mobile-pending-scrollport]'), "expanded legacy recovery");
    }
    const legacy = await until(() => container.querySelector<HTMLElement>(desktop ? '[data-desktop-region="prompt.draft"]:not([hidden])' : '[data-mobile-pending-panel="draft"]'), "recovered draft list");
    await until(() => legacy.textContent?.includes("Legacy scheduled text"), "legacy text");
    if (desktop) {
      const scheduled = await until(() => legacy.querySelector<HTMLElement>('[data-desktop-item="legacy-scheduled"]'), "scheduled row");
      scheduled.focus();
      await delay(150);
      check(!scheduled.querySelector('[data-desktop-item-action="default"], [data-desktop-item-action="edit"], [data-desktop-item-action="copy"]'), "Scheduled row has no direct edit, copy or delivery action");
      check(scheduled.querySelector('[data-desktop-item-action="remove"]'), "Scheduled row can be moved to Trash");
    } else {
      const scheduled = mobileDraftRow(legacy, "Legacy scheduled text");
      check(scheduled, "Scheduled row");
      await checkScheduledMobileDraft(scheduled);
    }
    assertClean(legacy);
    await observe("recovery");
    const parked = desktop
      ? legacy.querySelector<HTMLElement>('[data-desktop-item="legacy-parked"]')
      : mobileDraftRow(legacy, "Recovered legacy text");
    check(parked, "Parked legacy row");
    const primary = parked.querySelector<HTMLElement>('[data-desktop-item-action="default"]');
    check(primary?.querySelector('[data-testid="SendIcon"]'), "Parked row has primary delivery");
    await copyPendingDraft(parked, desktop);
    await until(() => document.body.textContent?.includes("Save or clear the current Composer draft before loading this message."), "nonempty Composer protection");
    check(draftText(container).includes("Continue with the next step."), "Recovery does not overwrite a nonempty Prompt");
    // The Desktop companion replaces (rather than sits beside) the Composer.
    // Return to the visible editor to clear it, then reopen Drafts for Copy.
    if (desktop) await click('[data-composer-action="companion-compose"]');
    await clearFixtureComposer(container);
    if (desktop) {
      await click('[data-composer-action="companion-drafts"]');
      await until(() => !legacy.hidden, "Desktop draft list restored");
    }
    const copySource = desktop
      ? await until(() => legacy.querySelector<HTMLElement>('[data-desktop-item="legacy-parked"]'), "restored parked row")
      : parked;
    await copyPendingDraft(copySource, desktop);
    await until(() => draftText(container).includes("Recovered legacy text"), "recovered copy in normal prompt");
    check(confirmedPending(SESSION)?.drafts.some(row => row.id === "legacy-parked"), "Recovery leaves its source row intact");
    results.push("Legacy scheduled content is read-only; parked text loads as a copy without overwriting or consuming its source");
    check(!sent.some(frame => ["add_draft", "schedule_draft", "activate_draft", "move_draft"].includes(frame.type)), "Copy sends no draft delivery mutations");
    if (!desktop) results.push(await checkMobileDraftDelivery(container, sent));
    return results;
  } finally {
    root.unmount();
    container.remove();
  }
}
