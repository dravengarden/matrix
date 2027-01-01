import type { SxProps, Theme } from "@mui/material";
import { tokenVar } from "../../ui/themes/variables";
import { UI_ICON, UI_RADIUS, UI_TYPE, UI_WEIGHT, uiSize } from "../../ui/tokens/designTokens";
import { desktopItemFocusBoxShadow } from "../DesktopEmbeddedControl";

const compactIcon = { fontSize: UI_ICON.sm, width: UI_ICON.sm, height: UI_ICON.sm };
const segment = {
  display: "grid",
  placeItems: "center",
  flex: 1,
  minWidth: 0,
  borderRadius: `${UI_RADIUS.inset}px`,
  border: "1px solid transparent",
  pointerEvents: "none",
} as const;
const activeSegment = {
  bgcolor: tokenVar("accent.bg"),
  color: tokenVar("accent.fg"),
  borderColor: tokenVar("accent.border"),
};

/** Run Config keeps the shared, server-wired SessionToolsSection. Dress its
 * native switches as two segments, without cloning a value or a write path.
 * Only the unselected half is the hit target: clicking the selected state
 * does nothing, while the real checkbox still owns focus, Space and H/L. */
export const runConfigToolsSx: SxProps<Theme> = {
  "& [data-session-tools]": {
    "& .MuiTypography-overline": {
      fontSize: UI_TYPE.xs,
      fontWeight: UI_WEIGHT.overline,
      color: tokenVar("text.secondary"),
      pt: uiSize(6),
    },
    "& [data-settings-row]": {
      minHeight: uiSize(32),
      gap: uiSize(8),
      py: uiSize(4),
      "& > *": { ml: 0 },
      "& .MuiTypography-body2": { fontSize: UI_TYPE.md, fontWeight: UI_WEIGHT.medium },
      "& .MuiTypography-caption": { fontSize: UI_TYPE.xs, color: tokenVar("text.secondary") },
    },
    "& .MuiSwitch-root": {
      position: "relative",
      display: "inline-flex",
      alignItems: "stretch",
      boxSizing: "border-box",
      flexShrink: 0,
      width: uiSize(76),
      height: uiSize(24),
      p: uiSize(2),
      m: 0,
      gap: uiSize(2),
      borderRadius: `${UI_RADIUS.control}px`,
      border: `1px solid ${tokenVar("border.subtle")}`,
      bgcolor: tokenVar("surface.panel"),
      color: tokenVar("text.secondary"),
      fontSize: UI_TYPE.xs,
      fontWeight: UI_WEIGHT.medium,
      "&::before": { ...segment, content: '"Off"', ...activeSegment },
      "&::after": { ...segment, content: '"On"' },
      "&:has(.Mui-checked)::before": {
        bgcolor: "transparent",
        color: tokenVar("text.secondary"),
        borderColor: "transparent",
      },
      "&:has(.Mui-checked)::after": activeSegment,
      "&:has(.Mui-disabled)": { opacity: 0.55 },
      "&:has(input:focus-visible)": { boxShadow: desktopItemFocusBoxShadow },
      "& .MuiSwitch-switchBase": {
        inset: "0 0 0 auto",
        width: "50%",
        p: 0,
        transform: "none",
        borderRadius: `${UI_RADIUS.inset}px`,
        "&.Mui-checked": { inset: "0 auto 0 0", transform: "none" },
        "&:hover": { bgcolor: tokenVar("element.hover") },
        "& .MuiSwitch-input": { left: 0, width: "100%", height: "100%" },
      },
      "& .MuiSwitch-thumb, & .MuiSwitch-track": { display: "none" },
    },
    // Keep the actual numeric and target Select menus (including their Vim
    // list grammar and current, possibly non-standard server value). Their
    // value and caret form one compact joined control.
    "& .MuiOutlinedInput-root": {
      minHeight: uiSize(24),
      borderRadius: `${UI_RADIUS.control}px`,
      bgcolor: tokenVar("surface.panel"),
      fontSize: UI_TYPE.xs,
      fontWeight: UI_WEIGHT.medium,
      "& .MuiSelect-select": {
        py: uiSize(4),
        pl: uiSize(8),
        pr: uiSize(24),
        minHeight: 0,
        lineHeight: 1.3,
      },
      "& .MuiSelect-icon": { ...compactIcon, right: uiSize(4), color: tokenVar("text.secondary") },
      "&:has(.MuiSelect-select)::after": {
        content: '""',
        position: "absolute",
        top: uiSize(3),
        bottom: uiSize(3),
        right: uiSize(22),
        width: "1px",
        bgcolor: tokenVar("border.subtle"),
        pointerEvents: "none",
      },
      "& .MuiOutlinedInput-notchedOutline": { borderColor: tokenVar("border.subtle") },
      "&.Mui-focused .MuiOutlinedInput-notchedOutline": {
        borderColor: tokenVar("accent.solid"),
        borderWidth: 1,
      },
    },
    "& [data-call-targets]": { py: uiSize(4), gap: uiSize(4), "& > *": { mt: 0 } },
    "& [data-call-target]": {
      borderRadius: `${UI_RADIUS.control}px`,
      borderColor: tokenVar("border.subtle"),
      bgcolor: tokenVar("surface.panel"),
      "&:has(.MuiSwitch-switchBase.Mui-checked)": { borderColor: tokenVar("accent.border") },
      "& > .MuiStack-root": { pr: uiSize(6) },
      "& > .MuiStack-root > .MuiButtonBase-root": {
        minHeight: uiSize(34),
        px: uiSize(8),
        gap: uiSize(6),
      },
      "& .MuiSvgIcon-root": compactIcon,
      "& .MuiTypography-body2": { fontSize: UI_TYPE.md, fontWeight: UI_WEIGHT.medium },
      "& .MuiTypography-caption": { fontSize: UI_TYPE.xs },
      "& [role='radio']": {
        minHeight: uiSize(30),
        py: uiSize(4),
        borderRadius: `${UI_RADIUS.control}px`,
        borderColor: tokenVar("border.subtle"),
        bgcolor: tokenVar("surface.canvas"),
        "&[aria-checked='true']": {
          borderColor: tokenVar("accent.border"),
          bgcolor: tokenVar("accent.bg"),
        },
      },
      "& [data-call-target-options] .MuiOutlinedInput-root": { minWidth: 0 },
    },
    "& .MuiButton-root": {
      minHeight: uiSize(24),
      px: uiSize(6),
      fontSize: UI_TYPE.xs,
      textTransform: "none",
    },
  },
};
