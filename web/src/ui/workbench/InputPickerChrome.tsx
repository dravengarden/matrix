import { Search } from "@mui/icons-material";
import { Box, InputBase, type InputBaseProps, type SxProps, type Theme } from "@mui/material";
import { createContext, type ReactNode, type RefObject, useRef } from "react";
import { Keycap } from "../primitives/Keycap";
import { useUiTokens } from "../primitives/useUiTokens";
import { type MatrixUiTokens, UI_ICON, UI_RADIUS, UI_TYPE, uiSize } from "../tokens/designTokens";

/** The generic workbench stays below the Desktop command router. Product
 * callers inject its keyboard port; an isolated workbench needs no router. */
export type InputPickerMotion = "h" | "j" | "k" | "l" | "halfDown" | "halfUp";
export interface InputPickerKeymap {
  desktopImeOwnsKey(event: KeyboardEvent): boolean;
  shortcutKey(event: KeyboardEvent): string | null;
  inputPickerMotionKey(event: KeyboardEvent): InputPickerMotion | null;
}

/** The Desktop host injects the physical/IME policy into shared popup
 * primitives. Touch and standalone scenes keep their existing keymaps. */
export const InputPickerKeymapContext = createContext<InputPickerKeymap | null>(null);

export const INPUT_PICKER_CLAIMS = "h j k l d u";

/** Half a visible option page, including a MenuList whose scrollport is its
 * containing Paper rather than the list itself. */
export function optionHalfPageSize(list: HTMLElement, row: HTMLElement | undefined): number {
  if (!row) return 1;
  let height = list.clientHeight;
  for (
    let parent = list.parentElement;
    parent && parent !== list.ownerDocument.body;
    parent = parent.parentElement
  ) {
    if (
      parent.scrollHeight > parent.clientHeight &&
      /auto|scroll/.test(getComputedStyle(parent).overflowY)
    ) {
      height = Math.min(height, parent.clientHeight);
      break;
    }
  }
  return Math.max(1, Math.floor(height / Math.max(1, row.offsetHeight) / 2));
}

/** Pure Control motion identity; the caller resolves composition first. */
export function inputPickerControlMotion(event: KeyboardEvent): InputPickerMotion | null {
  if (!event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return null;
  switch (event.code) {
    case "KeyH":
      return "h";
    case "KeyJ":
      return "j";
    case "KeyK":
      return "k";
    case "KeyL":
      return "l";
    case "KeyD":
      return "halfDown";
    case "KeyU":
      return "halfUp";
    default:
      return null;
  }
}

export function inputPickerMotionDelta(motion: InputPickerMotion, halfPage = 8): number {
  switch (motion) {
    case "j":
      return 1;
    case "k":
      return -1;
    case "halfDown":
      return halfPage;
    case "halfUp":
      return -halfPage;
    default:
      return 0;
  }
}

export function consumeInputPickerKey(
  event: Pick<KeyboardEvent, "preventDefault" | "stopPropagation">,
): void {
  event.preventDefault();
  event.stopPropagation();
}

/** The standalone primitive's small vocabulary is physical as well. */
function standalonePickerKey(event: KeyboardEvent): string {
  const letter = /^Key([A-Z])$/.exec(event.code)?.[1];
  if (letter) return event.shiftKey ? letter : letter.toLowerCase();
  const digit = /^(?:Digit|Numpad)(\d)$/.exec(event.code)?.[1];
  if (digit !== undefined && !event.shiftKey) return digit;
  if (event.code === "Slash") return event.shiftKey ? "?" : "/";
  if (event.code === "NumpadEnter") return "Enter";
  const modifier = /^(Shift|Control|Alt|Meta)(?:Left|Right)$/.exec(event.code)?.[1];
  if (modifier) return modifier;
  return event.code;
}

/** Standalone scenes have no Desktop composition store or global router.
 * Track their own single native search field, including the commit hold.
 * A product FuzzyPicker instead supplies the shared Desktop keymap port. */
export function useStandaloneInputPickerKeymap(inputRef: RefObject<HTMLInputElement | null>) {
  const composingUntil = useRef(0);
  const imeOwns = (event: KeyboardEvent) =>
    event.isComposing ||
    Date.now() < composingUntil.current ||
    (!event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      event.target === inputRef.current &&
      (event.keyCode === 229 || ["Process", "Dead", "Unidentified"].includes(event.key)));
  const keymap: InputPickerKeymap = {
    desktopImeOwnsKey: imeOwns,
    shortcutKey: (event) => (imeOwns(event) ? null : standalonePickerKey(event)),
    inputPickerMotionKey: (event) => (imeOwns(event) ? null : inputPickerControlMotion(event)),
  };
  return {
    keymap,
    onCompositionStartCapture: () => {
      composingUntil.current = Number.POSITIVE_INFINITY;
    },
    onCompositionEndCapture: () => {
      composingUntil.current = Date.now() + 50;
    },
    onBlurCapture: () => {
      if (composingUntil.current === Number.POSITIVE_INFINITY)
        composingUntil.current = Date.now() + 50;
    },
  };
}

/** Also usable by a legacy tree whose controlled field already owns its input. */
export function inputPickerSearchBarSx(tokens: MatrixUiTokens) {
  return {
    display: "flex",
    alignItems: "center",
    gap: uiSize(6),
    px: uiSize(8),
    minHeight: uiSize(32),
    minWidth: 0,
    flexShrink: 0,
    boxSizing: "border-box",
    border: `1px solid ${tokens.border.subtle}`,
    bgcolor: tokens.surface.subtle,
    borderRadius: uiSize(UI_RADIUS.control - 1),
    "&:focus-within": {
      borderColor: tokens.border.focus,
      bgcolor: tokens.surface.panel,
    },
  } as const;
}

/** A single-line Desktop search; input semantics stay with the picker. */
export function InputPickerSearchBar({
  sx,
  inputProps,
  ...props
}: InputBaseProps): React.JSX.Element {
  const tokens = useUiTokens();
  return (
    <Box
      data-input-picker-search=""
      sx={[inputPickerSearchBarSx(tokens), ...(Array.isArray(sx) ? sx : sx ? [sx] : [])]}
    >
      <Search aria-hidden sx={{ fontSize: UI_ICON.xs, color: tokens.text.muted, flexShrink: 0 }} />
      <InputBase
        {...props}
        fullWidth
        inputProps={{ "data-desktop-vim": "off", ...inputProps }}
        sx={{ minWidth: 0, fontSize: UI_TYPE.base, "& .MuiInputBase-input": { py: uiSize(4) } }}
      />
    </Box>
  );
}

export interface InputPickerHint {
  readonly keys: string;
  readonly label: string;
  readonly claimHint?: boolean | undefined;
}

export function InputPickerFooter({
  hints,
  trailing,
  sx,
}: {
  hints: readonly InputPickerHint[];
  trailing?: ReactNode;
  sx?: SxProps<Theme>;
}): React.JSX.Element {
  const tokens = useUiTokens();
  return (
    <Box
      data-input-picker-footer=""
      sx={[
        {
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          flexWrap: "wrap",
          gap: uiSize(6),
          px: uiSize(8),
          py: uiSize(5),
          flexShrink: 0,
          borderTop: `1px solid ${tokens.border.subtle}`,
          bgcolor: tokens.surface.subtle,
          fontSize: UI_TYPE.xs,
          color: tokens.text.muted,
        },
        ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
      ]}
    >
      <Box sx={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: uiSize(8) }}>
        {hints.map(({ keys, label, claimHint }) => (
          <Box key={keys} sx={{ display: "inline-flex", alignItems: "center", gap: uiSize(4) }}>
            <Keycap keys={keys} size="xs" claimHint={claimHint} />
            {label}
          </Box>
        ))}
      </Box>
      {trailing}
    </Box>
  );
}

/** An inset border keeps the active row crisp without moving any of its neighbors. */
export function inputPickerRowSx(tokens: MatrixUiTokens, active: boolean) {
  const bgcolor = active ? tokens.accent.softBg : "transparent";
  return {
    minHeight: uiSize(32),
    borderRadius: uiSize(UI_RADIUS.control - 1),
    bgcolor,
    boxShadow: active ? `inset 0 0 0 1px ${tokens.accent.softBorder}` : "none",
    "&:hover": { bgcolor: active ? tokens.accent.softBg : tokens.surface.hover },
    ...(active ? { "&.Mui-selected, &.Mui-selected:hover": { bgcolor } } : {}),
  } as const;
}
