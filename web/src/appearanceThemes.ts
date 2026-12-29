/** Temporary compatibility facade for the existing story Foundation and
 * Draft specimens. Production no longer builds a palette from an app icon. */
import { contrastRatio } from "./ui/themes/color";
import { muiPalette } from "./ui/themes/muiPalette";
import { resolvedTheme, themeForAppearance } from "./ui/themes/registry";

export const colorContrast = contrastRatio;
export function appearancePalette(id: string, dark: boolean) {
  return muiPalette(resolvedTheme(themeForAppearance(dark ? "dark" : "light", id)));
}
