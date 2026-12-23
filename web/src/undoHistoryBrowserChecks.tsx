/** Real notice + Undo history over synthetic HTTP: the notice leaves after
 *  UNDO_NOTICE_MS, the history keeps every entry with its state, and a
 *  failed undo explains itself instead of staying offered. */
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { CssBaseline, Menu, MenuItem } from "@mui/material";
import { BrowserProductTheme } from "./browserProductTheme";
import { SurfaceProvider, SurfaceScope } from "./surface/SurfaceProfile";
import { DocumentNotifications } from "./documents/DocumentNotifications";
import { UndoHistoryHost } from "./UndoHistorySheet";
import { recordUndo } from "./undoActions";
import { readUndoHistory, UNDO_NOTICE_MS, updateUndoEntry } from "./undoHistory";
import { DesktopWorkspaceProvider } from "./desktop/DesktopWorkspaceController";
import {
  DesktopCommandProvider,
  useDesktopCommand,
} from "./desktop/commands/DesktopCommandProvider";
import { undoNoticeCommand } from "./desktop/commands/workspaceCommands";
import { desktopShortcutCaps } from "./desktop/commands/DesktopKeycap";
import { DESKTOP_SHORTCUTS } from "./desktop/commands/workspaceShortcuts";
import { isMac } from "./platform";

function UndoWorkspaceFixture() {
  useDesktopCommand(undoNoticeCommand);
  return (
    <div>
      <button data-undo-fixture-chrome>Workspace</button>
      <input aria-label="Native input" data-undo-fixture-editor />
      <textarea aria-label="Native textarea" data-undo-fixture-editor />
      <div contentEditable suppressContentEditableWarning data-undo-fixture-editor>
        Editable text
      </div>
      <div className="cm-content" contentEditable={false} tabIndex={0} data-undo-fixture-editor>
        Composer Normal
      </div>
      <textarea
        data-vim-command-sink
        data-undo-fixture-editor
        aria-label="Vim Normal sink"
        readOnly
      />
    </div>
  );
}

function undoChord(target: Element): KeyboardEvent {
  const event = new KeyboardEvent("keydown", {
    key: "z",
    code: "KeyZ",
    metaKey: isMac,
    ctrlKey: !isMac,
    bubbles: true,
    cancelable: true,
  });
  target.dispatchEvent(event);
  return event;
}

export async function runUndoHistoryBrowserChecks(): Promise<void> {
  const check = (ok: unknown, message: string): void => {
    if (!ok) throw new Error(`undo history: ${message}`);
  };
  const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
  const until = async (ready: () => boolean, what: string) => {
    for (let i = 0; i < 100; i++) {
      if (ready()) return;
      await wait(30);
    }
    throw new Error(
      `undo history: timed out waiting for ${what} [${errors.join(" | ")}] ${document.body.textContent?.slice(0, 200) ?? ""}`,
    );
  };
  const button = (label: string, scope: ParentNode = document) =>
    [...scope.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent?.trim() === label || b.getAttribute("aria-label") === label,
    );
  const alert = () => document.querySelector('[role="alert"]');
  const errors: string[] = [];
  const onError = (event: ErrorEvent) => errors.push(String(event.error ?? event.message));
  globalThis.addEventListener("error", onError);
  const realConsoleError = console.error;
  console.error = (...args: unknown[]) => {
    errors.push(args.map(String).join(" ").slice(0, 300));
    realConsoleError(...args);
  };
  const realFetch = globalThis.fetch;
  const restored: string[][] = [];
  let failNext = false;
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url === "/api/sessions/parent/calls/dismiss") {
      if (failNext) return new Response("gone", { status: 409 });
      const body = JSON.parse(String(init?.body)) as { call_ids: string[] };
      restored.push(body.call_ids);
      return Response.json({ call_ids: body.call_ids });
    }
    return realFetch(input, init);
  }) as typeof fetch;
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  try {
    flushSync(() =>
      root.render(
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
            <CssBaseline />
            <DesktopWorkspaceProvider>
              <DesktopCommandProvider>
                <UndoWorkspaceFixture />
              </DesktopCommandProvider>
            </DesktopWorkspaceProvider>
            <DocumentNotifications />
            <UndoHistoryHost />
          </BrowserProductTheme>
        </SurfaceScope>,
      ),
    );
    recordUndo("2 calls cleared", [{ kind: "restore_calls", parent: "parent", ids: ["a", "b"] }]);
    await until(() => alert()?.textContent?.includes("2 calls cleared") === true, "the notice");
    check(
      button("Undo", alert()!) && button("Undo history", alert()!),
      "the notice offers Undo and history",
    );
    await wait(UNDO_NOTICE_MS - 600);
    check(alert(), "the notice is still visible before its duration");
    await until(() => alert() === null, "the notice to leave after its duration");

    recordUndo("1 call cleared", [{ kind: "restore_calls", parent: "parent", ids: ["c"] }]);
    await until(() => Boolean(alert() && button("Undo history", alert()!)), "the second notice");
    await checkUndoNoticeOverlap(alert, until, check);
    flushSync(() => button("Undo history", alert()!)!.click());
    await until(() => document.querySelector("[data-undo-history]") !== null, "the history sheet");
    const rows = () => [...document.querySelectorAll<HTMLElement>("[data-undo-entry]")];
    check(rows().length === 2, "both changes are listed");
    check(rows()[0]!.textContent?.includes("1 call cleared"), "newest first");
    check(
      rows().every((row) => row.querySelector('[data-undo-state="available"]')),
      "both start as Can undo",
    );

    flushSync(() => button("Undo", rows()[0]!)!.click());
    await until(() => rows()[0]!.querySelector('[data-undo-state="used"]') !== null, "Undone");
    check(
      JSON.stringify(restored) === JSON.stringify([["c"]]),
      "undo restores exactly its own calls",
    );
    check(!button("Undo", rows()[0]!), "an undone entry offers no action");

    failNext = true;
    flushSync(() => button("Undo", rows()[1]!)!.click());
    await until(
      () => rows()[1]!.querySelector('[data-undo-state="unavailable"]') !== null,
      "Unavailable",
    );
    check(rows()[1]!.textContent?.includes("retry safely"), "a failed undo shows its reason");
    check(!button("Undo", rows()[1]!), "a failed undo is not offered again");
    check(
      globalThis.localStorage.getItem("matrix.undoHistory.v1")?.includes("1 call cleared"),
      "history survives a reload",
    );
    const closeHistory = document.querySelector<HTMLButtonElement>(
      '[aria-label="Close Undo history (Esc)"]',
    );
    check(closeHistory, "history offers a Close action");
    flushSync(() => closeHistory!.click());
    await until(() => document.querySelector("[data-undo-history]") === null, "history to close");
    failNext = false;
    await checkUndoToastKeys(container, until, check, restored);
  } finally {
    flushSync(() => root.unmount());
    container.remove();
    globalThis.fetch = realFetch;
    globalThis.localStorage.removeItem("matrix.undoHistory.v1");
    globalThis.removeEventListener("error", onError);
    console.error = realConsoleError;
  }
}

async function checkUndoNoticeOverlap(
  alert: () => Element | null,
  until: (ready: () => boolean, what: string) => Promise<void>,
  check: (ok: unknown, message: string) => void,
) {
  // A menu opened while the notice is up must cover it, not the reverse.
  const menuHost = document.createElement("div");
  document.body.append(menuHost);
  const menuRoot = createRoot(menuHost);
  try {
    const noticeBox = alert()!.getBoundingClientRect();
    flushSync(() =>
      menuRoot.render(
        <BrowserProductTheme>
          <Menu
            open
            anchorReference="anchorPosition"
            anchorPosition={{ top: Math.round(noticeBox.top), left: Math.round(noticeBox.left) }}
            slotProps={{ paper: { "data-overlap-menu": "" } as object }}
          >
            {Array.from({ length: 12 }, (_, i) => (
              <MenuItem key={i}>Item {i}</MenuItem>
            ))}
          </Menu>
        </BrowserProductTheme>,
      ),
    );
    await until(
      () => document.querySelector("[data-overlap-menu]") !== null,
      "the overlapping menu",
    );
    const box = alert()!.getBoundingClientRect();
    const top = document.elementFromPoint(box.left + 12, box.top + box.height / 2);
    check(top?.closest("[data-overlap-menu]"), "an open menu stacks above the notice");
  } finally {
    flushSync(() => menuRoot.unmount());
    menuHost.remove();
  }
}

async function checkUndoToastKeys(
  container: HTMLElement,
  until: (ready: () => boolean, what: string) => Promise<void>,
  check: (ok: unknown, message: string) => void,
  restored: readonly string[][],
) {
  const target = () =>
    document.querySelector<HTMLButtonElement>("[data-desktop-undo-notice] button");
  const cap = () => target()?.querySelector<HTMLElement>("kbd");
  const chrome = container.querySelector<HTMLElement>("[data-undo-fixture-chrome]")!;
  const editors = [...container.querySelectorAll<HTMLElement>("[data-undo-fixture-editor]")];
  chrome.focus();
  recordUndo("Keyboard undo offer", [{ kind: "restore_calls", parent: "parent", ids: ["d"] }]);
  await until(() => cap()?.dataset.shortcutState === "available", "live Undo cap");
  check(
    cap()?.getAttribute("aria-label") === desktopShortcutCaps(DESKTOP_SHORTCUTS.undoNotice)[0],
    "platform Undo cap",
  );
  check(getComputedStyle(target()!).borderRadius === "6px", "Undo is a 6px chip");
  for (const editor of editors) {
    editor.focus();
    await until(() => cap()?.dataset.shortcutState === "inactive", "native editor owns Undo");
    check(!target()?.disabled, "a claimed key does not disable the action");
    check(!undoChord(editor).defaultPrevented, "the workspace leaves editor Undo untouched");
    check(restored.length === 1, "editor Undo does not restore calls");
    editor.blur();
    await until(() => cap()?.dataset.shortcutState === "available", "focusout restores the cap");
  }
  chrome.focus();
  check(undoChord(chrome).defaultPrevented, "the workspace claims Undo for the visible notice");
  await until(() => target() === null, "keyboard Undo completes");
  check(
    JSON.stringify(restored) === JSON.stringify([["c"], ["d"]]),
    "keyboard Undo restores only the active entry",
  );
  check(!undoChord(chrome).defaultPrevented, "without a notice the chord is untouched");
  recordUndo("Clickable while editing", [{ kind: "restore_calls", parent: "parent", ids: ["e"] }]);
  editors[0]!.focus();
  await until(() => cap()?.dataset.shortcutState === "inactive", "dimmed clickable Undo");
  flushSync(() => target()!.click());
  await until(() => target() === null, "pointer Undo completes");
  check(
    JSON.stringify(restored) === JSON.stringify([["c"], ["d"], ["e"]]),
    "the dimmed Undo chip still responds to clicks",
  );
}

/** Visual preview for screenshots: one entry in each settled state. */
export function renderUndoHistoryPreview(): void {
  globalThis.fetch = (async () => Response.json({ call_ids: [] })) as typeof fetch;
  const container = document.createElement("div");
  document.body.append(container);
  createRoot(container).render(
    <SurfaceProvider>
      <BrowserProductTheme>
        <CssBaseline />
        <DocumentNotifications />
        <UndoHistoryHost />
      </BrowserProductTheme>
    </SurfaceProvider>,
  );
  recordUndo('"CS-FWK-001 review" moved to Trash', [
    { kind: "restore_calls", parent: "p", ids: ["a"] },
  ]);
  recordUndo("Moved to Drafts: Investigate Marketplace sync retries", [
    { kind: "restore_calls", parent: "p", ids: ["b"] },
  ]);
  recordUndo("3 calls cleared", [{ kind: "restore_calls", parent: "p", ids: ["c"] }]);
  const [unavailable, used] = readUndoHistory().slice(1);
  updateUndoEntry(used!.id, { state: "used" });
  updateUndoEntry(unavailable!.id, {
    state: "unavailable",
    reason: "This draft was edited, scheduled, sent or removed; it has been kept",
  });
}
