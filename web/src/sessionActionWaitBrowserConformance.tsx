import { Box, CssBaseline } from "@mui/material";
import { StrictMode, useState } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { BrowserProductTheme } from "./browserProductTheme";
import { SessionActionConfirmDialog } from "./composerSheet/ComposerSheetControls";
import { DeleteSessionShell } from "./DeleteSessionShell";
import { DesktopCommandProvider } from "./desktop/commands/DesktopCommandProvider";
import { DesktopWorkspaceProvider } from "./desktop/DesktopWorkspaceController";
import { PromptSessionConfirm } from "./desktop/prompt/PromptSessionConfirm";
import { DocumentNotifications, documentNotice } from "./documents/DocumentNotifications";
import { isMac } from "./platform";
import type { SessionMeta } from "./protocol";
import { applyDocumentFontScale, FONT_SCALE_DEFAULT, LINE_HEIGHT_DEFAULT } from "./readingSettings";
import {
  SessionActionCancelled,
  type SessionActionOwner,
  sessionActionSnapshot,
  waitForSessionAction,
} from "./sessionActionWait";
import { SessionActionWaitDialog } from "./SessionActionWaitDialog";
import { classifySurface } from "./surface/profile";
import { SurfaceScope } from "./surface/SurfaceProfile";
import { movedToTrash } from "./trashFeedback";
import { Action, Surface, Text } from "./ui";

const session: SessionMeta = {
  id: "fixture-session",
  title: "Fix the flaky sync test",
  workspace_name: "matrix",
  provider: "codex",
  cwd: "/fixture",
  status: "running",
};

const clearAction = {
  id: "clear",
  kind: "reset",
  label: "Clear conversation",
  detail: "Start a fresh conversation with the current agent.",
  destructive: true,
} as const;
type Decision = "trash" | "delete" | "clear" | "prompt-clear";
const tick = (ms = 20) => new Promise<void>((resolve) => setTimeout(resolve, ms));

function assert(ok: unknown, message: string): asserts ok {
  if (!ok) throw new Error(message);
}

async function until(predicate: () => unknown, label: string) {
  for (let n = 0; n < 200; n++) {
    if (predicate()) return;
    await tick();
  }
  throw new Error(`Timed out: ${label}; ${document.body.textContent?.slice(-800)}`);
}

/** Also used by the screenshot capture. Only the transport's readiness and
 * acknowledgement are simulated; the modal, focus scopes and product theme
 * are the actual application components. */
export function mountSessionActionWaitPreview(mobile = false) {
  applyDocumentFontScale(document.documentElement, FONT_SCALE_DEFAULT, LINE_HEIGHT_DEFAULT);
  document.documentElement.style.setProperty(
    "--cowboy-desktop-size-unit",
    mobile ? "16px" : "var(--matrix-ui-unit, var(--cowboy-ui-unit, 1rem))",
  );
  const profile = classifySurface({
    finePointer: !mobile,
    hover: !mobile,
    tabletWidth: false,
    touchCapable: mobile,
    desktopHost: !mobile,
  });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  let ready = false;
  let starts = 0;
  let sent = 0;
  let cancelled = 0;
  let finished = 0;
  let acknowledge = () => {};
  let refuse = () => {};
  let detach = () => {};
  function request(label: string, owner?: SessionActionOwner): Promise<void> {
    starts++;
    const ack = new Promise<void>((resolve, reject) => {
      acknowledge = resolve;
      refuse = () => reject(new Error("Controller did not confirm this action"));
    });
    // Until the fresh connection check returns, the command must not send.
    return waitForSessionAction({
      label,
      owner,
      ready: () => ready,
      reconnect: () => {},
      unchanged: () => true,
      execute: () => {
        sent++;
        return ack;
      },
    })
      .catch((error: unknown) => {
        if (error instanceof SessionActionCancelled) cancelled++;
        throw error;
      })
      .finally(() => {
        finished++;
      });
  }
  function Harness() {
    const [decision, setDecision] = useState<Decision | null>(null);
    detach = () => setDecision(null);
    const close = () => setDecision(null);
    const trash = async (owner?: SessionActionOwner) => {
      // The old, unowned path closed its confirmation before the request.
      if (owner === undefined) close();
      await movedToTrash(session, request("Move to Trash", owner));
      close();
    };
    const execute = async (label: string, owner?: SessionActionOwner) => {
      try {
        await request(label, owner);
      } catch (error) {
        if (!(error instanceof SessionActionCancelled)) documentNotice(String(error), "error");
      } finally {
        close();
      }
    };
    return (
      <>
        <Surface variant="canvas" bordered={false} sx={{ minHeight: "100dvh", p: 2 }}>
          <Box
            sx={{
              display: "flex",
              gap: 1,
              alignItems: "stretch",
              flexDirection: mobile ? "column" : "row",
            }}
          >
            <Surface padding="md" sx={{ width: mobile ? "100%" : 250 }}>
              <Text role="overline">Sessions</Text>
              <Box sx={{ mt: 2 }}>
                <Text role="caption" tone="muted">
                  matrix
                </Text>
              </Box>
              <Surface variant="subtle" padding="sm">
                <Text role="body" weight={600}>
                  {session.title}
                </Text>
                <Text role="caption" tone="secondary">
                  Codex · idle
                </Text>
              </Surface>
            </Surface>
            <Surface padding="md" sx={{ flex: 1, minHeight: mobile ? 420 : "calc(100dvh - 32px)" }}>
              <Text role="section">{session.title}</Text>
              <Box sx={{ display: "flex", flexWrap: "wrap", gap: 1, mt: 2 }}>
                {(["trash", "delete", "clear", "prompt-clear"] as const).map((kind) => (
                  <Box key={kind} data-fixture-action={kind}>
                    <Action
                      onClick={() => setDecision(kind)}
                      density={mobile ? "touch" : "compact"}
                    >
                      {kind === "trash"
                        ? "Move to Trash"
                        : kind === "delete"
                          ? "Delete permanently"
                          : kind === "clear"
                            ? "Clear"
                            : "Prompt clear"}
                    </Action>
                  </Box>
                ))}
                <Box data-fixture-action="direct">
                  <Action onClick={() => void trash()}>Move directly to Trash</Action>
                </Box>
              </Box>
            </Surface>
          </Box>
        </Surface>
        {(decision === "trash" || decision === "delete") && (
          <DeleteSessionShell
            session={session}
            forcePermanent={decision === "delete"}
            onClose={close}
            onStopAndTrash={trash}
            onDeletePermanently={(owner) => execute("Delete session", owner)}
          />
        )}
        {decision === "clear" && (
          <SessionActionConfirmDialog
            action={clearAction}
            provider="Codex"
            activeTurn={false}
            onClose={close}
            onConfirm={(owner) => execute("Clear conversation", owner)}
          />
        )}
        {decision === "prompt-clear" && (
          <PromptSessionConfirm
            data={{
              open: "clear",
              close,
              confirm: (owner) => execute("Clear conversation", owner),
              sessionId: session.id,
              compact: null,
              clear: clearAction,
              busy: false,
              cache: { state: "unknown" },
              used: 0,
              size: 0,
              stale: true,
            }}
          />
        )}
        <DocumentNotifications mobile={mobile} />
        <SessionActionWaitDialog />
      </>
    );
  }
  flushSync(() =>
    root.render(
      <StrictMode>
        <SurfaceScope profile={profile}>
          <BrowserProductTheme>
            <CssBaseline enableColorScheme />
            {mobile ? (
              <Harness />
            ) : (
              <DesktopWorkspaceProvider>
                <DesktopCommandProvider>
                  <Harness />
                </DesktopCommandProvider>
              </DesktopWorkspaceProvider>
            )}
          </BrowserProductTheme>
        </SurfaceScope>
      </StrictMode>,
    ),
  );
  return {
    connect: () => {
      ready = true;
    },
    disconnect: () => {
      ready = false;
    },
    acknowledge: () => acknowledge(),
    refuse: () => refuse(),
    stats: () => ({ starts, sent, cancelled, finished }),
    detach: () => flushSync(detach),
    close: () => {
      root.unmount();
      container.remove();
    },
  };
}

const dialogs = () => [
  ...document.querySelectorAll<HTMLElement>('[role="dialog"][aria-modal="true"]'),
];
const currentDialog = () => dialogs().at(-1);
const primary = () =>
  currentDialog()?.querySelector<HTMLButtonElement>(
    '[data-session-action-primary], [data-ui-action="danger"]',
  );
const closeButton = () =>
  [...(currentDialog()?.querySelectorAll<HTMLButtonElement>("button") ?? [])].find(
    (button) =>
      button.getAttribute("aria-label") === "Close dialog (Esc)" ||
      button.textContent?.trim() === "Cancel",
  );
const phase = () =>
  currentDialog()?.querySelector<HTMLElement>("[data-session-action-phase]")?.dataset
    .sessionActionPhase;
const press = (key: string, extra: Partial<KeyboardEventInit> = {}) => {
  flushSync(() =>
    (document.activeElement ?? window).dispatchEvent(
      new KeyboardEvent("keydown", {
        key,
        code: key === "Escape" ? "Escape" : key === "Enter" ? "Enter" : `Key${key.toUpperCase()}`,
        bubbles: true,
        cancelable: true,
        ...extra,
      }),
    ),
  );
};
const mod = isMac ? { metaKey: true } : { ctrlKey: true };
function click(button: HTMLElement | undefined | null) {
  assert(button, "missing control");
  flushSync(() => button.click());
}
async function open(kind: Decision | "direct") {
  const trigger = document.querySelector<HTMLButtonElement>(
    `[data-fixture-action="${kind}"] button`,
  )!;
  trigger.focus();
  click(trigger);
  await until(() => currentDialog(), "decision opened");
  return { trigger, dialog: currentDialog()! };
}

function assertPending(dialog: HTMLElement, expected: "waiting" | "sending", mobile: boolean) {
  assert(
    dialogs().length === 1 && currentDialog() === dialog,
    "the same decision owns one modal throughout",
  );
  assert(phase() === expected, `phase ${expected} visible`);
  const button = primary();
  assert(
    button?.disabled && button.getAttribute("aria-busy") === "true",
    "primary action is busy and disabled",
  );
  assert(
    button.querySelector("[data-mobile-css-animation]"),
    "primary has the shared inline LoadingMark",
  );
  assert(dialog.querySelector('[role="status"][aria-live="polite"]'), "phase is announced");
  assert(
    Boolean(dialog.querySelector("[data-modal-status-strip]")) === !mobile,
    "Desktop cockpit status / Mobile decision card",
  );
  assert(
    Boolean(dialog.querySelector("[data-mobile-decision-footer-shelf]")) === mobile,
    "correct touch shelf",
  );
  assert(
    closeButton() && closeButton()!.disabled === (expected === "sending"),
    "only unsent wait can close",
  );
  assert(
    dialog.textContent?.includes(expected === "waiting" ? "has not been sent" : "has been sent"),
    "honest phase copy",
  );
}

async function runDesktopChecks(check: (label: string) => void) {
  const fixture = mountSessionActionWaitPreview();
  try {
    let { trigger, dialog } = await open("trash");
    press("G", { shiftKey: true });
    assert(
      document.activeElement === primary(),
      "the shared modal motion reaches the confirm control",
    );
    press("Enter");
    assert(fixture.stats().starts === 0, "bare Enter must not confirm");
    press("Enter", { ...mod, repeat: true });
    assert(fixture.stats().starts === 0, "held chord must not confirm");
    press("Enter", mod);
    await until(() => phase() === "waiting", "offline wait");
    assertPending(dialog, "waiting", false);
    assert(fixture.stats().sent === 0, "not sent while offline");
    check("offline Trash retains the target, cockpit and inline cancellable loading action");
    press("Enter", mod);
    click(primary());
    assert(fixture.stats().starts === 1, "no duplicate confirmations");
    press("Escape", { isComposing: true });
    assert(phase() === "waiting", "IME Escape owns itself");
    press("Escape");
    await until(() => !currentDialog(), "unsent cancellation closed");
    assert(
      fixture.stats().cancelled === 1 && fixture.stats().sent === 0,
      "unsent request cancelled exactly once",
    );
    await until(() => document.activeElement === trigger, "focus restored after cancel");
    check("confirmed keyboard intent is single-shot; fresh Esc cancels unsent and restores focus");

    ({ trigger, dialog } = await open("trash"));
    click(primary());
    await until(() => phase() === "waiting", "second offline wait");
    fixture.connect();
    await until(() => phase() === "sending", "sent request waiting");
    assertPending(dialog, "sending", false);
    press("Escape");
    press("Enter", mod);
    click(closeButton());
    const backdrop = dialog.closest("[data-ui-modal-layer]")!;
    flushSync(() => {
      backdrop.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
      backdrop.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
    assert(
      currentDialog() === dialog && fixture.stats().sent === 1 && fixture.stats().starts === 2,
      "sent wait cannot dismiss or resend",
    );
    check(
      "reconnection transitions in place; sent Trash ignores close, Esc, backdrop and Mod+Enter",
    );
    fixture.acknowledge();
    await until(
      () => !currentDialog() && document.activeElement === trigger,
      "success closes and restores focus",
    );
    assert(document.body.textContent?.includes("moved to Trash"), "existing success notice/Undo");
    check("acknowledged Trash closes once and preserves Undo feedback and focus");

    for (const kind of ["delete", "clear", "prompt-clear"] as const) {
      ({ dialog } = await open(kind));
      click(primary());
      await until(() => phase() === "sending", `${kind} sent`);
      assertPending(dialog, "sending", false);
      if (kind === "prompt-clear") press("L", { ...mod, shiftKey: true });
      press("Escape");
      assert(currentDialog() === dialog, `${kind} is still waiting`);
      fixture.acknowledge();
      await until(() => !currentDialog(), `${kind} settled`);
      check(`${kind}: the original confirmation owns the sent wait`);
    }
    fixture.disconnect();
    ({ dialog } = await open("direct"));
    await until(() => phase() === "waiting", "direct offline wait");
    assertPending(dialog, "waiting", false);
    fixture.connect();
    await until(() => phase() === "sending", "direct sent wait");
    assertPending(dialog, "sending", false);
    fixture.refuse();
    await until(() => !currentDialog(), "direct refusal");
    assert(
      document.body.textContent?.includes("Controller did not confirm"),
      "error routed through existing notice",
    );
    check("direct request gets the same modal shell, phase fence and failure notice");
    ({ dialog } = await open("trash"));
    click(primary());
    await until(() => phase() === "sending", "owned wait");
    fixture.detach();
    await until(
      () => currentDialog() !== dialog && phase() === "sending",
      "fallback takes ownership",
    );
    assertPending(currentDialog()!, "sending", false);
    fixture.acknowledge();
    await until(() => !currentDialog(), "detached request confirmed");
    check("a disappearing confirmation hands the same sent request to the global fallback");
  } finally {
    sessionActionSnapshot()?.cancel?.();
    fixture.acknowledge();
    fixture.close();
  }
}

async function runMobileChecks(check: (label: string) => void) {
  const fixture = mountSessionActionWaitPreview(true);
  try {
    let { dialog } = await open("trash");
    click(primary());
    await until(() => phase() === "waiting", "touch wait");
    assertPending(dialog, "waiting", true);
    click(closeButton());
    await until(() => !currentDialog(), "touch cancellation");
    assert(
      fixture.stats().cancelled === 1 && fixture.stats().sent === 0,
      "touch cancel does not send",
    );
    check("Mobile keeps the decision card and safe Cancel during the offline wait");
    ({ dialog } = await open("trash"));
    click(primary());
    await until(() => phase() === "waiting", "touch next wait");
    fixture.connect();
    await until(() => phase() === "sending", "touch sent");
    assertPending(dialog, "sending", true);
    press("Escape");
    click(closeButton());
    click(document.querySelector<HTMLElement>("[data-obsidian-sheet-scrim]"));
    await tick(300);
    assert(
      currentDialog() === dialog && dialog.getBoundingClientRect().top < innerHeight,
      "blocked dismiss cannot animate the card offscreen",
    );
    fixture.acknowledge();
    await until(() => !currentDialog(), "touch ack");
    check("Mobile sent wait blocks Cancel, Escape and scrim dismissal until acknowledgement");
    fixture.disconnect();
    ({ dialog } = await open("direct"));
    await until(() => phase() === "waiting", "direct touch wait");
    assertPending(dialog, "waiting", true);
    fixture.connect();
    await until(() => phase() === "sending", "direct touch sent");
    assertPending(dialog, "sending", true);
    fixture.acknowledge();
    await until(() => !currentDialog(), "direct touch ack");
    check("Mobile direct actions use the same decision card and completion fence");
  } finally {
    sessionActionSnapshot()?.cancel?.();
    fixture.acknowledge();
    fixture.close();
  }
}

export async function runSessionActionWaitBrowserConformance(): Promise<string[]> {
  const results: string[] = [];
  await runDesktopChecks((label) => results.push(label));
  await runMobileChecks((label) => results.push(label));
  return results;
}
