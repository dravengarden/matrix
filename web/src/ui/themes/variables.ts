import { nestedTokens } from "./resolve";
import { TOKEN_KEYS, type FlatTokens, type SurfaceEffectKey, type TokenKey } from "./types";

export function cssPropertyName(key: TokenKey | SurfaceEffectKey): string {
  return key === "surface.backdropBlur"
    ? "--matrix-surface-backdrop-blur"
    : `--cb-${key.replaceAll(".", "-")}`;
}

export function tokenVar(key: TokenKey | SurfaceEffectKey): string {
  return key === "surface.backdropBlur"
    ? `var(${cssPropertyName(key)}, blur(4px))`
    : `var(${cssPropertyName(key)})`;
}

export const CSS_TOKEN_VALUES = Object.fromEntries(
  TOKEN_KEYS.map((key) => [key, tokenVar(key)]),
) as FlatTokens;
export const CSS_TOKENS = nestedTokens(CSS_TOKEN_VALUES);

/** CSS, not JavaScript colour math: preserves live token references, including
 * inside SVG, gradients, CM6 themes and MUI sx callbacks. The share is [0, 1]. */
export function cssTint(color: string, share: number): string {
  // Safari gradients must end in zero alpha OF THE SOURCE colour, not
  // the transparent keyword (which historically faded through black).
  if (share <= 0) return `rgb(from ${color} r g b / 0)`;
  return share >= 1 ? color : `color-mix(in oklch, ${color} ${String(share * 100)}%, transparent)`;
}

export function shadeVar(mode: "dark" | "light"): string {
  return tokenVar(mode === "dark" ? "surface.canvas" : "text.primary");
}

export function rimVar(mode: "dark" | "light"): string {
  return tokenVar(mode === "dark" ? "text.primary" : "surface.panel");
}

/** Tone aliases for code which selects a MUI colour dynamically. */
export function paletteToneVar(
  tone: "primary" | "secondary" | "error" | "warning" | "info" | "success",
): string {
  return tokenVar(
    tone === "primary" || tone === "secondary" ? "accent.solid" : `status.${tone}.solid`,
  );
}
