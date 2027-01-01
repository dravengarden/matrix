import type { Theme, ThemeOptions } from "@mui/material";
import { glyphSize } from "./surface/desktopSize";
import { UI_TOUCH_TARGET, uiSize } from "./ui/tokens/designTokens";

type Controls = NonNullable<ThemeOptions["components"]>;

// MUI draws its controls in fixed pixels. Here they follow the global
// interface scale like the text beside them. Line widths stay.

/** A switch thumb is 1.25 times the text beside it, as MUI draws 20 to 16. The
 * label of a switch is 12.5 design px on a desktop and 1rem on a phone. */
const SWITCH_TEXT = { desktop: (px: number): string => uiSize((px * 12.5) / 16), touch: glyphSize };

/** A finger keeps its full target around the smaller drawing. */
function fingerTarget(drawn: string, moved: string): Record<string, unknown> {
  const target = `${UI_TOUCH_TARGET.frequent}px`;
  const place = { top: `calc(50% - ${target} / 2)`, width: target, height: target };
  return {
    "& .MuiSwitch-input": { ...place, left: `calc((${drawn} - ${target}) / 2)` },
    "&.Mui-checked .MuiSwitch-input": { left: `calc((${drawn} - ${target}) / 2 - ${moved})` },
  };
}

function switchScale(touch: boolean): NonNullable<Controls["MuiSwitch"]> {
  // Whole pixels: Chromium draws a circle of 15.6 px as an oval.
  const size = (px: number): string =>
    `round(${(touch ? SWITCH_TEXT.touch : SWITCH_TEXT.desktop)(px)}, 1px)`;
  // The smaller drawing keeps its distance from the text and the edge.
  const box = touch ? (px: number): string => `${px}px` : uiSize;
  const aside = (padding: number, edge: boolean): string =>
    `calc(${box(edge ? padding - 8 : padding)} - ${size(padding)})`;
  return {
    styleOverrides: {
      root: ({ ownerState }) => {
        const small = ownerState.size === "small";
        const [width, padding, thumb, inset] = small ? [40, 7, 16, 4] : [58, 12, 20, 9];
        const height = `calc(${size(thumb)} + 2 * ${size(inset)})`;
        const moved = `calc(${size(width)} - ${height})`;
        return {
          width: size(width),
          height,
          padding: size(padding),
          marginLeft: aside(padding, ownerState.edge === "start"),
          marginRight: aside(padding, ownerState.edge === "end"),
          ...(touch ? { overflow: "visible" } : {}),
          "& .MuiSwitch-thumb": { width: size(thumb), height: size(thumb) },
          "& .MuiSwitch-switchBase": {
            padding: size(inset),
            "&.Mui-checked": { transform: `translateX(${moved})` },
            ...(touch ? fingerTarget(size(width), moved) : {}),
          },
        };
      },
      track: { borderRadius: "999px" },
    },
  };
}

/** Marks that no finger aims at: the same on every surface. */
function markScale(touch: boolean): Controls {
  return {
    MuiSwitch: switchScale(touch),
    MuiLinearProgress: { styleOverrides: { root: { height: uiSize(4) } } },
    MuiBadge: {
      styleOverrides: {
        standard: { minWidth: uiSize(20), height: uiSize(20), borderRadius: uiSize(10), padding: `0 ${uiSize(6)}` },
        dot: { minWidth: uiSize(8), height: uiSize(8), borderRadius: uiSize(4), padding: 0 },
      },
    },
  };
}

/** Boxes that hold text or a glyph. At 100 % they measure what MUI draws. A
 * phone keeps the fixed ones, because they are targets for a finger. */
const desktopBoxes: Controls = {
  MuiFormControlLabel: {
    styleOverrides: {
      root: ({ ownerState }) =>
        (ownerState.labelPlacement ?? "end") === "end"
          ? { marginLeft: uiSize(-11), marginRight: uiSize(16) }
          : {},
    },
  },
  MuiCheckbox: { styleOverrides: { root: { padding: uiSize(9) } } },
  MuiRadio: { styleOverrides: { root: { padding: uiSize(9) } } },
  MuiButton: {
    styleOverrides: {
      root: { minWidth: uiSize(64) },
      text: { padding: `${uiSize(6)} ${uiSize(8)}` },
      outlined: { padding: `${uiSize(5)} ${uiSize(15)}` },
      contained: { padding: `${uiSize(6)} ${uiSize(16)}` },
      textSizeSmall: { padding: `${uiSize(4)} ${uiSize(5)}` },
      outlinedSizeSmall: { padding: `${uiSize(3)} ${uiSize(9)}` },
      containedSizeSmall: { padding: `${uiSize(4)} ${uiSize(10)}` },
    },
  },
  MuiToggleButton: {
    styleOverrides: { root: { padding: uiSize(11) }, sizeSmall: { padding: uiSize(7) } },
  },
  MuiOutlinedInput: {
    styleOverrides: {
      root: ({ ownerState }) => ({
        ...(ownerState.startAdornment ? { paddingLeft: uiSize(14) } : {}),
        ...(ownerState.endAdornment ? { paddingRight: uiSize(14) } : {}),
        ...(ownerState.multiline
          ? { padding: `${uiSize(ownerState.size === "small" ? 8.5 : 16.5)} ${uiSize(14)}` }
          : {}),
      }),
      input: ({ ownerState }) =>
        ownerState.multiline
          ? {}
          : {
              paddingTop: uiSize(ownerState.size === "small" ? 8.5 : 16.5),
              paddingBottom: uiSize(ownerState.size === "small" ? 8.5 : 16.5),
              ...(ownerState.startAdornment ? {} : { paddingLeft: uiSize(14) }),
              ...(ownerState.endAdornment ? {} : { paddingRight: uiSize(14) }),
            },
    },
  },
  MuiSelect: {
    styleOverrides: {
      outlined: { "&&&": { paddingRight: uiSize(32) } },
      iconOutlined: { right: uiSize(7) },
    },
  },
  MuiMenuItem: {
    styleOverrides: {
      root: { paddingTop: uiSize(6), paddingBottom: uiSize(6) },
      gutters: { paddingLeft: uiSize(16), paddingRight: uiSize(16) },
      dense: { minHeight: uiSize(32), paddingTop: uiSize(4), paddingBottom: uiSize(4) },
    },
  },
  MuiListItemButton: {
    styleOverrides: {
      root: { paddingTop: uiSize(8), paddingBottom: uiSize(8) },
      gutters: { paddingLeft: uiSize(16), paddingRight: uiSize(16) },
      dense: { paddingTop: uiSize(4), paddingBottom: uiSize(4) },
    },
  },
  MuiTab: {
    styleOverrides: { root: { minHeight: uiSize(48), padding: `${uiSize(12)} ${uiSize(16)}` } },
  },
  MuiTabs: { styleOverrides: { root: { minHeight: uiSize(48) } } },
};

type Slots = Record<string, unknown>;

function joined(first: unknown, second: unknown): unknown {
  if (!first) return second;
  if (!second) return first;
  return (props: { theme: Theme }): unknown[] =>
    [first, second].map((rule) => (typeof rule === "function" ? rule(props) : rule));
}

/** The theme with its controls on the scale. What the theme itself says about
 * a slot comes after and wins. */
export function scaledControls(components: Controls, touch: boolean): Controls {
  const scale = { ...markScale(touch), ...(touch ? {} : desktopBoxes) };
  const result: Record<string, unknown> = { ...components };
  for (const [name, entry] of Object.entries(scale)) {
    const own = (result[name] ?? {}) as { styleOverrides?: Slots };
    const base = (entry as { styleOverrides: Slots }).styleOverrides;
    const over = own.styleOverrides ?? {};
    const slots = new Set([...Object.keys(base), ...Object.keys(over)]);
    result[name] = {
      ...own,
      styleOverrides: Object.fromEntries([...slots].map((slot) => [slot, joined(base[slot], over[slot])])),
    };
  }
  return result as Controls;
}
