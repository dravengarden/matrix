import { presentUiResponse } from "@cowboy/app-shell";
import { uiSize, UI_FONT_FAMILY, UI_ICON, UI_RADIUS, UI_TYPE } from "./ui/tokens/designTokens";
import { uiFocusItemSx } from "./ui/primitives/focusStyles";
import { desktopSize } from "./surface/desktopSize";
import { scaledControls } from "./controlScale";
import { loadingProgress, loadingProgressKeyframes } from "./loadingProgress";
import { thoughtLensGlobals } from "./thoughtSurface";
// Matrix owns the resolved complete theme. MUI receives concrete aliases
// for its internals and CSS vars for component styling.
import { useLayoutEffect, useMemo } from "react";
import { createTheme, type Theme, type ThemeOptions } from "@mui/material";
import { muiPalette } from "./ui/themes/muiPalette";
import {
  applyThemeToDocument,
  cycleThemeMode,
  setThemeMode,
  useActiveTheme,
  useThemePreview,
  useThemeSettings,
  type ThemeMode,
} from "./ui/themes/runtime";
import { cssPropertyName, cssTint, tokenVar } from "./ui/themes/variables";
import { themeForAppearance } from "./ui/themes/registry";
import type { ResolvedTheme } from "./ui/themes/types";

import {
  COARSE_POINTER_ROOT_CLASS,
  prefersCoarsePointer,
  syncCoarsePointerRootClass,
} from "./platform";
import { browserTooltipListenerPolicy } from "./tooltipPolicy";
import {
  tooltipLayerZIndex,
  tooltipSurface,
  tooltipViewportModifiers,
} from "./ui/tooltip/tooltipSurface";
import { QuotaMetricTooltip } from "./ui/tooltip/QuotaMetricTooltip";
import { rememberBootTheme } from "./bootSnapshot";

// cowboy's selection surface (Settings dialog, theme toggle) speaks the same
// system/light/dark vocabulary as the shared hook.
export type Mode = ThemeMode;

// Opaque by design: translucent focus colors look different over Composer
// paper and Draft `action.selected` even when their alpha is identical.
export function desktopFocusBoundary(_theme: Theme): string {
  return tokenVar("border.focus");
}

// A quiet fill for every desktop workspace target.
export function desktopFocusFill(_theme: Theme): string {
  return tokenVar("accent.focusFill");
}

// Keep the iOS standalone status bar in lockstep with the navbar surface. The
// AppBar is pinned to the selected style's `background.default`, so the
// theme-color meta uses the SAME value: status bar →
// navbar read as one surface (status-bar-style="default" lets iOS tint the bar
// + auto-contrast its glyphs). Must stay in sync with the palette's
// background.default below.
//
// REPLACE the <meta> node rather than mutate its `content`: an iOS standalone
// PWA latches the status-bar colour from the theme-color meta and routinely
// IGNORES a later `setAttribute` on the same node, so a live dark→light switch
// left the status bar stuck on the load-time (dark) colour. Removing the node
// and appending a fresh one forces iOS to re-read it. Harmless elsewhere —
// every other browser honours either path.
function applyThemeColor(color: string): void {
  const doc = globalThis.document;
  if (!doc) return;
  for (const m of doc.querySelectorAll('meta[name="theme-color"]')) m.remove();
  const meta = doc.createElement("meta");
  meta.setAttribute("name", "theme-color");
  meta.setAttribute("content", color);
  doc.head.appendChild(meta);
  // iOS paints the unlaid-out strip under a rising keyboard from the
  // document background. Keep it on the app surface so that frame is
  // not a black/white flash.
  doc.documentElement.style.backgroundColor = color;
  if (doc.body) doc.body.style.backgroundColor = color;
}

// Native desktop UIs size their system font per-OS: macOS renders SF at ~13px,
// Windows/Linux UIs sit a touch larger. The web default of 16px is a *document
// reading* size and looks oversized for an app chrome on macOS (the reference
// being native apps like Zed) — so pick the platform's native UI size and the
// panel reads like a native app, not a web page. Touch (iOS/iPad) stays at 16:
// it's the right reading size for a phone, and < 16px on inputs triggers iOS's
// focus auto-zoom. Computed once at module load — platform doesn't change mid-
// session — and the `system-ui` font stack already matches each OS's UI face.
function osBaseFontSize(): number {
  const nav = globalThis.navigator as
    | (Navigator & { userAgentData?: { platform?: string } })
    | undefined;
  if (globalThis.matchMedia?.("(pointer: coarse)").matches) return 16;
  const ua = nav?.userAgent ?? "";
  const platform = nav?.userAgentData?.platform ?? nav?.platform ?? "";
  if (/mac/i.test(platform) || /Macintosh/i.test(ua)) return 13;
  if (/win/i.test(platform) || /Windows/i.test(ua)) return 14;
  return 14; // Linux / other — GTK/Qt UIs sit around 14–15px
}

const OS_BASE_FONT_SIZE = osBaseFontSize();

/** MUI `shape.borderRadius`; design/foundation mirrors it as `semantic.radius.md`. */
export const THEME_SHAPE_RADIUS_PX = 10;
syncCoarsePointerRootClass();

export interface ThemeControls {
  theme: Theme;
  mode: Mode;
  setMode: (m: Mode) => void;
  /** Cycle system → light → dark → system. Kept for the legacy single-button
   *  call site; new code should use `setMode` directly. */
  cycle: () => void;
}

export function useThemeMode(): ThemeControls {
  const { mode } = useThemeSettings();
  const preview = useThemePreview();
  const resolved = useActiveTheme();
  const palette = resolved.nested;
  useLayoutEffect(() => {
    syncCoarsePointerRootClass();
    applyThemeToDocument(resolved);
    applyThemeColor(palette.surface.canvas);
    globalThis.document?.documentElement.toggleAttribute("data-cb-theme-preview", preview !== null);
    // Preview is deliberately transient. Do not cache its colours for boot.
    if (preview === null)
      rememberBootTheme({
        bg: palette.surface.canvas,
        ink: palette.text.secondary,
        paper: palette.element.hover,
        line: palette.border.strong,
      });
    // iOS standalone and bfcache restore retain their status-bar reassertion.
    const reassert = (): void => applyThemeColor(palette.surface.canvas);
    const onVisible = (): void => {
      if (globalThis.document?.visibilityState === "visible") reassert();
    };
    globalThis.addEventListener("visibilitychange", onVisible);
    globalThis.addEventListener("pageshow", reassert);
    return () => {
      globalThis.removeEventListener("visibilitychange", onVisible);
      globalThis.removeEventListener("pageshow", reassert);
    };
  }, [resolved, palette, preview]);

  const theme = useMemo(() => createMatrixTheme(resolved), [resolved]);
  return { theme, mode, setMode: setThemeMode, cycle: cycleThemeMode };
}

// Static styling stays shared across theme rebuilds; pointer-dependent defaults
// are refreshed by createMatrixTheme.
const matrixComponents: NonNullable<ThemeOptions["components"]> = {
  MuiCircularProgress: loadingProgress,
  MuiSkeleton: {
    styleOverrides: {
      root: ({ ownerState }) => ({
        backgroundColor: tokenVar("element.hover"),
        ...(ownerState.variant !== "circular" ? { borderRadius: `${UI_RADIUS.inset}px` } : {}),
        "&::after": { animationPlayState: "inherit" },
        "@media (prefers-reduced-motion: reduce)": {
          animation: "none",
          "&::after": { animation: "none" },
        },
      }),
    },
  },
  // iOS Safari and the WKWebView shell both paint the UA tap wash on
  // the element under the finger. Opening Session settings mounts the
  // sheet dismiss under that same point, so the wash lands on the
  // bottom chrome / close island and stays there. Kill it at the
  // document root before any control can inherit the default grey.
  MuiCssBaseline: {
    styleOverrides: {
      ...loadingProgressKeyframes,
      ...thoughtLensGlobals,
      html: { WebkitTapHighlightColor: "transparent" },
      "::selection": { backgroundColor: tokenVar("selection.bg"), color: tokenVar("selection.fg") },
      "*": { scrollbarColor: `${tokenVar("scrollbar.thumb")} ${tokenVar("scrollbar.track")}` },
      body: { WebkitTapHighlightColor: "transparent" },
      "#root": { WebkitTapHighlightColor: "transparent" },
      // A native <button> takes the browser's fixed 13.33px Arial, which
      // ignores the global font size and the type scale. Every button
      // inherits its context's font instead, so unsized button text is
      // never a browser size. This must be a zero-specificity element
      // default: nested under ButtonBase's class (`.css-x:where(button)`)
      // it kept class specificity and, emitted after the base rule, beat
      // every Button, IconButton and `sx` font size.
      ":where(button)": { font: "inherit" },
    },
  },
  // Session-sheet dismiss is a ButtonBase, not an IconButton. Clear a
  // leftover hover/focus latch on unfilled controls, but retain the
  // semantic fill of contained actions and selected views (aria-selected
  // or MUI's .Mui-selected, e.g. the current Session row). iOS keeps
  // :hover after a tap, and this selector outranks MUI's own
  // .Mui-selected:hover, so without the exclusion the current row lost
  // its highlight; transparent + contrastText paints contained buttons
  // as blank bars.
  // Desktop menus move by keyboard (FOCUS.md "Menus"). MUI paints its
  // own focus-visible class only for keys it observed; a row focused by
  // a captured Vim key or a scoped picker command must still show the
  // cursor. Fine pointers only: touch keeps no latched fill.
  MuiMenuItem: {
    styleOverrides: {
      root: ({ theme }) => ({
        "@media (hover: hover) and (pointer: fine)": {
          "&:focus-visible": {
            backgroundColor: theme.palette.action.focus,
          },
        },
      }),
    },
  },
  MuiButtonBase: {
    styleOverrides: {
      root: {
        WebkitTapHighlightColor: "transparent",
        // Only the Desktop option dispatcher emits these cursor markers.
        // Paint inward so even flush menu rows keep all four focus edges.
        "&&[data-desktop-popup-cursor], &&[data-desktop-search-cursor]": {
          ...uiFocusItemSx(true),
          backgroundColor: tokenVar("accent.focusFill"),
        },
        [`html.${COARSE_POINTER_ROOT_CLASS} &`]: {
          "&:not(.MuiButton-contained):not([aria-selected='true']):not([aria-pressed='true']):not(.Mui-selected):hover, &:not(.MuiButton-contained):not([aria-selected='true']):not([aria-pressed='true']):not(.Mui-selected).Mui-focusVisible":
            {
              backgroundColor: "transparent",
            },
        },
        "@media (hover: none), (pointer: coarse), (any-pointer: coarse)": {
          "&:not(.MuiButton-contained):not([aria-selected='true']):not([aria-pressed='true']):not(.Mui-selected):hover, &:not(.MuiButton-contained):not([aria-selected='true']):not([aria-pressed='true']):not(.Mui-selected).Mui-focusVisible":
            {
              backgroundColor: "transparent",
            },
        },
      },
    },
  },
  // Touch ergonomics (ui.md §7): on a coarse pointer no interactive
  // control drops below the ~40px tap-target floor, even when size="small"
  // is asked for desktop density — "mobile never small". Desktop keeps it.
  // Unify every icon button to the large session-list TAP TARGET (44px),
  // while the Mobile GLYPH stays 1.5rem (MUI "medium") so it scales WITH the
  // reading font like the rest of the UI — a big box, a font-tracking
  // glyph. `1.5rem` also normalises the icons that asked for `small`
  // (1.25rem) up to one size, and the text "/" skills glyph (1.375rem) is
  // tuned to match it. An instance can override size + its own
  // `& .MuiSvgIcon-root` rule via sx (e.g. the compact copy button).
  MuiIconButton: {
    styleOverrides: {
      root: {
        width: `max(32px, ${desktopSize(44)})`,
        height: `max(32px, ${desktopSize(44)})`,
        "& .MuiSvgIcon-root": { fontSize: "1.5rem" },
        // WebKit synthesizes hover/focus after a finger tap. A later
        // unscoped MUI v6 color variant sets --IconButton-hoverBg and
        // wins a same-specificity media-query reset; iOS can also flip
        // the primary pointer to `fine`/`hover` after the first tap so
        // `(pointer: coarse)` stops matching. Pin the kill to the
        // document class (snapshotted at load) and beat color=primary
        // with an extra class.
        [`html.${COARSE_POINTER_ROOT_CLASS} &`]: {
          "--IconButton-hoverBg": "transparent",
          "&.MuiIconButton-root.MuiIconButton-colorPrimary, &.MuiIconButton-root.MuiIconButton-colorSecondary, &.MuiIconButton-root.MuiIconButton-colorError, &.MuiIconButton-root.MuiIconButton-colorInfo, &.MuiIconButton-root.MuiIconButton-colorSuccess, &.MuiIconButton-root.MuiIconButton-colorWarning":
            {
              "--IconButton-hoverBg": "transparent",
            },
          "&:hover, &.Mui-focusVisible": {
            backgroundColor: "transparent",
          },
          "&:not(.Mui-selected):active": {
            backgroundColor: "action.selected",
          },
        },
        "@media (hover: none), (pointer: coarse), (any-pointer: coarse)": {
          "--IconButton-hoverBg": "transparent",
          "&:not(.Mui-selected):hover, &:not(.Mui-selected).Mui-focusVisible": {
            backgroundColor: "transparent",
          },
          "&:not(.Mui-selected):active": {
            backgroundColor: "action.selected",
          },
        },
      },
    },
  },
  // MUI's Button start/end-icon rules use fixed 18px/20px glyphs by
  // default. That breaks Matrix's global font-size contract: labels grow
  // while their action glyphs stay behind. Own the child size with rem so
  // every ordinary Button icon follows the root scale. The physical tap
  // target remains independently bounded below on touch surfaces.
  MuiButton: {
    styleOverrides: {
      root: {
        "& .MuiButton-startIcon.MuiButton-icon > :nth-of-type(1), & .MuiButton-endIcon.MuiButton-icon > :nth-of-type(1)":
          {
            fontSize: "1.25rem",
          },
      },
      sizeSmall: {
        "& .MuiButton-startIcon.MuiButton-icon > :nth-of-type(1), & .MuiButton-endIcon.MuiButton-icon > :nth-of-type(1)":
          {
            fontSize: "1.125rem",
          },
        "@media (pointer: coarse)": { minHeight: 40 },
      },
    },
  },
  // Alert and Chip glyphs are fixed px in MUI too (Alert 22px, Chip
  // 32/24px with 22/16px delete icons), so a warning or a linked-session
  // chip stayed one size while its text followed the global font size.
  // Same geometry at 100%, rem-scaled with the root.
  MuiAlert: {
    styleOverrides: {
      icon: { fontSize: "1.375rem" },
    },
  },
  MuiChip: {
    styleOverrides: {
      root: {
        height: "2rem",
        borderRadius: "1rem",
        "& .MuiChip-icon": { fontSize: "1.5rem" },
        "& .MuiChip-deleteIcon": { fontSize: "1.375rem" },
      },
      sizeSmall: {
        height: "1.5rem",
        "& .MuiChip-icon": { fontSize: "1.125rem" },
        "& .MuiChip-deleteIcon": { fontSize: "1rem" },
      },
    },
  },
  MuiToggleButton: {
    styleOverrides: {
      sizeSmall: {
        "@media (pointer: coarse)": { minHeight: 40, minWidth: 40 },
      },
    },
  },
  // Tooltips are a DESKTOP-HOVER affordance only. On a touch screen MUI
  // fires them on tap-focus AND long-press, and they LINGER — tapping any
  // icon button focuses it and pops a bubble that's hard to dismiss (the
  // reported stuck "Rename session" tooltip). Disable the focus + touch
  // triggers globally. iOS also synthesizes mouse hover after a tap, so
  // disable the hover listener unless the primary pointer can genuinely
  // hover. Every control carries an `aria-label`, so no information is
  // lost on touch / for assistive tech. Desktop mouse hover stays intact.
  MuiTooltip: {
    styleOverrides: {
      tooltip: tooltipSurface("compact"),
      popper: ({ theme }) => ({ zIndex: tooltipLayerZIndex(theme.zIndex.snackbar) }),
      arrow: { color: tokenVar("surface.elevated") },
    },
  },
  // Elevation uses actual semantic surfaces, rather than MUI's independent
  // mode-specific white overlays.
  MuiPaper: {
    styleOverrides: {
      root: ({ ownerState }) =>
        ownerState.variant !== "outlined" && (ownerState.elevation ?? 0) > 0
          ? {
              backgroundImage: "none",
              backgroundColor: tokenVar("surface.elevated"),
            }
          : {},
    },
  },
  // (No selected-MenuItem override — the solid primary fill read as heavy;
  // a selected item is marked by its ✓ checkmark + MUI's default subtle
  // `action.selected` tint, which is enough.)
};

/** Only a Desktop modal separates visual planes. A Popover (including
 * Menu/Select) may have an invisible click-away host, never a painted scrim.
 * Mobile keeps the original canvas-tinted, unblurred MUI backdrop. */
function backdropComponents(
  resolved: ResolvedTheme,
  coarse: boolean,
): NonNullable<ThemeOptions["components"]> {
  const blur = tokenVar("surface.backdropBlur");
  const modal = {
    backgroundColor: tokenVar("surface.scrim"),
    backdropFilter: blur,
    WebkitBackdropFilter: blur,
  };
  const invisible = {
    backgroundColor: "transparent",
    backdropFilter: "none",
    WebkitBackdropFilter: "none",
  };
  return {
    MuiCssBaseline: {
      styleOverrides: {
        ...(matrixComponents.MuiCssBaseline?.styleOverrides as Record<string, unknown>),
        // A physical effect is defined alongside the theme's scrim, but is
        // not a colour to be passed through the palette/contrast resolver.
        ":root": {
          [cssPropertyName("surface.backdropBlur")]: themeForAppearance(
            resolved.appearance,
            resolved.id,
          ).backdropBlur,
        },
        ...(!coarse && {
          // Workbench's inline ModalLayer and Settings' nested help sheet
          // are not MUI Dialogs; their placement host is the scrim.
          "[data-ui-modal-layer], [data-desktop-settings-workbench] [data-desktop-focus-layer]:not([role])":
            modal,
        }),
      },
    },
    MuiBackdrop: {
      styleOverrides: {
        root: ({ ownerState }) =>
          ownerState.invisible
            ? invisible
            : coarse
              ? {
                  backgroundColor: cssTint(
                    tokenVar("surface.canvas"),
                    resolved.appearance === "dark" ? 0.66 : 0.36,
                  ),
                }
              : modal,
      },
    },
    MuiDialog: {
      defaultProps: { TransitionProps: { onEnter: () => presentUiResponse("overlay") } },
      ...(!coarse && {
        // Dialog-specific slot sx can override the generic Backdrop. Keep
        // the painted modal host on the same material as ModalLayer.
        styleOverrides: { root: { "& > .MuiBackdrop-root:not(.MuiBackdrop-invisible)": modal } },
      }),
    },
    MuiDrawer: { defaultProps: { SlideProps: { onEnter: () => presentUiResponse("overlay") } } },
    MuiPopover: {
      defaultProps: { ...(coarse ? {} : { disableScrollLock: true }), TransitionProps: { onEnter: () => presentUiResponse("overlay") } },
      styleOverrides: {
        root: ({ theme }) => ({
          // An undo/error snackbar cannot obscure an open menu.
          zIndex: theme.zIndex.snackbar + 1,
          "& > .MuiBackdrop-root": invisible,
        }),
      },
    },
  };
}

/** Desktop glyph hierarchy; retain the shared IconButton hit box and touch
 * rules. Coarse-pointer products keep their established icon geometry. */
const desktopIconComponents: NonNullable<ThemeOptions["components"]> = {
  MuiSvgIcon: {
    styleOverrides: {
      root: { fontSize: UI_ICON.lg },
      fontSizeSmall: { fontSize: UI_ICON.md },
      fontSizeMedium: { fontSize: UI_ICON.lg },
      fontSizeLarge: { fontSize: UI_ICON.xl },
      fontSizeInherit: { fontSize: "inherit" },
    },
  },
  MuiListItemIcon: {
    styleOverrides: {
      root: {
        minWidth: uiSize(28),
        "& .MuiSvgIcon-root": { fontSize: UI_ICON.md },
      },
    },
  },
  MuiIconButton: {
    ...matrixComponents.MuiIconButton,
    defaultProps: { disableFocusRipple: false },
    styleOverrides: {
      root: {
        ...(matrixComponents.MuiIconButton?.styleOverrides?.root as Record<string, unknown>),
        width: uiSize(32),
        height: uiSize(32),
        "& .MuiSvgIcon-root": { fontSize: UI_ICON.lg },
      },
    },
  },
};

function buildDesktopThemeTypography(coarse: boolean) {
  if (coarse) return {};
  return {
    h3: { fontSize: UI_TYPE.display },
    h4: { fontSize: UI_TYPE["3xl"] },
    h5: { fontSize: UI_TYPE["2xl"] },
    h6: { fontSize: UI_TYPE.xl },
    subtitle1: { fontSize: UI_TYPE.lg },
    subtitle2: { fontSize: UI_TYPE.base },
    body1: { fontSize: UI_TYPE.base },
    body2: { fontSize: UI_TYPE.md },
    button: { fontSize: UI_TYPE.md },
    caption: { fontSize: UI_TYPE.sm },
    overline: { fontSize: UI_TYPE.xs },
  };
}

function buildDesktopThemeComponents(coarse: boolean): NonNullable<ThemeOptions["components"]> {
  if (coarse) return {};
  return {
    ...desktopIconComponents,
    MuiButton: {
      styleOverrides: {
        root: {
          ...(matrixComponents.MuiButton?.styleOverrides?.root as Record<string, unknown>),
          fontSize: UI_TYPE.md,
        },
        sizeSmall: {
          ...(matrixComponents.MuiButton?.styleOverrides?.sizeSmall as Record<string, unknown>),
          fontSize: UI_TYPE.sm,
        },
      },
    },
    MuiMenuItem: {
      styleOverrides: {
        root: ({ theme }) => ({
          fontSize: UI_TYPE.md,
          "@media (hover: hover) and (pointer: fine)": {
            "&:focus-visible, &.Mui-focusVisible": {
              ...uiFocusItemSx(true),
              backgroundColor: theme.palette.action.focus,
            },
          },
        }),
      },
    },
    MuiListItemText: {
      styleOverrides: {
        primary: { fontSize: UI_TYPE.md },
        secondary: { fontSize: UI_TYPE.sm },
      },
    },
    MuiInputBase: {
      styleOverrides: {
        root: { fontSize: UI_TYPE.base },
        sizeSmall: { fontSize: UI_TYPE.md },
      },
    },
    MuiFormHelperText: {
      styleOverrides: {
        root: { fontSize: UI_TYPE.sm },
      },
    },
    MatrixQuotaStrip: { defaultProps: { tooltip: QuotaMetricTooltip } },
    MuiChip: {
      styleOverrides: {
        root: {
          height: uiSize(24),
          borderRadius: uiSize(12),
          fontSize: UI_TYPE.sm,
          "& .MuiChip-icon": { fontSize: uiSize(16) },
          "& .MuiChip-deleteIcon": { fontSize: uiSize(15) },
        },
        sizeSmall: {
          height: uiSize(20),
          fontSize: UI_TYPE.xs,
          "& .MuiChip-icon": { fontSize: uiSize(13.5) },
          "& .MuiChip-deleteIcon": { fontSize: uiSize(13) },
        },
      },
    },
    MuiTab: {
      styleOverrides: {
        root: { fontSize: UI_TYPE.md },
      },
    },
    MuiTableCell: {
      styleOverrides: {
        root: { fontSize: UI_TYPE.md },
      },
    },
  };
}

/** Matrix's MUI theme for one resolved appearance palette. `useThemeMode`
 *  builds it from the persisted choice; scenes and fixtures build it for a
 *  fixed mode through `MatrixThemeProvider`. */
export function createMatrixTheme(
  resolved: ResolvedTheme,
  baseFontSize: number = OS_BASE_FONT_SIZE,
): Theme {
  const coarse = prefersCoarsePointer();
  const palette = muiPalette(resolved);
  const shadows = Array.from({ length: 25 }, (_, i) =>
    i === 0
      ? "none"
      : i <= 3
        ? resolved.nested.shadow.control
        : i <= 8
          ? resolved.nested.shadow.panel
          : resolved.nested.shadow.overlay,
  ) as Theme["shadows"];
  // Desktop Cockpit v4 runs at a 65% root font scale by default (1rem = 10.4px = UI_DEFAULT_ROOT_PX)
  // and authors all v4 primitives against UI_TYPE (root-relative rem). Align MUI's typography
  // and core control slots to the same UI_TYPE steps on Desktop so every MUI Typography, Button,
  // Menu, Input, Tooltip, and Chip shares one unified scale and tracks global font size together.
  const theme = createTheme({
    cssVariables: { disableCssColorScheme: true },
    shadows,
    typography: {
      fontFamily: UI_FONT_FAMILY.ui,
      fontSize: baseFontSize,
      ...buildDesktopThemeTypography(coarse),
    },
    components: scaledControls({
      ...matrixComponents,
      ...backdropComponents(resolved, coarse),
      MuiButtonBase: {
        ...matrixComponents.MuiButtonBase,
        defaultProps: {
          disableRipple: prefersCoarsePointer(),
          disableTouchRipple: prefersCoarsePointer(),
        },
      },
      MuiIconButton: {
        ...matrixComponents.MuiIconButton,
        defaultProps: { disableFocusRipple: prefersCoarsePointer() },
      },
      MuiTooltip: {
        ...matrixComponents.MuiTooltip,
        defaultProps: {
          ...browserTooltipListenerPolicy(),
          disableInteractive: true,
          enterDelay: 420,
          enterNextDelay: 140,
          // MUI recursively merges default slotProps and discards a caller's
          // popper owner-state function. The base PopperProps default keeps
          // raw tooltips bounded without clobbering Layer T's per-anchor slot.
          PopperProps: { popperOptions: { modifiers: tooltipViewportModifiers() } },
        },
      },
      ...buildDesktopThemeComponents(coarse),
    }, coarse),
    palette,
    shape: { borderRadius: THEME_SHAPE_RADIUS_PX },
  });
  theme.matrixThemeId = resolved.id;
  return theme;
}
