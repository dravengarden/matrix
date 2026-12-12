import {
  Box,
  type BoxProps,
  FormLabel,
  TextField,
  type StandardTextFieldProps,
} from "@mui/material";
import type { ReactNode } from "react";
import { DropdownCaret } from "../ui/primitives/DropdownCaret";
import { KeyLayerGate, KeyScope } from "../ui/primitives/KeyScope";
import {
  uiFocusControlSx,
  uiFocusModalPaneFrameSx,
  uiFocusModalPaneSx,
  uiFocusTransition,
} from "../ui/primitives/focusStyles";
import { useUiTokens } from "../ui/primitives/useUiTokens";
import { tokenVar } from "../ui/themes/variables";
import {
  UI_BORDER,
  UI_ICON,
  UI_RADIUS,
  UI_TYPE,
  UI_WEIGHT,
  uiSize,
} from "../ui/tokens/designTokens";
import { useModalCockpit } from "../ui/workbench/Overlay";
import { modalItemPaint, MODAL_PANE_MOTIONS } from "./modalCockpit";

export function modalPaneActive(
  reading: ReturnType<typeof useModalCockpit>,
  id: string,
  fallback = false,
): boolean {
  return reading ? reading.live && reading.pane === id : fallback;
}

type ModalPaneProps = BoxProps & {
  pane: string;
  label: string;
  entry?: string | undefined;
  entryMode?: "input" | "normal" | undefined;
  order?: number | undefined;
  column?: number | undefined;
  row?: number | undefined;
  initial?: boolean | undefined;
  fallbackActive?: boolean | undefined;
  /** Only for a modal's own legacy read-only list/search keymap. Real inline
   * picker descendants must keep their claimed motions. */
  routeMotions?: string | undefined;
  /** Paint the focus border & inward halo above opaque descendants (for
   * non-scrolling pane hosts that wrap an inner scrollport). */
  frameOverlay?: boolean | undefined;
  /** Flat form sections reserve the perimeter for pane focus alone. */
  flat?: boolean | undefined;
  /** A form's top tabs keep their digits throughout the live modal. */
  modalWideKeys?: boolean | undefined;
};

const MODAL_ITEM_SELECTOR =
  ":is([data-modal-item], [data-settings-row], [data-config-choice], [data-config-preset], [role='tab'], [role='treeitem'], [role='option'], [data-shortcut-catalog-row])";

/** A bounded modal pane is both a focus frame and a key scope. The local
 * gate also dims declared global/legacy child scopes, without silencing a
 * separately registered popup opened by one of its controls. */
export function ModalPane({
  pane,
  label,
  entry,
  entryMode,
  order,
  column,
  row,
  initial,
  fallbackActive,
  routeMotions,
  frameOverlay,
  flat,
  modalWideKeys,
  children,
  sx,
  ...props
}: ModalPaneProps) {
  const tokens = useUiTokens();
  const reading = useModalCockpit();
  const focused = modalPaneActive(reading, pane, fallbackActive);
  const normal = focused && reading?.mode !== "INPUT";
  const restingBorder = flat ? "transparent" : tokens.border.subtle;
  return (
    <Box
      tabIndex={-1}
      {...props}
      data-modal-pane={pane}
      data-modal-pane-label={label}
      data-modal-pane-focused={String(focused)}
      data-modal-pane-initial={initial ? "" : undefined}
      data-modal-pane-entry={entry}
      data-modal-pane-entry-mode={entryMode}
      data-modal-pane-order={order}
      data-modal-pane-column={column}
      data-modal-pane-row={row}
      data-modal-pane-route-motions={routeMotions}
      data-desktop-claims={MODAL_PANE_MOTIONS}
      sx={[
        {
          border: frameOverlay ? "none" : `1px solid ${restingBorder}`,
          borderRadius: `${flat ? UI_RADIUS.control : UI_RADIUS.panel}px`,
          minWidth: 0,
          minHeight: 0,
          outline: "none",
          boxSizing: "border-box",
          ...(frameOverlay && { position: "relative" }),
        },
        ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
        {
          ...(frameOverlay
            ? { "&::after": uiFocusModalPaneFrameSx(focused, restingBorder) }
            : uiFocusModalPaneSx(focused, restingBorder)),
          // A focused cockpit field paints its own ring. Keep pane ownership
          // and the Normal-mode frame when focus returns to the pane.
          ...(flat && {
            "&:has([data-cockpit-field] .MuiInputBase-root.Mui-focused)": uiFocusModalPaneSx(
              false,
              restingBorder,
            ),
          }),
          [`& ${MODAL_ITEM_SELECTOR}`]: { transition: uiFocusTransition("background-color") },
          // Selected-only controls in a pane must not look like its cursor.
          // These are the existing row/choice contracts, not new selection state.
          "&& :is([aria-selected='true'], [aria-pressed='true'], [data-selected='true'], .Mui-selected):not(:focus-within):not([data-modal-cursor='true'])":
            {
              boxShadow: "none",
              borderColor: "transparent",
            },
          // Legacy destination trees retain a roving tabindex even when
          // another pane owns the keyboard. That is not a focus ring.
          "&& [data-session-destination-row][tabindex='0']:not(:focus)": {
            boxShadow: "none",
            bgcolor: focused && reading?.mode === "PICKER" ? tokens.accent.softBg : "transparent",
          },
          "&& [data-session-destination-row][aria-selected='true']:not(:focus)": modalItemPaint(
            tokens,
            false,
            true,
          ),
          ...(focused
            ? {
                [`&& ${MODAL_ITEM_SELECTOR}:focus`]: modalItemPaint(tokens, true, false),
                "&& [data-settings-row]:focus-within, && [data-settings-cursor='true']":
                  modalItemPaint(tokens, true, false),
                "&& [data-shortcut-catalog-cursor]": modalItemPaint(tokens, true, false),
              }
            : {
                "&& [data-settings-cursor]": { boxShadow: "none", bgcolor: "transparent" },
                "&& [data-shortcut-catalog-cursor]": modalItemPaint(tokens, false, true),
                // The old Kbd primitive is not context-aware. Modern Keycap
                // instances receive their actual inactive state from the gate.
                "& kbd:not([data-ui-keycap])": { opacity: 0.48 },
              }),
        },
      ]}
    >
      <KeyLayerGate live={modalWideKeys ? (reading?.live ?? true) : focused}>
        <KeyScope focused={normal}>{children}</KeyScope>
      </KeyLayerGate>
    </Box>
  );
}

/** Do not add wrappers to touch layouts; these panes belong to Desktop only. */
export function DesktopOnlyModalPane({
  desktop,
  children,
  ...props
}: ModalPaneProps & { desktop: boolean; children: ReactNode }) {
  return desktop ? <ModalPane {...props}>{children}</ModalPane> : <>{children}</>;
}

/** The create form opts into this single inset paint for native inputs,
 * Selects and drill-down triggers. It is not a new keyboard control. */
export const cockpitInsetControlSx = {
  minHeight: uiSize(32),
  minWidth: 0,
  borderRadius: uiSize(UI_RADIUS.control),
  bgcolor: tokenVar("surface.inset"),
  color: tokenVar("text.primary"),
  border: UI_BORDER.subtle,
  boxSizing: "border-box",
} as const;

export const cockpitFieldLabelSx = {
  display: "block",
  position: "static",
  color: tokenVar("text.secondary"),
  fontSize: UI_TYPE.md,
  fontWeight: UI_WEIGHT.medium,
  lineHeight: 1.35,
} as const;

/** Also applied to the existing, unlabelled search fields inside the folder
 * defaults editor, without affecting that editor's other hosts. */
export const cockpitInputSx = {
  ...cockpitInsetControlSx,
  fontSize: UI_TYPE.base,
  "& .MuiOutlinedInput-notchedOutline": { display: "none" },
  "&.Mui-focused": {
    borderColor: "transparent",
    ...uiFocusControlSx(),
  },
  "&.Mui-error": { borderColor: tokenVar("status.error.border") },
  "& .MuiInputBase-input": {
    px: uiSize(8),
    py: uiSize(6),
    fontSize: UI_TYPE.base,
    lineHeight: 1.35,
    height: "auto",
    minWidth: 0,
  },
  "& .MuiInputAdornment-root": {
    mr: uiSize(4),
    ml: 0,
    gap: uiSize(4),
    "& svg": { fontSize: UI_ICON.sm },
  },
} as const;

function CockpitSelectCaret({ className }: { className?: string | undefined }) {
  return (
    <Box component="span" className={className} aria-hidden sx={{ display: "inline-flex" }}>
      <DropdownCaret />
    </Box>
  );
}

/** Keep MUI's input/select, accessible label and helper associations, event
 * routing and focus targets. Desktop Create uses a real static FormLabel and
 * a standard input without the underline; other callers keep TextField's
 * original outlined presentation. */
export function CockpitTextField({
  cockpit = false,
  slotProps,
  sx,
  ...props
}: Omit<StandardTextFieldProps, "variant"> & { cockpit?: boolean }) {
  if (!cockpit) return <TextField {...props} slotProps={slotProps} sx={sx} />;
  const { inputLabel: _floatingLabel, input, select, ...remaining } = slotProps ?? {};
  return (
    <TextField
      {...props}
      data-cockpit-field
      variant="standard"
      fullWidth
      slots={{ ...props.slots, inputLabel: FormLabel }}
      slotProps={{
        ...remaining,
        input: (state) => ({
          ...(typeof input === "function" ? input(state) : input),
          disableUnderline: true,
        }),
        select: (state) => ({
          ...(typeof select === "function" ? select(state) : select),
          IconComponent: CockpitSelectCaret,
        }),
      }}
      sx={[
        {
          minWidth: 0,
          gap: uiSize(4),
          "& .MuiFormLabel-root, & .MuiFormLabel-root.Mui-focused": cockpitFieldLabelSx,
          "& .MuiInputBase-root": { ...cockpitInputSx, mt: 0 },
          "& .MuiSelect-select.MuiInputBase-input": {
            pr: uiSize(28),
            minHeight: 0,
          },
          "& .MuiSelect-icon": {
            right: uiSize(8),
            top: "50%",
            transform: "translateY(-50%)",
          },
          "& .MuiSelect-iconOpen": { transform: "translateY(-50%) rotate(180deg)" },
          "& .MuiFormHelperText-root": {
            m: 0,
            color: tokenVar("text.secondary"),
            fontSize: UI_TYPE.sm,
            lineHeight: 1.35,
            overflowWrap: "anywhere",
            "&.Mui-error": { color: tokenVar("status.error.fg") },
          },
        },
        ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
      ]}
    />
  );
}
