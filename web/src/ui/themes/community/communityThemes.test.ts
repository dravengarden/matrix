import { describe, expect, test } from "bun:test";
import { LILAC_GARDEN_DARK, LILAC_GARDEN_LIGHT } from "../lilacGarden";
import {
  MATRIX_CONSTRUCT_DARK,
  MATRIX_CONSTRUCT_LIGHT,
  MATRIX_DARK,
  MATRIX_LIGHT,
  MATRIX_RAIN_DARK,
  MATRIX_RAIN_LIGHT,
} from "../matrixTheme";
import { parseColor } from "../color";
import { resolveTheme } from "../resolve";
import { ANSI_KEYS, SYNTAX_KEYS, type ThemeDefinition } from "../types";
import { cssPropertyName, tokenVar } from "../variables";
import { COMMUNITY_THEMES } from "./index";

/**
 * Palette-level contrast checks for every shipped theme
 * (docs/design/color-system.md §4). Pairs that need the resolver (derived
 * surfaces, `accent.fg` lightening, diff and selection fills) are covered
 * by the resolver's own matrix; here each theme's raw palette must clear
 * the hard floors, and every pair under its target is pinned below with its
 * measured ratio so a palette edit cannot silently lower it.
 */
const THEMES: readonly ThemeDefinition[] = [
  MATRIX_DARK,
  MATRIX_LIGHT,
  MATRIX_RAIN_DARK,
  MATRIX_RAIN_LIGHT,
  MATRIX_CONSTRUCT_DARK,
  MATRIX_CONSTRUCT_LIGHT,
  LILAC_GARDEN_DARK,
  LILAC_GARDEN_LIGHT,
  ...COMMUNITY_THEMES,
];

/**
 * `"<theme id> <colour>/<surface>": ratio` for pairs at or above the hard
 * floor but under the target: faithful upstream colours (text 4.5–7:1,
 * syntax 3–4.5:1) and status/accent hues under 4.5:1 on panel (the
 * resolver lightens their `fg`). Adjusted colours sit just over the floor
 * and are listed too; see the `// adjusted from` comments in each theme.
 */
const KNOWN_LOW_CONTRAST: Readonly<Record<string, number>> = {
  "one-dark error/panel": 3.78,
  "one-dark syntax.keyword/canvas": 4.33,
  "one-dark syntax.property/canvas": 4.24,
  "one-dark syntax.escape/canvas": 4.24,
  "one-dark syntax.heading/canvas": 4.24,
  "one-dark syntax.invalid/canvas": 4.24,
  "one-light accent/panel": 3.36,
  "one-light info/panel": 3.36,
  "one-light success/panel": 3.04,
  "one-light warning/panel": 3.04,
  "one-light error/panel": 3.15,
  "one-light syntax.string/canvas": 3.03,
  "one-light syntax.number/canvas": 4.0,
  "one-light syntax.constant/canvas": 3.06,
  "one-light syntax.function/canvas": 3.8,
  "one-light syntax.type/canvas": 3.99,
  "one-light syntax.property/canvas": 3.62,
  "one-light syntax.operator/canvas": 3.99,
  "one-light syntax.tag/canvas": 3.84,
  "one-light syntax.attribute/canvas": 3.84,
  "one-light syntax.regexp/canvas": 4.0,
  "one-light syntax.escape/canvas": 3.88,
  "one-light syntax.heading/canvas": 3.62,
  "one-light syntax.emphasis/canvas": 3.84,
  "one-light syntax.link/canvas": 3.99,
  "one-light syntax.invalid/canvas": 3.59,
  "github-dark syntax.heading/canvas": 4.08,
  "github-dark-dimmed text/panel": 6.45,
  "github-dark-dimmed text/elevated": 6.45,
  "github-dark-dimmed accent/panel": 4.47,
  "github-dark-dimmed info/panel": 4.47,
  "github-dark-dimmed success/panel": 4.48,
  "github-dark-dimmed error/panel": 3.44,
  "github-dark-dimmed syntax.heading/canvas": 3.03,
  "github-dark-dimmed syntax.invalid/canvas": 4.06,
  "tokyo-night-night error/panel": 4.39,
  "tokyo-night-night syntax.invalid/canvas": 4.17,
  "tokyo-night-storm error/panel": 3.79,
  "tokyo-night-storm syntax.keyword/canvas": 4.38,
  "tokyo-night-storm syntax.invalid/canvas": 3.55,
  "tokyo-night-day text/canvas": 5.14,
  "tokyo-night-day text/panel": 4.53,
  "tokyo-night-day text/elevated": 4.53,
  "tokyo-night-day accent/panel": 3.04,
  "tokyo-night-day info/panel": 3.02,
  "tokyo-night-day success/panel": 3.56,
  "tokyo-night-day warning/panel": 3.3,
  "tokyo-night-day error/panel": 3.34,
  "tokyo-night-day syntax.string/canvas": 4.04,
  "tokyo-night-day syntax.number/canvas": 3.69,
  "tokyo-night-day syntax.constant/canvas": 3.69,
  "tokyo-night-day syntax.function/canvas": 3.11,
  "tokyo-night-day syntax.type/canvas": 3.57,
  "tokyo-night-day syntax.property/canvas": 4.4,
  "tokyo-night-day syntax.tag/canvas": 3.11,
  "tokyo-night-day syntax.attribute/canvas": 4.4,
  "tokyo-night-day syntax.escape/canvas": 3.33,
  "tokyo-night-day syntax.heading/canvas": 3.11,
  "tokyo-night-day syntax.link/canvas": 4.4,
  "tokyo-night-day syntax.invalid/canvas": 3.79,
  "catppuccin-latte text/panel": 6.57,
  "catppuccin-latte text/elevated": 5.17,
  "catppuccin-latte accent/panel": 4.45,
  "catppuccin-latte info/panel": 4.04,
  "catppuccin-latte success/panel": 3.04,
  "catppuccin-latte warning/panel": 3.04,
  "catppuccin-latte error/panel": 4.46,
  "catppuccin-latte syntax.string/canvas": 3.03,
  "catppuccin-latte syntax.number/canvas": 3.03,
  "catppuccin-latte syntax.constant/canvas": 3.03,
  "catppuccin-latte syntax.function/canvas": 4.34,
  "catppuccin-latte syntax.type/canvas": 3.02,
  "catppuccin-latte syntax.property/canvas": 4.34,
  "catppuccin-latte syntax.operator/canvas": 3.02,
  "catppuccin-latte syntax.tag/canvas": 4.34,
  "catppuccin-latte syntax.attribute/canvas": 3.02,
  "catppuccin-latte syntax.regexp/canvas": 3.02,
  "catppuccin-latte syntax.escape/canvas": 3.02,
  "catppuccin-latte syntax.emphasis/canvas": 3.48,
  "catppuccin-latte syntax.link/canvas": 4.34,
  "rose-pine-main success/panel": 3.16,
  "rose-pine-main syntax.keyword/canvas": 3.38,
  "rose-pine-main syntax.escape/canvas": 3.38,
  "rose-pine-moon success/panel": 3.94,
  "rose-pine-moon syntax.keyword/canvas": 4.29,
  "rose-pine-moon syntax.escape/canvas": 4.29,
  "rose-pine-dawn accent/panel": 3.65,
  "rose-pine-dawn info/panel": 3.3,
  "rose-pine-dawn warning/panel": 3.02,
  "rose-pine-dawn error/panel": 4.04,
  "rose-pine-dawn syntax.string/canvas": 3.02,
  "rose-pine-dawn syntax.number/canvas": 3.02,
  "rose-pine-dawn syntax.constant/canvas": 3.02,
  "rose-pine-dawn syntax.function/canvas": 3.03,
  "rose-pine-dawn syntax.type/canvas": 3.14,
  "rose-pine-dawn syntax.property/canvas": 3.14,
  "rose-pine-dawn syntax.operator/canvas": 4.02,
  "rose-pine-dawn syntax.tag/canvas": 3.14,
  "rose-pine-dawn syntax.attribute/canvas": 3.47,
  "rose-pine-dawn syntax.regexp/canvas": 3.47,
  "rose-pine-dawn syntax.heading/canvas": 3.14,
  "rose-pine-dawn syntax.link/canvas": 3.47,
  "rose-pine-dawn syntax.invalid/canvas": 3.84,
  "gruvbox-dark text/elevated": 6.43,
  "gruvbox-dark info/panel": 4.31,
  "gruvbox-dark error/panel": 3.37,
  "gruvbox-dark syntax.keyword/canvas": 4.29,
  "gruvbox-dark syntax.invalid/canvas": 4.29,
  "gruvbox-light accent/panel": 3.64,
  "gruvbox-light success/panel": 3.55,
  "gruvbox-light warning/panel": 3.03,
  "gruvbox-light syntax.string/canvas": 4.29,
  "gruvbox-light syntax.function/canvas": 4.29,
  "gruvbox-light syntax.type/canvas": 3.33,
  "gruvbox-light syntax.tag/canvas": 4.4,
  "gruvbox-light syntax.attribute/canvas": 4.4,
  "gruvbox-light syntax.heading/canvas": 4.29,
  "nord-dark text/elevated": 6.39,
  "nord-dark info/panel": 3.74,
  "nord-dark error/panel": 3.04,
  "nord-dark syntax.number/canvas": 4.41,
  "nord-dark syntax.invalid/canvas": 3.05,
  "dracula-alucard warning/panel": 4.09,
  "dracula-alucard error/panel": 4.14,
  "solarized-dark text/canvas": 5.61,
  "solarized-dark text/panel": 4.86,
  "solarized-dark text/elevated": 4.86,
  "solarized-dark accent/panel": 3.53,
  "solarized-dark info/panel": 3.53,
  "solarized-dark success/panel": 4.06,
  "solarized-dark warning/panel": 4.05,
  "solarized-dark error/panel": 3.04,
  "solarized-dark syntax.number/canvas": 3.3,
  "solarized-dark syntax.function/canvas": 4.08,
  "solarized-dark syntax.variable/canvas": 4.08,
  "solarized-dark syntax.tag/canvas": 4.08,
  "solarized-dark syntax.regexp/canvas": 3.25,
  "solarized-dark syntax.escape/canvas": 3.25,
  "solarized-dark syntax.heading/canvas": 3.26,
  "solarized-dark syntax.link/canvas": 3.43,
  "solarized-dark syntax.invalid/canvas": 3.25,
  "solarized-light text/canvas": 5.14,
  "solarized-light text/panel": 4.52,
  "solarized-light text/elevated": 4.52,
  "solarized-light accent/panel": 3.0,
  "solarized-light info/panel": 3.0,
  "solarized-light success/panel": 3.03,
  "solarized-light warning/panel": 3.02,
  "solarized-light error/panel": 3.77,
  "solarized-light syntax.keyword/canvas": 3.03,
  "solarized-light syntax.string/canvas": 3.04,
  "solarized-light syntax.number/canvas": 4.21,
  "solarized-light syntax.constant/canvas": 3.04,
  "solarized-light syntax.function/canvas": 3.41,
  "solarized-light syntax.type/canvas": 3.03,
  "solarized-light syntax.variable/canvas": 3.41,
  "solarized-light syntax.property/canvas": 4.13,
  "solarized-light syntax.operator/canvas": 3.03,
  "solarized-light syntax.tag/canvas": 3.41,
  "solarized-light syntax.attribute/canvas": 3.03,
  "solarized-light syntax.regexp/canvas": 4.29,
  "solarized-light syntax.escape/canvas": 4.29,
  "solarized-light syntax.heading/canvas": 4.27,
  "solarized-light syntax.link/canvas": 4.06,
  "solarized-light syntax.invalid/canvas": 4.29,
  "everforest-dark text/panel": 6.4,
  "everforest-dark text/elevated": 5.57,
  "everforest-dark error/panel": 3.95,
  "everforest-light text/canvas": 5.18,
  "everforest-light text/panel": 4.87,
  "everforest-light text/elevated": 4.66,
  "everforest-light accent/panel": 3.02,
  "everforest-light info/panel": 3.03,
  "everforest-light success/panel": 3.02,
  "everforest-light warning/panel": 3.03,
  "everforest-light error/panel": 3.05,
  "everforest-light syntax.keyword/canvas": 3.04,
  "everforest-light syntax.string/canvas": 3.04,
  "everforest-light syntax.number/canvas": 3.02,
  "everforest-light syntax.constant/canvas": 3.04,
  "everforest-light syntax.function/canvas": 3.04,
  "everforest-light syntax.type/canvas": 3.03,
  "everforest-light syntax.property/canvas": 3.13,
  "everforest-light syntax.operator/canvas": 3.04,
  "everforest-light syntax.tag/canvas": 3.04,
  "everforest-light syntax.attribute/canvas": 3.04,
  "everforest-light syntax.regexp/canvas": 3.04,
  "everforest-light syntax.escape/canvas": 3.04,
  "everforest-light syntax.heading/canvas": 3.04,
  "everforest-light syntax.link/canvas": 3.13,
  "everforest-light syntax.invalid/canvas": 3.04,
  "kanagawa-wave info/panel": 3.59,
  "kanagawa-wave error/panel": 3.17,
  "kanagawa-wave syntax.invalid/canvas": 3.66,
  "kanagawa-dragon text/elevated": 6.99,
  "kanagawa-dragon info/panel": 3.79,
  "kanagawa-dragon error/panel": 3.34,
  "kanagawa-dragon syntax.invalid/canvas": 4.04,
  "kanagawa-lotus text/canvas": 6.19,
  "kanagawa-lotus text/panel": 5.32,
  "kanagawa-lotus text/elevated": 4.66,
  "kanagawa-lotus accent/panel": 3.95,
  "kanagawa-lotus info/panel": 3.41,
  "kanagawa-lotus success/panel": 3.04,
  "kanagawa-lotus warning/panel": 3.04,
  "kanagawa-lotus error/panel": 3.19,
  "kanagawa-lotus syntax.string/canvas": 3.26,
  "kanagawa-lotus syntax.number/canvas": 3.73,
  "kanagawa-lotus syntax.constant/canvas": 3.04,
  "kanagawa-lotus syntax.type/canvas": 3.88,
  "kanagawa-lotus syntax.property/canvas": 4.15,
  "kanagawa-lotus syntax.operator/canvas": 4.03,
  "kanagawa-lotus syntax.tag/canvas": 3.02,
  "kanagawa-lotus syntax.attribute/canvas": 4.15,
  "kanagawa-lotus syntax.regexp/canvas": 4.03,
  "kanagawa-lotus syntax.escape/canvas": 4.03,
  "kanagawa-lotus syntax.link/canvas": 3.02,
  "kanagawa-lotus syntax.invalid/canvas": 3.72,
  "ayu-light text/canvas": 6.1,
  "ayu-light text/panel": 5.93,
  "ayu-light text/elevated": 5.99,
  "ayu-light accent/panel": 3.05,
  "ayu-light info/panel": 3.45,
  "ayu-light success/panel": 3.05,
  "ayu-light warning/panel": 3.05,
  "ayu-light error/panel": 3.54,
  "ayu-light syntax.keyword/canvas": 3.03,
  "ayu-light syntax.string/canvas": 3.03,
  "ayu-light syntax.number/canvas": 3.29,
  "ayu-light syntax.constant/canvas": 3.29,
  "ayu-light syntax.function/canvas": 3.03,
  "ayu-light syntax.type/canvas": 3.03,
  "ayu-light syntax.property/canvas": 3.05,
  "ayu-light syntax.operator/canvas": 3.03,
  "ayu-light syntax.tag/canvas": 3.03,
  "ayu-light syntax.attribute/canvas": 3.03,
  "ayu-light syntax.regexp/canvas": 3.05,
  "ayu-light syntax.escape/canvas": 3.05,
  "ayu-light syntax.heading/canvas": 3.03,
  "ayu-light syntax.emphasis/canvas": 3.05,
  "ayu-light syntax.link/canvas": 3.03,
  "ayu-light syntax.invalid/canvas": 3.64,
  "vitesse-light syntax.string/canvas": 4.09,
  "vitesse-light syntax.function/canvas": 4.24,
  "vitesse-light syntax.type/canvas": 3.91,
  "vitesse-light syntax.variable/canvas": 3.58,
  "vitesse-light syntax.property/canvas": 3.7,
  "vitesse-light syntax.attribute/canvas": 3.58,
  "vitesse-light syntax.escape/canvas": 3.02,
  "vitesse-light syntax.link/canvas": 4.09,
};

const HEX = /^#[0-9a-f]{6}$/;

function luminance(hex: string): number {
  const [r, g, b] = [1, 3, 5].map((i) => {
    const c = Number.parseInt(hex.slice(i, i + 2), 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  }) as [number, number, number];
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x) as [number, number];
  return (hi + 0.05) / (lo + 0.05);
}

function kebab(text: string): string {
  return text
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "");
}

interface Pair {
  readonly key: string;
  readonly ratio: number;
  /** Below this the theme fails outright. */
  readonly floor: number;
  /** Below this (and at or above `floor`) the pair must be allowlisted. */
  readonly target: number;
}

function measure(theme: ThemeDefinition): Pair[] {
  const p = theme.palette;
  const pairs: Pair[] = [];
  const add = (
    name: string,
    fg: string,
    surface: "canvas" | "panel" | "elevated",
    floor: number,
    target: number,
  ) =>
    pairs.push({
      key: `${theme.id} ${name}/${surface}`,
      ratio: contrast(fg, p[surface]),
      floor,
      target,
    });
  for (const surface of ["canvas", "panel", "elevated"] as const)
    add("text", p.text, surface, 4.5, 7);
  for (const surface of ["canvas", "panel"] as const) add("textMuted", p.textMuted, surface, 3, 3);
  for (const role of ["accent", "info", "success", "warning", "error"] as const) {
    add(role, p[role], "panel", 3, 4.5);
  }
  for (const key of SYNTAX_KEYS) {
    const meta = key === "comment" || key === "punctuation";
    add(`syntax.${key}`, p.syntax[key], "canvas", 3, meta ? 3 : 4.5);
  }
  return pairs;
}

const round = (n: number) => Math.round(n * 100) / 100;

describe("theme definitions", () => {
  test("ids are unique and follow family-variant", () => {
    const ids = THEMES.map((t) => t.id);
    expect(new Set(ids).size).toBe(ids.length);
    for (const theme of THEMES) {
      const family = kebab(theme.family);
      expect(theme.id).toMatch(/^[a-z0-9]+(-[a-z0-9]+)+$/);
      expect(theme.id.startsWith(`${family}-`)).toBe(true);
      expect(theme.id.length).toBeGreaterThan(family.length + 1);
    }
  });

  test("community themes record their lineage", () => {
    for (const theme of COMMUNITY_THEMES) {
      expect(theme.source?.url).toMatch(/^https:\/\//);
      expect(theme.source?.license).toMatch(/^(MIT|Apache-2\.0)$/);
    }
  });

  test("every Desktop modal has a theme-owned translucent scrim and physical blur token", () => {
    expect(cssPropertyName("surface.backdropBlur")).toBe("--matrix-surface-backdrop-blur");
    expect(tokenVar("surface.backdropBlur")).toContain("var(--matrix-surface-backdrop-blur");
    for (const theme of THEMES) {
      expect(theme.backdropBlur, theme.id).toBe("blur(4px)");
      const scrim = resolveTheme(theme).nested.surface.scrim;
      expect(scrim).toBe(theme.overrides?.["surface.scrim"]);
      const { r, g, b, a } = parseColor(scrim);
      expect(a).toBeGreaterThan(0.5);
      expect(a).toBeLessThan(1);
      if (theme.appearance === "light") {
        // Frosted cool light, not a grey or black wash.
        expect(Math.min(r, g, b)).toBeGreaterThan(0.7);
        expect(b).toBeGreaterThan(r);
      } else {
        expect(Math.max(r, g, b)).toBeLessThan(0.2);
      }
    }
  });

  test("every colour is a complete #rrggbb set", () => {
    for (const theme of THEMES) {
      const { syntax, ansi, ...base } = theme.palette;
      for (const [key, value] of Object.entries(base))
        expect(`${theme.id} ${key} ${value}`).toMatch(/ #[0-9a-f]{6}$/);
      for (const key of SYNTAX_KEYS) expect(syntax[key], `${theme.id} syntax.${key}`).toMatch(HEX);
      for (const key of ANSI_KEYS) expect(ansi[key], `${theme.id} ansi.${key}`).toMatch(HEX);
      expect(Object.keys(syntax).sort()).toEqual([...SYNTAX_KEYS].sort());
      expect(Object.keys(ansi).sort()).toEqual([...ANSI_KEYS].sort());
      expect(theme.palette.panel).not.toBe(theme.palette.canvas);
    }
  });
});

describe("thought palette", () => {
  test("every theme declares a thought hue that clears the decorative floor", () => {
    // `thought.solid` only tints washes and sweeps; text uses the resolved
    // `thought.fg`/`thought.shimmer`, which the resolver matrix holds at 4.5:1.
    for (const theme of THEMES) {
      expect(theme.palette.thought, theme.id).toMatch(HEX);
      expect(theme.palette.thought, theme.id).not.toBe(theme.palette.accent);
      const resolved = resolveTheme(theme).nested.thought;
      expect(contrast(resolved.fg, theme.palette.panel), theme.id).toBeGreaterThanOrEqual(4.5);
      expect(contrast(resolved.shimmer, theme.palette.panel), theme.id).toBeGreaterThanOrEqual(4.5);
    }
  });
});

describe("palette contrast", () => {
  const pairs = THEMES.flatMap(measure);

  test("every pair clears its hard floor", () => {
    const failing = pairs
      .filter((p) => p.ratio < p.floor)
      .map((p) => `${p.key} ${round(p.ratio)} < ${p.floor}`);
    expect(failing).toEqual([]);
  });

  test("pairs under target match the known-low allowlist exactly", () => {
    const low = Object.fromEntries(
      pairs
        .filter((p) => p.ratio >= p.floor && p.ratio < p.target)
        .map((p) => [p.key, round(p.ratio)]),
    );
    expect(low).toEqual(KNOWN_LOW_CONTRAST);
  });
});
