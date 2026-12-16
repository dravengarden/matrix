import { readDesktopTopBarSource } from "../appSource.test.ts";
import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import { desktopEmbeddedControlIconSx } from "./DesktopEmbeddedIcon.ts";
import { readAppSource } from "../appSource.test.ts";

const conversationControlsSource = await readFile(
  new URL("./DesktopConversationControls.tsx", import.meta.url),
  "utf8",
);
const projectionToggleSource = await readFile(
  new URL("../explore/ProjectionToggle.tsx", import.meta.url),
  "utf8",
);
const embeddedControlSource = await readFile(
  new URL("./DesktopEmbeddedControl.ts", import.meta.url),
  "utf8",
);
const shortcutKeycapSource = await readFile(
  new URL("../ShortcutKeycap.tsx", import.meta.url),
  "utf8",
);
const appSource = await readAppSource();

test("desktop embedded control icons follow the global root font size", () => {
  assertEquals(desktopEmbeddedControlIconSx(), {
    fontSize: "calc(20px * var(--matrix-font-scale, var(--cowboy-font-scale, 1)))",
    width: "calc(20px * var(--matrix-font-scale, var(--cowboy-font-scale, 1)))",
    height: "calc(20px * var(--matrix-font-scale, var(--cowboy-font-scale, 1)))",
    flexShrink: 0,
  });
});

test("desktop Follow delegates its glyph to the global font-scale primitive", () => {
  assertEquals(
    conversationControlsSource.includes(
      "startIcon={<South sx={desktopEmbeddedControlIconSx()} />}",
    ),
    true,
  );
  assertEquals(conversationControlsSource.includes('fontSize: "1.25rem"'), false);
});

test("Conversation top-bar selection is not derived from shared shortcut availability", () => {
  for (const source of [projectionToggleSource, conversationControlsSource]) {
    assertEquals(source.includes("desktopEmbeddedControlSx({ active: shortcutActive })"), false);
  }
  assertEquals(projectionToggleSource.includes("<ToggleButtonGroup\n        exclusive"), true);
  assertEquals(conversationControlsSource.includes("aria-pressed={followingCurrentView}"), true);
  assertEquals(conversationControlsSource.includes('color="inherit"'), true);
  assertEquals(
    conversationControlsSource.includes('color={followingCurrentView ? "primary" : "inherit"}'),
    false,
  );
  assertEquals(conversationControlsSource.includes('bgcolor: "action.selected"'), false);
  assertEquals(conversationControlsSource.includes("accent={false}"), true);
});

test("idle Desktop controls use a neutral boundary", () => {
  assertEquals(embeddedControlSource.includes(": theme.palette.divider"), true);
  assertEquals(embeddedControlSource.includes("open ? 0.68 : active ? 0.5 : 0.3"), false);
});

test("Top Bar run configuration is the region's default keyboard target", async () => {
  const topbar = await readDesktopTopBarSource();
  assertEquals(topbar.includes('data-desktop-item="topbar-config"'), true);
  assertEquals(topbar.includes("data-desktop-focus-default"), true);
});

test("focused Topbar paints the region without selecting every inherit control", () => {
  assertEquals(
    appSource.includes(
      "\"& [data-desktop-region='topbar.controls'][data-desktop-focused='true']\":",
    ),
    true,
  );
  assertEquals(appSource.includes("inset 0 -2px 0 0"), false);
  assertEquals(
    appSource.includes(
      "\"& [data-desktop-region='topbar.controls'][data-desktop-focused='true'] [data-desktop-item]:focus\"",
    ),
    true,
  );
});

test("desktop shortcut keycap geometry follows root font size", () => {
  assertEquals(
    shortcutKeycapSource.includes("minWidth: compact ? uiSize(14) : uiSize(16),"),
    true,
  );
  assertEquals(shortcutKeycapSource.includes("height: compact ? uiSize(14) : uiSize(16),"), true);
  assertEquals(shortcutKeycapSource.includes("px: compact ? uiSize(4) : uiSize(5),"), true);
  assertEquals(shortcutKeycapSource.includes("fontSize: `${UI_TYPE.xs} !important`,"), true);
});

test("repeated desktop shortcut keycaps do not allocate backdrop blur layers", () => {
  assertEquals(shortcutKeycapSource.includes("backdropFilter"), false);
  assertEquals(shortcutKeycapSource.includes("WebkitBackdropFilter"), false);
});

test("desktop shortcut keycaps and context badges avoid compositor-promoted opacity/filter/transform transitions", async () => {
  const contextShortcutSource = await readFile(
    new URL("./commands/DesktopContextShortcut.tsx", import.meta.url),
    "utf8",
  );
  assertEquals(shortcutKeycapSource.includes("filter:"), false);
  assertEquals(shortcutKeycapSource.includes("opacity 120ms"), false);
  assertEquals(shortcutKeycapSource.includes("filter 120ms"), false);
  assertEquals(contextShortcutSource.includes("transition:"), false);
});
