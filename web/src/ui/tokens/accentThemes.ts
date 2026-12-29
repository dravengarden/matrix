/** Temporary story picker adapter, backed entirely by the complete theme
 * registry. Remove these old names when the Drafts/Foundation picker migrates. */
import { DEFAULT_DARK_THEME_ID, THEMES } from "../themes/registry";

export interface CuratedAccentTheme {
  readonly id: string;
  readonly name: string;
  readonly seedHex: string;
  readonly reference: string;
  readonly family: string;
  readonly isDefault?: boolean;
}

export const DEFAULT_ACCENT_THEME_ID = DEFAULT_DARK_THEME_ID;
export const CURATED_ACCENT_THEMES: readonly CuratedAccentTheme[] = THEMES.map((def) => ({
  id: def.id,
  name: def.name,
  seedHex: def.palette.accent,
  reference: def.source?.name ?? def.family,
  family: def.family,
  isDefault: def.family === "Matrix",
}));
