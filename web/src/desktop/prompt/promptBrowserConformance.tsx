import { runBtwBrowserConformance } from "../../btw/btwBrowserConformance";
import { Box, CssBaseline } from "@mui/material";
import { createRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { BrowserProductTheme } from "../../browserProductTheme";
import { SurfaceScope } from "../../surface/SurfaceProfile";
import { classifySurface } from "../../surface/profile";
import { PlatformComposerEditor } from "../../composer/PlatformComposerEditor";
import type { ComposerEditorHandle } from "../../ComposerEditor";
import { DesktopComposerToolbarView } from "../DesktopComposerToolbar";
import { DesktopWorkspaceProvider, useDesktopWorkspace } from "../DesktopWorkspaceController";
import { DesktopCommandProvider } from "../commands/DesktopCommandProvider";
import { PromptConfirmModal } from "./PromptConfirmModal";
import { REPEAT_STOP } from "./usePromptConfirmKeys";
import { runPromptWorkbenchConformance } from "./promptWorkbenchBrowserConformance";
import { isMac } from "../../platform";

// Headless Chromium does not guarantee fine-pointer media queries.
const desktopProfile = classifySurface({
  finePointer: true,
  hover: true,
  tabletWidth: true,
  touchCapable: false,
  desktopHost: true,
});

const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 60));
function assert(condition: unknown, detail: string): asserts condition {
  if (!condition) throw new Error(detail);
}
function press(key: string, code: string, extra: Partial<KeyboardEventInit> = {}): void {
  flushSync(() => {
    (document.activeElement ?? window).dispatchEvent(
      new KeyboardEvent("keydown", {
        key,
        code,
        bubbles: true,
        cancelable: true,
        ...extra,
      }),
    );
  });
}
const mod = isMac ? { metaKey: true } : { ctrlKey: true };

function ToolbarHarness({
  editor,
  sendRef,
  calls,
  captureFocus,
  captureStop,
}: {
  editor: React.RefObject<ComposerEditorHandle | null>;
  sendRef: React.RefObject<HTMLButtonElement | null>;
  calls: string[];
  captureFocus: (focus: () => void) => void;
  captureStop: (stop: () => void) => void;
}) {
  const workspace = useDesktopWorkspace();
  captureFocus(() => workspace.focusRegion("prompt.composer"));
  const [busy, setBusy] = useState(true);
  const [confirm, setConfirm] = useState(false);
  const showStop = () => setConfirm(true);
  captureStop(showStop);
  return (
    <Box data-desktop-pane="prompt" sx={{ height: 460, display: "flex", flexDirection: "column" }}>
      <Box
        data-desktop-region="prompt.composer"
        tabIndex={-1}
        sx={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0 }}
      >
        <PlatformComposerEditor
          ref={editor}
          value="A real CM6 prompt"
          onChange={() => {}}
          sessionId="prompt-v4-fixture"
          commands={() => []}
          vim={false}
          fill
          borderless
        />
        <DesktopComposerToolbarView
          session={{
            compact: {
              used: 51_000,
              size: 100_000,
              stale: false,
              running: false,
              title: "Compact · context 51%",
              open: () => calls.push("compact"),
            },
            clear: { open: () => calls.push("clear") },
            stop: { busy, open: showStop },
            dialogs: confirm ? (
              <PromptConfirmModal
                title="Stop current turn?"
                label="Stop"
                danger
                repeat={REPEAT_STOP}
                onConfirm={() => {
                  calls.push("stop");
                  setConfirm(false);
                  setBusy(false);
                }}
                onCancel={() => setConfirm(false)}
              />
            ) : (
              <></>
            ),
          }}
          editorRef={editor}
          sendButtonRef={sendRef}
          canInsert
          sendable
          canJumpFront
          canForce
          canCurrentTurn
          onCurrentTurn={() => calls.push("steer")}
          pending={false}
          progress={false}
          sendLabel="Queue"
          sendDescription="Queue for next turn"
          unavailableReason=""
          overlayOpen={false}
          onAttach={() => calls.push("attach")}
          onJumpFront={() => calls.push("front")}
          onForce={() => calls.push("delivery")}
          onSubmit={() => calls.push("send")}
        />
      </Box>
    </Box>
  );
}

async function runPromptToolbarConformance(): Promise<string[]> {
  const container = document.createElement("div");
  document.body.append(container);
  container.style.width = "960px";
  const oldFont = document.documentElement.style.fontSize;
  document.documentElement.style.fontSize = "13px";
  const root = createRoot(container);
  const editor = createRef<ComposerEditorHandle>();
  const sendRef = createRef<HTMLButtonElement>();
  const calls: string[] = [];
  let focusPrompt = () => {};
  let showStop = () => {};
  try {
    flushSync(() =>
      root.render(
        <SurfaceScope profile={desktopProfile}>
          <BrowserProductTheme>
            <CssBaseline />
            <DesktopWorkspaceProvider>
              <DesktopCommandProvider>
                <ToolbarHarness
                  editor={editor}
                  sendRef={sendRef}
                  calls={calls}
                  captureFocus={(focus) => {
                    focusPrompt = focus;
                  }}
                  captureStop={(stop) => {
                    showStop = stop;
                  }}
                />
              </DesktopCommandProvider>
            </DesktopWorkspaceProvider>
          </BrowserProductTheme>
        </SurfaceScope>,
      ),
    );
    await tick();
    assert(editor.current, "Production CM6 editor mounted");
    flushSync(focusPrompt);
    editor.current.focusSelection({ anchor: 2, head: 6 });
    const content = container.querySelector(".cm-content");
    assert(content, "Production CodeMirror content mounted");
    const click = (id: string) => {
      const button = container.querySelector<HTMLButtonElement>(`[data-composer-action="${id}"]`);
      assert(button, `Missing ${id}`);
      flushSync(() => button.click());
    };
    await checkToolbarWidths(container);
    await tick();
    assert(container.querySelector(".cm-content") === content, "Resize kept the same CM6 DOM");
    assert(editor.current.getSelection().anchor === 2, "Resize retained selection");
    container.style.width = "960px";
    await tick();
    press("Enter", "Enter", mod);
    press("Enter", "Enter", { ...mod, shiftKey: true });
    assert(
      calls.join(",") === "delivery,steer",
      "Choose delivery and explicit Steer enter disjoint handlers",
    );
    assert(
      !container.querySelector('[data-composer-action="draft"], [data-composer-action="schedule"]'),
      "Prompt has no draft or schedule action",
    );
    press("s", "KeyS", mod);
    assert(calls.length === 2, "Save chord does not park a new prompt");
    click("stop");
    await tick();
    const modal = document.querySelector('[data-ui-overlay="confirm"]');
    assert(modal, "Stop opens a v4 confirm");
    assert(
      ![...modal.querySelectorAll("button")].some(
        (button) => button.textContent?.trim() === "Cancel",
      ),
      "Only header close dismisses",
    );
    press("Enter", "Enter");
    assert(calls.at(-1) === "steer", "Bare Enter cannot stop");
    press(".", "Period", { ...mod, repeat: true });
    assert(calls.at(-1) === "steer", "Held stop chord cannot confirm");
    press("Escape", "Escape");
    assert(!document.querySelector('[data-ui-overlay="confirm"]'), "Esc cancels");
    flushSync(showStop);
    await tick();
    press(".", "Period", mod);
    await tick();
    assert(calls.at(-1) === "stop", "Fresh repeated stop chord confirms");
    assert(!container.querySelector('[data-composer-action="steer"]'), "Idle turn omits Steer");
    return [
      "Real CM6 identity and selection",
      "V4 prompt toolbar geometry",
      "Independent delivery picker and Steer chords",
      "Retired draft and schedule actions absent",
      "Exclusive interrupt confirmation",
      "Repeat chord and idle Steer visibility",
    ];
  } finally {
    document.documentElement.style.fontSize = oldFont;
    root.unmount();
    container.remove();
  }
}

/** L50 permits a mandatory strip to scroll once no secondary chip remains
 * to fold. A reachable chip must still fit whole within that scrollport. */
export function reachableControl(item: HTMLElement, bounds: DOMRect): boolean {
  const rect = item.getBoundingClientRect();
  for (let parent = item.parentElement; parent; parent = parent.parentElement) {
    if (!/auto|scroll/.test(getComputedStyle(parent).overflowX)) continue;
    const port = parent.getBoundingClientRect();
    if (rect.left >= port.left - 1 && rect.right <= port.right + 1) continue;
    if (parent.clientWidth < rect.width - 1) return false;
    const saved = parent.scrollLeft;
    parent.scrollLeft += rect.right > port.right ? rect.right - port.right : rect.left - port.left;
    const reached = item.getBoundingClientRect();
    parent.scrollLeft = saved;
    return (
      reached.left >= bounds.left - 1 &&
      reached.right <= bounds.right + 1 &&
      reached.left >= port.left - 1 &&
      reached.right <= port.right + 1
    );
  }
  return rect.left >= bounds.left - 1 && rect.right <= bounds.right + 1;
}

async function checkToolbarWidths(container: HTMLElement): Promise<void> {
  const visible = (element: HTMLElement): boolean =>
    getComputedStyle(element).visibility === "visible" &&
    element.getClientRects().length > 0 &&
    !element.closest("[inert]");
  const oldFont = document.documentElement.style.fontSize;
  try {
    for (const font of [8.32, 13]) {
      document.documentElement.style.fontSize = `${font}px`;
      for (const width of [960, 600, 420, 340, 280, 220]) {
        container.style.width = `${width}px`;
        await tick();
        const toolbar = container.querySelector<HTMLElement>("[data-desktop-composer-toolbar]")!;
        const bounds = toolbar.getBoundingClientRect();
        assert(toolbar.scrollWidth <= toolbar.clientWidth + 1, `Toolbar width ${width}/${font}`);
        const send = toolbar.querySelector<HTMLButtonElement>('[data-composer-action="send"]');
        assert(
          send && visible(send) && send.querySelector("kbd"),
          `Send keeps keycap at ${width}/${font}`,
        );
        assert(
          send.querySelector("[data-ui-dropdown-caret]"),
          `Send keeps caret at ${width}/${font}`,
        );
        const sendBounds = send.getBoundingClientRect();
        assert(
          sendBounds.left >= bounds.left + 2 &&
            sendBounds.right <= bounds.right - Math.max(2, (3 * font) / 10.4) &&
            sendBounds.right >= bounds.right - (10 * font) / 10.4,
          `Send is fully visible and keeps right padding at ${width}/${font}`,
        );
        assert(
          !send.textContent?.includes("Queue") && !send.textContent?.includes("Send"),
          "Send is icon-only",
        );
        for (const button of toolbar.querySelectorAll<HTMLElement>("button")) {
          if (!visible(button)) continue;
          assert(
            reachableControl(button, bounds),
            `Every inline control fits or remains reachable at ${width}/${font}: ${button.getAttribute("aria-label")}`,
          );
        }
      }
    }
  } finally {
    document.documentElement.style.fontSize = oldFont;
  }
}

export async function runPromptBrowserConformance(): Promise<string[]> {
  const original = globalThis.matchMedia;
  // The existing Vim extension also checks native pointer media directly.
  globalThis.matchMedia = (query) => {
    if (query.includes("(pointer: fine)") || query.includes("(hover: hover)")) {
      return {
        media: query,
        matches: true,
        onchange: null,
        addListener() {},
        removeListener() {},
        addEventListener() {},
        removeEventListener() {},
        dispatchEvent: () => true,
      };
    }
    return original.call(globalThis, query);
  };
  try {
    await runBtwBrowserConformance();
    return [...(await runPromptToolbarConformance()), ...(await runPromptWorkbenchConformance())];
  } finally {
    globalThis.matchMedia = original;
  }
}
