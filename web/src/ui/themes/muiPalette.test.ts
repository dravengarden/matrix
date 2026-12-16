import { test, expect } from "bun:test";
import { createMatrixTheme } from "../../theme";
import { THEMES, resolvedTheme } from "./registry";
import { providerMarkNeedsPlate } from "../../providerSurface/ProviderMarks";

test("MUI concrete colours and CSS aliases consume the same complete theme", () => {
  for (const def of THEMES) {
    const resolved = resolvedTheme(def);
    const t = resolved.nested;
    const theme = createMatrixTheme(resolved);
    expect(theme.matrixThemeId).toBe(def.id);
    expect(theme.palette.mode).toBe(def.appearance);
    expect(theme.palette.background.default).toBe(t.surface.canvas);
    expect(theme.palette.text.primary).toBe(t.text.primary);
    expect(theme.palette.primary.main).toBe(t.accent.solid);
    expect(theme.palette.primary.contrastText).toBe(t.accent.onSolid);
    expect(theme.palette.primary.light).toBe(def.appearance === "dark" ? t.accent.solidHover : t.accent.fg);
    expect(theme.palette.secondary.main).toBe(t.accent.solid);
    expect(theme.palette.secondary.light).toBe(theme.palette.primary.light);
    expect(theme.palette.info.main).toBe(t.status.info.solid);
    expect(theme.palette.info.light).toBe(def.appearance === "dark" ? t.status.info.fg : t.status.info.solid);
    expect(theme.palette.info.dark).toBe(def.appearance === "dark" ? t.status.info.solid : t.status.info.fg);
    expect(theme.palette.success.main).toBe(t.status.success.solid);
    expect(theme.palette.divider).toBe(t.border.default);
    expect(theme.palette.action.selected).toBe(t.element.selected);
    expect(theme.vars?.palette.background.default).toContain("var(--");
  }
});

test("a fixed provider mark gets a plate instead of changing its pigment", () => {
  expect(providerMarkNeedsPlate("#19191b", "#101014")).toBe(true);
  expect(providerMarkNeedsPlate("#19191b", "#ffffff")).toBe(false);
});
