import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createTheme, ThemeProvider } from "@mui/material/styles";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import { toolBreathSx, toolCardIconColor, toolCardStatusSx } from "./toolBreath.ts";
import { loadingProgressKeyframes } from "./loadingProgress.ts";
import { UI_MOTION } from "./ui/tokens/designTokens";
import { TOOL_STATUS_SLOT_SX, ToolStatusSlot } from "./ToolStatusSlot.tsx";
import { ToolStatusChip } from "./tools/ToolStatusChip.tsx";

const source = await readFile(new URL("./toolBreath.ts", import.meta.url), "utf8");
const items = await readFile(new URL("./TranscriptItems.tsx", import.meta.url), "utf8");

test("a running tool card animates only non-compositor paint properties", () => {
  const codeOnly = source.replace(/\/\/[^\n]*/g, "").replace(/\/\*[\s\S]*?\*\//g, "");
  assertEquals(codeOnly.includes("keyframes`"), false);
  const breathFrames = JSON.stringify(loadingProgressKeyframes["@keyframes matrix-tool-breath"]);
  assert(breathFrames.includes("backgroundColor"));
  for (const property of ["opacity", "transform", "filter", "will-change", "willChange"]) {
    assertEquals(breathFrames.includes(property), false);
  }
  assert(source.includes("matrix-tool-breath"));
  assert(source.includes("bottomEdgeLoadingSx"));
  // The card must not be dimmed or lifted into a layer in any other way.
  const card = items.slice(items.indexOf("...toolBreathSx(running, theme)"));
  assertEquals(items.includes("${pulse}"), false);
  assert(card.length > 0);
});

test("only a running card animates, completed cards stay neutral, and statuses stay visually distinct", () => {
  for (const mode of ["light", "dark"] as const) {
    const theme = createTheme({ palette: { mode } });
    const idle = toolBreathSx(false, theme);
    assertEquals(idle.bgcolor, "var(--cb-surface-panel)");
    assertEquals("animation" in idle, false);
    const running = toolBreathSx(true, theme) as Record<string, string>;
    assertEquals(running["bgcolor"], "var(--cb-surface-panel)");
    assertEquals(running["--tool-fill"], "var(--cb-surface-panel)");
    assert(running["--tool-fill-dim"] !== running["--tool-fill"]);
    assert(running["animation"]?.includes("1.6s"));

    const doing = toolCardStatusSx("in_progress", theme);
    const pending = toolCardStatusSx("pending", theme);
    const unknown = toolCardStatusSx("queued", theme);
    const done = toolCardStatusSx("completed", theme);
    const failed = toolCardStatusSx("failed", theme);
    const interrupted = toolCardStatusSx("interrupted", theme);

    assert("&::after" in doing);
    assert("&::after" in pending);
    const doingAfter = doing["&::after"] as Record<string, unknown>;
    assertEquals(doing["border"], "1px solid transparent");
    assertEquals(doingAfter["bottom"], 0);
    assertEquals("top" in doingAfter, false);
    assertEquals(doingAfter["height"], 11);
    assertEquals(doingAfter["animationDuration"], "2.6s");
    // Single smooth linear bottom-edge sweep without competing breath or loop-boundary clip.
    assertEquals(doing["animation"], "none");
    assertEquals(pending["animation"], "none");
    assertEquals(done["animation"], "none");
    assert(String(doingAfter["animation"]).includes("matrix-thought-sweep"));
    assert(String(doingAfter["animation"]).includes("linear"));
    assertEquals(doingAfter["backgroundSize"], "340% 2px, 340% 100%");
    const beamLayer = String(doingAfter["backgroundImage"]).split("radial-gradient")[0] ?? "";
    const stopPcts = [...beamLayer.matchAll(/(\d+(?:\.\d+)?)%/g)].map((m) => Number(m[1]));
    const windowPct = 100 / 3.4;
    assert(stopPcts.length >= 2 && stopPcts[0]! > windowPct && stopPcts.at(-1)! < 100 - windowPct);
    // Pending shares the active running surface and sheen with in_progress so
    // providers that execute directly from `pending` (such as Claude Code) show
    // identical loading treatment with zero visual jump on pending -> in_progress.
    assertEquals(pending["bgcolor"], doing["bgcolor"]);
    assertEquals(pending["boxShadow"], doing["boxShadow"]);
    assertEquals("&::after" in unknown, false);
    assertEquals("&::after" in done, false);

    for (const style of [doing, pending, unknown, done, failed, interrupted]) {
      assertEquals(style["border"], "1px solid transparent");
      assertEquals(String(style["boxShadow"]).includes("3px 0"), false);
      assertEquals(String(style["boxShadow"]).includes("0 0 0 1px"), false);
      assertEquals(style["transition"], `background-color ${UI_MOTION.fast}, border-color ${UI_MOTION.fast}, box-shadow ${UI_MOTION.fast}`);
      const reduced = style["@media (prefers-reduced-motion: reduce)"] as Record<string, unknown>;
      assertEquals(reduced.animation, "none");
      assertEquals(reduced.transition, "none");
    }

    // Completed cards stay clean neutral paper (no green fill), while running
    // and alert statuses remain clearly differentiated.
    assertEquals(done["bgcolor"], "var(--cb-surface-panel)");
    assertEquals(done["backgroundImage"], "none");
    assert(doing["bgcolor"] !== done["bgcolor"]);
    assertEquals(failed["bgcolor"], "var(--cb-status-error-bg)");
    assertEquals(failed["borderColor"], "var(--cb-status-error-border)");
    assertEquals(interrupted["bgcolor"], "var(--cb-status-warning-bg)");
    assertEquals(interrupted["borderColor"], "var(--cb-status-warning-border)");
    assertEquals(toolCardStatusSx("cancelled", theme), interrupted);
    assert(interrupted["bgcolor"] !== failed["bgcolor"]);
    assert(doing["boxShadow"] !== done["boxShadow"]);

    // Leading tool-kind icons stay in the theme primary accent across pending,
    // active, completed, failed, and interrupted states so the left spine stays
    // consistent while card tint and trailing status slot carry state.
    assertEquals(toolCardIconColor("completed", theme), theme.palette.primary.main);
    assertEquals(toolCardIconColor("in_progress", theme), theme.palette.primary.main);
    assertEquals(toolCardIconColor("pending", theme), theme.palette.primary.main);
    assertEquals(toolCardIconColor("failed", theme), theme.palette.primary.main);
    assertEquals(toolCardIconColor("interrupted", theme), theme.palette.primary.main);
  }
});

test("ToolStatusSlot and ToolStatusChip render a loading spinner for both in_progress and pending tools", () => {
  const theme = createTheme({ palette: { mode: "light" } });
  const renderSlot = (status: string, desktop: boolean) =>
    renderToStaticMarkup(
      createElement(ThemeProvider, { theme }, createElement(ToolStatusSlot, { status, desktop })),
    );
  for (const desktop of [true, false]) {
    const pendingHtml = renderSlot("pending", desktop);
    const doingHtml = renderSlot("in_progress", desktop);
    const doneHtml = renderSlot("completed", desktop);
    assert(pendingHtml.includes('data-tool-status-glyph="pending"'));
    assert(pendingHtml.includes("MuiCircularProgress-svg"));
    assert(doingHtml.includes('data-tool-status-glyph="in_progress"'));
    assert(doingHtml.includes("MuiCircularProgress-svg"));
    assert(doneHtml.includes('data-tool-status-glyph="completed"'));
    for (const [status, glyph, token] of [
      ["failed", "ErrorRounded", "error"],
      ["interrupted", "WarningRounded", "warning"],
      ["cancelled", "WarningRounded", "warning"],
    ] as const) {
      const html = renderSlot(status, desktop);
      assert(html.includes(`data-testid="${glyph}Icon"`));
      assert(html.includes(`var(--cb-status-${token}-fg)`));
    }
    assertEquals(doneHtml.includes("MuiCircularProgress-svg"), false);
  }
  const pendingChip = renderToStaticMarkup(
    createElement(ThemeProvider, { theme }, createElement(ToolStatusChip, { status: "pending" })),
  );
  assert(pendingChip.includes("Pending"));
  assert(pendingChip.includes("MuiCircularProgress-svg"));
  assert(items.includes("sx={running ? TOOL_CHEVRON_ACTIVE_SX : TOOL_CHEVRON_SX}"));
});

test("compact tool and task status changes use instant motion and respect reduced motion", async () => {
  assertEquals(TOOL_STATUS_SLOT_SX.transition, `color ${UI_MOTION.instant}`);
  assertEquals(TOOL_STATUS_SLOT_SX["@media (prefers-reduced-motion: reduce)"].transition, "none");
  for (const text of [items, await readFile(new URL("./TaskRow.tsx", import.meta.url), "utf8")]) {
    assert(!text.includes("color 280ms"));
    assert(text.includes('transition: `color ${UI_MOTION.instant}`'));
  }
});
