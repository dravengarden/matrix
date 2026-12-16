import { test } from "bun:test";
import { ThemeProvider } from "@mui/material";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { assert, assertEquals, assertStringIncludes } from "../../tools/test-assert.ts";
import type { LineageBranch, LineageHop } from "./ancestorHistory";
import {
  BranchListBody,
  branchModalAction,
  DesktopBranchSwitcherView,
} from "./LineageBranchSwitcher";
import { buildEntries, type SwitcherEntry } from "./lineage/LineageTreeViews";
import { loadProviderCatalog, resetProviderCatalog } from "./providerCatalogRegistry";
import { managementEntryFixture } from "./providerManagement.fixture";
import { createMatrixTheme } from "./theme";
import { UI_BORDER, UI_ICON, uiSize, uiTokenReferences } from "./ui/tokens/designTokens";
import { resolvedTheme, themeForAppearance } from "./ui/themes/registry";

function hop(id: string, patch: Partial<LineageHop>): LineageHop {
  return {
    depth: 1,
    session_id: id,
    child_session_id: "current",
    kind: "linked_fork",
    before_seq: 8,
    title: id,
    provider: "antigravity",
    parent_state: "live",
    history_state: "live",
    edge_version: 1,
    segment_id: null,
    created_at_ms: 1,
    ...patch,
  };
}

const live = hop("Previous session", { kind: "replace", provider: "claude-code" });
const archived = hop("Archived ancestor", { parent_state: "purged", history_state: "archived" });
const trash = hop("Trashed ancestor", { parent_state: "trashed", history_state: "archived" });
const unavailable = hop("Unavailable ancestor", {
  parent_state: "purged",
  history_state: "unavailable",
});
const child: LineageBranch = {
  session_id: "child",
  parent_session_id: "current",
  relation: "child",
  kind: "native_fork",
  title: "Child branch",
  provider: "claude-code",
  status: "exited",
  trashed: false,
  created_at_ms: 2,
};
const sibling: LineageBranch = {
  ...child,
  session_id: "sibling",
  relation: "sibling",
  title: "Trashed sibling",
  trashed: true,
};
const entries = buildEntries(
  "current",
  "Current session",
  "codex",
  [live, trash, archived, unavailable],
  [child, sibling],
);
const currentIndex = entries.findIndex((entry) => entry.section === "current");
const indexOf = (id: string): number => entries.findIndex((entry) => entry.sessionId === id);
const noop = () => {};

function key(key: string, patch: Partial<KeyboardEvent> = {}): KeyboardEvent {
  return {
    key,
    code: /^[a-z]$/.test(key) ? `Key${key.toUpperCase()}` : key,
    target: null,
    isComposing: false,
    defaultPrevented: false,
    metaKey: false,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    repeat: false,
    ...patch,
  } as KeyboardEvent;
}

test("lineage cursor moves in both directions, with Vim and arrow aliases, and clamps at the ends", () => {
  for (const next of ["j", "ArrowDown"]) {
    assertEquals(branchModalAction(key(next), entries, currentIndex), {
      kind: "move",
      index: currentIndex + 1,
    });
    assertEquals(branchModalAction(key(next, { repeat: true }), entries, entries.length - 1), {
      kind: "move",
      index: entries.length - 1,
    });
  }
  for (const previous of ["k", "ArrowUp"]) {
    assertEquals(branchModalAction(key(previous), entries, currentIndex), {
      kind: "move",
      index: currentIndex - 1,
    });
    assertEquals(branchModalAction(key(previous), entries, 0), { kind: "move", index: 0 });
  }
  assertEquals(branchModalAction(key("j"), [], 0), null);
});

test("Enter selects live, current and peekable read-only entries; P only previews available ancestors", () => {
  for (const id of [live.session_id, archived.session_id, trash.session_id, "current", "child"]) {
    const index = indexOf(id);
    assertEquals(branchModalAction(key("Enter"), entries, index), {
      kind: "open",
      entry: entries[index],
    });
  }
  for (const hop of [live, archived, trash]) {
    assertEquals(branchModalAction(key("p"), entries, indexOf(hop.session_id)), {
      kind: "peek",
      hop,
    });
  }
  for (const id of ["sibling", unavailable.session_id]) {
    assertEquals(branchModalAction(key("Enter"), entries, indexOf(id)), null);
  }
  for (const id of ["current", "child", "sibling", unavailable.session_id]) {
    assertEquals(branchModalAction(key("p"), entries, indexOf(id)), null);
  }
  assertEquals(branchModalAction(key("f"), entries, currentIndex), { kind: "fork" });
  assertEquals(branchModalAction(key("Escape"), entries, currentIndex), { kind: "close" });
});

test("the Desktop keymap respects IME, modified chords, consumed keys and held action keys", () => {
  for (const patch of [
    { isComposing: true },
    { ctrlKey: true },
    { metaKey: true },
    { altKey: true },
    { shiftKey: true },
    { defaultPrevented: true },
  ]) {
    assertEquals(branchModalAction(key("f", patch), entries, currentIndex), null);
  }
  for (const action of ["f", "p", "Enter", "Escape"]) {
    assertEquals(
      branchModalAction(key(action, { repeat: true }), entries, indexOf(live.session_id)),
      null,
    );
  }
  assertEquals(
    branchModalAction(key("Process", { code: "KeyJ", keyCode: 229 }), entries, currentIndex),
    { kind: "move", index: currentIndex + 1 },
  );
  assertEquals(
    branchModalAction(key("Process", { code: "Escape", keyCode: 229 }), entries, currentIndex),
    { kind: "close" },
  );
});

function paintDesktop(
  activeIndex: number,
  {
    covered = false,
    rows = entries,
    loading = false,
    mode = "light",
  }: {
    covered?: boolean;
    rows?: readonly SwitcherEntry[];
    loading?: boolean;
    mode?: "light" | "dark";
  } = {},
): string {
  return renderToStaticMarkup(
    createElement(
      ThemeProvider,
      { theme: createMatrixTheme(resolvedTheme(themeForAppearance(mode))) },
      createElement(DesktopBranchSwitcherView, {
        sessionId: "current",
        entries: rows,
        activeIndex,
        loading,
        covered,
        onSelectIndex: noop,
        onOpen: noop,
        onPeek: noop,
        onClose: noop,
        onNewFork: noop,
      }),
    ),
  );
}

function markup(html: string): string {
  return html.replace(/<style\b[^>]*>[\s\S]*?<\/style>/g, "");
}

function cssForTag(html: string, tag: string): string {
  const classes = tag.match(/class="([^"]+)"/)?.[1]?.split(" ") ?? [];
  return classes
    .map((name) => html.match(new RegExp(`\\.${name}\\{([^{}]*)\\}`))?.[1] ?? "")
    .join(";");
}

function keycaps(html: string) {
  return [
    ...markup(html).matchAll(/<kbd\b[^>]*aria-label="([^"]+)"[^>]*data-shortcut-state="([^"]+)"/g),
  ].map((cap) => ({ keys: cap[1], state: cap[2] }));
}

test("Desktop header and footer give each shortcut one home, and the preview silences the parent", () => {
  const activeIndex = indexOf(archived.session_id);
  const html = paintDesktop(activeIndex);
  const body = markup(html);
  assertStringIncludes(body, 'data-ui-modal-layer="true"');
  assertStringIncludes(body, 'role="dialog" aria-modal="true" aria-label="Branches &amp; lineage"');
  assertStringIncludes(body, 'aria-label="Close branches and lineage (Esc)"');
  assertStringIncludes(body, 'data-ui-action="primary"');
  assertStringIncludes(body, "New fork or switch agent…");
  assertEquals(
    keycaps(html).map((cap) => cap.keys),
    ["Esc", "P", "J/K", "↵", "F"],
  );
  assertEquals(
    keycaps(paintDesktop(currentIndex)).map((cap) => cap.keys),
    ["Esc", "J/K", "↵", "F"],
  );
  assert(
    keycaps(paintDesktop(activeIndex, { covered: true })).every((cap) => cap.state === "inactive"),
  );
  const disabledOpen = keycaps(paintDesktop(indexOf(unavailable.session_id))).find(
    (cap) => cap.keys === "↵",
  );
  assertEquals(disabledOpen?.state, "inactive");
});

test("Desktop keeps compact separate current and cursor paints, lifecycle badges and preview-only actions", () => {
  for (const mode of ["light", "dark"] as const) {
    const tokens = uiTokenReferences(mode);
    const activeIndex = indexOf(archived.session_id);
    const html = paintDesktop(activeIndex, { mode });
    const body = markup(html);
    const cards = [...body.matchAll(/<div\b[^>]*data-lineage-row-card[^>]*>/g)];
    assertEquals(cards.length, entries.length);
    const currentCss = cssForTag(html, cards[currentIndex]![0]);
    const cursorCss = cssForTag(html, cards[activeIndex]![0]);
    assertStringIncludes(currentCss, "border-radius:4px");
    assertStringIncludes(currentCss, `background-color:${tokens.accent.softBg}`);
    assertStringIncludes(currentCss, `border:1px solid ${tokens.accent.softBorder}`);
    assertStringIncludes(cursorCss, `background-color:${tokens.surface.selected}`);
    assertStringIncludes(cursorCss, `box-shadow:${UI_BORDER.focusItem}`);
    assertStringIncludes(html, "width:1px;background-color:var(--cb-border-subtle)");
    assertEquals([...body.matchAll(/data-lineage-rail-node/g)].length, entries.length);
    assertEquals([...body.matchAll(/aria-label="Peek ancestor"/g)].length, 3);
    assertStringIncludes(body, 'data-ui-status-badge="accent"');
    assertStringIncludes(body, "Archived");
    assertStringIncludes(body, "In Trash");
    // Unavailable ancestors and trashed sibling branches are not clickable.
    const buttons = [...body.matchAll(/<button\b[^>]*data-lineage-open-index="(\d+)"[^>]*>/g)];
    assertEquals(
      buttons.map((button) => Number(button[1])),
      [1, 2, 3, 4, 5],
    );
  }
});

test("Desktop uses the installed ProviderIcon at the shared 13.5px size on every known entry", async () => {
  const previous = globalThis.fetch;
  resetProviderCatalog();
  try {
    const providers = ["antigravity", "claude-code", "codex"].map((id) => {
      const entry = managementEntryFixture(id);
      entry.publisher = entry.manifest.publisher;
      entry.manifest.display.name = id;
      entry.manifest.ui.assets.find(
        (asset) => asset.id === entry.manifest.display.icon_asset,
      )!.accessible_label = `${id} logo`;
      return entry;
    });
    globalThis.fetch = () =>
      Promise.resolve(
        Response.json({
          providers,
          authentications: [],
          authentication_executors: [],
          platform: { hosts: [] },
        }),
      );
    await loadProviderCatalog();
    const html = paintDesktop(currentIndex);
    const icons = [
      ...markup(html).matchAll(/<svg\b[^>]*data-lineage-provider-icon="([^"]+)"[^>]*>/g),
    ];
    assertEquals(
      icons.map((icon) => icon[1]),
      entries.map((entry) => entry.provider),
    );
    for (const icon of icons) {
      assertStringIncludes(icon[0], `aria-label="${icon[1]} logo"`);
      assertStringIncludes(cssForTag(html, icon[0]), `font-size:${UI_ICON.sm}`);
    }
  } finally {
    globalThis.fetch = previous;
    resetProviderCatalog();
  }
});

test("loading remains visible while the compact Desktop footer and current session are available", () => {
  const html = paintDesktop(0, { rows: [entries[currentIndex]!], loading: true });
  assertStringIncludes(markup(html), "Loading branches…");
  assertStringIncludes(markup(html), "Current session");
  assertEquals(keycaps(html).find((cap) => cap.keys === "J/K")?.state, "inactive");
  assertEquals(keycaps(html).find((cap) => cap.keys === "↵")?.state, "available");
});

test("Mobile continues to use the original tree body, larger touch rows and fork button", () => {
  const html = renderToStaticMarkup(
    createElement(BranchListBody, {
      sessionId: "current",
      desktop: false,
      entries,
      loading: false,
      activeIndex: currentIndex,
      onSelectIndex: noop,
      onOpen: noop,
      onPeek: noop,
      onNewFork: noop,
    }),
  );
  const body = markup(html);
  assertStringIncludes(body, 'data-lineage-branch-list="current"');
  assertStringIncludes(body, "New fork or switch agent…");
  assertEquals([...body.matchAll(/data-lineage-rail-node/g)].length, entries.length);
  assert(!body.includes("data-lineage-row-index"));
  assert(!body.includes("data-ui-keycap"));
  assert(!body.includes("data-ui-status-badge"));
  assertStringIncludes(html, "min-height:54px");
  assert(!html.includes(`padding-top:${uiSize(6)}`));
});
