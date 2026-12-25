import { Box, CssBaseline } from "@mui/material";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { BrowserProductTheme } from "../../browserProductTheme";
import type { ReaderMessageCursor } from "./readerDomHelpers";
import { FollowBar } from "./DesktopConversationReader";

interface DockState {
  width: number;
  following: boolean;
  newCount: number;
  focused: boolean;
  cursor: boolean;
}

const noop = (): void => {};
const cursor: ReaderMessageCursor = {
  id: "dock:2",
  key: "2",
  index: 2,
  total: 2,
  actions: ["y", "Y", "B", "L"],
};
const messages = ["1", "2"].map((key) => ({
  kind: "message" as const,
  role: "assistant" as const,
  key,
  chunks: [{ type: "text" as const, text: "Reply" }],
}));
const lifecycle = {
  stop: { busy: true, open: noop },
  compact: {
    used: 31_000,
    size: 100_000,
    stale: false,
    running: false,
    title: "Compact conversation",
    open: noop,
  },
  clear: { open: noop },
};

/** The real reader dock in a pane of a chosen width; screenshots reuse it. */
export function mountReaderDockFixture(): {
  pane: HTMLElement;
  show: (state: DockState) => Promise<void>;
  unmount: () => void;
} {
  const pane = document.createElement("div");
  document.body.append(pane);
  const root = createRoot(pane);
  return {
    pane,
    async show(state) {
      flushSync(() =>
        root.render(
          <BrowserProductTheme>
            <CssBaseline />
            <Box sx={{ position: "relative", width: state.width, height: 160 }}>
              <FollowBar
                paneId={1}
                following={state.following}
                newCount={state.newCount}
                inScope={state.focused}
                cursor={state.cursor ? cursor : null}
                messages={messages}
                onClick={noop}
                onMessageAction={noop}
                onClearCursor={noop}
                onJump={noop}
                projection="history"
                onToggleProjection={noop}
                onOpenBranches={noop}
                lifecycle={lifecycle}
              />
            </Box>
          </BrowserProductTheme>,
        ),
      );
      // The dock settles from ResizeObserver callbacks.
      for (let i = 0; i < 3; i++) await new Promise((resolve) => requestAnimationFrame(resolve));
    },
    unmount() {
      flushSync(() => root.unmount());
      pane.remove();
    },
  };
}

function check(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}

const overlaps = (a: DOMRect, b: DOMRect): boolean =>
  a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;

const places = (pane: HTMLElement): string =>
  [...pane.querySelectorAll("button, button > *")]
    .filter((node) => !node.matches(".MuiTouchRipple-root"))
    .map((node) => {
      const { left, top, width, height } = node.getBoundingClientRect();
      return [left, top, width, height].map((value) => value.toFixed(1)).join(" ");
    })
    .join("|");

function checkFollowButton(pane: HTMLElement, state: DockState): void {
  const at = JSON.stringify(state);
  const button = pane.querySelector<HTMLElement>("[data-cockpit-follow] button");
  const icon = button?.querySelector("svg");
  const keycap = button?.querySelector("kbd");
  check(button && icon && keycap, `follow control lost its icon or key: ${at}`);
  const count = button.querySelector("[data-reader-new-count]");
  const unread = !state.following && state.newCount > 0;
  check(Boolean(count) === unread, `count presence is wrong: ${at}`);
  const name = state.following
    ? "Stay here (hold auto-follow) (F)"
    : unread
      ? `Jump to latest (${String(state.newCount)} new) (G)`
      : "Jump to latest (G)";
  check(button.getAttribute("aria-label") === name, `accessible name changed: ${at}`);
  if (!count) return;
  check(
    count.textContent === (state.newCount > 99 ? "99+" : String(state.newCount)),
    `count text is wrong: ${at}`,
  );
  const box = count.getBoundingClientRect();
  const outer = button.getBoundingClientRect();
  check(!overlaps(box, keycap.getBoundingClientRect()), `count covers the key hint: ${at}`);
  check(!overlaps(box, icon.getBoundingClientRect()), `count covers the arrow: ${at}`);
  check(
    box.left >= outer.left &&
      box.right <= outer.right &&
      box.top >= outer.top &&
      box.bottom <= outer.bottom,
    `count leaves the button: ${at}`,
  );
}

export async function runReaderDockBrowserConformance(): Promise<string[]> {
  const { pane, show, unmount } = mountReaderDockFixture();
  try {
    for (const width of [900, 480, 260]) {
      for (const focused of [true, false]) {
        for (const withCursor of [false, true]) {
          const base = { width, focused, cursor: withCursor };
          let still: string | null = null;
          for (const [following, newCount] of [
            [true, 0],
            [false, 0],
            [false, 1],
            [false, 32],
            [false, 99],
            [false, 150],
          ] as const) {
            const state = { ...base, following, newCount };
            await show(state);
            checkFollowButton(pane, state);
            const now = places(pane);
            still ??= now;
            check(now === still, `the dock moved: ${JSON.stringify(state)}`);
          }
        }
      }
    }
    return [
      "arrow, unread count and key hint stay apart inside the follow control",
      "no dock control moves when following stops or the unread count appears or grows",
    ];
  } finally {
    unmount();
  }
}
