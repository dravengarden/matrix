import type { ColorSystemOptions } from "@mui/material/styles";
import { composite, contrastRatio, formatColor, mixOklch, parseColor } from "./color";
import type { ResolvedTheme, ThemeTokens } from "./types";

/** MUI's colour-consuming internals need real sRGB values, not var() strings.
 * The CSS-vars ThemeProvider publishes their aliases for sx and components. */
type MuiPaletteOptions = NonNullable<ColorSystemOptions["palette"]>;

function muiComponentPalette(t: ThemeTokens, dark: boolean): Partial<MuiPaletteOptions> {
  const progress = {
    primaryBg: t.accent.bg,
    secondaryBg: t.accent.bg,
    successBg: t.status.success.bg,
    warningBg: t.status.warning.bg,
    infoBg: t.status.info.bg,
    errorBg: t.status.error.bg,
  };
  return {
    Alert: {
      errorColor: t.status.error.fg,
      infoColor: t.status.info.fg,
      warningColor: t.status.warning.fg,
      successColor: t.status.success.fg,
      errorFilledBg: t.status.error.solid,
      infoFilledBg: t.status.info.solid,
      warningFilledBg: t.status.warning.solid,
      successFilledBg: t.status.success.solid,
      errorFilledColor: t.status.error.onSolid,
      infoFilledColor: t.status.info.onSolid,
      warningFilledColor: t.status.warning.onSolid,
      successFilledColor: t.status.success.onSolid,
      errorStandardBg: t.status.error.bg,
      infoStandardBg: t.status.info.bg,
      warningStandardBg: t.status.warning.bg,
      successStandardBg: t.status.success.bg,
      errorIconColor: t.status.error.fg,
      infoIconColor: t.status.info.fg,
      warningIconColor: t.status.warning.fg,
      successIconColor: t.status.success.fg,
    },
    AppBar: { defaultBg: t.surface.subtle },
    Avatar: { defaultBg: t.status.neutral.solid },
    Button: { inheritContainedBg: t.surface.elevated, inheritContainedHoverBg: t.surface.subtle },
    Chip: {
      defaultBorder: t.border.strong,
      defaultAvatarColor: t.text.secondary,
      defaultIconColor: t.text.secondary,
    },
    FilledInput: { bg: t.element.hover, hoverBg: t.element.active, disabledBg: t.element.disabled },
    LinearProgress: progress,
    Skeleton: { bg: t.border.default },
    Slider: {
      primaryTrack: progress.primaryBg,
      secondaryTrack: progress.secondaryBg,
      successTrack: progress.successBg,
      warningTrack: progress.warningBg,
      infoTrack: progress.infoBg,
      errorTrack: progress.errorBg,
    },
    SnackbarContent: { bg: t.surface.elevated, color: t.text.primary },
    SpeedDialAction: { fabHoverBg: t.element.hover },
    StepConnector: { border: t.border.default },
    StepContent: { border: t.border.default },
    Switch: {
      defaultColor: dark ? t.text.primary : t.surface.panel,
      defaultDisabledColor: t.text.disabled,
      primaryDisabledColor: t.accent.border,
      secondaryDisabledColor: t.accent.border,
      errorDisabledColor: t.status.error.border,
      warningDisabledColor: t.status.warning.border,
      infoDisabledColor: t.status.info.border,
      successDisabledColor: t.status.success.border,
    },
    TableCell: { border: t.border.default },
    Tooltip: { bg: t.surface.elevated },
  };
}

/** Concrete bridge for the library's built-in compatibility aliases. */
export function muiPalette(theme: ResolvedTheme): MuiPaletteOptions & {
  mode: ResolvedTheme["appearance"];
  primary: { main: string; light: string; dark: string; contrastText: string };
  secondary: { main: string; light: string; dark: string; contrastText: string };
  background: { default: string; paper: string };
  text: { primary: string; secondary: string; disabled: string };
  divider: string;
} {
  const t = theme.nested;
  const dark = theme.appearance === "dark";
  const primary = {
    main: t.accent.solid,
    light: dark ? t.accent.solidHover : t.accent.fg,
    dark: dark ? t.accent.fg : t.accent.solidHover,
    contrastText: t.accent.onSolid,
  };
  const status = (tone: typeof t.status.info) => ({
    main: tone.solid,
    light: dark ? tone.fg : tone.solid,
    dark: dark ? tone.solid : tone.fg,
    contrastText: tone.onSolid,
  });
  const lighter = dark ? t.text.primary : t.surface.panel;
  const darker = dark ? t.surface.canvas : t.text.primary;
  const grey = (weight: number) => mixOklch(lighter, darker, weight);
  return {
    ...muiComponentPalette(t, dark),
    mode: theme.appearance,
    primary,
    secondary: { ...primary },
    error: status(t.status.error),
    warning: status(t.status.warning),
    info: status(t.status.info),
    success: status(t.status.success),
    background: { default: t.surface.canvas, paper: t.surface.panel },
    text: { primary: t.text.primary, secondary: t.text.secondary, disabled: t.text.disabled },
    divider: t.border.default,
    action: {
      active: t.text.secondary,
      hover: t.element.hover,
      hoverOpacity: dark ? 0.055 : 0.04,
      selected: t.element.selected,
      selectedOpacity: dark ? 0.16 : 0.1,
      disabled: t.text.disabled,
      disabledBackground: t.element.disabled,
      disabledOpacity: 0.6,
      focus: t.accent.focusFill,
      focusOpacity: dark ? 0.065 : 0.04,
      activatedOpacity: dark ? 0.075 : 0.06,
    },
    common: {
      black: darker,
      white: lighter,
      background: t.surface.canvas,
      onBackground: t.text.primary,
    },
    // Legacy numeric grey aliases are a monotonic neutral ramp between
    // the active theme's semantic endpoints. No independent MUI seed.
    grey: {
      50: grey(0.02),
      100: grey(0.06),
      200: grey(0.12),
      300: grey(0.22),
      400: grey(0.34),
      500: grey(0.46),
      600: grey(0.58),
      700: grey(0.7),
      800: grey(0.82),
      900: grey(0.95),
      A100: grey(0.04),
      A200: grey(0.2),
      A400: grey(0.42),
      A700: grey(0.65),
    },
    contrastThreshold: 4.5,
    getContrastText: (background) => {
      // MUI requests a concrete colour when building a contained component.
      try {
        const painted = formatColor(composite(parseColor(background), parseColor(t.surface.panel)));
        return contrastRatio(t.text.primary, painted) >= contrastRatio(t.text.inverse, painted)
          ? t.text.primary
          : t.text.inverse;
      } catch {
        // Third-party/native CSS aliases cannot be parsed in JS. The
        // explicit semantic onSolid colours remain the ordinary path.
        return t.accent.onSolid;
      }
    },
  };
}

// MUI merges its theme object in the provider; carry the stable registry id,
// not a second palette or a CSSOM read, for concrete-colour renderers.
declare module "@mui/material/styles" {
  interface Theme {
    matrixThemeId?: string;
  }
  interface ThemeOptions {
    matrixThemeId?: string;
  }
}
