import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { createTheme } from "@mui/material/styles";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import {
  bottomEdgeLoadingSx,
  compactingCardSurfaceSx,
  thoughtCardSurfaceSx,
  thoughtLensGlobals,
} from "./thoughtSurface.ts";

const source = await readFile(new URL("./thoughtSurface.ts", import.meta.url), "utf8");
const themeSource = await readFile(new URL("./theme.ts", import.meta.url), "utf8");

test("thought surface hoists its sweep keyframe once into MuiCssBaseline and stays paint-only", () => {
  assert("@keyframes matrix-thought-sweep" in thoughtLensGlobals);
  assert(themeSource.includes("...thoughtLensGlobals"));

  const codeOnly = source.replace(/\/\/[^\n]*/g, "").replace(/\/\*[\s\S]*?\*\//g, "");
  assertEquals(codeOnly.includes("keyframes`"), false);
  for (const property of ["opacity", "transform", "filter", "will-change", "maskImage", "WebkitMask"]) {
    assertEquals(codeOnly.includes(property), false);
  }
  assertEquals(codeOnly.includes('"antigravity"'), false);
});

test("thought cards stay borderless with the theme-owned thought tint and bottom-edge luminous loading", () => {
  for (const mode of ["light", "dark"] as const) {
    const theme = createTheme({ palette: { mode } });
    for (const levitate of [false, true]) {
      const active = thoughtCardSurfaceSx(true, theme, levitate);
      const settled = thoughtCardSurfaceSx(false, theme, levitate);

      assertEquals(active["border"], "none");
      assertEquals(settled["border"], "none");
      assertEquals(active["bgcolor"], "var(--cb-thought-streamingBg)");
      assertEquals(settled["bgcolor"], "var(--cb-thought-settledBg)");
      for (const surface of [active, settled])
        assertEquals(JSON.stringify(surface).includes("status-info"), false);
      assert(String(active["boxShadow"]).includes("var(--cb-thought-solid)"));
      assertEquals("&::before" in active, false);
      assertEquals("&::before" in settled, false);
      assertEquals("&::after" in settled, false);
      assert("&::after" in active);

      const edge = active["&::after"] as Record<string, unknown>;
      assert(String(edge["backgroundImage"]).includes("var(--cb-thought-solid)"));
      if (mode === "dark") assert(String(edge["backgroundImage"]).includes("var(--cb-thought-shimmer)"));
      assertEquals(edge["bottom"], 0);
      assertEquals("top" in edge, false);
      assertEquals(edge["backgroundSize"], "340% 2px, 340% 100%");
      assertEquals(edge["backgroundRepeat"], "no-repeat, no-repeat");
      assert(String(edge["animation"]).includes("matrix-thought-sweep"));
      assert(String(edge["animation"]).includes("linear"));
      assert(active["boxShadow"] !== settled["boxShadow"]);
      assert(String(settled["transition"]).includes("box-shadow"));
    }
  }
});

test("bottomEdgeLoadingSx paints a bottom-anchored glow with reduced-motion fallback", () => {
  for (const dark of [false, true]) {
    const edge = bottomEdgeLoadingSx("#7c3aed", "#a78bfa", dark);
    assertEquals(edge["bottom"], 0);
    assertEquals(edge["left"], 0);
    assertEquals(edge["right"], 0);
    assertEquals(edge["height"], 16);
    assert(String(edge["backgroundImage"]).includes("linear-gradient(90deg, transparent"));
    assert(String(edge["backgroundImage"]).includes("radial-gradient("));
    const reduced = edge["@media (prefers-reduced-motion: reduce)"] as Record<string, unknown>;
    assertEquals(reduced["animation"], "none");
    assertEquals(reduced["backgroundImage"], "none");
  }
  const compact = bottomEdgeLoadingSx("#7c3aed", "#a78bfa", false, { height: 11, onSolidAccent: true });
  assertEquals(compact["height"], 11);
  assert(String(compact["backgroundImage"]).includes("color-mix(in oklch, var(--cb-accent-onSolid) 98%, transparent)"));
});

test("compactingCardSurfaceSx stays borderless and attaches bottom loading only while active", () => {
  for (const mode of ["light", "dark"] as const) {
    const theme = createTheme({ palette: { mode } });
    const active = compactingCardSurfaceSx(true, "#7c3aed", theme, false);
    const settled = compactingCardSurfaceSx(false, "#7c3aed", theme, false);
    assertEquals(active["border"], "none");
    assertEquals(settled["border"], "none");
    assertEquals(active["borderRadius"], "12px");
    assert("&::after" in active);
    assertEquals("&::after" in settled, false);
    assertEquals((active["&::after"] as Record<string, unknown>)["bottom"], 0);
  }
});
