// Fixed-mode theme for scenes, fixtures and embedded previews. Both this and
// the production root use the same resolver and palette builder.
import { type ReactNode, useLayoutEffect, useMemo } from "react";
import { CssBaseline, ThemeProvider } from "@mui/material";
import { createMatrixTheme } from "./theme";
import { applyThemeToDocument } from "./ui/themes/runtime";
import { resolvedTheme, themeById, themeForAppearance } from "./ui/themes/registry";

export interface MatrixThemeProviderProps {
  mode: "light" | "dark";
  /** Theme id; old Curlseal and legacy default ids fall back to Matrix. */
  appearance?: string | undefined;
  baseFontSize?: number | undefined;
  children: ReactNode;
}

/** @ux-role provider
 * @ux-usage Wrap scenes and fixtures in it with the review theme.
 * @ux-status stable
 */
export function MatrixThemeProvider({
  mode,
  appearance,
  baseFontSize,
  children,
}: MatrixThemeProviderProps): React.JSX.Element {
  const definition = (appearance ? themeById(appearance) : undefined) ?? themeForAppearance(mode);
  const resolved = resolvedTheme(definition);
  const theme = useMemo(() => createMatrixTheme(resolved, baseFontSize), [resolved, baseFontSize]);
  useLayoutEffect(() => applyThemeToDocument(resolved), [resolved]);
  return (
    <ThemeProvider theme={theme} storageManager={null}>
      <CssBaseline enableColorScheme />
      {children}
    </ThemeProvider>
  );
}

/** @deprecated Use MatrixThemeProvider. Retained for Storybook preview compatibility. */
export const CowboyThemeProvider = MatrixThemeProvider;
export type CowboyThemeProviderProps = MatrixThemeProviderProps;
