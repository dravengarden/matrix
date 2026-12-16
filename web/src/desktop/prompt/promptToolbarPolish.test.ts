import { test } from "bun:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { type ComponentProps, createElement, createRef } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { BrowserProductTheme } from "../../browserProductTheme";
import {
  DesktopPromptDeliveryContext,
  desktopDeliveryPlacement,
} from "../../DeliveryPicker";
import { compactPendingBody } from "./PromptPendingList";
import { DesktopCacheGlanceView } from "../../SessionCacheGlanceCue";
import type { SessionMeta } from "../../protocol";
import { PaneControlDock, PaneControlDockDivider } from "../../ui";
import {
  DesktopComposerToolbarView,
  promptConversationDockVisible,
  promptSubmitUsesPicker,
} from "../DesktopComposerToolbar";
import { DesktopEditorFormatRow } from "../DesktopEditorFormatRow";
import { DesktopWorkspaceProvider } from "../DesktopWorkspaceController";
import { DesktopCommandProvider } from "../commands/DesktopCommandProvider";
import { DesktopCommandContext } from "../commands/commandRegistryStore";
import { desktopShortcutCaps } from "../commands/DesktopKeycap";
import { clearNativeCompositionHold } from "../commands/keyIntent";
import { DESKTOP_SHORTCUTS } from "../commands/workspaceShortcuts";
import { resolveDockDensity } from "../reader/DockOverflowPopover";
import { FollowBar } from "../reader/DesktopConversationReader";
import { compactContextPercent } from "../reader/useDesktopReaderController";
import type { PaneSlot } from "../stage/tilingStore";
import { clearImeStatus, setImeComposing } from "../vim/imeStatusStore";
import { guardToolbarClick } from "./PromptChip";
import {
  buildPromptLifecycleCommands,
  requestPromptClear,
  requestPromptCompact,
  requestPromptStop,
} from "./usePromptSessionActions";

const read = (path: string) => readFile(new URL(path, import.meta.url), "utf8");
const pendingList = await read("./PromptPendingList.tsx");
const preview = await read("../../MessagePreview.tsx");
const formatRow = await read("../DesktopEditorFormatRow.tsx");
const composerToolbar = await read("../DesktopComposerToolbar.tsx");
const draftToolbar = await read("../DesktopDraftToolbar.tsx");
const chip = await read("./PromptChip.tsx");
const dockSource = await read("../../ui/workbench/PaneControlDock.tsx");
const readerSource = await read("../reader/DesktopConversationReader.tsx");
const stageSource = await read("../tiling/DesktopTilingWorkStage.tsx");
const globalActionsSource = await read("../DesktopGlobalActions.tsx");
const lifecycleSource = await read("./usePromptSessionActions.ts");

function between(source: string, start: string, end: string): string {
  const from = source.indexOf(start);
  const to = source.indexOf(end, from + start.length);
  assert(from >= 0 && to > from, `Expected source between ${start} and ${end}`);
  return source.slice(from, to);
}

function stylesAfter(source: string, anchor: string): string {
  const from = source.indexOf(anchor);
  assert(from >= 0, `Missing ${anchor}`);
  return between(source.slice(from), "sx={{", "}}");
}

test("desktop pending cards and their read-only previews cannot widen the companion list", () => {
  assert.match(stylesAfter(pendingList, "data-desktop-pending-list"), /overflowX: "hidden"/);
  const row = stylesAfter(pendingList, "data-desktop-item={row.id}");
  assert.match(row, /overflow: "hidden"/);
  assert.match(row, /width: "100%"/);
  assert.match(row, /boxSizing: "border-box"/);
  const title = stylesAfter(pendingList, "title={row.text}");
  assert.match(title, /flex: 1/);
  assert.match(title, /minWidth: 0/);
  assert.match(title, /overflow: "hidden"/);
  assert.match(pendingList, /WebkitLineClamp: 4/);
  assert.match(pendingList, /WebkitBoxOrient: "vertical"/);
  assert.doesNotMatch(pendingList, /maxHeight: "8rem"/);
  assert.match(pendingList, /data-pending-row-footer/);
  assert.match(pendingList, /tone: id === "default" \? "primary" : "neutral"/);
  assert.match(pendingList, /data-desktop-item-action=\{id\}/);
  assert.match(pendingList, /data-desktop-delivering=\{delivering \? "true" : undefined\}/);
  assert.match(pendingList, /align="left"/);
  assert.doesNotMatch(pendingList, /ghost: true/);

  assert.equal(
    compactPendingBody("这里有 bug\n\n![shot](cowboy-att:1)\n\n![shot2](cowboy-att:2)\n\n这种 case 为啥无法 steer"),
    "这里有 bug\n这种 case 为啥无法 steer",
  );
  assert.equal(
    desktopDeliveryPlacement({ top: 180, bottom: 204, left: 320, right: 380 }, 900, 1440, "left").horizontal,
    "left",
  );
  assert.equal(
    desktopDeliveryPlacement({ top: 760, bottom: 784, left: 1180, right: 1240 }, 900, 1440, "right").horizontal,
    "right",
  );
  assert.doesNotMatch(globalActionsSource, /<Menu\b/);
  assert.doesNotMatch(globalActionsSource, /topbar\.providerUpdate/);
  assert.match(stageSource, /providerUpdate:/);
  assert.match(readerSource, /data-dock-action="provider-update"/);

  const editor = between(preview, '"& .cm-editor, & .cm-scroller, & .cm-content": {', "},");
  for (const property of ["minWidth: 0", 'maxWidth: "100%"', 'overflowX: "hidden"']) {
    assert(editor.includes(property), `Preview editor requires ${property}`);
  }
  assert.match(preview, /"& \.cm-line": { overflowWrap: "anywhere" }/);
  assert(preview.includes("...livePreviewExtensions()"), "Retain the wrapping live-preview engine");
});

test("session insertion tools are icon-only formatting buttons, not tier-hidden chips", () => {
  const inserts = between(
    formatRow,
    "function DesktopEditorInsertCluster(",
    "function DesktopEditorMoreMenu(",
  );
  for (const id of ["slash", "reference", "attach"]) {
    const spec = between(inserts, `id: "${id}"`, "onClick:");
    assert.match(spec, /hideKeycap: kind === "session"/);
    assert(!spec.includes("formatTier"));
  }
  assert.match(inserts, /fontSize: UI_ICON\.sm/);
  assert.match(formatRow, /kind === "session" && !spec\.formatTier && !spec\.hideKeycap/);
  assert.match(formatRow, /@container prompt-format \(max-width: 12rem\)/);

  const noop = () => {};
  const row = createElement(DesktopEditorFormatRow, {
    kind: "session",
    ariaLabel: "Prompt editing",
    menuId: "format-test",
    canInsert: true,
    canAttach: true,
    sourceMode: false,
    scoped: true,
    sourceScope: true,
    prefixAvailable: true,
    overlayOwnsKeys: false,
    moreRef: createRef<HTMLButtonElement>(),
    moreAnchor: null,
    onMoreOpen: noop,
    onMoreClose: noop,
    onSlash: noop,
    onReference: noop,
    onAttach: noop,
    onFormat: noop,
    onToggleSourceMode: noop,
  });
  const html = renderToStaticMarkup(
    createElement(
      BrowserProductTheme,
      null,
      createElement(
        DesktopCommandContext.Provider,
        {
          value: {
            register: () => noop,
            execute: () => false,
            list: () => [],
            getSnapshot: () => [],
            subscribe: () => noop,
          },
        },
        row,
      ),
    ),
  );
  for (const [id, label] of [
    ["slash", "Slash command / skill"],
    ["reference", "Reference a file"],
    ["attach", "Attach image or file"],
  ]) {
    const button = between(html, `data-composer-action="${id}"`, "</button>");
    assert(button.includes(`aria-label="${label}"`));
    assert(!button.includes("<kbd"), `${id} has no inline shortcut keycap`);
    assert(!button.includes("data-composer-action-label"), `${id} is icon-only`);
  }
});

test("Compact moves its ring and reading beside Clear in the context-management group", () => {
  const html = renderFollow();
  const compact = between(html, 'data-dock-action="compact"', 'data-dock-action="clear"');
  assert.match(compact, /aria-valuenow="31"/);
  assert.match(compact, /31%/);
  assert(compact.includes(desktopShortcutCaps(DESKTOP_SHORTCUTS.compact).join(" ")));
  assert.match(html, /data-dock-context-management="true"/);
  assert.doesNotMatch(composerToolbar, /id: "(compact|clear)"|<CacheImpactMark/);

  for (const unavailable of [undefined, { ...compactAction, stale: true }]) {
    const noReading = between(
      renderFollow({
        lifecycle: {
          stop: { busy: false, open: noop },
          ...(unavailable && { compact: unavailable }),
        },
      }),
      'data-dock-action="compact"',
      'data-dock-action="clear"',
    );
    assert.match(noReading, /CompressIcon/);
    assert.match(noReading, /—/);
    assert.doesNotMatch(noReading, /aria-valuenow|>31%</);
  }
  assert.equal(compactContextPercent({ used: 110_000, size: 100_000, stale: false }), 100);
  assert.equal(compactContextPercent({ used: 31_000, size: 0, stale: false }), undefined);
  assert.equal(compactContextPercent({ used: 1, size: 100_000, stale: false }), 1);
});

function renderToolbar(
  overrides: Partial<ComponentProps<typeof DesktopComposerToolbarView>> = {},
  onSaveDraft?: () => void,
) {
  const row = createElement(DesktopComposerToolbarView, {
    session: { stop: { busy: false, open: noop }, dialogs: createElement("div") },
    editorRef: createRef(),
    sendButtonRef: createRef(),
    canInsert: true,
    sendable: true,
    canSave: true,
    canJumpFront: false,
    canForce: false,
    pending: false,
    progress: false,
    sendLabel: "Send",
    sendDescription: "Send message",
    unavailableReason: "",
    overlayOpen: false,
    onAttach: noop,
    onJumpFront: noop,
    onForce: noop,
    onSubmit: noop,
    ...overrides,
  });
  return renderToStaticMarkup(
    createElement(
      BrowserProductTheme,
      null,
      createElement(
        DesktopWorkspaceProvider,
        null,
        createElement(
          DesktopCommandProvider,
          null,
          createElement(DesktopPromptDeliveryContext.Provider, { value: { onSaveDraft } }, row),
        ),
      ),
    ),
  );
}

test("Prompt has one Send dropdown with the paper plane and its Mod+Enter keycap", () => {
  for (const props of [
    { sendLabel: "Send" as const },
    { sendLabel: "Send & switch" as const },
    { sendLabel: "Queue" as const, deliveryOpen: true },
  ]) {
    const html = renderToolbar(props);
    assert.equal((html.match(/data-composer-action="send"/g) ?? []).length, 1);
    assert.doesNotMatch(
      html,
      /data-prompt-send-split|data-(composer-action|prompt-measure)="delivery"/,
    );
    const send = between(html, 'data-composer-action="send"', "</button>");
    assert.match(send, /data-testid="SendIcon"/);
    assert.match(send, /aria-label="Send message · Choose delivery mode"/);
    assert.match(send, /aria-haspopup="menu"/);
    assert.match(
      send,
      new RegExp(
        `aria-expanded="${"deliveryOpen" in props && props.deliveryOpen ? "true" : "false"}"`,
      ),
    );
    assert.match(send, /data-ui-dropdown-caret=""/);
    assert(send.indexOf("data-ui-dropdown-caret") < send.indexOf("<kbd"));
    assert(send.includes(desktopShortcutCaps("Mod+Enter").join(" ")));
    assert(!send.includes(desktopShortcutCaps("Alt+Enter").join(" ")));
  }
  const save = between(
    renderToolbar({ primaryAction: "save", sendLabel: "Save" }),
    'data-composer-action="send"',
    "</button>",
  );
  assert.doesNotMatch(save, /data-ui-dropdown-caret|aria-haspopup="menu"/);
  assert.doesNotMatch(composerToolbar, /deliveryAnchor|deliveryRef|join: "(left|right)"/);
  assert.match(composerToolbar, /px: uiSize\(6\)/);
});

test("Prompt footer has fixed Save, optional Stop, Cache immediately before Send, and no overflow", () => {
  const cacheCue = createElement(DesktopCacheGlanceView, {
    cue: {
      status: "Warm",
      tone: "success",
      shortLabel: "59m",
      cachedShare: "77%",
      strategy: "Idle renewal · 1h (Provider default)",
      window: "Idle 1m · 59m left",
      lastTurn: "#16880 · 76.8% cached",
    },
    onInspect: noop,
  });
  const enabled = renderToolbar({ cacheCue }, noop);
  const empty = renderToolbar({ cacheCue, sendable: false, canSave: false }, noop);
  for (const html of [enabled, empty]) {
    const footer = html.slice(html.indexOf("data-composer-delivery"));
    const buttons = dockButtons(footer);
    assert.deepEqual(
      buttons.map((button) => /data-composer-action="([^"]+)"/.exec(button)?.[1]),
      ["save-draft", "stop", "cache-glance", "send"],
    );
    assert.match(buttons[0]!, /SaveOutlinedIcon/);
    assert.match(buttons[0]!, /aria-label="Save to Draft"/);
    assert(buttons[0]!.includes(desktopShortcutCaps(DESKTOP_SHORTCUTS.saveDraft).join(" ")));
    assert.match(buttons[2]!, /data-cache-glance-status="Warm"/);
    assert.match(buttons[2]!, /59m/);
    assert.equal(disabled(buttons[0]!), html === empty);
    assert.equal(disabled(buttons[3]!), html === empty);
  }
  const edit = renderToolbar({ onSave: noop, onDiscard: noop });
  assert.match(between(edit, 'data-composer-action="save-edit"', "</button>"), /Save changes/);
  assert.match(edit, /data-composer-action="buffer-discard"/);
  assert.doesNotMatch(
    edit,
    /data-composer-action="(compact|clear|overflow|steer|run-next|fork|save-draft)"/,
  );
});

test("click and Mod+Enter share the Desktop delivery choice; scheduled buffers remain save-only", () => {
  assert(promptSubmitUsesPicker({}));
  assert(promptSubmitUsesPicker({ primaryAction: "submit" }));
  assert.equal(promptSubmitUsesPicker({ primaryAction: "save" }), false);
  assert.match(
    composerToolbar,
    /return promptSubmitUsesPicker\(props\) \? props\.onForce : props\.onSubmit/,
  );
  assert.match(composerToolbar, /onClick: primarySubmit\(props\)/);
  assert.match(composerToolbar, /submit: primarySubmit\(props\)/);
});

test("transient composition does not drive toolbar disabled paint but still gates dispatch", async () => {
  for (const source of [composerToolbar, draftToolbar, formatRow]) {
    assert(!source.includes("useImeStatus()"), "IME phase must not subscribe the toolbar face");
    assert.doesNotMatch(source, /disabled\s*[:=][^\n]*composing/);
    assert.match(source, /onClickCapture[=:]\s*(?:{)?guardToolbarClick/);
  }
  assert.match(composerToolbar, /const ready = props\.sendable && !props\.pending;/);
  assert.match(composerToolbar, /const canInsert = props\.canInsert;/);
  assert.match(
    await read("./usePromptToolbarCommands.ts"),
    /when: \(\) => !desktopCompositionActive\(\)/,
  );
  assert.match(draftToolbar, /when: \(\) =>\s*!desktopCompositionActive\(\)/);

  const click = () => {
    let prevented = false;
    let stopped = false;
    guardToolbarClick({
      preventDefault: () => {
        prevented = true;
      },
      stopPropagation: () => {
        stopped = true;
      },
    });
    return { prevented, stopped };
  };
  try {
    clearNativeCompositionHold();
    clearImeStatus();
    assert.deepEqual(click(), { prevented: false, stopped: false });
    setImeComposing(false);
    assert.deepEqual(click(), { prevented: true, stopped: true });
    setImeComposing(true);
    assert.deepEqual(click(), { prevented: true, stopped: true });
    clearImeStatus();
    assert.deepEqual(click(), { prevented: false, stopped: false });
  } finally {
    clearImeStatus();
    clearNativeCompositionHold();
  }
});

test("the fixed delivery strip measures real controls and preserves their scaled geometry", () => {
  assert.match(composerToolbar, /resize\.observe\(row\)/);
  assert.match(composerToolbar, /resize\.observe\(end\.current\)/);
  assert.match(composerToolbar, /row\.scrollLeft = row\.scrollWidth/);
  assert.doesNotMatch(composerToolbar, /PromptFold|data-ui-fold-measurer|CACHE_SLOT_WIDTH/);
  assert.match(chip, /lineHeight: 0/);
  assert.match(chip, /width: uiSize\(13\.5\)/);
  assert.match(chip, /height: uiSize\(13\.5\)/);
  assert.match(chip, /flexShrink: 0/);
});

test("PaneControlDock is a single out-of-flow row with a bounded overlay anchor", () => {
  const geometry = stylesAfter(dockSource, 'data-ui-pane-control-dock=""');
  for (const property of [
    'position: "absolute"',
    "inset: 0",
    'pointerEvents: "none"',
    'flexDirection: "column"',
    'alignItems: "center"',
    'justifyContent: "flex-end"',
    "--matrix-pane-dock-overlay-bottom",
  ]) {
    assert(geometry.includes(property), `Dock requires ${property}`);
  }
  const bar = between(dockSource, "const bar = {", "} as const");
  for (const property of [
    'flex: "0 0 auto"',
    'flexDirection: "row"',
    'maxWidth: "100%"',
    'pointerEvents: "auto"',
    'whiteSpace: "nowrap"',
    'overflowX: "auto"',
    'scrollbarWidth: "none"',
    "tokens.surface.elevated",
    "tokens.border.subtle",
    "tokens.shadow.overlay",
    "UI_RADIUS.panel",
  ]) {
    assert(bar.includes(property), `Dock row requires ${property}`);
  }
  const render = (overlay?: string) =>
    renderToStaticMarkup(
      createElement(
        BrowserProductTheme,
        null,
        createElement(PaneControlDock, {
          overlay,
          children: createElement(
            "span",
            null,
            "Persistent controls",
            createElement(PaneControlDockDivider),
          ),
        }),
      ),
    );
  const rest = render();
  const open = render("Floating popup");
  const mainTag = /<div[^>]*data-ui-pane-control-dock-main=""[^>]*>/;
  assert.match(rest, mainTag);
  assert.equal(rest.match(mainTag)?.[0], open.match(mainTag)?.[0]);
  for (const html of [rest, open]) {
    assert.equal((html.match(/data-ui-pane-control-dock-main=""/g) ?? []).length, 1);
    assert(!html.includes("data-ui-pane-control-dock-contextual"));
  }
});

const noop = () => {};
const compactAction = {
  used: 31_000,
  size: 100_000,
  stale: false,
  running: false,
  title: "Compact conversation · context 31%",
  open: noop,
};
const dockMessages = [
  { kind: "message", role: "user", key: "1", chunks: [{ type: "text", text: "Question" }] },
  { kind: "message", role: "assistant", key: "2", chunks: [{ type: "text", text: "Reply" }] },
] as const;
// Keep the actual verb identities and state visible without relying on
// incidental MUI class names or hidden accessible labels.
const renderFollow = (overrides: Partial<ComponentProps<typeof FollowBar>> = {}) =>
  renderToStaticMarkup(
    createElement(
      BrowserProductTheme,
      null,
      createElement(FollowBar, {
        following: true,
        paneId: 1,
        newCount: 0,
        onClick: noop,
        onMessageAction: noop,
        onClearCursor: noop,
        onJump: noop,
        cursor: null,
        messages: dockMessages.map((message) => ({ ...message, chunks: [...message.chunks] })),
        projection: "history",
        onToggleProjection: noop,
        lifecycle: {
          stop: { busy: true, open: noop },
          compact: compactAction,
          clear: { open: noop },
        },
        ...overrides,
      }),
    ),
  );

const messageCursor = {
  id: "session:2",
  key: "2",
  index: 2,
  total: 2,
  actions: ["y", "Y", "L"] as const,
};
const dockButtons = (html: string) =>
  [...html.matchAll(/<button\b[^>]*>[\s\S]*?<\/button>/g)].map((match) => match[0]);
const disabled = (button: string) => /\sdisabled=""/.test(button.split(">")[0]!);

test("dock hides message actions while idle and dynamically mounts applicable verbs when a message is focused", async () => {
  const idle = renderFollow({ lifecycle: undefined });
  const focused = renderFollow({
    cursor: messageCursor,
    onOpenBranches: noop,
    following: false,
    newCount: 3,
    projection: "explore",
  });
  const idleButtons = dockButtons(idle);
  const focusedButtons = dockButtons(focused);
  // Reading state: Counter, V, T, F/G, Stop, Compact, Clear.
  assert.equal(idleButtons.length, 7);
  // Focused without openable resource ("o" omitted): the seven slots plus five message verbs.
  assert.equal(focusedButtons.length, 12);
  for (const buttons of [idleButtons, focusedButtons]) {
    assert.match(buttons[0]!, /data-message-jump-trigger/);
    for (const button of buttons.slice(1)) {
      assert.match(button, /<svg/);
      assert.match(button, /<kbd/);
      assert.doesNotMatch(
        button,
        /<span>(Copy|Markdown|Fork|Reply|Open|Stop|Clear|Stay|Latest|History|Explore|Branches)<\/span>/,
      );
    }
  }
  assert.match(idleButtons[0]!, /—\/2/);
  assert.match(focusedButtons[0]!, /2\/2/);
  assert.doesNotMatch(idle, /data-reader-cursor-controls=""/);
  assert.match(focused, /data-reader-cursor-controls=""/);
  // Focused message verbs: y (enabled), Y (enabled), f (disabled), r (enabled), Esc (enabled).
  assert.deepEqual(focusedButtons.slice(1, 6).map(disabled), [false, false, true, false, false]);
  // Branches (index 2 idle, index 7 focused)
  assert.equal(disabled(idleButtons[2]!), true);
  assert.equal(disabled(focusedButtons[7]!), false);
  // Stop & Clear (indices 4 & 5 idle, indices 9 & 10 focused)
  assert.equal(disabled(idleButtons[4]!), true);
  assert.equal(disabled(idleButtons[5]!), true);
  assert.equal(disabled(focusedButtons[9]!), false);
  assert.equal(disabled(idleButtons[6]!), true);
  assert.equal(disabled(focusedButtons[10]!), false);
  assert.equal(disabled(focusedButtons[11]!), false);
  assert.match(focusedButtons[9]!, /data-ui-chrome-action="danger"/);
  assert.doesNotMatch(focusedButtons[11]!, /data-ui-cache-impact/);
  assert(focusedButtons[9]!.includes(desktopShortcutCaps(DESKTOP_SHORTCUTS.stop).join(" ")));
  assert(focusedButtons[10]!.includes(desktopShortcutCaps(DESKTOP_SHORTCUTS.compact).join(" ")));
  assert(focusedButtons[11]!.includes(desktopShortcutCaps(DESKTOP_SHORTCUTS.clear).join(" ")));
  assert.match(
    renderFollow({ lifecycle: { stop: { busy: false, open: noop } } }),
    /data-dock-action="clear"/,
  );
  assert.match(readerSource, /<KeyClaim keys=\{\["Esc"\]\} active=\{ownsEscape\}>/);
  assert.match(
    await read("../reader/useDesktopReaderController.ts"),
    /if \(focused && key === "Escape" && !event\.shiftKey\) return \{ kind: "clear" \};/,
  );
});

test("follow morphs between F and G with an unread badge only when held with unread messages", () => {
  const following = renderFollow();
  const heldQuiet = renderFollow({ following: false, newCount: 0 });
  const heldUnread = renderFollow({ following: false, newCount: 3 });
  assert.match(following, /Stay here \(hold auto-follow\) \(F\)/);
  assert.match(following, /PushPinOutlinedIcon/);
  assert.doesNotMatch(following, /data-reader-new-count/);
  assert.doesNotMatch(heldQuiet, /data-reader-new-count/);
  assert.match(heldUnread, /Jump to latest \(3 new\) \(G\)/);
  assert.match(heldUnread, /ArrowDownwardOutlinedIcon/);
  assert.match(heldUnread, /data-reader-new-count/);
  for (const html of [following, heldQuiet, heldUnread]) {
    assert.doesNotMatch(html, />\s*(Held|Following)(?: · [^<]*)?<\//);
    const group = between(html, 'data-cockpit-follow="1"', 'data-dock-action="stop"');
    assert.equal((group.match(/<button\b/g) ?? []).length, 1);
  }
});

test("PaneControlDock wraps at narrower widths while keeping every shortcut keycap visible", () => {
  assert.equal(resolveDockDensity(640, 10.4), "full");
  assert.equal(resolveDockDensity(480, 10.4), "compact");
  assert.equal(resolveDockDensity(320, 10.4), "narrow");
  // Larger root font scale raises the pixel breakpoints proportionally.
  assert.equal(resolveDockDensity(640, 13), "compact");

  for (const density of ["compact", "narrow"] as const) {
    const html = renderFollow({ densityOverride: density, cursor: messageCursor });
    const buttons = dockButtons(html);
    assert.equal(buttons.length, 12);
    assert.doesNotMatch(html, /data-dock-overflow-trigger/);
    for (const button of buttons) {
      assert.match(button, /<kbd/);
    }
  }
});

test("History/Explore and lineage controls have a single home in the reader dock", async () => {
  const html = renderFollow({ onOpenBranches: noop });
  assert.match(html, /data-desktop-conversation-projection="history"/);
  assert.match(html, /Switch to Explore view \(V\)/);
  assert.match(html, /data-desktop-branch-switcher=""/);
  assert.match(html, /Branches &amp; lineage \(T\)/);
  const strip = await read("../tiling/DesktopWorkTabStrip.tsx");
  assert.doesNotMatch(
    strip,
    /data-desktop-branch-switcher|DesktopReaderProjectionToggle|SessionReaderChrome/,
  );
  assert.match(
    await read("../tiling/useCockpitCommands.ts"),
    /\[data-desktop-conversation-projection\] button`/,
  );
  assert.match(stageSource, /id: "session.branches"/);
  assert.match(stageSource, /writable \|\| relationCount > 0/);
  const topBar = await read("../DesktopTopBarControls.tsx");
  const fork = between(topBar, 'id: "topbar.replaceOrFork"', 'id: "topbar.usage"');
  assert.match(fork, /desktopLeaderSequence\("TF"\)/);
  assert.match(fork, /leaderAnywhere: true/);
  assert.match(stageSource, /desktopLeaderSequence\(DESKTOP_WORKSPACE_KEYS.sessionsBranches\)/);
});

test("only the Prompt owns command registrations and confirmation requests", () => {
  const registration = between(
    lifecycleSource,
    "function usePromptLifecycleCommands(",
    "export function usePromptSessionActions(",
  );
  assert.match(
    registration,
    /if \(!registerCommands\) return;\s*const cleanup = commands\.map\(registry\.register\)/,
  );
  const listeners = between(
    lifecycleSource,
    "// The bound Prompt is the sole receiver",
    "usePromptLifecycleCommands(",
  );
  assert.match(listeners, /if \(!registerCommands\) return;/);
  for (const event of ["STOP_EVENT", "CLEAR_EVENT", "COMPACT_EVENT"]) {
    assert(listeners.includes(`addEventListener(${event},`));
    assert(listeners.includes(`removeEventListener(${event},`));
  }
  assert.match(listeners, /detail === sessionId && busy/);
  assert.match(listeners, /detail === sessionId && hasClear/);
  assert.match(listeners, /detail === sessionId && hasCompact && !compacting/);
  assert.match(stageSource, /session\.id === stage\.prompt\.bound\?\.sessionId/);
  assert.match(
    stageSource,
    /usePromptSessionActions\(session\.id, session\.status, \{\s*registerCommands: false/,
  );
  assert.match(
    stageSource,
    /promptOwns \? \(\) => requestPromptStop\(session\.id\) : actions\.stop\.open/,
  );
  assert.match(
    stageSource,
    /promptOwns \? \(\) => requestPromptClear\(session\.id\) : actions\.clear\.open/,
  );
  assert.match(
    stageSource,
    /writable && !promptOwns && <PromptSessionConfirm key=\{confirmation\.sessionId\} data=\{confirmation\}/,
  );
  assert.match(composerToolbar, /dialogs: <PromptSessionConfirm key=\{confirmation\.sessionId\} data=\{confirmation\}/);
  assert.match(
    stageSource,
    /promptOwns \? \(\) => requestPromptCompact\(session\.id\) : actions\.compact\.open/,
  );

  const requests: Array<[string, string]> = [];
  const listener = (event: Event) =>
    requests.push([event.type, (event as CustomEvent<string>).detail]);
  const stopEvent = "cowboy:desktop-prompt-stop-confirm";
  const clearEvent = "cowboy:desktop-prompt-clear-confirm";
  const compactEvent = "cowboy:desktop-prompt-compact-confirm";
  globalThis.addEventListener(compactEvent, listener);
  globalThis.addEventListener(stopEvent, listener);
  globalThis.addEventListener(clearEvent, listener);
  try {
    requestPromptStop("bound");
    requestPromptClear("other");
    requestPromptCompact("bound");
    assert.deepEqual(requests, [
      [stopEvent, "bound"],
      [clearEvent, "other"],
      [compactEvent, "bound"],
    ]);
  } finally {
    globalThis.removeEventListener(stopEvent, listener);
    globalThis.removeEventListener(clearEvent, listener);
    globalThis.removeEventListener(compactEvent, listener);
  }
});

test("the single lifecycle command owner follows the focused reader, without falling back to a different Prompt", () => {
  const opened: string[] = [];
  let reader = false;
  let busy = true;
  let clearAvailable = true;
  let compactAvailable = true;
  const commands = buildPromptLifecycleCommands(
    { busy: false, hasClear: true, hasCompact: true, compacting: false },
    (action) => opened.push(`prompt:${action}`),
    (action) =>
      !reader
        ? undefined
        : action === "clear" && !clearAvailable
          ? null
          : {
              disabled: (action === "stop" && !busy) || (action === "compact" && !compactAvailable),
              click: () => opened.push(`reader:${action}`),
            },
  );
  const stop = commands.find(({ id }) => id === "session.stop")!;
  const clear = commands.find(({ id }) => id === "prompt.clear")!;
  const compact = commands.find(({ id }) => id === "prompt.compact")!;
  assert.equal(new Set(commands.map(({ id }) => id)).size, commands.length);
  assert.deepEqual(clear.contexts, ["prompt", "conversation"]);
  assert.deepEqual(clear.regions, ["prompt.composer", "conversation.transcript"]);
  assert.deepEqual(compact.regions, clear.regions);
  assert.deepEqual(compact.contexts, clear.contexts);
  assert.equal(stop.when?.(), false);
  assert.equal(stop.consumeWhenDisabled, true);
  assert.equal(clear.when?.(), true);
  clear.run();
  compact.run();
  reader = true;
  assert.equal(stop.when?.(), true, "The split reader is busy even though the Prompt is idle");
  stop.run();
  clear.run();
  compact.run();
  busy = clearAvailable = compactAvailable = false;
  assert.equal(stop.when?.(), false);
  assert.equal(clear.when?.(), false);
  assert.equal(compact.when?.(), false);
  stop.run();
  clear.run();
  compact.run();
  assert.deepEqual(opened, [
    "prompt:clear",
    "prompt:compact",
    "reader:stop",
    "reader:clear",
    "reader:compact",
  ]);
});

test("Prompt footer moves lifecycle chips to the visible bound dock and falls back when it is absent", () => {
  const session: SessionMeta = {
    id: "bound",
    title: "Bound",
    cwd: "/workspace",
    provider: "codex",
    status: "running",
  };
  const pane: PaneSlot = {
    id: 1,
    tabs: [{ id: "main", surface: { kind: "session", sessionId: "bound" } }],
    activeTabId: "main",
  };
  const stage = {
    root: session,
    sessions: new Map([[session.id, session]]),
    prompt: { bound: { paneId: 1 as const, sessionId: session.id } },
    visiblePanes: [pane],
  };
  assert.equal(promptConversationDockVisible(stage), true);
  const noDock = [
    null, // Standalone/legacy browser fixtures.
    { ...stage, visiblePanes: [] }, // Folded work stage.
    { ...stage, root: { ...session, system: true } },
    { ...stage, visiblePanes: [{ ...pane, activeTabId: null }] }, // Reader hidden in its tab.
    { ...stage, prompt: { bound: { paneId: 2 as const, sessionId: "other" } } },
  ];
  for (const state of noDock) assert.equal(promptConversationDockVisible(state), false);
  assert.match(composerToolbar, /promptConversationDockVisible\(useOptionalStage\(\)\)/);
  assert.match(composerToolbar, /!dockVisible && \(/);
  assert.doesNotMatch(composerToolbar, /id: "(compact|clear|overflow)"/);
});
