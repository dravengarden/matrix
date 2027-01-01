import { test } from "bun:test";
import { Glob } from "bun";
import { readFileSync } from "node:fs";
import { Skeleton, ThemeProvider } from "@mui/material";
import { AddRounded } from "@mui/icons-material";
import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { assert, assertEquals, assertStringIncludes } from "../../../tools/test-assert.ts";
import { createMatrixTheme } from "../theme";
import { TranscriptSkeleton, TranscriptLoadingFill, ScrollbackLoadingSkeleton } from "../transcript/TranscriptEmptyViews";
import { desktopSize, glyphSize } from "../surface/desktopSize";
import { Action } from "./primitives/Action";
import { Notice } from "./primitives/Notice";
import { Row } from "./primitives/Row";
import {
  LoadingLine,
  LoadingSweepBar,
  SkeletonBlock,
  SkeletonConversation,
  SkeletonLine,
} from "./primitives/Loading";
import { Progress } from "./primitives/Progress";
import { LoadingMark, StatusBadge, StatusDot, Tag } from "./primitives/StatusBadge";
import { StatusGlyph } from "./primitives/StatusGlyph";
import { Text } from "./primitives/layout";
import { ChoiceMenu } from "./workbench/ChoiceMenu";
import { ChromeAction } from "./workbench/ChromeAction";
import { PromptChip } from "../desktop/prompt/PromptChip";
import { StatusSegment } from "./workbench/ChromeBar";
import { Navigator } from "./workbench/Navigator";
import { RunConfigStrip } from "./workbench/RunConfigStrip";
import { TabStrip } from "./workbench/TabStrip";
import { MobileWorkbenchDock } from "./workbench/WorkbenchDock";
import { resolvedTheme, themeForAppearance } from "./themes/registry";
import { tokenVar } from "./themes/variables";
import {
  UI_BORDER,
  UI_DEFAULT_ROOT_PX,
  UI_FONT_FAMILY,
  UI_ICON,
  UI_ICON_STEPS,
  UI_RADIUS,
  UI_MOTION,
  UI_TYPE,
  UI_TYPOGRAPHY_VARIANTS,
  UI_WEIGHT,
  type UiMode,
  uiHitSlop,
  uiIconDesignPx,
  uiIconSize,
  uiSize,
} from "./tokens/designTokens";

// FOCUS.md "One sizing unit": design-system text uses the UI_TYPE scale and
// chrome lengths go through uiSize(); no hard-coded px/rem sizes creep back.
const root = new URL("./", import.meta.url).pathname;
const files = [...new Glob("{primitives,workbench}/*.tsx").scanSync(root)];

const productRoot = new URL("../", import.meta.url).pathname;
const uiLength = /^calc\([0-9.]+ \* var\(--matrix-ui-unit, var\(--cowboy-ui-unit, 1rem\)\)\)$/;
function productViews(glob: string): string[] {
  return [...new Glob(glob).scanSync(productRoot)]
    .filter((file) => !/\.test\.|\.stories\.|Conformance|BrowserChecks|Fixture/i.test(file))
    .sort();
}

test("product loading rings use root-relative sizes rather than numeric MUI sizes", () => {
  const paths = [
    ...productViews("*.tsx"),
    ...productViews(
      "{desktop,transcript,sessions,settings,tasks,lineage,explore,tools,auth,machineBrowser}/**/*.tsx",
    ),
  ];
  const offenders: string[] = [];
  for (const file of paths) {
    const source = readFileSync(productRoot + file, "utf8");
    // Match the entire opening JSX tag, including multi-line attributes.
    for (const match of source.matchAll(/<CircularProgress\b[^<]*?\/>/g)) {
      if (/\bsize\s*=\s*\{\s*\d+(?:\.\d+)?\s*\}/.test(match[0])) {
        offenders.push(`${file}: ${match[0].replace(/\s+/g, " ")}`);
      }
    }
  }
  assertEquals(offenders, []);
});

test("Desktop glyph and text font sizes never use literal CSS pixels", () => {
  const offenders: string[] = [];
  const fixedFontSize =
    /\bfontSize\s*:\s*(?:-?\d+(?:\.\d+)?\b|["'`]\d+(?:\.\d+)?px\b)|\bfontSize\s*=\s*\{\s*\d+(?:\.\d+)?\s*\}/g;
  for (const file of productViews("desktop/**/*.tsx")) {
    const source = readFileSync(productRoot + file, "utf8");
    for (const match of source.matchAll(fixedFontSize)) {
      offenders.push(`${file}: ${match[0]}`);
    }
  }
  assertEquals(offenders, []);
});

test("transcript loading views compose canonical conversation and preparation primitives", () => {
  const source = readFileSync(productRoot + "transcript/TranscriptEmptyViews.tsx", "utf8");
  const imports = source.match(/import\s*\{([^}]+)\}\s*from "\.\.\/ui"/)?.[1] ?? "";
  for (const primitive of ["LoadingLine", "LoadingSweepBar", "SkeletonConversation"]) {
    assert(new RegExp(`\\b${primitive}\\b`).test(imports), `missing shared import: ${primitive}`);
    assert(new RegExp(`<${primitive}\\b`).test(source), `missing shared view: ${primitive}`);
  }
  assert(!source.includes("prepareSweep"));
  assert(!/borderRadius\s*:\s*(?:99\b|999\b|["']99(?:9)?px["'])/.test(source));
  assert(!/<Skeleton\b/.test(source), "use conversation placeholders, not raw MUI skeletons");
});

test("design-system text sizes come from the UI_TYPE scale", () => {
  const offenders: string[] = [];
  for (const file of files) {
    const text = readFileSync(root + file, "utf8");
    text.split("\n").forEach((line, i) => {
      if (/fontSize:\s*["'`][0-9.]+(px|rem)/.test(line)) offenders.push(`${file}:${String(i + 1)}`);
      if (
        /fontSize:\s*uiSize\([0-9]/.test(line) &&
        !/<[A-Z]\w*(Outlined|Rounded|Icon)\b|"& svg"/.test(line)
      ) {
        offenders.push(`${file}:${String(i + 1)} (use UI_TYPE)`);
      }
    });
  }
  assert(offenders.length === 0, `hard-coded text sizes:\n${offenders.join("\n")}`);
});

test("design-system chrome lengths are root-relative", () => {
  const offenders: string[] = [];
  const geometry =
    /\b(height|width|minWidth|minHeight|maxWidth|maxHeight|px|py|pl|pr|pt|pb|mt|mb|ml|mr|mx|my|gap|top|left|right|bottom)\s*:\s*["'`]-?([3-9]|[1-9][0-9]+)(\.[0-9]+)?px["'`]/;
  for (const file of files) {
    const text = readFileSync(root + file, "utf8");
    text.split("\n").forEach((line, i) => {
      if (geometry.test(line)) offenders.push(`${file}:${String(i + 1)}`);
    });
  }
  assert(offenders.length === 0, `fixed px chrome lengths (use uiSize):\n${offenders.join("\n")}`);
});

test("design-system glyphs never use fixed pixel sizes", () => {
  const offenders: string[] = [];
  // Numeric MUI fontSize is CSS px. On a raw SVG, static width/height
  // attributes are likewise pixels, unlike its internal viewBox geometry.
  const fixedStyle =
    /(?:^|[,{])\s*((?:fontSize|width|height)\s*:\s*(?:-?\d+(?:\.\d+)?\b|["'`]-?\d+(?:\.\d+)?px["'`]))(?=\s*[,}])/gm;
  const fixedAttribute =
    /\b(?:fontSize|width|height)\s*=\s*(?:["']\d+(?:\.\d+)?(?:px)?["']|\{\s*(?:\d+(?:\.\d+)?|["'`]\d+(?:\.\d+)?(?:px)?["'`])\s*\})/g;
  for (const file of files) {
    const source = readFileSync(root + file, "utf8");
    for (const [, style] of source.matchAll(fixedStyle)) {
      // A hairline is structure, not a glyph; fractional MUI dimensions
      // are percentages, not CSS px.
      if (/^(?:width|height)\s*:\s*(?:["']1px["']|0|1|0\.\d+)$/.test(style!)) continue;
      offenders.push(`${file}: ${style}`);
    }
    for (const match of source.matchAll(fixedAttribute)) {
      offenders.push(`${file}: ${match[0]}`);
    }
  }
  assertEquals(offenders, []);
});

test("design lengths follow the explicit scale unit, including negative hit slop", () => {
  assertEquals(uiSize(UI_DEFAULT_ROOT_PX), "calc(1 * var(--matrix-ui-unit, var(--cowboy-ui-unit, 1rem)))");
  assertEquals(uiSize(24), "calc(2.3077 * var(--matrix-ui-unit, var(--cowboy-ui-unit, 1rem)))");
  assertEquals(uiSize(-2), "calc(-0.1923 * var(--matrix-ui-unit, var(--cowboy-ui-unit, 1rem)))");
  assert(!uiSize(-2).includes("-calc("));
  assertEquals(uiHitSlop(24), {
    position: "relative",
    "&::after": { content: '""', position: "absolute", inset: uiSize(-2) },
  });
  assertEquals(uiHitSlop(24, "block"), {
    position: "relative",
    "&::after": {
      content: '""',
      position: "absolute",
      top: uiSize(-2),
      bottom: uiSize(-2),
      left: 0,
      right: 0,
    },
  });
  assertEquals(uiHitSlop(28), {});
  assertEquals(glyphSize(16), "calc(1 * var(--matrix-ui-unit, var(--cowboy-ui-unit, 1rem)))");
  assertEquals(desktopSize(16), "calc(1 * var(--matrix-desktop-size-unit, var(--cowboy-desktop-size-unit, 16px)))");
});

test("icon tokens expose five scale-relative steps and numeric design sizes", () => {
  assertEquals(UI_DEFAULT_ROOT_PX, 10.4);
  assertEquals(UI_ICON_STEPS, [11.5, 13.5, 15, 18, 22]);
  assertEquals(Object.keys(UI_ICON), ["xs", "sm", "md", "lg", "xl"]);
  for (const [index, key] of (Object.keys(UI_ICON) as (keyof typeof UI_ICON)[]).entries()) {
    const px = UI_ICON_STEPS[index]!;
    assertEquals(UI_ICON[key], uiSize(px));
    assertEquals(uiIconSize(key), UI_ICON[key]);
    assertEquals(uiIconDesignPx(key), px);
    assert(uiLength.test(UI_ICON[key]), key);
  }
  assertEquals(uiIconSize(7.25), uiSize(7.25));
  assertEquals(uiIconDesignPx(7.25), 7.25);
});

test("border tokens refer to the complete semantic border palette", () => {
  assertEquals(UI_BORDER, {
    subtle: `1px solid ${tokenVar("border.subtle")}`,
    default: `1px solid ${tokenVar("border.default")}`,
    strong: `1px solid ${tokenVar("border.strong")}`,
    focus: `1px solid ${tokenVar("border.focus")}`,
    focusItem: `inset 0 0 0 1px ${tokenVar("border.focusItem")}`,
    dashed: `1.5px dashed ${tokenVar("border.focus")}`,
  });
});

test("typography defines every text role from the canonical family, size and weight tokens", () => {
  assertEquals(Object.keys(UI_TYPOGRAPHY_VARIANTS), [
    "title",
    "section",
    "body",
    "reading",
    "caption",
    "micro",
    "mono",
    "overline",
    "chip",
  ]);
  for (const [role, variant] of Object.entries(UI_TYPOGRAPHY_VARIANTS)) {
    assert(Object.values(UI_FONT_FAMILY).includes(variant.fontFamily), role);
    assert(Object.values(UI_TYPE).includes(variant.fontSize), role);
    assert(Object.values(UI_WEIGHT).includes(variant.fontWeight), role);
    assert(uiLength.test(variant.fontSize), role);
    assert(variant.lineHeight, role);
  }
  assertEquals(UI_TYPOGRAPHY_VARIANTS.reading.fontFamily, UI_FONT_FAMILY.reading);
  assertEquals(UI_TYPOGRAPHY_VARIANTS.mono.fontFamily, UI_FONT_FAMILY.mono);
  assertEquals(UI_TYPOGRAPHY_VARIANTS.overline.textTransform, "uppercase");
  assertEquals(UI_TYPOGRAPHY_VARIANTS.chip.fontWeight, UI_WEIGHT.strong);
  assert(Object.values(UI_TYPE).every((size) => uiLength.test(size)));
});

function themeForPointer(coarse: boolean, mode: UiMode = "dark") {
  const navigatorDescriptor = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  const mediaDescriptor = Object.getOwnPropertyDescriptor(globalThis, "matchMedia");
  try {
    Object.defineProperty(globalThis, "navigator", {
      configurable: true,
      value: { maxTouchPoints: coarse ? 1 : 0 },
    });
    Object.defineProperty(globalThis, "matchMedia", {
      configurable: true,
      value: () => ({ matches: false }),
    });
    return createMatrixTheme(resolvedTheme(themeForAppearance(mode)));
  } finally {
    if (navigatorDescriptor) Object.defineProperty(globalThis, "navigator", navigatorDescriptor);
    else Reflect.deleteProperty(globalThis, "navigator");
    if (mediaDescriptor) Object.defineProperty(globalThis, "matchMedia", mediaDescriptor);
    else Reflect.deleteProperty(globalThis, "matchMedia");
  }
}

test("Desktop MUI glyph slots use the icon scale without changing Mobile IconButton targets", () => {
  const desktop = themeForPointer(false).components!;
  const touch = themeForPointer(true).components!;
  assertEquals(desktop.MuiSvgIcon?.styleOverrides, {
    root: { fontSize: UI_ICON.lg },
    fontSizeSmall: { fontSize: UI_ICON.md },
    fontSizeMedium: { fontSize: UI_ICON.lg },
    fontSizeLarge: { fontSize: UI_ICON.xl },
    fontSizeInherit: { fontSize: "inherit" },
  });
  assertEquals(desktop.MuiListItemIcon?.styleOverrides?.root, {
    minWidth: uiSize(28),
    "& .MuiSvgIcon-root": { fontSize: UI_ICON.md },
  });
  const desktopButton = desktop.MuiIconButton?.styleOverrides?.root as Record<string, unknown>;
  const touchButton = touch.MuiIconButton?.styleOverrides?.root as Record<string, unknown>;
  assertEquals(desktopButton["& .MuiSvgIcon-root"], { fontSize: UI_ICON.lg });
  assertEquals(touchButton["& .MuiSvgIcon-root"], { fontSize: "1.5rem" });
  assertEquals(desktopButton.width, uiSize(32));
  assertEquals(desktopButton.height, uiSize(32));
  assertEquals(touchButton.width, touchButton.height);
  assert(String(touchButton.width).startsWith("max(32px"));
  assertEquals(touch.MuiSvgIcon, undefined);
  assertEquals(touch.MuiIconButton?.defaultProps?.disableFocusRipple, true);
});

test("MUI controls with a fixed size follow the interface scale", () => {
  const root = (coarse: boolean, size: string, edge?: string) => {
    const style = themeForPointer(coarse).components!.MuiSwitch?.styleOverrides?.root;
    assert(typeof style === "function");
    return style({ ownerState: { size, edge } } as never) as Record<string, unknown>;
  };
  for (const size of ["medium", "small"]) {
    const sizes = (style: unknown) => JSON.stringify(style).replaceAll(", 1px)", ")");
    assert(!/\dpx/.test(sizes(root(false, size, "end"))), `desktop ${size}`);
    // Only the distance to the text and the 44px target stay on a phone.
    const { width, height, padding, "& .MuiSwitch-thumb": thumb } = root(true, size);
    assert(!/\dpx/.test(sizes([width, height, padding, thumb])), `phone ${size}`);
    assert(JSON.stringify(root(true, size)).includes("44px"));
  }
  const desktop = themeForPointer(false).components!;
  assertEquals(desktop.MuiCheckbox?.styleOverrides?.root, { padding: uiSize(9) });
  assertEquals(themeForPointer(true).components!.MuiCheckbox, undefined);
});

function render(element: ReactElement, mode: UiMode = "dark", coarse = false): string {
  return renderToStaticMarkup(
    createElement(ThemeProvider, { theme: themeForPointer(coarse, mode) }, element),
  );
}

// A wrapper font size alone does not beat the Desktop MuiSvgIcon override.
// Check the rendered class of each bare test icon's slot, not just that the
// component contains an unrelated overriding CSS rule (such as its caret).
function assertIconSlots(element: ReactElement, sizes: readonly string[], name: string): void {
  for (const mode of ["light", "dark"] as const) {
    const html = render(element, mode);
    const markup = html.replace(/<style\b[^>]*>[\s\S]*?<\/style>/g, "");
    const slots = [
      ...markup.matchAll(
        /<(?:span|div|button)\b[^>]*class="([^"]+)"[^>]*><svg\b[^>]*data-slot-glyph="true"/g,
      ),
    ];
    assertEquals(slots.length, sizes.length, `${name}: rendered glyph slots`);
    assertEquals(markup.match(/data-slot-glyph="true"/g)?.length, sizes.length, name);
    for (const [index, slot] of slots.entries()) {
      const size = sizes[index]!;
      const classes = slot[1]!.split(" ");
      assert(
        classes.some((cls) => {
          const rule = html.match(new RegExp(`\\.${cls}\\{([^{}]*)\\}`))?.[1];
          const svgRule = html.match(
            new RegExp(`\\.${cls}\\s*(?:>|\\s)\\.MuiSvgIcon-root\\{([^{}]*)\\}`),
          )?.[1];
          return (
            (rule?.includes(`font-size:${size};`) && svgRule?.includes("font-size:inherit;")) ||
            Boolean(svgRule?.includes(`font-size:${size};`))
          );
        }),
        `${name}: glyph ${String(index + 1)} must use ${size}`,
      );
    }
  }
}

test("compact chrome slots constrain bare MUI icons to the 13.5px step", () => {
  const icon = createElement(AddRounded, { "data-slot-glyph": "true" });
  const onClick = () => undefined;
  const choice = {
    label: "Test choice",
    options: [{ id: "one", title: "One", short: "1", icon }],
    chord: "C",
    open: false,
    onOpenChange: onClick,
    onChange: onClick,
  };
  const cases: [string, ReactElement, number][] = [
    [
      "ChromeAction",
      createElement(ChromeAction, { label: "Create", icon, shortcut: "N", onClick }),
      1,
    ],
    ["StatusSegment", createElement(StatusSegment, { label: "State", icon }), 1],
    [
      "ChoiceMenu selected",
      createElement(ChoiceMenu, { ...choice, value: "one", status: icon }),
      2,
    ],
    ["ChoiceMenu command", createElement(ChoiceMenu, { ...choice, triggerIcon: icon }), 1],
    ["Action", createElement(Action, { icon, trailingIcon: icon }, "Apply"), 2],
    ["Row", createElement(Row, { title: "Item", leading: icon, trailing: icon }), 2],
    ["Notice", createElement(Notice, { icon, children: "Notice" }), 1],
    ["StatusBadge", createElement(StatusBadge, { label: "v4", icon }), 1],
    ["Tag", createElement(Tag, { label: "Filter", leading: icon, onClick }), 1],
    [
      "RunConfigStrip",
      createElement(RunConfigStrip, { density: "compact", items: [], icon, onOpen: onClick }),
      1,
    ],
    [
      "TabStrip",
      createElement(TabStrip, {
        items: [{ id: "a", label: "A", icon }],
        activeId: "a",
        onSelect: onClick,
      }),
      1,
    ],
    [
      "Navigator filter",
      createElement(Navigator, {
        title: "Items",
        filterIcon: icon,
        filterOpen: true,
        onFilterOpenChange: onClick,
        children: null,
      }),
      1,
    ],
  ];
  for (const [name, element, count] of cases) {
    assertIconSlots(element, Array(count).fill(UI_ICON.sm), name);
  }
});

test("larger and explicitly sized icon slots retain their own glyph steps", () => {
  const icon = createElement(AddRounded, { "data-slot-glyph": "true" });
  const onClick = () => undefined;
  const dock = {
    slots: [{ id: "a", label: "A", icon }],
    activeSlotId: "a",
    onSelectSlot: onClick,
    onBackToAgent: onClick,
    agentIcon: icon,
    identTitle: "Review",
    identBinding: "a",
    triggerLabel: "Open",
    triggerIcon: icon,
    onTrigger: onClick,
  };
  assertIconSlots(
    createElement(Action, { density: "touch", icon, trailingIcon: icon }),
    [UI_ICON.lg, UI_ICON.lg],
    "touch Action",
  );
  assertIconSlots(
    createElement(Action, { density: "comfortable", icon }),
    [UI_ICON.md],
    "comfortable Action",
  );
  assertIconSlots(
    createElement(Row, { density: "touch", title: "Item", leading: icon, trailing: icon }),
    [UI_ICON.md, UI_ICON.md],
    "touch Row",
  );
  assertIconSlots(
    createElement(StatusBadge, { label: "v4", icon, size: 14 }),
    [uiSize(14)],
    "explicit StatusBadge icon size",
  );
  assertIconSlots(
    createElement(RunConfigStrip, { items: [], icon, onOpen: onClick }),
    [UI_ICON.md],
    "bar RunConfigStrip",
  );
  assertIconSlots(
    createElement(MobileWorkbenchDock, dock),
    [UI_ICON.md, UI_ICON.lg, UI_ICON.md],
    "WorkbenchDock",
  );
  assertIconSlots(
    createElement(MobileWorkbenchDock, { ...dock, compact: true }),
    [UI_ICON.lg, UI_ICON.md, UI_ICON.md],
    "compact WorkbenchDock",
  );
});

test("Text truncate actually clips the default span and a block element", () => {
  for (const mode of ["light", "dark"] as const) {
    for (const as of [undefined, "div"] as const) {
      const html = render(
        createElement(Text, { as, truncate: true }, "A very long row title"),
        mode,
      );
      assertStringIncludes(html, `<${as ?? "span"} class="MuiBox-root`);
      for (const rule of [
        "display:block;",
        "max-width:100%;",
        "overflow:hidden;",
        "text-overflow:ellipsis;",
        "white-space:nowrap;",
        "min-width:0;",
      ]) {
        assertStringIncludes(html, rule);
      }
    }
    const plain = render(createElement(Text, null, "Inline text"), mode);
    assert(!plain.includes("text-overflow:ellipsis"));
  }
});

test("status and progress glyphs resolve named and design-pixel dimensions", () => {
  for (const size of ["xl", 14] as const) {
    const length = uiIconSize(size);
    for (const element of [
      createElement(StatusDot, { size }),
      createElement(LoadingMark, { size }),
      createElement(StatusGlyph, { status: "done", size }),
      createElement(StatusGlyph, { status: "running", size }),
    ]) {
      const html = render(element);
      assertStringIncludes(html, `width:${length};`);
      assertStringIncludes(html, `height:${length};`);
    }
    const ring = render(createElement(Progress, { variant: "ring", value: 42, size }));
    assertStringIncludes(ring, `width:${length};height:${length};display:block`);
    assertStringIncludes(ring, `viewBox="0 0 ${uiIconDesignPx(size)} ${uiIconDesignPx(size)}"`);
    const badge = render(createElement(StatusBadge, { label: "v4", loading: true, size }));
    assertStringIncludes(badge, `width:${length};`);
  }
  const mark = render(createElement(LoadingMark));
  assertStringIncludes(mark, `border:${uiSize(1.75)} solid`);
});

test("loading rows, sweep and skeleton shapes use quiet motion and root-relative geometry", () => {
  const action = createElement("button", null, "Continue");
  const row = render(
    createElement(LoadingLine, { label: "Loading earlier messages", size: "xs", action }),
  );
  assertEquals(row.match(/role="status"/g)?.length, 1);
  assertStringIncludes(row, `width:${UI_ICON.xs};`);
  const paused = render(
    createElement(LoadingLine, { label: "Earlier messages", paused: true, action }),
  );
  assert(!paused.includes("data-mobile-css-animation"));
  assertStringIncludes(paused, ">Continue</button>");

  const sweep = render(createElement(LoadingSweepBar, { label: "Preparing" }));
  assertStringIncludes(sweep, `height:${uiSize(3)};`);
  assertStringIncludes(sweep, `background-color:${tokenVar("accent.solid")};`);
  assertStringIncludes(sweep, "prefers-reduced-motion: reduce");
  assert(!sweep.includes("aria-valuenow"));

  const line = render(createElement(SkeletonLine, { width: 40 }));
  assertStringIncludes(line, `width:${uiSize(40)};`);
  assertStringIncludes(line, `height:${uiSize(11)};`);
  assertStringIncludes(line, `border-radius:${UI_RADIUS.inset}px;`);
  assertStringIncludes(line, "MuiSkeleton-wave");
  assertStringIncludes(line, "prefers-reduced-motion: reduce");
  const block = render(
    createElement(SkeletonBlock, { height: 36, radius: "bubble", tone: "accent", paused: true }),
  );
  assertStringIncludes(block, `height:${uiSize(36)};`);
  assertStringIncludes(block, `border-radius:${UI_RADIUS.bubble}px;`);
  assertStringIncludes(block, `background-color:${tokenVar("accent.bg")};`);
  assert(!block.includes("MuiSkeleton-wave"));

  const muiSkeleton = render(createElement(Skeleton, { variant: "rounded" }));
  assertStringIncludes(muiSkeleton, `border-radius:${UI_RADIUS.inset}px;`);
  assertStringIncludes(muiSkeleton, `background-color:${tokenVar("element.hover")};`);
  assertStringIncludes(
    render(createElement(Skeleton, { variant: "circular" })),
    "border-radius:50%;",
  );
});

test("conversation skeleton fits either clipped edge, aligns user bubbles right and can be still", () => {
  for (const fadeEdge of ["top", "bottom"] as const) {
    const html = render(
      createElement(SkeletonConversation, { compact: true, fadeEdge, paused: true }),
    );
    assertStringIncludes(
      html,
      `mask-image:linear-gradient(to ${fadeEdge === "top" ? "bottom" : "top"}`,
    );
    assertStringIncludes(html, "align-self:flex-end;");
    assertStringIncludes(html, `height:${uiSize(28)};`);
    assertStringIncludes(html, `height:${uiSize(11)};`);
    assert(!html.includes("MuiSkeleton-wave"));
    assertStringIncludes(html, 'aria-hidden="true"');
  }
});

test("transcript's three loading stages retain announcements, wave shapes and retry actions", () => {
  const retry = (): void => undefined;
  for (const mode of ["light", "dark"] as const) {
    for (const desktop of [true, false]) {
      const hydrate = render(
        createElement(TranscriptSkeleton, { desktop, provider: "fixture agent", onRetry: retry }),
        mode,
        !desktop,
      );
      assertStringIncludes(hydrate, 'data-transcript-switch-skeleton="true"');
      assertStringIncludes(hydrate, 'aria-busy="true"');
      assertStringIncludes(hydrate, 'aria-label="Loading chat history"');
      assertStringIncludes(hydrate, "Restoring fixture agent conversation");
      assertStringIncludes(hydrate, "MuiSkeleton-wave");
      assertStringIncludes(hydrate, `0ms ${UI_MOTION.asyncSpinnerDelayMs}ms forwards`);
      assertStringIncludes(hydrate, "0ms 1000ms forwards");
      assertStringIncludes(hydrate, `height:${uiSize(desktop ? 38 : 28)};`);

      const fill = render(
        createElement(TranscriptLoadingFill, { label: "Loading earlier messages" }),
        mode,
        !desktop,
      );
      assertStringIncludes(fill, 'data-transcript-loading-fill="true"');
      assertStringIncludes(fill, 'aria-live="polite"');
      assertStringIncludes(fill, 'aria-label="Loading earlier messages"');
      assertStringIncludes(fill, "mask-image:linear-gradient(to top");
      assertStringIncludes(fill, "flex:1;min-height:0;");
      assertStringIncludes(fill, "MuiSkeleton-wave");
      const readable = render(
        createElement(TranscriptLoadingFill, { label: "Loading earlier messages", readable: true }),
        mode,
        !desktop,
      );
      assertStringIncludes(readable, 'data-transcript-loading-fill="true"');
      assertStringIncludes(readable, "Loading earlier messages");
      assertStringIncludes(readable, "justify-content:flex-end;");
      assert(!readable.includes("MuiSkeleton-wave"));
      const paused = render(
        createElement(TranscriptLoadingFill, {
          label: "Earlier messages",
          paused: true,
          onContinue: retry,
        }),
        mode,
        !desktop,
      );
      assertStringIncludes(paused, 'aria-label="Earlier messages"');
      assertStringIncludes(paused, ">Continue</button>");
      assert(!paused.includes("MuiSkeleton-wave"));
      assert(!paused.includes("data-mobile-css-animation"));
    }
    for (const loading of [true, false]) {
      const boundary = render(
        createElement(ScrollbackLoadingSkeleton, {
          height: 132,
          loading,
          failed: false,
          onRetry: retry,
        }),
        mode,
      );
      assertStringIncludes(boundary, 'data-transcript-scrollback-fill="true"');
      assertStringIncludes(boundary, "height:132px;");
      assertStringIncludes(boundary, 'aria-label="Loading earlier messages"');
      assertStringIncludes(boundary, "mask-image:linear-gradient(to bottom");
      // Keep the band still while new rows arrive above the reader.
      assert(!boundary.includes("MuiSkeleton-wave"));
    }
    const failed = render(
      createElement(ScrollbackLoadingSkeleton, {
        height: 44,
        loading: false,
        failed: true,
        onRetry: retry,
      }),
      mode,
    );
    assertStringIncludes(failed, "height:44px;");
    assertStringIncludes(failed, "Retry earlier messages");
    assert(!failed.includes("MuiSkeleton-root"));
  }
});

test("Desktop sidebar and prompt chrome keep the v4 frame and directional affordances", () => {
  const sidebar = readFileSync(new URL("../desktop/DesktopSidebarAction.tsx", import.meta.url), "utf8");
  const chip = readFileSync(new URL("../desktop/prompt/PromptChip.tsx", import.meta.url), "utf8");
  for (const source of [sidebar, chip]) {
    assertStringIncludes(source, "height: uiSize(24)");
    assertStringIncludes(source, "UI_RADIUS.control");
    assertStringIncludes(source, "tokens.surface.panel");
  }
  assertStringIncludes(sidebar, "desktopLeaderLabel(leaderPath(shortcut))");
  assertStringIncludes(sidebar, "matrix-sidebar-slot");
  assert(chip.indexOf("<DropdownCaret") < chip.indexOf("<Keycap"));
  assert(chip.indexOf("<Keycap") < chip.indexOf("<OpensChevron"));
});

test("thought markdown edges reset after block spacing and marks use a scaled lane", () => {
  const markdown = readFileSync(new URL("../markdown/markdownStyles.ts", import.meta.url), "utf8");
  const provider = readFileSync(new URL("../ProviderTranscript.tsx", import.meta.url), "utf8");
  const thought = readFileSync(new URL("../ThoughtCard.tsx", import.meta.url), "utf8");
  for (const block of ["data-md-p", "data-md-list", "data-md-quote"]) {
    assert(markdown.indexOf(block) < markdown.indexOf("& :first-child"));
    assert(markdown.indexOf(block) < markdown.indexOf("& :last-child"));
  }
  assertStringIncludes(provider, "width: TRANSCRIPT_LEADING.brandSize");
  assertStringIncludes(provider, "& [data-md-p=true]");
  assertStringIncludes(thought, "[TRANSCRIPT_THOUGHT_LINE_BOX]");
  assertStringIncludes(thought, 'lineHeight: "inherit"');
});

test("prompt menu renders the caret, keycap and open state in both themes", () => {
  for (const mode of ["light", "dark"] as const) {
    const markup = render(createElement(PromptChip, {
      spec: { id: "buffer-transfer", label: "Move or return message", icon: createElement(AddRounded),
        path: "TM", dropdown: "open", onClick: () => {} },
    }), mode).replace(/<style\b[^>]*>[\s\S]*?<\/style>/g, "");
    assertStringIncludes(markup, 'aria-expanded="true"');
    assertStringIncludes(markup, 'aria-haspopup="menu"');
    assertStringIncludes(markup, 'data-ui-dropdown-caret');
    assertStringIncludes(markup, 'data-ui-keycap');
    assert(markup.indexOf("data-ui-dropdown-caret") < markup.indexOf("data-ui-keycap"));
  }
});

test("Run Config Context views use the v4 row, notice and picker vocabulary", () => {
  const fields = readFileSync(productRoot + "desktop/runConfig/ContextField.tsx", "utf8");
  const rows = readFileSync(productRoot + "desktop/runConfig/ContextTreeRow.tsx", "utf8");
  const picker = readFileSync(productRoot + "SessionContextPicker.tsx", "utf8");
  const settings = readFileSync(productRoot + "desktop/runConfig/NewSessionFormLayout.tsx", "utf8");
  for (const source of [fields, rows]) {
    assert(!/\bfontSize\s*:\s*\d|\bborderRadius\s*:\s*\d|<Typography\b|<Alert\b|<Checkbox\b/.test(source));
  }
  assertStringIncludes(fields, "data-config-row");
  assertStringIncludes(fields, "UI_RADIUS.control");
  assertStringIncludes(rows, "MicroBadge");
  assertStringIncludes(picker, "compact={inline}");
  assertStringIncludes(settings, "<Notice");
});
