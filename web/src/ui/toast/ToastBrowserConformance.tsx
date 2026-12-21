/** Real Desktop App over the existing isolated composer-surfaces fixture.
 * The update and outage inputs are synthetic; no connection to a Controller,
 * credentials or real reload is needed to exercise Layer N. */
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { StrictMode, useState, useSyncExternalStore } from "react";
import { Box } from "@mui/material";
import { BrowserProductTheme } from "../../browserProductTheme";
import { SurfaceScope } from "../../surface/SurfaceProfile";
import {
  applyDocumentFontScale,
  FONT_SCALE_DEFAULT,
  LINE_HEIGHT_DEFAULT,
} from "../../readingSettings";
import { mountComposerSurfacesKeyboardAcceptance } from "../../composerSurfacesBrowserConformance";
import { conn } from "../../clientConnection";
import { notify, outage, qStatus, reconnect, rt, setState } from "../../store/state";
import { commitQueue, durableQueue } from "../../store/queueCore";
import { getSyncStatus, heldDeliveryDetails, publishSyncStatus } from "../../store/replica";
import { DocumentNotifications } from "../../documents/DocumentNotifications";
import { recordUndo } from "../../undoActions";
import { UndoHistoryHost } from "../../UndoHistorySheet";
import { readUndoHistory } from "../../undoHistory";
import { isMac } from "../../platform";
import { currentDesktopVisitKey, desktopJumplist } from "../../desktop/sessionVisits";
import { SYNC_OUTAGE_NOTICE_MS, SYNC_RECOVERED_FLASH_MS } from "../../syncStatus";
import { NotificationSettingsContent } from "../../NotificationSettings";
import { ModalLayer, Overlay } from "../workbench";
import { ToastStack, ToastSurface } from "./index";
import { setDesktopToastPlacement } from "./toastPlacement";
import { uiSize, UI_FONT_FAMILY, UI_RADIUS } from "../tokens/designTokens";
import { tokenVar } from "../themes/variables";

const BUILD = "/assets/main-CU_zI0Zg.js";
const delay = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

function check(value: unknown, label: string): asserts value {
  if (!value) throw new Error(`Layer N: ${label}`);
}

async function until<T>(read: () => T | null | undefined | false, label: string): Promise<T> {
  for (let attempt = 0; attempt < 200; attempt++) {
    const value = read();
    if (value) return value;
    await delay(25);
  }
  throw new Error(
    `Layer N: timed out waiting for ${label}; phase=${getSyncStatus().phase}; detail=${detail() ?? ""}; text=${document.body.innerText.slice(0, 300)}`,
  );
}

function backoff(seconds = 13) {
  reconnect.cancel();
  reconnect.schedule(seconds * 1000, () => publishSyncStatus());
  publishSyncStatus();
}

function desktopPointer() {
  // CDP's isolated headless context reports no hover/pointer. Match the
  // Desktop keyboard-acceptance harness, not a Mobile user agent.
  const native = globalThis.matchMedia;
  globalThis.matchMedia = (query) => {
    if (!/\((?:any-)?pointer:|\(hover:/.test(query)) return native.call(globalThis, query);
    return {
      matches: query.includes("(pointer: fine)") || query.includes("(hover: hover)"),
      media: query,
      onchange: null,
      addListener() {},
      removeListener() {},
      addEventListener() {},
      removeEventListener() {},
      dispatchEvent: () => true,
    };
  };
}

/** Separate React root to exercise the actual root-level document notice
 * producer alongside the independently mounted stage/app notice producers. */
function ExtraNotices({ actions }: { actions: string[] }) {
  const [approval, setApproval] = useState(true);
  const dismiss = () => {
    actions.push("dismiss approval");
    setApproval(false);
  };
  return (
    <>
      <DocumentNotifications />
      <UndoHistoryHost />
      {approval && (
        <ToastStack>
          <ToastSurface
            variant="approval"
            title="Approval requested"
            detail="Review this command before allowing the agent to proceed."
            body={
              <Box
                component="code"
                sx={{
                  display: "block",
                  p: uiSize(8),
                  borderRadius: `${UI_RADIUS.control}px`,
                  bgcolor: tokenVar("surface.inset"),
                  color: tokenVar("text.primary"),
                  border: `1px solid ${tokenVar("border.default")}`,
                  fontFamily: UI_FONT_FAMILY.mono,
                }}
              >
                git status --short
              </Box>
            }
            actions={[
              {
                label: "Allow once",
                kind: "primary",
                onClick: () => {
                  actions.push("allow");
                  setApproval(false);
                },
              },
              { label: "Details", kind: "secondary", onClick: () => actions.push("details") },
              { label: "Dismiss", kind: "dismiss", onClick: dismiss },
            ]}
            durationMs={500}
            persistent
            onDismiss={dismiss}
          />
        </ToastStack>
      )}
    </>
  );
}

export async function mountToastBrowserConformance() {
  desktopPointer();
  // The private loopback namespace may report offline. The synthetic
  // socket scenario models an online device whose Matrix link is down.
  Object.defineProperty(navigator, "onLine", { configurable: true, value: true });
  applyDocumentFontScale(document.documentElement, FONT_SCALE_DEFAULT, LINE_HEIGHT_DEFAULT);
  const actions: string[] = [];
  const listeners = new Set<() => void>();
  const update = { kind: "update", version: BUILD } as const;
  let banner: typeof update | undefined;
  const read = () => banner;
  const subscribe = (listener: () => void) => {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  };
  conn.useConnectionBanner = function useFixtureBanner() {
    return useSyncExternalStore(subscribe, read, read);
  };
  conn.downloadUpdate = async (progress) => {
    progress(1, 1);
    return "ready";
  };
  conn.reloadIntoUpdate = async () => {
    actions.push("reload");
  };

  await mountComposerSurfacesKeyboardAcceptance();
  await until(() => getSyncStatus().phase === "live", "initial fixture connection");
  outage.markLive();
  outage.begin();
  outage.countFailure();
  outage.countFailure();
  outage.countFailure();
  setState({ ...rt.state, connected: false });
  backoff();
  // Start past the notice gate; its timing is covered by syncStatus.test.ts.
  if (rt.syncStatus)
    rt.syncStatus = { ...rt.syncStatus, outageSince: Date.now() - SYNC_OUTAGE_NOTICE_MS };
  banner = update;
  for (const listener of listeners) listener();

  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  let openSettings = () => {};
  function FixtureSettings() {
    // The App acceptance harness deliberately has no ProductAuthGate. Use the
    // real Notifications content inside the normal modal primitive instead
    // of starting a sign-in just to navigate to a preference.
    const [open, setOpen] = useState(false);
    openSettings = () => setOpen(true);
    if (!open) return null;
    const close = () => setOpen(false);
    return (
      <Box sx={{ position: "fixed", inset: 0, zIndex: 1300 }}>
        <ModalLayer onDismiss={close} closeOnEscape>
          <Overlay intent="form" size="compact" title="Notification preferences" onClose={close}>
            <NotificationSettingsContent embedded />
          </Overlay>
        </ModalLayer>
      </Box>
    );
  }
  flushSync(() =>
    root.render(
      <StrictMode>
        <SurfaceScope
          profile={{
            kind: "desktop",
            input: "keyboard-pointer",
            touchCapable: false,
            finePointer: true,
            hover: true,
          }}
        >
          <BrowserProductTheme>
            <ExtraNotices actions={actions} />
            <FixtureSettings />
          </BrowserProductTheme>
        </SurfaceScope>
      </StrictMode>,
    ),
  );

  return {
    actions,
    publishSuccess: () => recordUndo("Draft moved to Trash", []),
    publishWarning: () => notify("Retry limit reached", "warning"),
    backoff,
    beginAttempt: () => {
      reconnect.cancel();
      publishSyncStatus();
    },
    recover: () => {
      reconnect.cancel();
      outage.recovered();
      setState({ ...rt.state, connected: true });
    },
    setPlacement: setDesktopToastPlacement,
    openSettings: () => openSettings(),
    dispose: () => {
      reconnect.cancel();
      flushSync(() => root.unmount());
      host.remove();
    },
  };
}

const connectionCard = () =>
  document.querySelector<HTMLElement>("[data-desktop-connection-notice]");
const detail = () =>
  connectionCard()?.querySelector("[data-desktop-connection-detail]")?.textContent;
const glyph = () =>
  connectionCard()?.querySelector<HTMLElement>("[data-ui-status-glyph]")?.dataset.uiStatusGlyph;
const toastTitle = (title: string) =>
  [...document.querySelectorAll<HTMLElement>("[data-ui-toast-title]")].find(
    (node) => node.textContent === title,
  );

async function checkOutageCycle(fixture: Awaited<ReturnType<typeof mountToastBrowserConformance>>) {
  const card = await until(connectionCard, "debounced outage card");
  fixture.backoff();
  await until(() => /^Retrying in (12|13) s$/.test(detail() ?? ""), "fresh backoff detail");
  const size = card.getBoundingClientRect();
  const stable = () => {
    check(connectionCard() === card, "the outage card must not remount");
    check(
      document.querySelectorAll("[data-desktop-connection-notice]").length === 1,
      "one outage toast",
    );
    const next = card.getBoundingClientRect();
    check(
      Math.abs(size.width - next.width) < 0.5 && Math.abs(size.height - next.height) < 0.5,
      "fixed outage geometry",
    );
  };
  check(glyph() === "waiting", "backoff uses the waiting glyph");
  const detailNode = card.querySelector<HTMLElement>("[data-desktop-connection-detail]")!;
  check(
    getComputedStyle(detailNode).whiteSpace === "nowrap" &&
      getComputedStyle(detailNode).fontVariantNumeric.includes("tabular-nums"),
    "the countdown is a single tabular line",
  );
  check(!card.textContent?.includes("Check the VPN"), "long diagnostics are not toast detail");
  fixture.beginAttempt();
  await until(
    () => detail() === "Retrying now…" && glyph() === "running",
    "in-place reconnect animation",
  );
  stable();
  // Model the phase changing to a new attempt, then a fresh backoff.
  outage.recovered();
  outage.begin();
  publishSyncStatus();
  await until(() => card.textContent?.includes("Reconnecting…"), "connecting phase");
  stable();
  outage.countFailure();
  outage.countFailure();
  fixture.backoff();
  await until(
    () => /^Retrying in (12|13) s$/.test(detail() ?? "") && glyph() === "waiting",
    "next backoff",
  );
  stable();
  notify("Network error");
  await delay(120);
  check(!toastTitle("Network error"), "generic connection errors do not stack");
  notify("Could not save draft: network error");
  const explicit = await until(
    () => toastTitle("Could not save draft: network error"),
    "explicit action error",
  );
  explicit
    .closest("[data-ui-toast]")
    ?.querySelector<HTMLButtonElement>('[aria-label="Dismiss"]')
    ?.click();
  notify("Failed to fetch");
  await delay(120);
  check(!toastTitle("Failed to fetch"), "generic browser error is suppressed");
  fixture.recover();
  await until(
    () => glyph() === "done" && card.textContent?.includes("Reconnected"),
    "same recovery card",
  );
  stable();
  check(!card.querySelector("[data-desktop-sync-retry]"), "recovered card has no retry action");
  await delay(1000);
  check(connectionCard() === card, "recovery confirmation lingers before dismissal");
  await until(() => connectionCard() === null, "recovery flash expires");
  check(!toastTitle("Failed to fetch"), "consumed errors cannot resurface after recovery");
}

function pressUndo(target: HTMLElement) {
  const event = new KeyboardEvent("keydown", {
    key: "z",
    code: "KeyZ",
    ctrlKey: !isMac,
    metaKey: isMac,
    bubbles: true,
    cancelable: true,
  });
  target.dispatchEvent(event);
  return event;
}

async function checkComposerUndo(
  fixture: Awaited<ReturnType<typeof mountToastBrowserConformance>>,
) {
  const editor = await until(
    () =>
      document.querySelector<HTMLElement>(
        ".cm-content[contenteditable='true'], [data-vim-command-sink]",
      ),
    "real Composer editor",
  );
  editor.focus();
  fixture.publishSuccess();
  const id = readUndoHistory()[0]!.id;
  const undo = () => document.querySelector<HTMLButtonElement>("[data-desktop-undo-notice] button");
  const cap = () => undo()?.querySelector<HTMLElement>("kbd")?.dataset.shortcutState;
  await until(() => cap() === "inactive", "Composer owns Undo");
  check(!undo()?.disabled, "Undo still clickable while the editor owns its key");
  pressUndo(editor);
  check(
    readUndoHistory().find((entry) => entry.id === id)?.state === "available",
    "Composer Undo cannot run a workspace Undo",
  );
  const chrome = document.querySelector<HTMLElement>(
    "[data-desktop-status-line] button:not(:disabled)",
  );
  check(chrome, "non-editor focus target");
  chrome.focus();
  await until(() => cap() === "available", "Undo cap follows workspace focus");
  check(
    pressUndo(chrome).defaultPrevented,
    "registered native Undo command runs outside an editor",
  );
  await until(
    () => readUndoHistory().find((entry) => entry.id === id)?.state === "used",
    "Undo entry used",
  );
  await until(() => undo() === null, "Undo toast resolved");
}

async function heldFixture(sessionId: string, text: string) {
  const id = crypto.randomUUID();
  const queue = await durableQueue(sessionId);
  // Seed the actual durable outbox, with the real held identity and row. The
  // fixture socket is synthetic; failure prevents the initial transmission.
  qStatus.set(id, "failed");
  await queue.mutateDurably(
    "addQueue",
    { row: { id: `opt-${id}`, cmid: id, text, attachments: [] } },
    id,
  );
  qStatus.set(id, "failed");
  commitQueue(sessionId);
  return id;
}

const heldChip = () =>
  document.querySelector<HTMLButtonElement>("[data-desktop-held-attention] button");
const heldPopup = () => document.querySelector<HTMLElement>("[data-desktop-held-messages]");
const heldRow = (id: string) =>
  heldPopup()?.querySelector<HTMLElement>(`[data-desktop-held-message="${id}"]`);
function rowAction(id: string, label: string) {
  const action = [...(heldRow(id)?.querySelectorAll<HTMLButtonElement>("button") ?? [])].find(
    (button) => button.textContent?.trim() === label,
  );
  check(action, `held row ${id} has ${label}`);
  action.click();
}

async function checkHeldAttention() {
  const active = "surface-session";
  const other = "surface-destination";
  const socket = rt.socket;
  await heldFixture(active, "Held in this session");
  const retry = await heldFixture(other, "Retry this message");
  const draft = await heldFixture(other, "Preserve this message");
  const discard = await heldFixture(other, "Discard this message");
  const go = await heldFixture(other, "Go to this session");
  const chip = await until(() => {
    const button = heldChip();
    return button?.textContent?.includes("4 messages need attention") ? button : null;
  }, "held messages chip");
  check(
    chip.textContent?.includes("4 messages need attention"),
    "count excludes the visible Prompt's session",
  );
  check(
    chip.dataset.uiChromeAction === "warning" && chip.querySelector("[data-ui-opens]"),
    "warning chip and opens chevron",
  );
  check(
    document.querySelector("[data-desktop-sync-slot]")?.textContent === "LIVE",
    "connection stays LIVE with held rows",
  );
  check(!document.querySelector("[data-desktop-sync-retry]"), "no fake reconnect action");
  chip.click();
  await until(() => heldRow(go), "held popover and rows");
  check(heldPopup()?.textContent?.includes("Destination session"), "affected session title");
  check(
    !heldPopup()?.textContent?.includes("Held in this session"),
    "no duplicate current-session rows",
  );
  rowAction(retry, "Retry");
  await until(() => !heldRow(retry), "only retried row leaves attention");
  check(
    rt.socket === socket && qStatus.get(retry) !== "failed",
    "retry uses the delivery, not the WebSocket",
  );
  rowAction(draft, "Save as draft");
  await until(
    () => !heldDeliveryDetails(other).some((row) => row.id === draft),
    "draft retires its exact held delivery",
  );
  check(
    rt.state.drafts.get(other)?.some((row) => row.text === "Preserve this message"),
    "saved original content as a draft",
  );
  rowAction(discard, "Discard");
  const confirmation = await until(
    () =>
      [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].find((dialog) =>
        dialog.textContent?.includes("Discard unconfirmed message?"),
      ),
    "discard confirmation",
  );
  check(
    heldDeliveryDetails(other).some((row) => row.id === discard),
    "discard has not run before confirmation",
  );
  const confirm = [...confirmation.querySelectorAll<HTMLButtonElement>("button")].find((button) =>
    button.textContent?.trim().startsWith("Discard"),
  );
  check(confirm, "discard confirmation action");
  confirm.click();
  await until(
    () => !heldDeliveryDetails(other).some((row) => row.id === discard),
    "discard retires its exact row",
  );
  await until(() => heldRow(go), "remaining held row");
  rowAction(go, "Go");
  await until(() => currentDesktopVisitKey() === other, "navigation to originating session");
  check(
    desktopJumplist().get().back.at(-1)?.sessionId === active,
    "Go preserves the original jumplist location",
  );
  await until(() => !heldPopup(), "Go closes the popup");
  check(rt.socket === socket, "held actions leave the healthy connection alone");
}

/** Run against the real App + outbox with no Controller or credentials. */
export async function runToastBrowserConformance(): Promise<string[]> {
  const fixture = await mountToastBrowserConformance();
  try {
    await checkOutageCycle(fixture);
    await checkComposerUndo(fixture);
    await checkHeldAttention();
    const buttons = [...document.querySelectorAll<HTMLElement>("[data-ui-toast] [data-ui-action]")];
    check(
      buttons.length > 0 &&
        buttons.every((button) => getComputedStyle(button).borderRadius === "6px"),
      "all Layer N actions use 6px chips",
    );
    return [
      `One stable outage card through attempts/backoff and a ${SYNC_RECOVERED_FLASH_MS}ms recovery; errors deduplicated`,
      "Real Composer claims native Undo; focus outside routes to the active Undo notice",
      "Other-session held rows: LIVE, warning popover, per-delivery retry/draft/discard and jumplist navigation",
      "All visible Layer N action chips have the control radius",
    ];
  } finally {
    fixture.dispose();
  }
}
