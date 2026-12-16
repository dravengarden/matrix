import { test } from "bun:test";
import { ThemeProvider } from "@mui/material";
import { createElement as h, createRef, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import type { RenderItem } from "../derive";
import { createMatrixTheme } from "../theme";
import { UI_ICON, UI_RADIUS, UI_TYPE, UI_WEIGHT, uiSize } from "../ui";
import { resolvedTheme, themeForAppearance } from "../ui/themes/registry";
import { CollapsibleLayout } from "./Collapsible";
import {
  LineLayoutControl,
  ShellPresentationControl,
  ToolInspectorDesktopLayout,
} from "./ToolLineLayoutControl";
import { ToolDetailsDesktopDialog } from "./ToolDetailsDesktopDialog";
import { ToolDetailsFormatBody, ToolDetailsHistoryRail } from "./ToolDetailsPanels";
import { ToolDetailsRunCalls } from "./ToolDetailsRunCalls";
import { providerName } from "./presentation";
import type { ToolItem, ToolRun } from "./runs";
import { ToolStatusChip, toolStatusLabel } from "./ToolStatusChip";
import { ToolTranscriptContext } from "./ToolTranscriptContext";

const noop = () => {};
const tool = (key: string, status: string): ToolItem => ({
  kind: "tool",
  key,
  id: key,
  status,
  toolKind: "execute",
  toolName: "Bash",
  title: "Inspect files",
  rawInput: { command: "git status" },
  content: [{ type: "content", content: { type: "text", text: "ok" } }],
});
const items = [tool("first", "completed"), tool("second", "failed"), tool("third", "in_progress")];
const runs: ToolRun[] = items.map((item) => ({ key: item.key, server: null, tools: [item] }));
const rail = () =>
  h(ToolDetailsHistoryRail, {
    historyRef: createRef<HTMLElement>(),
    runs,
    runIndex: 1,
    provider: "codex",
    historyComplete: false,
    onSelect: noop,
  });
const render = (element: ReactElement, mode: "light" | "dark" = "light"): string =>
  renderToStaticMarkup(
    h(
      ThemeProvider,
      { theme: createMatrixTheme(resolvedTheme(themeForAppearance(mode))) },
      element,
    ),
  );
const markupOnly = (html: string) => html.replace(/<style\b[^>]*>[\s\S]*?<\/style>/g, "");

function inInspector(desktop: boolean, element: ReactElement): ReactElement {
  return h(ToolInspectorDesktopLayout.Provider, { value: desktop }, element);
}

/** Inspect only the Emotion styles owned by a specific rendered element. */
function stylesFor(html: string, selector: RegExp): string {
  const tag = markupOnly(html).match(selector)?.[0];
  assert(tag, `missing element: ${selector}`);
  const styleClass = tag.match(/\bcss-([^"\s]+)/)?.[1];
  assert(styleClass, `missing style class: ${tag}`);
  const css = html.match(
    new RegExp(
      `<style[^>]*data-emotion="css ${styleClass}(?:\\s[^"]*)?"[^>]*>([\\s\\S]*?)</style>`,
    ),
  )?.[1];
  assert(css, `missing styles for ${styleClass}`);
  return css;
}

function renderDialog(
  quote = false,
  rawOnly = false,
  navigationPrefixArmed = false,
  details = h("div", {}, "Tool content"),
): string {
  return render(
    h(ToolDetailsDesktopDialog, {
      dialogRootRef: createRef<HTMLDivElement>(),
      heading: "Inspect files",
      providerLabel: "Codex",
      runIndex: 1,
      runsLength: 3,
      historyComplete: false,
      runTitle: null,
      rawOnly,
      navigationPrefixArmed,
      desktopHistory: rail(),
      details,
      onPreviousRun: noop,
      onNextRun: noop,
      onLocate: noop,
      onQuoteToPrompt: quote ? noop : undefined,
      onClose: noop,
    }),
  );
}

test("Desktop tool inspector uses the v4 workspace layer and independent history/detail panes", () => {
  const html = renderDialog();
  assert(html.includes('data-ui-modal-layer="true"'));
  assert(html.includes('data-ui-overlay="inspector"'));
  assert(html.includes('data-ui-overlay-surface="desktop"'));
  assert(html.includes('data-ui-overlay-size="workspace"'));
  assert(html.includes('data-desktop-modal-keys="own"'));
  assert(html.includes('data-ui-inspector-rail="true"'));
  assert(html.includes("data-ui-inspector-canvas"));
  assert(html.includes("calc(100vw - 48px)") && html.includes("calc(100dvh - 48px)"));
  assert(/grid-template-columns:min\(248px,\s*34%\) minmax\(0,\s*1fr\)/.test(html));
  assert(!html.includes("MuiDialog-paper"));
  assert(markupOnly(html).includes("Codex · Tool 2 of 3+"));
});

test("Desktop inspector gives each action shortcut one home and keeps the optional quote action conditional", () => {
  for (const quote of [false, true]) {
    const markup = markupOnly(renderDialog(quote));
    const keys = [...markup.matchAll(/<kbd\b[^>]*aria-label="([^"]+)"/g)].map((match) => match[1]);
    for (const key of ["j", "k", "Esc", "↵"]) {
      assertEquals(keys.filter((value) => value === key).length, 1, `single ${key} keycap`);
    }
    assertEquals(keys.filter((value) => value === "q").length, quote ? 1 : 0);
    assertEquals(markup.includes("Quote to Prompt"), quote);
    for (const [label, key] of [
      ["Previous tool run", "k"],
      ["Next tool run", "j"],
      ["Locate tool in transcript", "↵"],
    ]) {
      const button = [...markup.matchAll(/<button\b[\s\S]*?<\/button>/g)].find(([tag]) =>
        tag.includes(`aria-label="${label}"`),
      )?.[0];
      assert(button?.includes(`aria-label="${key}"`), `${key} belongs to ${label}`);
    }
    assert(keys.includes("gg / G"));
  }
  assert(!markupOnly(renderDialog(false, true)).includes('aria-label="h / l / r"'));
  assert(markupOnly(renderDialog(false, false, true)).includes("Oldest run (prefix armed)"));
});

test("the selected history row has the semantic lavender inset and distinct status marks in both themes", () => {
  for (const mode of ["light", "dark"] as const) {
    const html = render(rail(), mode);
    const markup = markupOnly(html);
    const rows = [
      ...markup.matchAll(/<button\b[^>]*data-ui-inspector-tool-row="[^"]+"[^>]*>/g),
    ].map(([tag]) => tag);
    assertEquals(rows.length, 3);
    assert(!rows[0]!.includes('aria-current="step"'));
    const selected = rows[1]!;
    assert(selected.includes('aria-current="step"'));
    assert(selected.includes('data-ui-inspector-selected="true"'));
    const styleClass = selected.match(/\b(css-[^"\s]+)/)?.[1];
    assert(styleClass, "selected row has a generated style");
    const rule = html.match(new RegExp(`\\.${styleClass}\\{([^{}]*)\\}`))?.[1];
    assert(rule?.includes("background-color:var(--cb-accent-bg)"));
    assert(rule?.includes("border:1px solid var(--cb-accent-border)"));
    assert(rule?.includes("border-radius:4px"));
    assert(markup.includes("CheckCircleOutlineOutlinedIcon"));
    assert(markup.includes("ErrorOutlineOutlinedIcon"));
    assert(markup.includes("HourglassEmptyOutlinedIcon"));
    assert(markup.includes('aria-label="Done"'));
    assert(markup.includes('aria-label="Failed"'));
    assert(markup.includes('aria-label="Doing"'));
    assert(markup.includes("Tools (3+)"));
    assert(markup.includes('data-shell-preview="true"'));
    const icon = stylesFor(html, /<svg\b[^>]*data-testid="CheckCircleOutlineOutlinedIcon"[^>]*>/);
    for (const property of ["font-size", "width", "height"]) {
      assert(icon.includes(`${property}:${UI_ICON.md}`), `history glyph has scaled ${property}`);
    }
  }
});

test("the v4 canvas is Desktop-only; Mobile retains its existing view selector and loading body", () => {
  for (const desktop of [true, false]) {
    const item = items[0]!;
    const html = render(
      h(ToolDetailsFormatBody, {
        item,
        ctx: {
          provider: "codex",
          toolName: "Bash",
          kind: "execute",
          title: item.title,
          rawInput: { command: "git status" },
          content: item.content,
          running: false,
          status: item.status,
        },
        raw: true,
        rawOnly: false,
        running: false,
        desktop,
        detailReady: false,
        provider: "codex",
        onToggleRaw: noop,
      }),
    );
    const markup = markupOnly(html);
    assertEquals(markup.includes('data-ui-tool-detail="first"'), desktop);
    assertEquals(markup.includes('aria-label="Copy tool payload"'), desktop);
    assert(markup.includes('aria-label="Tool detail view"'));
    assert(markup.includes(">Formatted</button>"));
    assert(markup.includes(">Raw</button>"));
    assert(markup.includes('aria-label="Loading tool details"'));
    if (!desktop) {
      assert(html.includes("min-height:32px"), "Mobile retains the original view segment size");
    }
  }
});

test("Desktop inspector keeps Scroll and Wrap visible even on a touch-capable display, without changing Mobile", () => {
  const theme = createMatrixTheme(resolvedTheme(themeForAppearance("light")));
  theme.components = {
    ...theme.components,
    MuiUseMediaQuery: { defaultProps: { ssrMatchMedia: () => ({ matches: true }) } },
  };
  const paint = (desktop: boolean) =>
    renderToStaticMarkup(
      h(
        ThemeProvider,
        { theme },
        h(
          ToolInspectorDesktopLayout.Provider,
          { value: desktop },
          h(LineLayoutControl, { wrapped: false, onChange: noop, label: "Command line layout" }),
        ),
      ),
    );
  const desktopHtml = paint(true);
  const desktop = markupOnly(desktopHtml);
  assert(desktop.includes('role="group"') && desktop.includes('aria-label="Command line layout"'));
  assert(desktop.includes(">Scroll</button>") && desktop.includes(">Wrap</button>"));
  const group = stylesFor(desktopHtml, /<div\b[^>]*aria-label="Command line layout"[^>]*>/);
  assert(group.includes(`min-height:${uiSize(22)}`));
  assert(group.includes(`font-size:${UI_TYPE.xs}`));
  assert(!group.includes("min-height:44px"));
  const mobileHtml = paint(false);
  const mobile = markupOnly(mobileHtml);
  assert(mobile.includes('aria-label="Command line layout: wrap long lines"'));
  assert(!mobile.includes('role="group"') && !mobile.includes(">Wrap</button>"));
  assert(mobileHtml.includes("min-height:44px"));
  assert(mobileHtml.includes("min-width:44px"));
});

test("shell presentation segments use the same compact Desktop geometry without shrinking Mobile", () => {
  for (const desktop of [true, false]) {
    const html = render(
      inInspector(
        desktop,
        h(ShellPresentationControl, {
          mode: "source",
          pending: false,
          enhanced: true,
          nested: true,
          touch: true,
          onChange: noop,
        }),
      ),
    );
    const markup = markupOnly(html);
    for (const label of ["Readable", "Nested", "Source"]) {
      assert(markup.includes(`>${label}</button>`));
    }
    const group = stylesFor(html, /<div\b[^>]*aria-label="Shell command presentation"[^>]*>/);
    if (desktop) {
      assert(group.includes(`min-height:${uiSize(22)}`));
      assert(group.includes(`font-size:${UI_TYPE.xs}`));
    } else {
      assert(group.includes("height:44px"));
    }
  }
});

const contextItems: RenderItem[] = [
  {
    kind: "message",
    key: "context",
    role: "assistant",
    chunks: [{ type: "text", text: "Inspect the result." }],
  },
];

test("transcript context uses compact v4 cards and chevrons only inside the Desktop inspector", () => {
  for (const mode of ["light", "dark"] as const) {
    for (const desktop of [false, true]) {
      for (const open of [false, true]) {
        const element = h(ToolTranscriptContext, {
          items: contextItems,
          position: "before",
          defaultOpen: open,
        });
        const html = render(inInspector(desktop, element), mode);
        const markup = markupOnly(html);
        const card = stylesFor(html, /<div\b[^>]*aria-label="Previous transcript context"[^>]*>/);
        const header = stylesFor(html, /<button\b[^>]*aria-expanded="[^"]+"[^>]*>/);
        assert(markup.includes(`aria-expanded="${open}"`));
        assert(markup.includes("Inspect the result."));
        if (desktop) {
          assert(card.includes("border:1px solid var(--cb-border-subtle)"));
          assert(card.includes(`border-radius:${UI_RADIUS.panel}px`));
          assert(card.includes(`background-color:var(--cb-surface-${open ? "subtle" : "canvas"})`));
          assert(header.includes(`min-height:${uiSize(28)}`));
          assert(header.includes(`padding-left:${uiSize(10)}`));
          assert(header.includes(`padding-top:${uiSize(4)}`));
          const overline = stylesFor(html, /<span\b[^>]*MuiTypography-overline[^>]*>/);
          assert(overline.includes(`font-size:${UI_TYPE.xs}`));
          assert(overline.includes("text-transform:uppercase"));
          assert(html.includes(`font-size:${UI_TYPE.sm}`));
          const chevron = stylesFor(html, /<svg\b[^>]*data-testid="ExpandMoreIcon"[^>]*>/);
          for (const property of ["font-size", "width", "height"]) {
            assert(chevron.includes(`${property}:${UI_ICON.sm}`));
          }
        } else {
          assert(card.includes("border-radius:calc(1.5 * var(--mui-shape-borderRadius))"), card);
          assert(header.includes("min-height:48px"));
        }
      }
    }
  }
  // Context cards are siblings of the format body; the actual Dialog must
  // provide the Desktop layout to them as well as to nested tool renderers.
  const dialog = renderDialog(
    false,
    false,
    false,
    h(ToolTranscriptContext, {
      items: contextItems,
      position: "after",
      defaultOpen: false,
    }),
  );
  const card = stylesFor(dialog, /<div\b[^>]*aria-label="Following transcript context"[^>]*>/);
  assert(card.includes("background-color:var(--cb-surface-canvas)"));
});

function formatBody(item: ToolItem, desktop: boolean, provider = "antigravity"): ReactElement {
  const running = item.status === "pending" || item.status === "in_progress";
  return h(ToolDetailsFormatBody, {
    item,
    ctx: {
      provider,
      toolName: item.toolName,
      kind: item.toolKind,
      title: item.title,
      rawInput: item.rawInput as Record<string, unknown>,
      content: item.content,
      running,
      status: item.status,
    },
    raw: false,
    rawOnly: false,
    running,
    desktop,
    detailReady: false,
    provider,
    onToggleRaw: noop,
  });
}

test("Desktop detail header removes the repeated provider but keeps full tool identity and a scaled borderless status badge", () => {
  const provider = "antigravity";
  const providerLabel = providerName(provider);
  const states = [
    ["completed", "success"],
    ["failed", "error"],
    ["interrupted", "warning"],
    ["in_progress", "accent"],
    ["pending", "accent"],
  ] as const;
  for (const mode of ["light", "dark"] as const) {
    for (const [status, tone] of states) {
      const item = { ...tool("command", status), toolName: "run_command" };
      const html = render(formatBody(item, true, provider), mode);
      const markup = markupOnly(html);
      assert(markup.includes(`title="${providerLabel} · run_command"`));
      assert(markup.includes(">run_command</span>"));
      assert(!markup.includes(`>${providerLabel} · run_command<`));
      assert(!markup.includes("MuiChip-root") && !markup.includes("MuiChip-outlined"));
      assert(markup.includes(`aria-label="${toolStatusLabel(status)}"`));
      const badge = stylesFor(html, /<span\b[^>]*role="note"[^>]*>/);
      assert(badge.includes(`background-color:var(--cb-${tone === "accent" ? "accent" : `status-${tone}`}-bg)`));
      assert(!/(?:^|[;{])border(?:-width|-style)?:/.test(badge), "badge has no outline");
      assert(badge.includes(`height:${uiSize(16)}`));
      if (status === "in_progress" || status === "pending") {
        const ring = stylesFor(html, /<span\b[^>]*data-mobile-css-animation=""[^>]*>/);
        assert(ring.includes(`width:${uiSize(10)}`) && ring.includes(`height:${uiSize(10)}`));
        assert(markup.includes('aria-hidden="true" data-mobile-css-animation=""'));
      }
      const header = stylesFor(html, /<div\b[^>]*data-ui-tool-detail-header=""[^>]*>/);
      assert(header.includes(`min-height:${uiSize(28)}`));
      const copy = stylesFor(html, /<button\b[^>]*aria-label="Copy tool payload"[^>]*>/);
      for (const property of ["font-size", "width", "height"]) {
        assert(copy.includes(`${property}:${UI_ICON.sm}`));
      }
      // The Mobile title and outlined chip are still the original UI.
      const mobile = render(formatBody(item, false, provider), mode);
      assert(markupOnly(mobile).includes(`>${providerLabel} · run_command<`));
      const mobileStatus = markupOnly(render(h(ToolStatusChip, { status }), mode));
      assert(mobileStatus.includes("MuiChip-outlined"));
      assert(mobileStatus.includes(`>${toolStatusLabel(status)}<`));
    }
    const mcp = {
      ...tool("mcp", "completed"),
      toolName: "mcp__demo__lookup",
      rawInput: { query: "test" },
    };
    const markup = markupOnly(render(formatBody(mcp, true, provider), mode));
    assert(markup.includes(">demo · lookup</span>"));
    assert(markup.includes(`title="${providerLabel} · MCP · demo · lookup"`));
    assert(!markup.includes(`>${providerLabel} · MCP`));
  }
});

test("continuous MCP runs use compact v4 call rows while Mobile keeps its original list", () => {
  const run = { key: "run", server: "demo", tools: items };
  for (const desktop of [true, false]) {
    const html = render(
      inInspector(
        desktop,
        h(ToolDetailsRunCalls, {
          run,
          runTitle: "Demo",
          itemIndex: 1,
          selectedKey: items[1]!.key,
          provider: "codex",
          select: noop,
        }),
      ),
    );
    const markup = markupOnly(html);
    assert(markup.includes("2 / 3 calls"));
    assertEquals(markup.match(/aria-current="step"/g)?.length, 1);
    const panel = stylesFor(html, /<div\b[^>]*aria-label="Demo run with 3 calls"[^>]*>/);
    const row = stylesFor(html, /<button\b[^>]*aria-current="step"[^>]*>/);
    if (desktop) {
      assert(panel.includes(`border-radius:${UI_RADIUS.panel}px`));
      assert(row.includes(`min-height:${uiSize(28)}`));
      assert(row.includes("background-color:var(--cb-accent-bg)"));
      assert(markup.includes('aria-label="Failed"'));
      assert(!markup.includes("MuiChip-outlined"));
    } else {
      assert(panel.includes("border-radius:calc(1.5 * var(--mui-shape-borderRadius))"), panel);
      assert(row.includes("min-height:42px"));
      assert(markup.includes(">Failed</span>"));
      assert(!markup.includes('role="note"'));
    }
  }
});

test("Desktop folds use a compact expandable toolbar and canvas fade; Mobile retains touch dimensions and panel fade", () => {
  for (const mode of ["light", "dark"] as const) {
    for (const desktop of [false, true]) {
      const paint = (open: boolean, overflows = true) =>
        render(
          inInspector(
            desktop,
            h(CollapsibleLayout, {
              open,
              overflows,
              maxHeight: 200,
              rootRef: createRef<HTMLDivElement>(),
              innerRef: createRef<HTMLDivElement>(),
              toggleRef: createRef<HTMLButtonElement>(),
              onToggle: noop,
              children: "Long output",
            }),
          ),
          mode,
        );
      const collapsed = paint(false);
      const expand = stylesFor(collapsed, /<button\b[^>]*aria-expanded="false"[^>]*>/);
      assert(expand.includes(`min-height:${desktop ? uiSize(26) : "44px"}`));
      assert(collapsed.includes(`68%, var(--cb-surface-${desktop ? "canvas" : "panel"}))`));
      const expanded = paint(true);
      const collapse = stylesFor(expanded, /<button\b[^>]*aria-label="Collapse content"[^>]*>/);
      for (const property of ["width", "height"]) {
        assert(collapse.includes(`${property}:${desktop ? uiSize(24) : "44px"}`));
      }
      if (desktop) {
        assert(expand.includes(`font-size:${UI_TYPE.xs}`));
        assert(expand.includes(`font-weight:${UI_WEIGHT.medium}`));
        assert(expand.includes("color:var(--cb-text-secondary)"));
        assert(expand.includes("background-color:var(--cb-element-hover)"));
        for (const style of [expand, collapse]) {
          for (const property of ["font-size", "width", "height"]) {
            assert(style.includes(`${property}:${UI_ICON.sm}`));
          }
        }
      }
      assert(expanded.includes("position:sticky"));
      assert(!expanded.includes("linear-gradient(to bottom"));
      assert(!markupOnly(paint(false, false)).includes('aria-expanded="false"'));
    }
  }
});
