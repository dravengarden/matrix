import { runComposerImeBrowserConformance } from "./desktop/vim/composerImeBrowserConformance";
import { reachableControl, runPromptBrowserConformance } from "./desktop/prompt/promptBrowserConformance";
import { checkInputVim } from "./desktop/inputVimBrowserConformance";
import { checkImeShortcutChrome } from "./desktop/imeShortcutBrowserConformance";
import { checkDeliveryPicker } from "./deliveryPickerBrowserConformance";
import { runDraftQueueLifecycleBrowserConformance } from "./desktop/prompt/draftQueueLifecycleBrowserConformance";
import {
  checkNativeMarkdownLinks,
  checkUnavailableMarkdownImage,
} from "./nativeMarkdownLinksBrowserConformance";
import { checkComposerDraftPersistence } from "./composer/composerDraftBrowserConformance";
import { checkDraftKeyboard } from "./desktop/draftKeyboardBrowserConformance";
import { checkPromptSuggestion } from "./composer/promptSuggestionBrowserConformance";
import {
  checkPendingEditSurvivesOwnSave,
  checkPendingPanelLayout,
  checkPendingPreviewTouchDisclosure,
} from "./pendingPanelBrowserConformance";
import { createRef, StrictMode, useState } from "react";
import { flushSync } from "react-dom";
import { checkCallNoticeLayout } from "./callNoticeBrowserConformance";
import { createRoot } from "react-dom/client";
import { Box, CssBaseline } from "@mui/material";
import { BrowserProductTheme } from "./browserProductTheme";
import { SurfaceProvider, SurfaceScope } from "./surface/SurfaceProfile";
import { classifySurface } from "./surface/profile";
import type { ComposerEditorHandle } from "./ComposerEditor";
import { PlatformComposerEditor } from "./composer/PlatformComposerEditor";
import {
  DesktopComposerToolbarView,
  type DesktopComposerToolbarProps,
} from "./desktop/DesktopComposerToolbar";
import { DesktopPromptWorkbench } from "./desktop/DesktopPromptWorkbench";
import {
  DesktopWorkspaceProvider,
  useDesktopWorkspace,
} from "./desktop/DesktopWorkspaceController";
import {
  DesktopCommandProvider,
  useDesktopCommands,
} from "./desktop/commands/DesktopCommandProvider";
import { desktopShortcutCaps } from "./desktop/commands/DesktopKeycap";
import {
  desktopLeaderLabel,
  DESKTOP_COMPOSER_FORMAT_CHORDS,
  DESKTOP_WORKSPACE_KEYS,
} from "./desktop/commands/workspaceShortcuts";
import { clearImeStatus, setImeComposing } from "./desktop/vim/imeStatusStore";
import { isMac } from "./platform";
import { getVimSetting, setVimSetting } from "./vimSetting";
import type { SessionMeta } from "./protocol";
import type { QueuedMessage } from "./store/types";
import { rt, setInteractiveState } from "./store/state";

export { runComposerImeBrowserConformance, runDraftQueueLifecycleBrowserConformance };

const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 35));
async function waitForMenuClose(): Promise<void> {
  for (let attempt = 0; attempt < 60 && document.querySelector("[role='menu']"); attempt++)
    await tick();
  check(!document.querySelector("[role='menu']"), "File/menu layer settled");
}
function check(value: unknown, message: string): asserts value {
  if (!value) throw new Error(message);
}

function laidOutControl(item: HTMLElement): boolean {
  return (
    item.getClientRects().length > 0 &&
    getComputedStyle(item).visibility === "visible" &&
    !item.closest("[inert],[aria-hidden=true]")
  );
}

/** Exercise the live Workbench dispatch and the actual delivery picker,
 * without sending a prompt or a policy mutation to a backend. */
async function checkSmartPromptDelivery(): Promise<string> {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const editorRef = createRef<ComposerEditorHandle>();
  const sendButtonRef = createRef<HTMLButtonElement>();
  const original = {
    state: rt.state,
    presented: rt.presentedState,
    abandoned: rt.productSessionAbandoned,
    fetch: globalThis.fetch,
  };
  const calls: string[] = [];
  const base: SessionMeta = {
    id: "smart-send-fixture",
    title: "Smart Send",
    provider: "codex",
    cwd: "/fixture",
    status: "running",
  };
  const queued: QueuedMessage = { id: "earlier", text: "Earlier prompt", attachments: [] };
  const noop = () => {};
  const mod = isMac ? { metaKey: true } : { ctrlKey: true };
  const profile = classifySurface({
    finePointer: true,
    hover: true,
    tabletWidth: true,
    touchCapable: false,
    desktopHost: true,
  });
  let focusPrompt = noop;
  rt.productSessionAbandoned = true;
  globalThis.fetch = (async (input, init) => {
    if (String(input) !== `/api/sessions/${base.id}/delivery-options`)
      return original.fetch(input, init);
    return Response.json({
      target: null,
      steer: false,
      controls: { version: 1, next_checkpoint: false },
      status: rt.state.sessionsById.get(base.id)?.status ?? "running",
      paused: false,
      hold: null,
      policy: { mode: "next_turn", revision: 0 },
    });
  }) as typeof fetch;

  function Harness({
    session,
    connected,
    queue,
  }: {
    session: SessionMeta;
    connected: boolean;
    queue: QueuedMessage[];
  }) {
    const workspace = useDesktopWorkspace();
    focusPrompt = () => workspace.focusRegion("prompt.composer");
    const busy = session.status === "busy";
    const paused = !!session.paused;
    return (
      <Box
        data-desktop-pane="prompt"
        sx={{ width: 420, height: 430, display: "flex", flexDirection: "column" }}
      >
        <DesktopPromptWorkbench
          sessionId={session.id}
          status={session.status}
          serverConnected={connected}
          paused={paused}
          currentTurnAvailable={false}
          queue={queue}
          drafts={[]}
          commands={() => []}
          handedOff={false}
          overlayOpen={false}
          newPromptEditorRef={editorRef}
          sendButtonRef={sendButtonRef}
          newPrompt={{
            sendable: true,
            canInsert: true,
            canJumpFront: queue.length > 0,
            canForce: busy || paused || queue.length > 0,
            canCurrentTurn: false,
            pending: false,
            progress: false,
            sendLabel: busy || paused || queue.length > 0 || !connected ? "Queue" : "Send",
            sendDescription: "Send message",
            unavailableReason: "",
            onAttach: noop,
            onJumpFront: noop,
            onForce: noop,
            onCurrentTurn: noop,
            onSubmit: noop,
            onDeliver: ({ mode }) => {
              calls.push(mode);
              return true;
            },
            getText: () => editorRef.current?.getValue() ?? "",
          }}
          beforeCanvas={null}
          newPromptCanvas={
            <PlatformComposerEditor
              ref={editorRef}
              value="A real prompt to deliver"
              onChange={noop}
              sessionId={session.id}
              commands={() => []}
              vim={false}
              fill
              borderless
            />
          }
          onOpenStop={noop}
        />
      </Box>
    );
  }
  const render = async (session: SessionMeta, queue: QueuedMessage[], connected: boolean) => {
    flushSync(() => {
      setInteractiveState({
        ...rt.state,
        connected,
        sessions: [session],
        sessionsById: new Map([[session.id, session]]),
        queues: new Map([[session.id, queue]]),
      });
      root.render(
        <SurfaceScope profile={profile}>
          <BrowserProductTheme>
            <CssBaseline />
            <DesktopWorkspaceProvider>
              <DesktopCommandProvider>
                <Harness session={session} queue={queue} connected={connected} />
              </DesktopCommandProvider>
            </DesktopWorkspaceProvider>
          </BrowserProductTheme>
        </SurfaceScope>,
      );
    });
    await tick();
    flushSync(focusPrompt);
    editorRef.current?.focusEnd();
  };
  const press = (key: string, code: string, modifiers: Partial<KeyboardEventInit> = {}) =>
    flushSync(() =>
      document.activeElement?.dispatchEvent(
        new KeyboardEvent("keydown", { key, code, bubbles: true, cancelable: true, ...modifiers }),
      ),
    );
  const picker = () => document.querySelector<HTMLElement>('[data-delivery-command="next"]');
  const expectPicker = async (
    before: number,
    detail: string,
    idle: boolean,
    choice?: "send" | "send_and_pause",
  ) => {
    for (let attempt = 0; attempt < 60 && !picker(); attempt++) await tick();
    check(picker() && calls.length === before, `${detail} opens Deliver without submitting`);
    check(sendButtonRef.current?.getAttribute("aria-expanded") === "true", "Send caret opens");
    const rows = Array.from(document.querySelectorAll<HTMLElement>("[data-delivery-command]"));
    if (idle) {
      check(
        rows.length >= 2 && rows.length <= 3 && rows[0] === picker() &&
          rows[0]?.dataset.deliveryCommand === "next" &&
          rows[1]?.dataset.deliveryCommand === "pause" &&
          document.activeElement === rows[0],
        "Idle pre-highlights Send now before Queue & pause drain",
      );
      press("j", "KeyJ");
      check(document.activeElement === rows[1], "j moves to Queue & pause drain");
      press("ArrowUp", "ArrowUp");
      check(document.activeElement === rows[0], "ArrowUp moves back to Send");
      if (choice === "send_and_pause") press("ArrowDown", "ArrowDown");
      if (choice) press("Enter", "Enter");
      else press("Escape", "Escape");
    } else {
      check(rows.some(row => row.dataset.deliveryCommand === "front"), "Non-idle exposes full delivery modes");
      if (choice) flushSync(() => picker()?.click());
      else press("Escape", "Escape");
    }
    await waitForMenuClose();
    check(!document.querySelector('[data-ui-overlay="confirm"]'), "Delivery choice needs no secondary confirmation");
    check(sendButtonRef.current?.getAttribute("aria-expanded") === "false", "Send caret closes");
    check(
      choice ? calls.length === before + 1 && calls.at(-1) === choice : calls.length === before,
      choice ? "Choosing a delivery submits exactly once" : "Closing Deliver never submits",
    );
    flushSync(focusPrompt);
    editorRef.current?.focusEnd();
  };
  try {
    for (const { name, session, queue, connected, idle } of [
      { name: "Idle", session: base, queue: [], connected: true, idle: true },
      {
        name: "Busy",
        session: { ...base, status: "busy" as const },
        queue: [],
        connected: true,
        idle: false,
      },
      {
        name: "Awaiting input",
        session: { ...base, attention: { approvals: 0, questions: 1 } },
        queue: [],
        connected: true,
        idle: false,
      },
      { name: "Non-empty queue", session: base, queue: [queued], connected: true, idle: false },
      { name: "Offline", session: base, queue: [], connected: false, idle: false },
      {
        name: "Paused",
        session: { ...base, paused: true },
        queue: [],
        connected: true,
        idle: false,
      },
    ]) {
      await render(session, queue, connected);
      const send = sendButtonRef.current;
      check(send && !send.disabled, `${name} has a ready Send button`);
      check(
        send.getAttribute("aria-haspopup") === "menu" &&
          send.querySelector("[data-ui-dropdown-caret]") &&
          send.getAttribute("aria-expanded") === "false",
        `${name} always exposes the delivery dropdown`,
      );
      const before = calls.length;
      flushSync(() => send.click());
      await expectPicker(before, `${name} click`, idle);
      press("Enter", "Enter", mod);
      await expectPicker(before, `${name} Mod+Enter`, idle, "send");
      if (idle) {
        const beforeOverride = calls.length;
        press("Enter", "Enter", { altKey: true });
        await expectPicker(beforeOverride, "Idle Alt+Enter", true, "send_and_pause");
        check(
          !host.querySelector('[data-composer-action="overflow"]'),
          "Delivery needs no secondary menu",
        );
        check(
          host.querySelector('[data-composer-action="save-draft"]:not(:disabled)'),
          "Save to Draft is a real first-class action",
        );
      }
    }
    return "Desktop Send click and Mod+Enter always open Deliver; idle pre-highlights Send, and immediate mode selection or Escape retains the single button and caret";
  } finally {
    root.unmount();
    host.remove();
    globalThis.fetch = original.fetch;
    rt.productSessionAbandoned = original.abandoned;
    rt.state = original.state;
    rt.presentedState = original.presented;
  }
}

/** Real toolbar, CodeMirror, command dispatcher and product theme; no account. */
export async function runDesktopComposerBrowserConformance(
  observe?: () => Promise<void>,
): Promise<string[]> {
  const container = document.createElement("div");
  container.style.width = "960px";
  document.body.append(container);
  const root = createRoot(container);
  const editorRef = createRef<ComposerEditorHandle>();
  const sendButtonRef = createRef<HTMLButtonElement>();
  const calls: string[] = [];
  let setOptions!: (next: Partial<DesktopComposerToolbarProps>) => void;
  let workspace!: ReturnType<typeof useDesktopWorkspace>;
  let commands!: ReturnType<typeof useDesktopCommands>;
  function Harness() {
    workspace = useDesktopWorkspace();
    commands = useDesktopCommands();
    const [options, update] = useState<Partial<DesktopComposerToolbarProps>>({});
    setOptions = update;
    return (
      <Box
        data-desktop-pane="prompt"
        sx={{
          display: "flex",
          flexDirection: "column",
          height: 650,
          minHeight: 0,
        }}
      >
        <Box
          sx={{
            px: 2,
            py: 1,
            borderBottom: 1,
            borderColor: "divider",
            fontSize: "0.7rem",
            letterSpacing: ".15em",
            color: "text.secondary",
          }}
        >
          PROMPT
        </Box>
        <Box
          data-desktop-region="prompt.composer"
          tabIndex={-1}
          sx={{
            display: "flex",
            flexDirection: "column",
            flex: 1,
            minHeight: 0,
          }}
        >
          <PlatformComposerEditor
            ref={editorRef}
            value="A prompt worth writing"
            onChange={() => {}}
            onSubmit={() => {
              calls.push("send");
              return true;
            }}
            sessionId="composer-fixture"
            commands={() => []}
            vim={false}
            fill
            borderless
            endInset={0}
          />
          <DesktopComposerToolbarView
            session={{
              // A Provider with a compact command at 51% context.
              compact: {
                used: 51_000,
                size: 100_000,
                stale: false,
                running: false,
                title: "Compact conversation · context 51%",
                open: () => calls.push("compact"),
              },
              clear: { open: () => calls.push("clear") },
              stop: { busy: false, open: () => calls.push("stop") },
              dialogs: <></>,
            }}
            editorRef={editorRef}
            sendButtonRef={sendButtonRef}
            canInsert
            sendable
            canJumpFront
            canForce={false}
            canCurrentTurn
            onCurrentTurn={() => {
              calls.push("current-turn");
            }}
            pending={false}
            progress={false}
            sendLabel="Send"
            sendDescription="Send message"
            unavailableReason="Write a message first"
            overlayOpen={false}
            onAttach={() => {
              calls.push("attach");
            }}
            onJumpFront={() => {
              calls.push("next");
            }}
            onForce={() => {
              calls.push("force");
            }}
            onSubmit={() => {
              calls.push("send");
            }}
            {...options}
          />
        </Box>
        <button
          type="button"
          data-desktop-pane="conversation"
          data-desktop-region="conversation.transcript"
        >
          Conversation
        </button>
      </Box>
    );
  }
  const button = (id: string): HTMLButtonElement => {
    const element = container.querySelector<HTMLButtonElement>(`[data-composer-action="${id}"]`);
    check(element, `Missing ${id} at ${container.style.width}`);
    return element;
  };
  const key = (key: string, code: string, modifiers: Partial<KeyboardEventInit> = {}): void => {
    flushSync(() =>
      (document.activeElement ?? globalThis).dispatchEvent(
        new KeyboardEvent("keydown", {
          key,
          code,
          bubbles: true,
          cancelable: true,
          ...modifiers,
        }),
      ),
    );
  };
  const prefix = (): void => key("k", "KeyK", isMac ? { metaKey: true } : { altKey: true });
  // A leader path: one key at the root (`A`) or a group and its key (`MB`).
  const sequence = (path: string): void => {
    prefix();
    for (const letter of path) {
      key(letter.toLowerCase(), letter === "/" ? "Slash" : `Key${letter.toUpperCase()}`);
    }
  };
  const click = (id: string): void => flushSync(() => button(id).click());
  const results: string[] = [];
  const originalFont = document.documentElement.style.fontSize;
  const originalVim = getVimSetting();
  // The opening harness deliberately renders a non-Vim editor; the global
  // format-chord policy must agree (Ctrl+B/Ctrl+I otherwise belong to Vim).
  setVimSetting(false);
  try {
    const smartDelivery = await checkSmartPromptDelivery();
    flushSync(() =>
      root.render(
        <StrictMode>
          <SurfaceProvider>
            <BrowserProductTheme>
              <CssBaseline />
              <DesktopWorkspaceProvider>
                <DesktopCommandProvider>
                  <Harness />
                </DesktopCommandProvider>
              </DesktopWorkspaceProvider>
            </BrowserProductTheme>
          </SurfaceProvider>
        </StrictMode>,
      ),
    );
    await tick();
    check(editorRef.current, "Real editor mounted");
    flushSync(() => workspace.focusRegion("prompt.composer"));
    editorRef.current.focusSelection({ anchor: 2, head: 8 });
    const editorNode = container.querySelector(".cm-content");
    const selection = editorRef.current.getSelection();
    for (const font of [16, 22]) {
      document.documentElement.style.fontSize = `${font}px`;
      for (const width of [320, 400, 420, 480, 540, 600, 760, 960, 1560]) {
        container.style.width = `${width}px`;
        await tick();
        const toolbar = container.querySelector<HTMLElement>("[data-desktop-composer-toolbar]")!;
        const bounds = toolbar.getBoundingClientRect();
        check(
          toolbar.scrollWidth <= toolbar.clientWidth + 1,
          `No toolbar overflow at ${width}/${font}`,
        );
        const visible = [...toolbar.querySelectorAll<HTMLButtonElement>("button")].filter(
          laidOutControl,
        );
        for (const item of visible) {
          check(reachableControl(item, bounds), `${item.ariaLabel} inside ${width}/${font}`);
        }
        check(
          !toolbar.querySelector('[data-composer-action="run-next"], [data-composer-action="compact"], [data-composer-action="clear"], [data-composer-action="overflow"]'),
          "Context, queue-first and delivery modes have no duplicate controls",
        );
        for (const id of ["attach", "send", "save-draft", "more"]) {
          check(
            button(id).getClientRects().length > 0,
            `${id} remains visible at ${width}/${font}`,
          );
        }
        check(
          Boolean(toolbar.querySelector('[data-composer-action="reference"]')) &&
            button("attach").querySelectorAll("svg").length === 1,
          "Reference (@) and Attach (paperclip) are separate single-icon actions",
        );
        check(
          button("send").querySelector('[data-testid="SendIcon"]') &&
            button("send").querySelector("kbd")?.getAttribute("aria-label") ===
              desktopShortcutCaps("Mod+Enter").join(" ") &&
            !button("send").textContent?.includes("Send") &&
            button("send").ariaLabel === "Send message · Choose delivery mode" &&
            button("send").querySelector("[data-ui-dropdown-caret]"),
          "Send uses the paper plane and keycap, with an accessible label",
        );
        check(
          !toolbar.querySelector(
            '[data-prompt-send-split], [data-composer-action="delivery"], [data-prompt-measure="delivery"]',
          ) && toolbar.querySelectorAll('[data-composer-action="send"]').length === 1,
          "Exactly one Send dropdown, with no split action or separate hidden width reservation",
        );
        check(
          button("stop").disabled &&
            getComputedStyle(button("stop")).visibility === "visible" &&
            Boolean(
              button("stop").compareDocumentPosition(button("send")) &
                Node.DOCUMENT_POSITION_FOLLOWING,
            ),
          `Idle Stop stays visible and disabled before Send at ${width}/${font}`,
        );
        check(
          button("save-draft").disabled && button("save-draft").querySelector("kbd"),
          "Standalone toolbar keeps the unavailable Save to Draft slot mounted and disabled",
        );
        // The fixed delivery strip stays on one line, with a scroll fallback
        // at exceptionally narrow or enlarged text widths.
        const delivery = [
          ...toolbar.querySelectorAll<HTMLElement>("[data-composer-delivery] button"),
        ].filter(laidOutControl);
        const tops = delivery.map((item) => Math.round(item.getBoundingClientRect().bottom));
        // The strip stays aligned even when the mandatory controls must scroll.
        check(
          Math.max(...tops) - Math.min(...tops) <= 6,
          `Delivery row stays on one line at ${width}/${font}: ${delivery
            .map(
              (item) =>
                `${item.dataset.composerAction}@${Math.round(item.getBoundingClientRect().bottom)}`,
            )
            .join(" ")}`,
        );
        const sendRight = button("send").getBoundingClientRect().right;
        check(
          sendRight >= bounds.right - (10 * font) / 10.4 && sendRight <= bounds.right - (3 * font) / 10.4,
          "Send remains at right edge with breathing room",
        );
        check(container.querySelector(".cm-content") === editorNode, "Resize retains editor DOM");
        check(
          JSON.stringify(editorRef.current.getSelection()) === JSON.stringify(selection),
          "Resize retains selection",
        );
      }
    }
    document.documentElement.style.fontSize = originalFont;
    container.style.width = "960px";
    await tick();
    await observe?.();
    results.push(
      "320–1560px panes and enlarged text retain visible delivery controls, one paper-plane Send at the right edge, editor and selection",
    );

    for (const [letter, call] of [
      ["F", "attach"],
      ["J", "next"],
    ]) {
      sequence(letter!);
      if (letter === "F") {
        await tick();
        check(document.querySelector("[role=menu]"), "␣F opens the shared file picker");
        key("a", "KeyA");
        await waitForMenuClose();
      }
      check(calls.at(-1) === call, `${letter} dispatches ${call}`);
    }
    const beforeRemoved = calls.length;
    key("s", "KeyS", isMac ? { metaKey: true } : { ctrlKey: true });
    sequence("H");
    check(calls.length === beforeRemoved, "Retired save and schedule chords do not dispatch");
    key("Enter", "Enter", { altKey: true });
    check(
      calls.at(-1) === "force",
      "Idle Alt+Enter opens delivery even without a contextual force hint",
    );
    check(!commands.list().some(c => ["composer.schedule", "composer.saveDraft", "composer.savePending", "composer.overflow", "composer.fork", "document.useInSession", "document.copyToSession"].includes(c.id)), "Retired and unavailable actions are not registered in the normal prompt");
    results.push("No schedule or junk-drawer commands; Save stays mounted even without a handler");
    // Space leader (FOCUS.md "Leader"): armed only where Matrix owns the
    // key, lights every live slot, and leaves typed spaces alone.
    {
      const region = container.querySelector<HTMLElement>(
        "[data-desktop-region='prompt.composer']",
      )!;
      const space = (target: Element, init: KeyboardEventInit = {}) => {
        const event = new KeyboardEvent("keydown", {
          key: " ",
          code: "Space",
          bubbles: true,
          cancelable: true,
          ...init,
        });
        flushSync(() => target.dispatchEvent(event));
        return event;
      };
      const typed = space(container.querySelector("[contenteditable=true], textarea")!);
      check(
        !typed.defaultPrevented && workspace.mode === "normal",
        "Space in a text editor stays text",
      );
      const composing = space(region, { isComposing: true });
      check(
        !composing.defaultPrevented && workspace.mode === "normal",
        "Space confirming an IME candidate stays with the IME",
      );
      const held = space(region, { repeat: true });
      check(!held.defaultPrevented, "Auto-repeated Space never arms");
      const armed = space(region);
      check(
        armed.defaultPrevented && (workspace.mode as string) === "command",
        "Space on Cowboy-owned focus arms the leader",
      );
      const up = new KeyboardEvent("keyup", {
        key: " ",
        code: "Space",
        bubbles: true,
        cancelable: true,
      });
      region.dispatchEvent(up);
      check(up.defaultPrevented, "The leader Space never activates a button on keyup");
      await tick();
      check(
        !button("attach").querySelector("kbd") &&
          !button("slash").querySelector("kbd") &&
          button("source").querySelector("[data-shortcut-state='active']") &&
          button("source").querySelector("kbd")?.getAttribute("aria-label") ===
            desktopLeaderLabel(DESKTOP_WORKSPACE_KEYS.toggleSourceMode).replaceAll("␣", "Space "),
        "Armed leader lights the Source slot while rich-text Slash/Attach omit keycaps",
      );
      flushSync(() =>
        region.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "f",
            code: "KeyF",
            bubbles: true,
            cancelable: true,
          }),
        ),
      );
      await tick();
      check(document.querySelector("[role=menu]"), "␣F opens Files and closes the leader");
      key("a", "KeyA");
      await waitForMenuClose();
      check(calls.at(-1) === "attach" && workspace.mode === "normal", "File picker A attaches");

      space(region);
      flushSync(() =>
        region.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "Escape",
            code: "Escape",
            bubbles: true,
            cancelable: true,
          }),
        ),
      );
      check(workspace.mode === "normal", "Esc closes the leader");
      space(region);
      flushSync(() =>
        document.body.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })),
      );
      check(workspace.mode === "normal", "A pointer press closes the leader");
      results.push(
        "Space leader arms only on Cowboy-owned focus (not text, IME or repeat), swallows its keyup, lights ␣ slots, runs ␣F and closes on Esc/pointer",
      );
    }
    check(
      !container.querySelector('[data-composer-action="next"]'),
      "Queue first belongs to the delivery picker, not a standalone control",
    );
    for (const id of ["attach", "send"]) {
      click(id);
      if (id === "attach") {
        await tick();
        key("a", "KeyA");
        await waitForMenuClose();
      }
      check(calls.at(-1) === (id === "send" ? "force" : id), `${id} click shares action`);
    }
    // Rich text is direct chords, never the leader.
    for (const [id, chord] of Object.entries(DESKTOP_COMPOSER_FORMAT_CHORDS)) {
      check(
        commands
          .list()
          .some(
            (command) =>
              command.id === `composer.format.${id}` &&
              command.shortcut === chord &&
              !command.sequence,
          ),
        `${id} is searchable with its chord`,
      );
    }
    {
      // Obsidian's direct chords run the same format commands as ␣B / ␣I.
      const editor = editorRef.current!;
      flushSync(() => workspace.focusRegion("prompt.composer"));
      if (editor.getValue().trim() === "") editor.insertText("word");
      const mod = isMac ? { metaKey: true } : { ctrlKey: true };
      const original = editor.getValue();
      const end = original.search(/\s|$/);
      editor.focusSelection({ anchor: 0, head: end });
      await tick();
      key("b", "KeyB", mod);
      await tick();
      check(
        editor.getValue() === `**${original.slice(0, end)}**${original.slice(end)}`,
        `Mod+B toggles bold: ${JSON.stringify(editor.getValue())} (focus=${document.activeElement?.className}, region=${workspace.focusedRegion}, mode=${workspace.mode})`,
      );
      const bold = editor.getValue();
      editor.focusSelection(editor.getSelection());
      key("i", "KeyI", mod);
      await tick();
      check(editor.getValue() !== bold && editor.getValue().includes("*"), "Mod+I toggles italic");
      check(
        commands
          .list()
          .some((command) => command.id === "composer.format.bold" && command.shortcut === "Mod+B"),
        "Bold advertises Mod+B in the palette",
      );
      editor.insertText(original, { anchor: 0, head: editor.getValue().length });
      await tick();
    }
    results.push(
      `${smartDelivery}. Buttons, native save/force chords, prefix actions and command palette share callbacks; Mod+B/Mod+I format in the editor`,
    );

    flushSync(() =>
      setOptions({
        sendable: false,
        canInsert: false,
        canForce: false,
        canJumpFront: false,
      }),
    );
    const before = calls.length;
    for (const letter of ["F", "H", "J"]) sequence(letter);
    key("s", "KeyS", isMac ? { metaKey: true } : { ctrlKey: true });
    key("Enter", "Enter", { altKey: true });
    check(calls.length === before, "Unavailable actions never execute from keys");
    for (const id of ["slash", "attach", "send", "save-draft"])
      check(button(id).disabled, `${id} disabled truthfully`);
    for (const options of [
      { pending: true, progress: true },
      { sendLabel: "Queue" as const, sendDescription: "Queue for next turn", canForce: false },
      { sendLabel: "Queue" as const, sendDescription: "Queue for next turn", canForce: true },
      { sendLabel: "Send" as const, sendDescription: "Send message" },
    ]) {
      flushSync(() => setOptions(options));
      check(
        button("send").disabled === Boolean(options.pending),
        "Pending submit blocks repeat click",
      );
      check(
        button("send").ariaLabel === `${options.sendDescription ?? "Send message"} · Choose delivery mode` &&
          button("send").querySelector("svg"),
        "State has truthful accessible Send/Queue label and invariant glyph",
      );
    }
    flushSync(() =>
      setOptions({
        sendLabel: "Queue",
        sendDescription: "Save changes · stays queued for the next turn",
        canSave: true,
        onSave: () => calls.push("save-edit"),
      }),
    );
    check(
      button("save-edit").querySelector("kbd") && button("send").querySelector("kbd"),
      "Save and next-turn send remain separate",
    );
    click("save-edit");
    check(calls.at(-1) === "save-edit", "Save edits without sending");
    click("send");
    check(calls.at(-1) === "force", "Send opens delivery choices for queued edit");
    key("s", "KeyS", isMac ? { metaKey: true } : { ctrlKey: true });
    check(calls.at(-1) === "save-edit", "Queue Mod+S runs save");
    key("Enter", "Enter", isMac ? { metaKey: true } : { ctrlKey: true });
    check(calls.at(-1) === "force", "Queue Mod+Enter opens the same delivery choices");
    container.style.width = "320px";
    await tick();
    const qRow = container.querySelector<HTMLElement>("[data-composer-delivery]")!;
    const qBounds = qRow.getBoundingClientRect();
    check(
      [...qRow.querySelectorAll<HTMLButtonElement>("button")]
        .filter(laidOutControl)
        .every((item) => reachableControl(item, qBounds)) &&
        button("send").getBoundingClientRect().right <= qBounds.right + 1,
      "Queue edit keeps fixed actions reachable without clipping at 320px",
    );
    // Restore a roomy pane for the command-scope checks.
    container.style.width = "960px";
    results.push(
      "Empty, unavailable, preparing/queued, paused and pending states keep stable controls and disabled bindings",
    );

    flushSync(() => setOptions({}));
    editorRef.current.focusSelection({ anchor: 2, head: 8 });
    key("b", "KeyB", isMac ? { metaKey: true } : { ctrlKey: true });
    check(
      editorRef.current.getValue() === "A **prompt** worth writing",
      "Mod+B bolds the current selection",
    );
    flushSync(() => {
      commands
        .list()
        .find((command) => command.id === "composer.format.undo")
        ?.run();
    });
    editorRef.current.focusSelection({ anchor: 2, head: 8 });
    key("x", "KeyX", { ...(isMac ? { metaKey: true } : { ctrlKey: true }), shiftKey: true });
    check(
      editorRef.current.getValue() === "A ~~prompt~~ worth writing",
      `Mod+Shift+X strikes through (got ${editorRef.current.getValue()})`,
    );
    flushSync(() => {
      commands
        .list()
        .find((command) => command.id === "composer.format.undo")
        ?.run();
    });
    editorRef.current.focusSelection({ anchor: 2, head: 8 });
    key("b", "KeyB", isMac ? { metaKey: true } : { ctrlKey: true });
    // Undo stays with the editor (Mod+Z / Vim u) and the toolbar command; the
    // leader keeps Z for zoom.
    flushSync(() => {
      commands
        .list()
        .find((command) => command.id === "composer.format.undo")
        ?.run();
    });
    check(
      editorRef.current.getValue() === "A prompt worth writing",
      "Toolbar formatting is undoable",
    );
    const originalText = editorRef.current.getValue();
    const originalSelection = editorRef.current.getSelection();
    sequence(DESKTOP_WORKSPACE_KEYS.toggleSourceMode);
    await tick();
    check(editorRef.current.getValue() === originalText, "Source mode preserves document");
    check(
      JSON.stringify(editorRef.current.getSelection()) === JSON.stringify(originalSelection),
      "Source mode preserves selection",
    );
    check(
      button("source").getAttribute("aria-pressed") === "true",
      "Source mode has toggle semantics",
    );
    sequence(DESKTOP_WORKSPACE_KEYS.toggleSourceMode);
    results.push(
      "Formatting and Undo edit the real selection; Source mode preserves text, caret and editor",
    );

    prefix();
    check(
      button("source").querySelector("[data-shortcut-state='active']"),
      "Armed leader lights the continuation slot",
    );
    key("Escape", "Escape");
    check(
      button("source").querySelector("[data-shortcut-state='available']"),
      "At rest the in-scope ␣UE slot is available, not lit",
    );
    flushSync(() => workspace.focusRegion("conversation.transcript"));
    const outside = calls.length;
    sequence("F");
    check(calls.length === outside, "Composer action cannot run in Conversation");
    check(
      button("source").querySelector("[data-shortcut-state='inactive']"),
      "Source hint follows focus owner",
    );
    flushSync(() => workspace.focusRegion("prompt.composer"));
    flushSync(() => setImeComposing(false));
    prefix();
    key("f", "KeyF", { isComposing: true });
    check(calls.length === outside, "Composition owns keys");
    const textDuringIme = editorRef.current.getValue();
    const sourceBeforeIme = button("source").getAttribute("aria-pressed");
    check(
      !button("source").disabled && !button("bold").disabled,
      "Toolbar controls stay visually steady during IME composition",
    );
    button("source").click();
    button("bold").click();
    check(
      button("source").getAttribute("aria-pressed") === sourceBeforeIme &&
        editorRef.current.getValue() === textDuringIme,
      "No source/formatting reconfigure during IME",
    );
    flushSync(() => clearImeStatus());
    results.push(
      "Shortcut slots track prefix, focus and IME ownership without consuming bare editor letters",
    );

    sequence(DESKTOP_WORKSPACE_KEYS.composerMore);
    await tick();
    check(document.querySelector("[role='menu']"), "More formatting opens by shortcut");
    check(button("source").querySelector("[data-shortcut-state='inactive']"), "Menu owns shortcuts");
    const menuCalls = calls.length;
    sequence("F");
    check(calls.length === menuCalls, "Exclusive menu blocks underlying actions");
    key("Escape", "Escape");
    for (let attempt = 0; attempt < 60 && document.querySelector("[role='menu']"); attempt++) {
      await tick();
    }
    check(!document.querySelector("[role='menu']"), "Escape closes only the menu");
    check(container.querySelector(".cm-content") === editorNode, "Menu retained editor instance");
    results.push(
      "Formatting menu and Escape respect exclusive shortcut scope and preserve the editor",
    );
    setVimSetting(originalVim);
    results.push(await checkComposerDraftPersistence());
    results.push(await checkPendingPanelLayout());
    results.push(await checkPendingEditSurvivesOwnSave());
    results.push(await checkCallNoticeLayout());
    results.push(await checkPendingPreviewTouchDisclosure());
    results.push(await checkNativeMarkdownLinks());
    results.push(await checkUnavailableMarkdownImage());
    results.push(await checkImeShortcutChrome());
    flushSync(() => root.render(null));
    results.push(await checkDeliveryPicker());
    results.push(await checkDraftKeyboard());
    results.push(await checkInputVim());
    results.push(...(await runComposerImeBrowserConformance()));
    results.push(await checkPromptSuggestion());
    results.push(...(await runPromptBrowserConformance()));
    results.push(...(await runDraftQueueLifecycleBrowserConformance()));
    return results;
  } finally {
    clearImeStatus();
    setVimSetting(originalVim);
    document.documentElement.style.fontSize = originalFont;
    if (new URL(location.href).searchParams.has("preview")) {
      container.style.width = new URL(location.href).searchParams.get("width") ?? "600px";
    } else {
      root.unmount();
      container.remove();
    }
  }
}
