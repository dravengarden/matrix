/** Real Transcript and Composer on both product surfaces over an isolated
 * transport. A Hub-queued head has one home; followers stay in Queue through
 * dispatch, cancellation, pause, and edit/context holds. */
import { Box, CssBaseline } from "@mui/material";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { useRef, useState } from "react";
import { PREFERENCES_CHANGED } from "./aboutPreferences";
import { AppErrorSnackbar } from "./app/AppDialogsHost";
import { BrowserProductTheme } from "./browserProductTheme";
import { ComposerWorkspace } from "./Composer";
import { getActiveSessionId } from "./controlPlane";
import { expandComposerStackPanel } from "./composerStackAccordion";
import { DesktopCommandProvider } from "./desktop/commands/DesktopCommandProvider";
import { DesktopWorkspaceProvider } from "./desktop/DesktopWorkspaceController";
import { setPendingEdit } from "./pendingEditStore";
import { bindProductSyncPrincipal } from "./productSyncIdentity";
import type { Envelope, MachineSummary, SessionMeta, WireQueued } from "./protocol";
import { ComposerRecovery } from "./PutBackButton";
import type { SessionContext } from "./sessionContext";
import { shouldShowSessionErrorSnackbar } from "./sessionErrorNotice";
import { useSessionFocusLifecycle } from "./sessionFocusLifecycle";
import { resolveActiveSession } from "./sessionSelection";
import { openSession, setQueueEditing, useStore } from "./store";
import { classifySurface } from "./surface/profile";
import { SurfaceScope } from "./surface/SurfaceProfile";
import { Transcript } from "./Transcript";
import { OutgoingDeliveryLineView } from "./transcript/OutgoingDeliveryLine";

const PNG =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
const CANCEL = "button[aria-label='Cancel and keep it in Drafts']";
const BUBBLE = "[data-optimistic-user-bubble='outgoing']";
type Surface = "mobile" | "desktop";

function message(id: string, text: string, image = false): WireQueued {
  return {
    id,
    text,
    cmid: `c-${id}`,
    origin: { kind: "owner" },
    content: image ? [{ type: "image", mimeType: "image/png", data: PNG }] : [],
  };
}

function machine(
  connected: boolean,
  lost: "reconnecting" | "offline" = "reconnecting",
): MachineSummary {
  return {
    id: "ovh",
    display_name: "ovh",
    platform: "linux",
    architecture: "x86_64",
    status: connected ? "online" : lost,
    local: false,
    connected,
    schedulable: true,
    workspaces: [],
    components: [],
  } as unknown as MachineSummary;
}

export async function runOutgoingDeliveryBrowserConformance(): Promise<string[]> {
  const originalFetch = globalThis.fetch;
  const originalSocket = globalThis.WebSocket;
  const session: SessionMeta = {
    id: "outgoing",
    title: "Outgoing delivery",
    provider: "example",
    cwd: "/fixture",
    status: "starting",
    machine_id: "ovh",
  };
  let meta = session;
  let queue: WireQueued[] = [];
  let drafts: WireQueued[] = [];
  let editing: string | null = null;
  let editingToken: string | null = null;
  let version = 0;
  let machineRevision = 0;
  let context: SessionContext = {
    revision: 1,
    applied_revision: 1,
    sources: [],
    next_agent: null,
    source_sessions: [],
    delivery: null,
    max_sources: 4,
  };
  const timeline: Envelope[] = [];
  let socket: FixtureSocket | undefined;
  function connectSocket(opened: FixtureSocket): void {
    socket = opened;
  }
  const commands: Array<Record<string, unknown>> = [];
  const check = (ok: unknown, message: string): void => {
    if (!ok) throw new Error(message);
  };
  const until = async (predicate: () => boolean, message: string): Promise<void> => {
    for (let i = 0; i < 200; i++) {
      if (predicate()) return;
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    throw new Error(
      `${message}; commands=${JSON.stringify(commands.map((c) => c.type))}; body=${document.body.textContent?.slice(
        0,
        800,
      )}`,
    );
  };
  const publishQueue = (extra: string[] = []): void => {
    socket?.publish({
      type: "sync_patch",
      state: `queue:${session.id}`,
      version: ++version,
      value: { queue, drafts, editing, editing_token: editingToken },
      confirmed: [...queue, ...drafts].flatMap((row) => (row.cmid ? [row.cmid] : [])).concat(extra),
    });
  };
  const publishSession = (next: SessionMeta): void => {
    meta = next;
    socket?.publish({ type: "sessions", sessions: [meta] });
  };
  const publishMachine = (connected: boolean, lost?: "reconnecting" | "offline"): void => {
    socket?.publish({
      type: "machines",
      revision: ++machineRevision,
      machines: [machine(connected, lost)],
    });
  };
  const stageAgent = (staged: boolean): void => {
    context = {
      ...context,
      revision: context.revision + 1,
      applied_revision: staged ? context.applied_revision : context.revision + 1,
      next_agent: staged
        ? {
            provider: "example",
            provider_account_id: "fixture",
            machine_id: "ovh",
            runtime_machine_id: null,
            cwd: "/fixture",
            preset: null,
          }
        : null,
    };
    globalThis.dispatchEvent(
      new CustomEvent(PREFERENCES_CHANGED, {
        detail: { [`session_context:${session.id}`]: context.revision },
      }),
    );
  };
  class FixtureSocket {
    static OPEN = 1;
    static CONNECTING = 0;
    static CLOSED = 3;
    readyState = 1;
    protocol = "cowboy-sync-v1";
    onopen: (() => void) | null = null;
    onmessage: ((event: { data: string }) => void) | null = null;
    onclose: (() => void) | null = null;
    onerror = null;
    constructor() {
      connectSocket(this);
      setTimeout(() => {
        this.onopen?.();
        publishMachine(true);
        publishSession(meta);
        this.publish({ type: "bootstrap_complete" });
        publishQueue();
      }, 20);
    }
    publish(message: unknown): void {
      this.onmessage?.({ data: JSON.stringify(message) });
    }
    send(data: string): void {
      const command = JSON.parse(data) as Record<string, unknown>;
      commands.push(command);
      if (command.type === "connection_probe") {
        this.publish(command);
        return;
      }
      const extra = typeof command.cmid === "string" ? [command.cmid] : [];
      if (command.type === "queued_to_draft" || command.type === "move_to_draft") {
        const moved = queue.find((row) => row.id === command.id);
        queue = queue.filter((row) => row.id !== command.id);
        if (moved) drafts = [...drafts, moved];
        publishQueue(extra);
      } else if (command.type === "set_queue_editing") {
        editing = typeof command.id === "string" ? command.id : null;
        editingToken = typeof command.token === "string" ? command.token : null;
        publishQueue();
      } else if (command.type === "reorder_queue") {
        const order = command.order as string[];
        queue = [...queue].sort(
          (a, b) =>
            (order.includes(a.id) ? order.indexOf(a.id) : order.length) -
            (order.includes(b.id) ? order.indexOf(b.id) : order.length),
        );
        publishQueue();
      } else if (command.type === "remove_queued") {
        queue = queue.filter((row) => row.id !== command.id);
        publishQueue(extra);
      } else if (command.type === "clear_queue") {
        queue = [];
        publishQueue();
      }
    }
    close(): void {
      this.readyState = 3;
    }
  }
  globalThis.WebSocket = FixtureSocket as unknown as typeof WebSocket;
  bindProductSyncPrincipal("outgoing-fixture");
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input);
    if (!path.startsWith("/api/")) return originalFetch(input, init);
    if (path === "/api/sync/dataset") {
      return Response.json({
        schema: "dravengarden.cowboy.product-sync-dataset/v1",
        dataset_id: `dataset-${"b".repeat(64)}`,
        user_id: "outgoing-fixture",
        database_version: 2,
        outbox_contract: "atomic-delta-v1",
      });
    }
    if (path.endsWith("/bootstrap")) {
      return Response.json({
        messages: [
          { type: "snapshot", session_id: session.id, events: timeline, reached_start: true },
        ],
      });
    }
    if (path.endsWith("/context")) return Response.json(context);
    if (path === "/api/usage") return Response.json({ providers: [], observed_at_ms: Date.now() });
    return new Response("Unavailable in isolated fixture", { status: 404 });
  }) as typeof fetch;
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);

  function FocusOpenNotice({ desktop }: { desktop: boolean }) {
    const state = useStore();
    const active = resolveActiveSession(state.sessions, session.id, null);
    const restoredFocusRef = useRef<string | null>(session.id);
    const goneCheckedRef = useRef(false);
    const [shown, setShown] = useState(0);
    useSessionFocusLifecycle({
      active,
      sessions: state.sessions,
      trashedSessions: state.trashedSessions,
      sessionsSource: state.sessionsSource,
      draftActive: false,
      restoredFocusRef,
      goneCheckedRef,
    });
    return (
      <AppErrorSnackbar
        mobile={!desktop}
        errorOpen={shouldShowSessionErrorSnackbar(state.lastError, active?.id, shown)}
        lastError={state.lastError}
        setShownErrorSeq={setShown}
        providerAuthShortcut={null}
        openSettings={() => {}}
      />
    );
  }

  function Fixture({
    surface,
    focusNotice = false,
  }: {
    surface: Surface;
    focusNotice?: boolean;
  }): React.JSX.Element {
    const state = useStore();
    const current = state.sessionsById.get(session.id) ?? meta;
    const desktop = surface === "desktop";
    const profile = classifySurface({
      finePointer: desktop,
      hover: desktop,
      tabletWidth: desktop,
      touchCapable: !desktop,
      desktopHost: desktop,
    });
    return (
      <SurfaceScope profile={profile}>
        <BrowserProductTheme>
          <CssBaseline />
          <DesktopWorkspaceProvider>
            <DesktopCommandProvider>
              <Box
                sx={{ height: "100%", display: "flex", flexDirection: desktop ? "row" : "column" }}
              >
                <Box
                  data-desktop-pane={desktop ? "conversation" : undefined}
                  sx={{
                    flex: 1,
                    minHeight: 0,
                    minWidth: 0,
                    display: "flex",
                    flexDirection: "column",
                  }}
                >
                  <ComposerRecovery.Provider value>
                    <Transcript
                      sessionId={session.id}
                      provider={session.provider}
                      cwd={session.cwd}
                      status={current.status}
                      timeline={state.timelines.get(session.id) ?? []}
                      loading={false}
                      connected={state.connected}
                      desktopNavigation={desktop}
                    />
                  </ComposerRecovery.Provider>
                </Box>
                <Box
                  data-open-check-composer=""
                  data-desktop-pane={desktop ? "prompt" : undefined}
                  sx={{
                    ...(desktop
                      ? { width: 400, minHeight: 0, display: "flex", flexDirection: "column" }
                      : { flexShrink: 0 }),
                    minWidth: 0,
                  }}
                >
                  <ComposerWorkspace
                    sessionId={session.id}
                    status={current.status}
                    surface={surface}
                    variant={desktop ? "column" : "overlay"}
                  />
                </Box>
              </Box>
              {focusNotice && <FocusOpenNotice desktop={desktop} />}
            </DesktopCommandProvider>
          </DesktopWorkspaceProvider>
        </BrowserProductTheme>
      </SurfaceScope>
    );
  }

  const outgoing = (): HTMLElement[] => Array.from(container.querySelectorAll(BUBBLE));
  const panel = (surface: Surface, kind: "queued" | "draft"): HTMLElement | null =>
    container.querySelector(
      surface === "mobile"
        ? `[data-mobile-pending-panel='${kind}']`
        : `[data-desktop-region='prompt.${kind}']`,
    );
  const rows = (surface: Surface, kind: "queued" | "draft"): HTMLElement[] =>
    Array.from(
      panel(surface, kind)?.querySelectorAll<HTMLElement>(
        surface === "mobile" ? "[data-mobile-pending-row]" : "[data-desktop-item]",
      ) ?? [],
    );
  const countMatches = (surface: Surface, count: number): boolean => {
    if (surface === "mobile")
      return count === 0
        ? panel(surface, "queued") === null
        : panel(surface, "queued")?.textContent?.includes(`${count} Queued Message`) === true;
    return (
      container
        .querySelector("[data-composer-action='companion-queue']")
        ?.firstElementChild?.textContent?.trim() === String(count)
    );
  };
  const showPanel = async (surface: Surface, kind: "queued" | "draft"): Promise<void> => {
    if (surface === "mobile") {
      expandComposerStackPanel(kind);
      return;
    }
    const chip = container.querySelector<HTMLButtonElement>(
      `[data-composer-action='companion-${kind === "queued" ? "queue" : "drafts"}']`,
    );
    if (chip?.getAttribute("aria-expanded") !== "true") chip?.click();
    await until(() => panel(surface, kind)?.hidden === false, `${surface}: open ${kind} companion`);
  };
  const homes = async (
    surface: Surface,
    transcript: WireQueued[],
    pending: WireQueued[],
    description: string,
  ): Promise<void> => {
    await until(() => {
      const bubbles = outgoing();
      const items = rows(surface, "queued");
      return (
        bubbles.length === transcript.length &&
        transcript.every((prompt) =>
          bubbles.some((node) => node.textContent?.includes(prompt.text)),
        ) &&
        items.length === pending.length &&
        pending.every((prompt, i) => items[i]?.textContent?.includes(prompt.text)) &&
        countMatches(surface, pending.length)
      );
    }, `${surface}: ${description}`);
  };
  const clearPanel = async (surface: Surface): Promise<void> => {
    const queuePanel = panel(surface, "queued")!;
    if (surface === "desktop") {
      queuePanel.querySelector<HTMLButtonElement>("[data-composer-action='clear-all']")!.click();
    } else {
      queuePanel.querySelector<HTMLButtonElement>("button[aria-label='Queue actions']")!.click();
      const menuItem = () =>
        Array.from(document.querySelectorAll<HTMLElement>("[role='menuitem']")).find((item) =>
          item.textContent?.includes("Clear all"),
        );
      await until(() => menuItem() !== undefined, "mobile: queue actions menu");
      menuItem()!.click();
    }
    const title =
      surface === "desktop" ? "Remove queued message(s)?" : "Clear all queued messages?";
    await until(
      () => document.body.textContent?.includes(title) === true,
      `${surface}: clear confirmation`,
    );
    const label = surface === "desktop" ? "Remove" : "Clear all";
    const button = Array.from(document.querySelectorAll<HTMLButtonElement>("button")).find(
      (item) => item.textContent?.trim().startsWith(label) && item.getClientRects().length > 0,
    );
    check(button, `${surface}: confirm clear button`);
    button!.click();
  };
  const moveFirstFollowerDown = async (surface: Surface): Promise<void> => {
    const [first, second] = rows(surface, "queued");
    const before = commands.length;
    if (surface === "desktop") {
      first!.focus();
      first!.querySelector<HTMLButtonElement>("[data-desktop-item-action='down']")!.click();
    } else {
      const grip = first!.querySelector<HTMLButtonElement>("button[aria-label='Drag to reorder']")!;
      // The mobile disclosure has a short height transition. Measure only
      // after it settles, like a user picking up the visible handle.
      await new Promise((resolve) => setTimeout(resolve, 260));
      const from = grip.getBoundingClientRect();
      const to = second!.getBoundingClientRect();
      const point = { clientX: from.x + from.width / 2, clientY: from.y + from.height / 2 };
      grip.dispatchEvent(
        new PointerEvent("pointerdown", {
          ...point,
          bubbles: true,
          pointerId: 1,
          pointerType: "mouse",
          isPrimary: true,
          button: 0,
        }),
      );
      await new Promise((resolve) => setTimeout(resolve, 50));
      for (const type of ["pointermove", "pointerup"])
        globalThis.dispatchEvent(
          new PointerEvent(type, {
            ...point,
            clientY: to.bottom,
            pointerId: 1,
            pointerType: "mouse",
            isPrimary: true,
            button: 0,
          }),
        );
    }
    await until(
      () => commands.slice(before).some((command) => command.type === "reorder_queue"),
      `${surface}: tail reorder sent`,
    );
  };

  async function runSurface(surface: Surface): Promise<string[]> {
    const a = message(`${surface}-a`, `Explain stitch ${surface}`, true);
    const b = message(`${surface}-b`, `Follow-up ${surface}`);
    const c = message(`${surface}-c`, `Third prompt ${surface}`);
    const results: string[] = [];
    queue = [a];
    drafts = [];
    editing = editingToken = null;
    meta = session;
    container.style.cssText = `height:760px;max-height:100vh;width:${surface === "desktop" ? 1100 : 390}px;max-width:100%;margin:auto`;
    flushSync(() => root.render(<Fixture key={surface} surface={surface} />));
    if (socket) {
      publishSession(session);
      publishMachine(true);
      publishQueue();
    } else openSession(session.id);
    await homes(surface, [a], [], "starting head owns the transcript, not Queue");
    check(
      container.textContent?.includes("Starting the agent…"),
      `${surface}: startup wait is named`,
    );
    check(
      outgoing()[0]?.querySelector("img"),
      `${surface}: the outgoing bubble includes the image`,
    );
    check(
      container.querySelector<HTMLButtonElement>(CANCEL)?.disabled === false,
      `${surface}: outgoing can be cancelled`,
    );
    if (surface === "desktop") await showPanel(surface, "queued");
    results.push(
      "Starting image/text head has one home and an accessible Cancel; Queue count is zero",
    );

    queue = [a, b];
    publishQueue();
    await homes(surface, [a], [b], "only the head is outgoing");
    await showPanel(surface, "queued");
    // Ordinary panel operations must be translated back to the complete raw
    // order; the outgoing head is not one of the rows being rearranged/cleared.
    queue = [a, b, c];
    publishQueue();
    await homes(surface, [a], [b, c], "two followers");
    await moveFirstFollowerDown(surface);
    await homes(surface, [a], [c, b], "tail reorder keeps the outgoing head first");
    check(
      queue.map((row) => row.id).join() === [a.id, c.id, b.id].join(),
      `${surface}: complete wire order preserves the head`,
    );
    const beforeClear = commands.length;
    await clearPanel(surface);
    await homes(surface, [a], [], "clear only the displayed followers");
    await until(
      () => queue.length === 1 && queue[0]?.id === a.id,
      `${surface}: head survives clear`,
    );
    check(
      !commands.slice(beforeClear).some((command) => command.type === "clear_queue"),
      `${surface}: filtered clear never clears unseen head`,
    );
    queue = [a, b];
    publishQueue();
    await homes(surface, [a], [b], "one follow-up");
    await showPanel(surface, "queued");
    const follower = rows(surface, "queued")[0];
    results.push(
      "Followers appear only in Queue with matching counts; reorder and clear preserve the head",
    );

    publishMachine(false);
    await until(
      () => container.textContent?.includes("Waiting for Machine ovh to reconnect") === true,
      `${surface}: Machine wait`,
    );
    await homes(surface, [a], [b], "Machine wait preserves ownership");
    publishMachine(true);
    publishSession({ ...session, status: "running", resource_wait: "Waiting for resources" });
    await until(
      () => container.textContent?.includes("Waiting for resources") === true,
      `${surface}: resource wait`,
    );
    publishSession({ ...session, status: "running" });
    await until(
      () => container.textContent?.includes("Sending…") === true,
      `${surface}: Sending wait`,
    );
    check(
      rows(surface, "queued")[0] === follower,
      `${surface}: the follower never remounted during wait changes`,
    );
    const reloadButton = (): HTMLElement | undefined =>
      [...container.querySelectorAll("button")].find(
        (button) => button.textContent === "Reload session runtime",
      );
    check(!reloadButton(), `${surface}: an ordinary wait offers no reload`);
    const sentBefore = commands.length;
    publishSession({
      ...session,
      status: "exited",
      resource_wait: "an earlier worker still runs",
      resource_wait_action: "reload",
    });
    await until(() => reloadButton() !== undefined, `${surface}: refused start offers a reload`);
    check(
      container.textContent?.includes(
        "An earlier worker still runs. Reload the session runtime to go on",
      ) === true,
      `${surface}: the row says why it waits`,
    );
    await homes(surface, [a], [b], "a refused start keeps its row");
    reloadButton()!.click();
    await until(
      () => document.querySelector('[role="dialog"]') !== null,
      `${surface}: the reload asks first`,
    );
    check(commands.length === sentBefore, `${surface}: nothing is sent before the person confirms`);
    // Whatever made the reload unnecessary takes its question away too.
    publishSession({ ...session, status: "running" });
    await until(
      () => !reloadButton() && document.querySelector('[role="dialog"]') === null,
      `${surface}: the offer ends with the wait`,
    );
    results.push("A refused start says why on its row and asks before a reload");

    results.push("Machine, resource and Sending waits leave the follower in place");

    publishSession({ ...meta, paused: true });
    await homes(surface, [], [a, b], "pause gives both rows to Queue");
    publishSession({ ...meta, paused: false });
    await homes(surface, [a], [b], "resume returns only the head to Transcript");
    results.push("Pause and resume exchange ownership without duplicate rows");

    // Local and remote editing signals drive both homes, including an
    // unconfirmed local lease. The fixture echoes its token independently.
    setQueueEditing(session.id, b.id);
    await homes(surface, [], [a, b], "local edit hold gives Queue both rows");
    setQueueEditing(session.id, null);
    await homes(surface, [a], [b], "local hold release");
    editing = b.id;
    publishQueue();
    await homes(surface, [], [a, b], "remote edit hold gives Queue both rows");
    editing = null;
    publishQueue();
    await homes(surface, [a], [b], "remote hold release");
    results.push("Local and remote edit holds give Queue its complete list");

    stageAgent(true);
    await homes(surface, [], [a, b], "staged agent owns its queued prompts");
    stageAgent(false);
    await homes(surface, [a], [b], "cleared staging returns outgoing ownership");
    results.push("A staged agent switch returns the outgoing head to Queue");

    const cancel = container.querySelector<HTMLButtonElement>(CANCEL);
    check(cancel, `${surface}: head Cancel is present`);
    const beforeCancel = commands.length;
    cancel!.click();
    await homes(surface, [b], [], "cancelling the head promotes the follower");
    await until(
      () => rows(surface, "draft").some((row) => row.textContent?.includes(a.text)),
      `${surface}: cancelled text is in Drafts`,
    );
    await showPanel(surface, "draft");
    await until(
      () =>
        commands
          .slice(beforeCancel)
          .some((command) => command.type === "queued_to_draft" && command.id === a.id),
      `${surface}: cancel sent queued_to_draft`,
    );
    check(
      !commands.slice(beforeCancel).some((command) => command.type === "remove_queued"),
      `${surface}: cancel never deletes`,
    );
    check(
      queue.length === 1 && drafts[0]?.content[0]?.data === PNG,
      `${surface}: cancelled draft retains image bytes`,
    );
    results.push("Cancel moves the head and its image to Drafts and promotes the follower");

    queue = [b, c];
    publishQueue();
    await homes(surface, [b], [c], "new follow-up waits in Queue");
    await showPanel(surface, "queued");
    const steady = rows(surface, "queued")[0];
    // Hub queue patch precedes the busy status; deliberately leave time for
    // this frame to paint. C must not masquerade as the outgoing head.
    queue = [c];
    publishQueue();
    await homes(surface, [b], [c], "departed head lingers, follower stays put");
    await until(
      () => container.querySelector(CANCEL) === null,
      `${surface}: departed head cannot be cancelled`,
    );
    publishSession({ ...session, status: "busy" });
    await homes(surface, [b], [c], "busy turn keeps the follower in Queue");
    check(
      rows(surface, "queued")[0] === steady,
      `${surface}: follower stays mounted across dispatch`,
    );
    results.push(
      "Dequeue-before-busy retains the departed head without Cancel and never promotes the follower",
    );

    const echo: Envelope = {
      session_id: session.id,
      seq: timeline.length + 1,
      cmid: b.cmid!,
      kind: "update",
      update: { sessionUpdate: "user_message_chunk", content: { type: "text", text: b.text } },
    };
    timeline.push(echo);
    socket!.publish({ type: "event", envelope: echo });
    await homes(surface, [], [c], "echo retires the outgoing overlay");
    check(
      Array.from(container.querySelectorAll("[data-transcript-message-body]")).some((node) =>
        node.textContent?.includes(b.text),
      ),
      `${surface}: the agent echo remains in the conversation`,
    );
    check(rows(surface, "queued")[0] === steady, `${surface}: follower stays mounted across echo`);
    results.push("The agent echo replaces the outgoing overlay while Queue stays steady");
    // Reset the fixture while busy, before mounting the other product surface.
    // A queue replacement while idle would instead look like a dispatch.
    queue = [];
    drafts = [];
    publishQueue();
    await homes(surface, [], [], "reset between surfaces");
    // Open the already-readable session while its Machine is disconnected.
    // Only the warning overlay may appear: the actual reader and composer
    // must stay mounted and neither viewport may change dimensions.
    const reader = container.querySelector<HTMLElement>("[data-transcript-session]")!;
    const prompt = container.querySelector<HTMLElement>("[data-open-check-composer]")!;
    check(reader && prompt, `${surface}: reader and prompt are present`);
    const geometry = () =>
      [reader, prompt].map((node) => {
        const rect = node.getBoundingClientRect();
        return [rect.x, rect.y, rect.width, rect.height];
      });
    await new Promise((resolve) => setTimeout(resolve, 300));
    const before = JSON.stringify(geometry());
    publishMachine(false);
    flushSync(() => root.render(<Fixture key={surface} surface={surface} focusNotice />));
    const warning = () =>
      [...document.querySelectorAll("[role='alert']")].find((node) =>
        node.textContent?.includes("Session history and drafts remain available"),
      );
    // A lost Machine redials by itself, so the warning waits until the
    // Controller gives up on it.
    await new Promise((resolve) => setTimeout(resolve, 600));
    check(warning() === undefined, `${surface}: a redialing Machine raises no warning yet`);
    publishMachine(false, "offline");
    await until(() => warning() !== undefined, `${surface}: disconnected Machine open warning`);
    check(getActiveSessionId() === session.id, `${surface}: disconnected focus retained`);
    check(
      reader === container.querySelector("[data-transcript-session]") &&
        prompt === container.querySelector("[data-open-check-composer]"),
      `${surface}: reader and composer stay mounted`,
    );
    check(
      JSON.stringify(geometry()) === before,
      `${surface}: warning does not move the conversation or composer`,
    );
    publishMachine(true);
    await until(() => warning() === undefined, `${surface}: warning clears on Machine reconnect`);
    check(JSON.stringify(geometry()) === before, `${surface}: recovery stays in place`);
    results.push(
      "Opening on a disconnected Machine keeps focus and reader/composer geometry through reconnect",
    );
    return results;
  }

  try {
    const mobile = await runSurface("mobile");
    const desktop = await runSurface("desktop");
    // A reload may find a local edit of the head before the server has seen
    // this device's renewed hold. Recovery still uses the raw queue.
    const recovered = message("recovered-head", "Original recovered prompt");
    setPendingEdit({
      sessionId: session.id,
      kind: "queued",
      id: recovered.id,
      text: "Uncommitted edit of recovered prompt",
      attachments: [],
      baseText: recovered.text,
      baseAttachments: [],
    });
    queue = [recovered];
    publishSession(session);
    publishQueue();
    flushSync(() => root.render(<Fixture key="mobile-recovery" surface="mobile" />));
    await until(() => {
      const editingRow = container.querySelector("[data-mobile-pending-row-editing='true']");
      return (
        outgoing().length === 0 &&
        countMatches("mobile", 1) &&
        (editingRow?.querySelector("textarea")?.value === "Uncommitted edit of recovered prompt" ||
          editingRow
            ?.querySelector(".cm-content")
            ?.textContent?.includes("Uncommitted edit of recovered prompt") === true)
      );
    }, "mobile: the otherwise-outgoing head recovers its pending edit and hold");
    check(editing === recovered.id, "recovered edit renewed the Hub's hold");
    // A cancel that cannot be done is said, and can be tried again.
    flushSync(() =>
      root.render(
        <BrowserProductTheme>
          <OutgoingDeliveryLineView
            label="Sending…"
            tone="progress"
            desktop={false}
            onCancel={() => Promise.reject(new Error("The cancel was refused"))}
          />
          <FocusOpenNotice desktop={false} />
        </BrowserProductTheme>,
      ),
    );
    container.querySelector<HTMLButtonElement>(CANCEL)!.click();
    await until(
      () => document.querySelector("[role='alert']")?.textContent?.includes("refused") === true,
      "a failed cancel reaches the person",
    );
    await until(
      () => container.querySelector<HTMLButtonElement>(CANCEL)?.disabled === false,
      "a failed cancel can be tried again",
    );
    check(mobile.length === desktop.length, "both product surfaces exercised the same contract");
    return mobile.map((description, i) => {
      check(description === desktop[i], "surface check descriptions agree");
      return `Mobile + Desktop: ${description}${i === 4 ? "; Mobile also restores a local edit of the hidden head" : ""}`;
    });
  } finally {
    root.unmount();
    container.remove();
    globalThis.fetch = originalFetch;
    globalThis.WebSocket = originalSocket;
  }
}
