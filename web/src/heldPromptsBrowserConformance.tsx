/** The composer of a session whose automatic prompts the storm guard holds, on both
 * product surfaces. Only the transport and the Controller's answers are simulated. */
import { Box, CssBaseline } from "@mui/material";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { BrowserProductTheme } from "./browserProductTheme";
import { ComposerWorkspace } from "./Composer";
import type { HeldPrompts } from "./deliveryPolicy";
import { DesktopCommandProvider } from "./desktop/commands/DesktopCommandProvider";
import { DesktopWorkspaceProvider } from "./desktop/DesktopWorkspaceController";
import { bindProductSyncPrincipal } from "./productSyncIdentity";
import type { SessionMeta, WireQueued } from "./protocol";
import { applyDocumentFontScale, FONT_SCALE_DEFAULT, LINE_HEIGHT_DEFAULT } from "./readingSettings";
import { openSession, useStore } from "./store";
import { classifySurface } from "./surface/profile";
import { SurfaceScope } from "./surface/SurfaceProfile";

const NOTICE = "[data-held-prompts]";
const RELEASE = "[data-held-prompts-release]";
const CONFIRM = "[data-held-prompts-confirm]";
const HOLD_PATH = "/delivery-hold/release";
type Surface = "mobile" | "desktop";

const automatic: WireQueued = {
  id: "row",
  text: "The background task has finished.",
  cmid: "c-row",
  origin: { kind: "automation" },
  content: [],
};

function heldBy(ids: number[], account: boolean, claude: boolean): HeldPrompts {
  const since_ms = new Date().setHours(9, 5, 0, 0);
  return { holds: ids.map((id) => ({ id, since_ms, account })), claude };
}

function check(ok: unknown, message: string): asserts ok {
  if (!ok) throw new Error(message);
}

async function until(predicate: () => unknown, label: string): Promise<void> {
  for (let i = 0; i < 200; i++) {
    if (predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  throw new Error(`Timed out: ${label}; ${document.body.textContent?.slice(0, 600)}`);
}

/** Also used for the screenshots. The product connects once in a page, so all cases
 * share this one. */
export function mountHeldPrompts() {
  const originalFetch = globalThis.fetch;
  const originalSocket = globalThis.WebSocket;
  applyDocumentFontScale(document.documentElement, FONT_SCALE_DEFAULT, LINE_HEIGHT_DEFAULT);
  let session: SessionMeta = {
    id: "held",
    title: "Held prompts",
    provider: "codex",
    cwd: "/fixture",
    status: "running",
  };
  const id = session.id;
  let queue: WireQueued[] = [];
  let held: HeldPrompts | null = null;
  let version = 0;
  let reads = 0;
  let answer = (): Promise<Response> => Promise.resolve(new Response(null, { status: 204 }));
  const released: unknown[] = [];
  let socket: FixtureSocket | undefined;
  function connectSocket(opened: FixtureSocket): void {
    socket = opened;
  }
  const publishQueue = () =>
    socket?.publish({
      type: "sync_patch",
      state: `queue:${id}`,
      version: ++version,
      value: { queue, drafts: [], editing: null, editing_token: null },
      confirmed: queue.flatMap((row) => (row.cmid ? [row.cmid] : [])),
    });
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
        this.publish({ type: "sessions", sessions: [session] });
        this.publish({ type: "bootstrap_complete" });
        publishQueue();
      }, 20);
    }
    publish(message: unknown): void {
      this.onmessage?.({ data: JSON.stringify(message) });
    }
    send(data: string): void {
      const command = JSON.parse(data) as { type?: string };
      if (command.type === "connection_probe") this.publish(command);
    }
    close(): void {
      this.readyState = 3;
    }
  }
  globalThis.WebSocket = FixtureSocket as unknown as typeof WebSocket;
  bindProductSyncPrincipal("held-fixture");
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input);
    if (!path.startsWith("/api/")) return originalFetch(input, init);
    if (path === "/api/sync/dataset") {
      return Response.json({
        schema: "dravengarden.cowboy.product-sync-dataset/v1",
        dataset_id: `dataset-${"c".repeat(64)}`,
        user_id: "held-fixture",
        database_version: 2,
        outbox_contract: "atomic-delta-v1",
      });
    }
    if (path.endsWith("/bootstrap")) {
      return Response.json({
        messages: [{ type: "snapshot", session_id: id, events: [], reached_start: true }],
      });
    }
    if (path.endsWith("/delivery-options")) {
      reads++;
      return Response.json({
        target: null,
        steer: false,
        controls: { version: 1, next_checkpoint: false },
        status: session.status,
        paused: false,
        hold: null,
        automatic_prompts: held,
        policy: { mode: "next_turn", revision: 0 },
      });
    }
    if (path.endsWith(HOLD_PATH)) {
      released.push(JSON.parse(String(init?.body)));
      return answer();
    }
    if (path === "/api/usage") return Response.json({ providers: [], observed_at_ms: Date.now() });
    return new Response("Unavailable in isolated fixture", { status: 404 });
  }) as typeof fetch;

  function Fixture({ surface }: { surface: Surface }): React.JSX.Element {
    const desktop = surface === "desktop";
    const profile = classifySurface({
      finePointer: desktop,
      hover: desktop,
      tabletWidth: desktop,
      touchCapable: !desktop,
      desktopHost: desktop,
    });
    const current = useStore().sessionsById.get(id) ?? session;
    return (
      <SurfaceScope profile={profile}>
        <BrowserProductTheme>
          <CssBaseline />
          <DesktopWorkspaceProvider>
            <DesktopCommandProvider>
              <Box
                data-desktop-pane={desktop ? "prompt" : undefined}
                sx={{ height: "100%", display: "flex", flexDirection: "column" }}
              >
                <ComposerWorkspace
                  sessionId={id}
                  status={current.status}
                  surface={surface}
                  variant={desktop ? "column" : "overlay"}
                />
              </Box>
            </DesktopCommandProvider>
          </DesktopWorkspaceProvider>
        </BrowserProductTheme>
      </SurfaceScope>
    );
  }
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  return {
    container,
    show(surface: Surface) {
      const width = surface === "desktop" ? 560 : 390;
      container.style.cssText = `width:${width}px;height:640px;position:relative`;
      openSession(id);
      flushSync(() => root.render(<Fixture key={surface} surface={surface} />));
    },
    released,
    reads: () => reads,
    set(next: HeldPrompts | null, rows: WireQueued[]) {
      held = next;
      queue = rows;
      publishQueue();
    },
    hold(next: HeldPrompts | null) {
      held = next;
    },
    session(change: Partial<SessionMeta>) {
      session = { ...session, ...change };
      socket?.publish({ type: "sessions", sessions: [session] });
    },
    heldMark(mark: number | null) {
      const { prompts_held_mark: _, ...rest } = session;
      session = mark === null ? rest : { ...rest, prompts_held_mark: mark };
      socket?.publish({ type: "sessions", sessions: [session] });
    },
    answer(next: () => Promise<Response>) {
      answer = next;
    },
    connected: () => socket !== undefined && composerReady(container),
    dispose() {
      root.unmount();
      container.remove();
      globalThis.fetch = originalFetch;
      globalThis.WebSocket = originalSocket;
    },
  };
}

function composerReady(container: HTMLElement): boolean {
  return container.querySelector(".cm-content, textarea") !== null;
}

async function runSurface(
  page: ReturnType<typeof mountHeldPrompts>,
  surface: Surface,
): Promise<string[]> {
  const results: string[] = [];
  const notice = () => page.container.querySelector<HTMLElement>(NOTICE);
  const confirm = () => document.querySelector<HTMLButtonElement>(CONFIRM);
  page.released.length = 0;
  page.show(surface);
  page.session({ provider: "codex" });
  await until(page.connected, `${surface}: composer`);
  // A person writes and sends as without the hold.
  const composer = () =>
    Array.from(page.container.querySelectorAll(".cm-content, textarea, [data-composer-action]"))
      .map((it) =>
        ["contenteditable", "disabled", "aria-disabled", "aria-label"].map((name) =>
          it.getAttribute(name),
        ),
      )
      .join();
  page.set(null, [automatic]);
  await until(() => page.reads() > 0, `${surface}: read`);
  await new Promise((resolve) => setTimeout(resolve, 200));
  check(!notice(), `${surface}: nothing is held`);
  const before = composer();
  page.set(null, []);
  await new Promise((resolve) => setTimeout(resolve, 200));
  const read = page.reads();
  page.hold(heldBy([7], false, false));
  await new Promise((resolve) => setTimeout(resolve, 200));
  check(page.reads() === read && !notice(), `${surface}: an empty queue asks nothing`);

  page.set(heldBy([7], false, false), [automatic]);
  await until(notice, `${surface}: notice`);
  const text = notice()!.textContent!;
  check(/Automatic prompts wait since .*9:05/.test(text), `${surface}: since when: ${text}`);
  check(text.includes("This session sent too many by itself."), `${surface}: why: ${text}`);
  check(text.includes("Your own prompts still go."), `${surface}: what still works`);
  check(!text.includes("Claude"), `${surface}: no Claude account`);
  const button = notice()!.querySelector<HTMLButtonElement>(RELEASE)!;
  const box = button.getBoundingClientRect();
  check(surface === "desktop" || box.height >= 44, `${surface}: touch target ${box.height}`);
  check(notice()!.scrollWidth <= notice()!.clientWidth, `${surface}: no sideways overflow`);
  check(composer() === before, `${surface}: the composer is as before: ${composer()}`);
  results.push("A held session says so, why and since when, and a person can still write");

  button.click();
  await until(confirm, `${surface}: confirmation`);
  check(page.released.length === 0, `${surface}: nothing before the confirmation`);
  page.answer(() => Promise.resolve(new Response("no", { status: 403 })));
  confirm()!.click();
  await until(
    () => document.body.textContent?.includes("Only the signed-in owner"),
    `${surface}: a refusal is shown`,
  );
  check(notice(), `${surface}: it still waits`);
  results.push("One confirmation comes first, and a refusal changes nothing");

  let settle: (response: Response) => void = () => {};
  const slow = new Promise<Response>((resolve) => {
    settle = resolve;
  });
  page.answer(() => slow);
  await until(() => confirm()?.disabled === false, `${surface}: try again`);
  const asked = page.released.length;
  confirm()!.click();
  confirm()!.click();
  await until(() => page.released.length > asked, `${surface}: asked`);
  confirm()?.click();
  check(page.released.length === asked + 1, `${surface}: pressing twice asks once`);
  check(
    JSON.stringify(page.released.at(-1)) === '{"automatic_prompts":[7]}',
    `${surface}: exactly the hold that was shown`,
  );
  page.hold(null);
  settle(new Response(null, { status: 204 }));
  await until(() => !notice() && !confirm(), `${surface}: gone`);
  results.push("Pressing twice releases once, exactly the hold that was shown");

  // Another session used up the account. Nothing else changes here.
  page.hold(heldBy([9], true, false));
  page.heldMark(9);
  await until(notice, `${surface}: a hold of the account`);
  // And the owner releases it there.
  page.hold(null);
  page.heldMark(null);
  await until(() => !notice(), `${surface}: released in another session`);
  page.hold(heldBy([9], true, false));
  page.heldMark(10);
  await until(notice, `${surface}: held again`);
  check(
    notice()!.textContent!.includes("The sessions on the account"),
    `${surface}: names the account: ${notice()!.textContent}`,
  );
  // The session's own hold comes beside it, also in this open client.
  page.hold(heldBy([9, 11], true, false));
  const reads = page.reads();
  page.heldMark(11);
  await until(() => page.reads() > reads, `${surface}: a second hold is asked for`);
  results.push("A hold of the account comes and goes without a change of this session");
  page.session({ provider: "claude-code" });
  page.set(heldBy([3], true, true), [{ ...automatic, id: "next", cmid: "c-next" }]);
  await until(
    () => notice()?.textContent?.includes("Claude account"),
    `${surface}: Claude in the line`,
  );
  notice()!.querySelector<HTMLButtonElement>(RELEASE)!.click();
  await until(confirm, `${surface}: Claude confirmation`);
  const dialog = document.body.textContent ?? "";
  check(
    dialog.includes("all sessions on the Claude account"),
    `${surface}: Claude in the confirmation: ${dialog}`,
  );
  page.answer(() => Promise.resolve(new Response(null, { status: 204 })));
  page.hold(null);
  confirm()!.click();
  await until(() => !notice() && !confirm(), `${surface}: Claude gone`);
  page.set(null, []);
  results.push("A Claude account is named in the line and in the confirmation");
  return results;
}

export async function runHeldPromptsBrowserConformance(): Promise<string[]> {
  const page = mountHeldPrompts();
  try {
    const mobile = await runSurface(page, "mobile");
    const desktop = await runSurface(page, "desktop");
    return [...mobile.map((it) => `Mobile: ${it}`), ...desktop.map((it) => `Desktop: ${it}`)];
  } finally {
    page.dispose();
  }
}
