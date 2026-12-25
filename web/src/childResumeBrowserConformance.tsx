import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { BrowserProductTheme } from "./browserProductTheme";
import { DesktopComposer } from "./desktop/DesktopComposer";
import { DesktopCommandProvider } from "./desktop/commands/DesktopCommandProvider";
import { DesktopWorkspaceProvider } from "./desktop/DesktopWorkspaceController";
import { MobileComposer } from "./mobile/MobileComposer";
import type { Inbound, SessionMeta } from "./protocol";
import { rt, setInteractiveState } from "./store/state";
import type { QueuedMessage } from "./store/types";
import { SurfaceScope } from "./surface/SurfaceProfile";
import { classifySurface } from "./surface/profile";

const RESUME = "Resume queue";
const WAITING = "Check the billing change again";
const profileOf = (desktop: boolean) =>
  classifySurface({
    finePointer: desktop,
    hover: desktop,
    tabletWidth: desktop,
    touchCapable: !desktop,
    desktopHost: desktop,
  });

function check(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}
async function until<T>(read: () => T | null | undefined, message: string): Promise<T> {
  for (let tries = 0; tries < 100; tries++) {
    const found = read();
    if (found) return found;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(message);
}
const button = (label: string) =>
  [...document.querySelectorAll<HTMLButtonElement>("button")].find(
    (node) => (node.getAttribute("aria-label") ?? node.textContent)?.trim() === label,
  );
const base = (id: string, patch: Partial<SessionMeta>): SessionMeta => ({
  id,
  title: id,
  provider: "codex",
  cwd: "/fixture",
  status: "running",
  paused: true,
  ...patch,
});

/** The queue of a child can be paused until a person resumes it. The Prompt of
 * every kind of child, on both surfaces, has to offer that. */
export async function runChildResumeBrowserConformance(): Promise<string[]> {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const results: string[] = [];
  const prior = {
    state: rt.state,
    send: rt.ops.send,
    abandoned: rt.productSessionAbandoned,
  };
  const wire: Inbound[] = [];
  rt.productSessionAbandoned = true;
  rt.ops.send = (command: Inbound) => {
    wire.push(command);
    return true;
  };
  const row: QueuedMessage = {
    id: "waiting",
    text: WAITING,
    attachments: [],
    serverOrigin: { kind: "owner" },
  };
  const show = (session: SessionMeta, desktop: boolean, connected = true) => {
    // No button of the session before may be found.
    flushSync(() => root.render(null));
    wire.length = 0;
    setInteractiveState({
      ...rt.state,
      connected,
      sessions: [session],
      sessionsById: new Map([[session.id, session]]),
      queues: new Map([[session.id, [row]]]),
    });
    flushSync(() =>
      root.render(
        <SurfaceScope profile={profileOf(desktop)}>
          <BrowserProductTheme>
            <DesktopWorkspaceProvider>
              <DesktopCommandProvider>
                {desktop ? (
                  <DesktopComposer
                    key={session.id}
                    sessionId={session.id}
                    status={session.status}
                    variant="column"
                  />
                ) : (
                  <MobileComposer key={session.id} sessionId={session.id} status={session.status} />
                )}
              </DesktopCommandProvider>
            </DesktopWorkspaceProvider>
          </BrowserProductTheme>
        </SurfaceScope>,
      ),
    );
  };
  const resumed = (id: string) => {
    const pauses = wire.filter((command) => command.type === "set_paused");
    check(
      pauses.length === 1 && pauses[0]?.session_id === id && pauses[0].paused === false,
      `resume must send one set_paused for ${id}: ${JSON.stringify(wire)}`,
    );
    check(wire.length === 1, `resume must send nothing else for ${id}: ${JSON.stringify(wire)}`);
  };
  try {
    for (const desktop of [false, true]) {
      const name = desktop ? "desktop" : "mobile";
      const managed = base(`managed-${name}`, {
        execution_binding: {
          schema: 1,
          phase: "managed_child",
          parent_session_id: "parent",
        },
      });
      show(managed, desktop);
      const resume = await until(() => button(RESUME), `${name}: managed child has no resume`);
      check(
        document.body.textContent?.includes(WAITING),
        `${name}: a person must see what waits before resuming`,
      );
      check(!document.querySelector(".cm-content"), `${name}: a managed child has no Prompt`);
      resume.click();
      resumed(managed.id);

      show(managed, desktop, false);
      await until(() => button(RESUME)?.disabled, `${name}: resume needs a connection`);

      show({ ...managed, paused: false }, desktop);
      await until(() => !button(RESUME), `${name}: nothing to resume without a pause`);
      check(button("Open parent"), `${name}: the child notice stays`);

      results.push(`managed-child-queue-resumes-${name}`);

      const children: Partial<SessionMeta>[] = [
        { swarm_id: "swarm", swarm_coordinator_id: "parent", swarm_member_id: "member" },
        { parent_session_id: "parent", parent_relation: "spawned" },
      ];
      for (const [at, patch] of children.entries()) {
        const child = base(`child-${name}-${String(at)}`, patch);
        show(child, desktop);
        if (desktop) {
          const queue = await until(
            () => document.querySelector<HTMLElement>('[data-composer-action="queue-pause"]'),
            "desktop: child has no queue panel",
          );
          check(queue.getAttribute("aria-label")?.includes("Resume"), "desktop: resume is named");
          queue.click();
        } else {
          (
            await until(
              () => document.querySelector<HTMLButtonElement>('button[aria-label="Resume"]'),
              "mobile: child has no resume",
            )
          ).click();
        }
        resumed(child.id);
      }
      results.push(`orchestrated-child-queue-resumes-${name}`);
    }
    return results;
  } finally {
    root.unmount();
    host.remove();
    rt.ops.send = prior.send;
    rt.productSessionAbandoned = prior.abandoned;
    setInteractiveState(prior.state);
  }
}
