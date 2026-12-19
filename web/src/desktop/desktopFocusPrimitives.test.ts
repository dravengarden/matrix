import { readAppSource, readDesktopCommandProviderSource } from "../appSource.test.ts";
import { readFile } from "node:fs/promises";
import { expect, test } from "bun:test";
import { createTheme } from "@mui/material";
import {
  uiFocusControlBoxShadow,
  uiFocusItemBoxShadow,
  uiFocusItemSx,
  uiFocusModalPaneSx,
  uiFocusRegionBoxShadow,
  uiFocusRegionSx,
} from "../ui/primitives/focusStyles";
import { UI_RADIUS } from "../ui/tokens/designTokens";
import {
  TRANSCRIPT_INLINE_FOCUS_SURFACE_SX,
  desktopAuxRegionFocusBg,
  desktopControlFocusRing,
  desktopFocusEdgeColor,
  desktopFocusHaloColor,
  desktopFocusRootSx,
  desktopItemFocusBoxShadow,
  desktopItemFocusEdgeColor,
  desktopRegionFocusBoxShadow,
  PROMOTABLE_DESKTOP_PANE_SELECTOR,
  PROMOTED_DESKTOP_PANE_SELECTOR,
  transcriptReaderCursorSx,
} from "./desktopFocusPrimitives.ts";
import {
  isDesktopRegionVisible,
  resolvePaneEntryRegion,
  resolveVisiblePointerRegion,
  resolveVisibleRegionElement,
} from "./desktopFocusResolution.ts";

test("desktopFocusPrimitives applies one paint-only perimeter frame to every Desktop region with zero exclusions", () => {
  const light = createTheme({ palette: { mode: "light", primary: { main: "#6d4aff" } } });
  const dark = createTheme({ palette: { mode: "dark", primary: { main: "#b99af3" } } });

  expect(desktopFocusEdgeColor(light)).toBe("var(--cb-border-focus)");
  expect(desktopFocusEdgeColor(dark)).toBe("var(--cb-border-focus)");
  expect(desktopItemFocusEdgeColor(light)).toBe("var(--cb-border-focusItem)");
  expect(desktopItemFocusEdgeColor(dark)).toBe("var(--cb-border-focusItem)");
  expect(desktopItemFocusBoxShadow(light)).toBe(
    uiFocusItemBoxShadow(true),
  );
  expect(desktopItemFocusBoxShadow(dark)).toBe(
    uiFocusItemBoxShadow(true),
  );
  expect(desktopRegionFocusBoxShadow(light)).toBe(uiFocusRegionBoxShadow());
  expect(desktopRegionFocusBoxShadow(dark)).toBe(uiFocusRegionBoxShadow());
  expect(desktopFocusHaloColor(light)).toBe("var(--cb-accent-focusHalo)");
  expect(desktopAuxRegionFocusBg(dark)).toBe("var(--cb-accent-focusFill)");
  expect(desktopControlFocusRing(light)).toBe(uiFocusControlBoxShadow());

  const root = desktopFocusRootSx();
  const keys = Object.keys(root);
  // Universal selector must cover ALL regions with zero `:not(...)` exclusions
  expect(keys.some((k) => k.includes(":not([data-desktop-region="))).toBe(false);
  expect(root["& [data-desktop-region]"]).toBeDefined();
  expect(root["& [data-desktop-region][data-desktop-focused='true']::after"]).toBeDefined();

  // Base `::after` overlay must be strictly paint-only with hardware-snapped 1px border (zero layout shift)
  const regionRule = root["& [data-desktop-region]"] as Record<string, unknown>;
  const afterRule = regionRule["&::after"] as Record<string, unknown>;
  expect(afterRule.position).toBe("absolute");
  expect(afterRule.inset).toBe(0);
  expect(afterRule.boxSizing).toBe("border-box");
  expect(afterRule.border).toBe("1px solid transparent");
  expect(afterRule.pointerEvents).toBe("none");
  expect(afterRule.borderRadius).toBe("inherit");
  const focusedAfter = root[
    "& [data-desktop-region][data-desktop-focused='true']::after"
  ] as Record<string, unknown>;
  expect(focusedAfter).toEqual(uiFocusRegionSx());

  // Single-region panes promote the identical paint-only perimeter frame onto
  // the outer pane (enclosing PaneHeader) and suppress the inner region frame.
  const promotablePane = root[PROMOTABLE_DESKTOP_PANE_SELECTOR] as Record<string, unknown>;
  expect(promotablePane.position).toBe("relative");
  expect(promotablePane["&::after"]).toEqual(afterRule);
  const promotedAfter = root[`${PROMOTED_DESKTOP_PANE_SELECTOR}::after`] as Record<string, unknown>;
  expect(promotedAfter).toEqual(uiFocusRegionSx());
  const suppressedInner = root[
    `${PROMOTED_DESKTOP_PANE_SELECTOR} [data-desktop-region][data-desktop-focused='true']::after`
  ] as Record<string, unknown>;
  expect(suppressedInner.borderColor).toBe("transparent");
  expect(suppressedInner.boxShadow).toBe("none");

  // Tier 3 focused items use the paint-only 1px perimeter border (never a left-only bar),
  // including when the keyboard cursor coincides with the currently open Session row.
  const genericItemFocus = root["& [data-desktop-item]:focus-visible"] as Record<string, unknown>;
  expect(genericItemFocus).toMatchObject(uiFocusItemSx(true));
  const sessionItemFocus = root[
    "& [data-desktop-region='sessions.list'][data-desktop-focused='true'] [data-desktop-item]:focus"
  ] as Record<string, unknown>;
  expect(sessionItemFocus).toMatchObject(uiFocusItemSx(true));
  const currentSessionFocus = root[
    "& [data-desktop-region='sessions.list'][data-desktop-focused='true'] [data-desktop-item][data-desktop-current='true']:focus"
  ] as Record<string, unknown>;
  expect(currentSessionFocus).toMatchObject(uiFocusItemSx(true));
});

test("Desktop transcript transfers a single clip-safe item ring from the padded row to its visual surface", () => {
  const root = desktopFocusRootSx();
  const surface = ":is([data-transcript-focus-surface], [data-transcript-message-body])";
  const item = `[data-desktop-item]:has(${surface})`;
  const focused = `& [data-desktop-region='conversation.transcript'][data-desktop-focused='true'] ${item}:is(:focus, :focus-visible)`;
  const keyboard = `& ${item}:focus-visible`;
  const marker = "&[data-transcript-focus-surface]";
  expect(root[`${focused}, ${keyboard}`]).toEqual({
    outline: "none",
    boxShadow: "none",
    bgcolor: "transparent",
  });
  const surfaceFocus = root[
    `${focused} ${surface}, ${keyboard} ${surface}`
  ] as Record<string, unknown>;
  expect(surfaceFocus).toMatchObject(uiFocusItemSx(true));
  // Card paint sits above both the bottom-edge loading sweep and positioned
  // child content, not beneath them. There must not be a second ring below.
  const cardFocus = surfaceFocus[marker] as Record<string, unknown>;
  expect(cardFocus).toMatchObject({
    ...uiFocusItemSx(true, false),
    position: "relative",
    "&::before": {
      ...uiFocusItemSx(true),
      content: '""',
      position: "absolute",
      inset: 0,
      boxSizing: "border-box",
      borderRadius: "inherit",
      pointerEvents: "none",
      zIndex: 2,
    },
  });
  const fallback = `& [data-desktop-transcript-scroller] [data-desktop-item]:not(:has(${surface})):is(:focus, :focus-visible)`;
  expect(root[fallback]).toEqual({
    ...uiFocusItemSx(true),
    borderRadius: `${UI_RADIUS.control}px`,
  });

  // The Conversation perimeter should not compete with its active item.
  const activeItem =
    "[data-desktop-transcript-scroller] [data-desktop-item]:is(:focus, :focus-visible, [data-reader-focused-message='true'])";
  const softenedTranscriptPane = root[
    `${PROMOTED_DESKTOP_PANE_SELECTOR}:has(${activeItem})::after`
  ] as Record<string, unknown>;
  expect(softenedTranscriptPane).toEqual(uiFocusModalPaneSx());
  expect(
    root[`& [data-desktop-region='conversation.transcript'][data-desktop-focused='true']:has(${activeItem})::after`],
  ).toEqual(uiFocusModalPaneSx());

  // Covered workspace cursors (including the overlay on non-message cards)
  // lose their live halo. The exclusive layer keeps its own focus paint.
  const covered = "html[data-desktop-overlay-active]:not([data-desktop-overlay-active='']) &[data-desktop-workspace-root]";
  const outsideLayer = ":not(:where([data-ui-exclusive-layer], [data-ui-exclusive-layer] *, [data-desktop-focus-layer] *, [role='dialog'] *, [role='menu'] *))";
  expect(
    root[`${covered} ${item}${outsideLayer}:is(:focus, :focus-visible) ${surface}`],
  ).toEqual({
    ...uiFocusItemSx(true, false),
    [`${marker}::before`]: uiFocusItemSx(true, false),
  });
  expect(
    root[`${covered} :is([data-desktop-item], [data-desktop-field-cursor], button, a[href], [role='button'], [role='tab'])${outsideLayer}:is(:focus, :focus-visible, .Mui-focusVisible)`],
  ).toEqual(uiFocusItemSx(true, false));
});

test("DesktopConversationReader transfers reader cursor paint onto the card/body surface without padding gaps", async () => {
  const surface = ":is([data-transcript-focus-surface], [data-transcript-message-body])";
  const rowWithSurface = `&& [data-reader-focused-message="true"]:has(${surface})`;
  const active = transcriptReaderCursorSx(true);
  expect(active[rowWithSurface]).toEqual({
    outline: "none",
    boxShadow: "none",
    bgcolor: "transparent",
  });
  expect(active[`${rowWithSurface} ${surface}`]).toMatchObject({
    ...uiFocusItemSx(true, true),
    "&[data-transcript-focus-surface]": {
      ...uiFocusItemSx(true, false),
      position: "relative",
      "&::before": {
        ...uiFocusItemSx(true, true),
        inset: 0,
        borderRadius: "inherit",
        zIndex: 2,
      },
    },
  });
  expect(active[`&& [data-reader-focused-message="true"]:not(:has(${surface}))`]).toEqual({
    ...uiFocusItemSx(true, true),
    borderRadius: `${UI_RADIUS.control}px`,
  });

  const inactive = transcriptReaderCursorSx(false);
  expect(inactive[`${rowWithSurface} ${surface}`]).toMatchObject({
    ...uiFocusItemSx(true, false),
    "&[data-transcript-focus-surface]": {
      "&::before": uiFocusItemSx(true, false),
    },
  });

  const readerSrc = await readFile(new URL("./reader/DesktopConversationReader.tsx", import.meta.url), "utf8");
  expect(readerSrc).toContain("...transcriptReaderCursorSx(reader.inScope && layerLive)");
  expect(readerSrc).not.toContain("UI_RADIUS.panel");
  expect(readerSrc).not.toContain("tokens.accent.focusFill");
});

test("Transcript card and inline record surfaces do not masquerade as selectable message bodies", async () => {
  const mark = 'data-transcript-focus-surface="true"';
  const body = 'data-transcript-message-body="true"';
  const cases = [
    ["../ThoughtCard.tsx", 1, /data-thought-card\s+data-transcript-focus-surface="true"/],
    ["../TaskRow.tsx", 2, /data-task-row=\{task.key\}\s+data-transcript-focus-surface="true"[\s\S]*data-call-row-pending\s+data-transcript-focus-surface="true"/],
    // Agent and Matrix notes mark the inner card; a managed Call marks its
    // coextensive wrapper instead of the padded origin container.
    ["../PromptOriginNote.tsx", 3, /data-transcript-focus-surface="true"\s+sx=\{\(theme\)/],
    ["../NoticeRow.tsx", 2, /<Box\s+data-transcript-focus-surface="true"\s+role="status"/],
    ["../transcript/TranscriptRecoveryPrimitives.tsx", 2, /<Stack\s+data-transcript-focus-surface="true"/],
  ] as const;
  for (const [file, count, rootMarker] of cases) {
    const src = await readFile(new URL(file, import.meta.url), "utf8");
    expect(src.split(mark).length - 1).toBe(count);
    expect(src).toMatch(rootMarker);
    expect(src).not.toContain("data-transcript-message-body");
  }

  const items = await readFile(new URL("../TranscriptItems.tsx", import.meta.url), "utf8");
  const nonMessages = items.slice(items.indexOf("export function ToolCard"));
  expect(nonMessages).toMatch(
    /data-tool-status=\{item.status\}\s+data-transcript-focus-surface="true"/,
  );
  expect(nonMessages).toMatch(
    /data-transcript-context-boundary\s+data-transcript-focus-surface="true"/,
  );
  expect(
    nonMessages.match(/data-transcript-focus-surface="true"\s+sx=\{\{ \.\.\.LIFECYCLE_ROW_SX/g),
  ).toHaveLength(3);
  expect(nonMessages).not.toContain("data-transcript-message-body");
  expect(items.split(body).length - 1).toBe(2); // user and assistant bubbles only

  const bubbles = await readFile(
    new URL("../transcript/TranscriptBubbleViews.tsx", import.meta.url),
    "utf8",
  );
  expect(bubbles).toMatch(/data-compacting-widget=\{[^\n]+\}\s+data-transcript-focus-surface="true"/);
  expect(bubbles.split(body).length - 1).toBe(1); // optimistic user bubble
  expect(bubbles.slice(0, bubbles.indexOf("export function OptimisticUserBubble"))).not.toContain(
    "data-transcript-message-body",
  );
});

test("Desktop focused items never regress to lopsided left-only accent bars", async () => {
  const files = [
    "./desktopFocusPrimitives.ts",
    "./DesktopEmbeddedControl.ts",
    "./DesktopPaneCollapse.tsx",
    "./RunConfigurationDialog.tsx",
    "./review/ReviewAllChangesStream.tsx",
    "../SessionList.tsx",
    "../PendingPanel.tsx",
    "../PlanDock.tsx",
    "../tasks/TaskRoster.tsx",
  ];
  for (const rel of files) {
    const src = await readFile(new URL(rel, import.meta.url), "utf8");
    expect(src).not.toMatch(/inset [23]px 0 0/);
  }
});

test("all Desktop workspaces mount desktopFocusRootSx, avoid duplicate DraftEditor regions, and keep scrollable regions wrapped cleanly", async () => {
  const [appSrc, draftWsSrc, draftEditorSrc, tasksSrc, collapseSrc, wsSrc] = await Promise.all([
    readAppSource(),
    readFile(new URL("../documents/DraftWorkspace.tsx", import.meta.url), "utf8"),
    readFile(new URL("../documents/DraftEditor.tsx", import.meta.url), "utf8"),
    readFile(new URL("../tasks/DesktopTasksView.tsx", import.meta.url), "utf8"),
    readFile(new URL("./DesktopSessionsRail.tsx", import.meta.url), "utf8"),
    readFile(new URL("./DesktopWorkspace.tsx", import.meta.url), "utf8"),
  ]);

  expect(appSrc).toContain("...desktopFocusRootSx(CURRENT_ROW_FILL)");
  expect(draftWsSrc).toContain("desktopFocusRootSx()");
  // DraftEditor must declare only ONE prompt.composer region (no nested double frame)
  const draftRegionMatches = draftEditorSrc.match(/data-desktop-region=/g) ?? [];
  expect(draftRegionMatches.length).toBe(1);
  // tasks.roster and sessions.rail must be non-scrolling hosts (`overflow: "hidden"`)
  expect(tasksSrc).toMatch(/data-desktop-region="tasks\.roster"[\s\S]*?overflow: "hidden"/);
  expect(collapseSrc).toMatch(/data-desktop-region="sessions\.rail"[\s\S]*?overflow: "hidden"/);
  // All 3 panes (Sessions in App.tsx, Prompt & Conversation in DesktopWorkspace.tsx) render data-desktop-pane-dot
  expect(appSrc).toContain("data-desktop-pane-dot");
  expect(wsSrc).toContain("data-desktop-pane-dot");
  // Stable workspace root marker spans all 3 panes across compact->wide resizes
  expect(appSrc).toContain("data-desktop-workspace-root");
  expect(draftWsSrc).toContain("data-desktop-workspace-root");
  // Portaled DesktopModal regions (e.g. Page Index) mount shared focus primitives
  const [modalSrc, reviewSrc, tabStripSrc, controllerSrc, cmdProviderSrc, workViewSrc] =
    await Promise.all([
      readFile(new URL("./DesktopModal.tsx", import.meta.url), "utf8"),
      readFile(new URL("./review/DesktopReviewView.tsx", import.meta.url), "utf8"),
      readFile(new URL("./DesktopTabStrip.tsx", import.meta.url), "utf8"),
      readFile(new URL("./DesktopWorkspaceController.tsx", import.meta.url), "utf8"),
      readDesktopCommandProviderSource(),
      readFile(new URL("./review/useDesktopWorkView.ts", import.meta.url), "utf8"),
    ]);
  expect(modalSrc).toContain("desktopFocusRootSx()");
  // Hidden mounted views carry the native `hidden` attribute so pure-CSS
  // single-region pane promotion accurately ignores hidden siblings.
  expect(wsSrc).toMatch(
    /data-desktop-region="conversation\.transcript"[\s\S]*?hidden=\{!conversationShown\}/,
  );
  expect(reviewSrc).toMatch(
    /data-desktop-region=\{REVIEW_INSPECTOR_REGION\}[\s\S]*?hidden=\{!panel\.shown\}/,
  );
  // Inset Inspector keeps position:absolute via host attribute without losing ::after frame
  expect(reviewSrc).toContain(
    'data-desktop-region-position={panel.beside ? undefined : "absolute"}',
  );
  const root = desktopFocusRootSx();
  const regionRule = root["& [data-desktop-region]"] as Record<string, unknown>;
  expect(regionRule["&[data-desktop-region-position='absolute']"]).toEqual({
    position: "absolute",
  });
  const focusedAfter = root[
    "& [data-desktop-region][data-desktop-focused='true']::after"
  ] as Record<string, unknown>;
  expect(focusedAfter["@media (forced-colors: active)"]).toBeDefined();
  // Row-1 top strip height is shared across App Sessions bar, collapsed rail head, and DesktopTabStrip
  expect(appSrc).toContain("DESKTOP_TOP_STRIP_HEIGHT");
  expect(collapseSrc).toContain("DESKTOP_TOP_STRIP_HEIGHT");
  expect(tabStripSrc).toContain("DESKTOP_TOP_STRIP_HEIGHT");
  // Controller scopes pane chrome to [data-desktop-workspace-root], Top Bar Ctrl+J routes via focusAdjacentRegion(1)
  expect(controllerSrc).toContain("[data-desktop-workspace-root]");
  expect(cmdProviderSrc).toContain(
    'workspace.focusedRegion === "topbar.controls" && motion === "j"',
  );
  expect(workViewSrc).toContain("isDesktopRegionVisible");
});

test("desktopFocusResolution resolves visible sub-regions and remembers last focused sub-region per pane", () => {
  // Minimal DOM stub matching the Element / HTMLElement API used by resolution helpers
  interface StubEl {
    dataset: Record<string, string | undefined>;
    hidden: boolean;
    isConnected: boolean;
    offsetParent: object | null;
    parentElement: StubEl | null;
    display: string;
    children: StubEl[];
    closest: (sel: string) => StubEl | null;
    querySelectorAll: (sel: string) => StubEl[];
  }
  const makeEl = (
    dataset: Record<string, string>,
    opts: { hidden?: boolean; display?: string; parent?: StubEl | null } = {},
  ): StubEl => {
    const el: StubEl = {
      dataset,
      hidden: opts.hidden ?? false,
      isConnected: true,
      offsetParent: opts.display === "none" || opts.hidden ? null : {},
      parentElement: opts.parent ?? null,
      display: opts.display ?? "flex",
      children: [],
      closest(sel: string) {
        let cur: StubEl | null = el;
        while (cur) {
          if (sel === "[hidden]" && cur.hidden) return cur;
          if (sel === "[data-desktop-region]" && cur.dataset.desktopRegion) return cur;
          if (sel === "[data-desktop-pane]" && cur.dataset.desktopPane) return cur;
          cur = cur.parentElement;
        }
        return null;
      },
      querySelectorAll(sel: string) {
        const out: StubEl[] = [];
        const walk = (node: StubEl) => {
          for (const child of node.children) {
            if (sel === "[data-desktop-region]" && child.dataset.desktopRegion) out.push(child);
            else if (
              sel.startsWith('[data-desktop-pane="') &&
              child.dataset.desktopPane === sel.slice(20, -2)
            )
              out.push(child);
            else if (
              sel.startsWith('[data-desktop-region="') &&
              child.dataset.desktopRegion === sel.slice(22, -2)
            )
              out.push(child);
            walk(child);
          }
        };
        walk(el);
        return out;
      },
    };
    if (opts.parent) opts.parent.children.push(el);
    return el;
  };

  const globals = ["getComputedStyle", "Element", "CSS"] as const;
  const original = globals.map((name) => Object.getOwnPropertyDescriptor(globalThis, name));
  try {
    Object.defineProperty(globalThis, "CSS", {
      value: { escape: (v: string) => v },
      configurable: true,
    });
    Object.defineProperty(globalThis, "getComputedStyle", {
      value: (el: StubEl) => ({ display: el.display, visibility: "visible", position: "relative" }),
      configurable: true,
    });

    const doc = makeEl({});
    const convPane = makeEl({ desktopPane: "conversation" }, { parent: doc });
    const convHeader = makeEl({}, { parent: convPane });
    const transcript = makeEl(
      { desktopRegion: "conversation.transcript" },
      { parent: convPane, display: "none" },
    );
    const reviewWrap = makeEl({}, { parent: convPane });
    const reviewNav = makeEl({ desktopRegion: "review.navigator" }, { parent: reviewWrap });
    const reviewDoc = makeEl({ desktopRegion: "review.document" }, { parent: reviewWrap });

    expect(isDesktopRegionVisible(transcript as unknown as HTMLElement)).toBe(false);
    expect(isDesktopRegionVisible(reviewDoc as unknown as HTMLElement)).toBe(true);

    // When Review is open (transcript display:none), entering Conversation picks review.document (not hidden transcript!)
    expect(resolvePaneEntryRegion("conversation", null, doc as unknown as ParentNode)).toBe(
      "review.document",
    );

    // When last focused sub-region was review.navigator and it's still visible, restore review.navigator
    expect(
      resolvePaneEntryRegion("conversation", "review.navigator", doc as unknown as ParentNode),
    ).toBe("review.navigator");

    // If review.navigator becomes hidden, fall back to visible review.document
    reviewNav.display = "none";
    reviewNav.offsetParent = null;
    expect(
      resolvePaneEntryRegion("conversation", "review.navigator", doc as unknown as ParentNode),
    ).toBe("review.document");

    // resolveVisibleRegionElement skips hidden duplicate and picks visible one
    expect(resolveVisibleRegionElement("review.document", doc as unknown as ParentNode)).toBe(
      reviewDoc as unknown as HTMLElement,
    );

    // Clicking Conversation pane header while Review is open resolves to visible review.document
    class FakeElement {}
    Object.setPrototypeOf(convHeader, FakeElement.prototype);
    Object.defineProperty(globalThis, "Element", { value: FakeElement, configurable: true });
    expect(
      resolveVisiblePointerRegion(
        convHeader as unknown as EventTarget,
        {},
        doc as unknown as ParentNode,
      ),
    ).toBe("review.document");
  } finally {
    globals.forEach((name, index) => {
      const descriptor = original[index];
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else Reflect.deleteProperty(globalThis, name);
    });
  }
});


test("Desktop transcript cards use the six-pixel control radius", async () => {
  expect(UI_RADIUS.control).toBe(6);
  const radius = 'borderRadius: `${UI_RADIUS.control}px`';
  const origin = await readFile(new URL("../PromptOriginNote.tsx", import.meta.url), "utf8");
  expect(origin.split(radius)).toHaveLength(4);
  expect(origin).not.toMatch(/borderRadius: 1(?:\.5)?[ ,}]/);
  expect(origin).toContain('& > [data-call-notice]');
  const notice = await readFile(new URL("../NoticeRow.tsx", import.meta.url), "utf8");
  // L69: the shared widget frame and its focus surface use a scaled control corner.
  expect(notice).toContain("borderRadius: uiSize(UI_RADIUS.control)");
  const widgetFrame = await readFile(new URL("../ui/workbench/WidgetFrame.tsx", import.meta.url), "utf8");
  expect(widgetFrame).toMatch(/borderRadius: report\s*\? uiSize\(UI_RADIUS.control\)/);
  expect(notice).not.toContain("DESKTOP_SURFACE_RADIUS");
  expect(notice).toContain('"& > [data-cowboy-widget]": { my: 0, borderRadius: "inherit" }');
  const toolRows = await readFile(new URL("../TranscriptItems.tsx", import.meta.url), "utf8");
  expect(toolRows).toContain("borderRadius: grouped ? 0 : uiSize(UI_RADIUS.control)");
  expect(toolRows).toMatch(/data-transcript-tool-run[\s\S]*?borderRadius: uiSize\(UI_RADIUS.control\)/);
  for (const [file, count] of [
    ["../ThoughtCard.tsx", 1],
    ["../TaskRow.tsx", 2],
  ] as const) {
    const source = await readFile(new URL(file, import.meta.url), "utf8");
    expect(source.split('borderRadius: desktop ? `${UI_RADIUS.control}px`').length - 1).toBe(count);
  }
  expect(TRANSCRIPT_INLINE_FOCUS_SURFACE_SX["[data-desktop-item] &"].borderRadius).toBe("6px");
});
