import { ButtonBase, Menu, MenuItem, useMediaQuery } from "@mui/material";
import { useEffect, useId, useRef, useState } from "react";
import { desktopImeOwnsKey } from "../desktop/commands/imeShortcut";
import { DropdownCaret, Keycap, KeyScope, Text, useUiTokens } from "../ui/primitives";
import {
  UI_CHIP_LABEL,
  UI_FONT_FAMILY,
  UI_RADIUS,
  UI_TOUCH_TARGET,
  UI_TYPE,
  uiSize,
} from "../ui/tokens/designTokens";
import { choiceMenuIntent } from "../ui/workbench/ChoiceMenu";

/** Reuse the workbench ChoiceMenu grammar on the native MenuList. Native
 * options remain ordinary buttons/ARIA menu items and keep their callbacks. */
function useSettingsSelectKeys(open: boolean, close: () => void) {
  const pendingG = useRef(0);
  useEffect(() => {
    pendingG.current = 0;
  }, [open]);
  return (event: React.KeyboardEvent<HTMLElement>): void => {
    if (
      event.defaultPrevented ||
      desktopImeOwnsKey(event.nativeEvent) ||
      event.metaKey ||
      event.ctrlKey ||
      event.altKey
    )
      return;
    if (event.key === "Escape" && (event.shiftKey || event.repeat)) {
      // Modified/held Escape must not pop another layer.
      event.stopPropagation();
      return;
    }
    const items = [...event.currentTarget.querySelectorAll<HTMLElement>("[data-settings-choice]")];
    const cursor = Math.max(0, items.indexOf(document.activeElement as HTMLElement));
    const wasG = pendingG.current;
    pendingG.current = 0;
    const intent = choiceMenuIntent(event.key, {
      optionKeys: items.map(() => undefined),
      actionKeys: [],
      cursor,
      gArmed: wasG > 0 && event.timeStamp - wasG < 1000,
    });
    if (intent.kind === "none") return;
    event.preventDefault();
    event.stopPropagation();
    if (intent.kind === "close" && !event.repeat) close();
    else if (intent.kind === "choose" && !event.repeat) items[intent.index]?.click();
    else if (intent.kind === "pending-g" && !event.repeat) pendingG.current = event.timeStamp;
    else if (intent.kind === "move") {
      const index =
        intent.to === "first"
          ? 0
          : intent.to === "last"
            ? items.length - 1
            : Math.max(0, Math.min(items.length - 1, cursor + (intent.to === "next" ? 1 : -1)));
      items[index]?.focus();
    }
  };
}

/** A value takes one compact chip, regardless of the number of choices.
 * The options stay mounted in the Settings workbench so pointer, closed-state
 * keyboard stepping and native menu activation all use the same callbacks. */
export function SettingsSelect<T extends string | number>({
  name,
  values,
  value,
  change,
  label = String,
  disabled = false,
  width,
  minWidth,
}: {
  name: string;
  values: readonly T[];
  value: T;
  change: (v: T) => void;
  label?: (v: T) => string;
  disabled?: boolean;
  width?: string | number | undefined;
  minWidth?: string | number | undefined;
}) {
  const tokens = useUiTokens();
  const coarse = useMediaQuery("(pointer: coarse)");
  const trigger = useRef<HTMLButtonElement>(null);
  const menuId = useId();
  const [open, setOpen] = useState(false);

  useEffect(() => {
    if (disabled && open) setOpen(false);
  }, [disabled, open]);

  const closeAndRestoreFocus = () => {
    setOpen(false);
    requestAnimationFrame(() => trigger.current?.focus({ preventScroll: true }));
  };

  const menuKeys = useSettingsSelectKeys(open, closeAndRestoreFocus);
  return (
    <>
      <ButtonBase
        ref={trigger}
        disabled={disabled}
        data-settings-select-trigger
        aria-label={`${name}: ${label(value)}`}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={menuId}
        onClick={() => {
          if (!disabled) setOpen(!open);
        }}
        sx={{
          height: coarse ? `${UI_TOUCH_TARGET.frequent}px` : uiSize(24),
          px: coarse ? uiSize(10) : uiSize(7),
          gap: uiSize(6),
          width,
          minWidth,
          maxWidth: "100%",
          justifyContent: "space-between",
          borderRadius: `${UI_RADIUS.control}px`,
          border: `1px solid ${open ? tokens.accent.softBorder : tokens.border.subtle}`,
          bgcolor: open ? tokens.accent.softBg : tokens.surface.panel,
          color: tokens.text.primary,
          fontFamily: UI_FONT_FAMILY.ui,
          ...UI_CHIP_LABEL,
          "&:hover:not(:disabled)": { borderColor: tokens.border.strong },
          "&.Mui-disabled": {
            opacity: 0.48,
            bgcolor: tokens.surface.subtle,
            color: tokens.text.muted,
          },
          "&.Mui-focusVisible": { boxShadow: `inset 0 0 0 1px ${tokens.border.focusItem}` },
        }}
      >
        <Text role="chip" truncate>
          {label(value)}
        </Text>
        <DropdownCaret open={open} />
      </ButtonBase>
      <Menu
        open={open && !disabled}
        anchorEl={() => trigger.current}
        onClose={closeAndRestoreFocus}
        container={() =>
          trigger.current?.closest<HTMLElement>("[data-desktop-settings-workbench]") ??
          document.body
        }
        keepMounted
        anchorOrigin={{ vertical: "bottom", horizontal: "right" }}
        transformOrigin={{ vertical: "top", horizontal: "right" }}
        slotProps={{
          list: {
            id: menuId,
            "aria-label": name,
            disableListWrap: true,
            onKeyDownCapture: menuKeys,
            sx: { p: uiSize(4) },
          },
          paper: {
            sx: {
              maxHeight: "min(60dvh, 22.5rem)",
              minWidth: uiSize(136),
              mt: uiSize(3),
              borderRadius: `${UI_RADIUS.panel}px`,
              bgcolor: tokens.surface.elevated,
              border: `1px solid ${tokens.border.strong}`,
              boxShadow: tokens.shadow.overlay,
            },
          },
        }}
      >
        {values.map((option, index) => (
          <MenuItem
            key={option}
            role="menuitemradio"
            aria-label={label(option)}
            aria-checked={option === value}
            aria-pressed={option === value}
            disabled={disabled}
            data-settings-choice
            selected={option === value}
            onClick={() => {
              if (disabled) return;
              change(option);
              closeAndRestoreFocus();
            }}
            sx={{
              minHeight: coarse ? `${UI_TOUCH_TARGET.frequent}px` : uiSize(26),
              px: uiSize(9),
              py: uiSize(3),
              borderRadius: `${UI_RADIUS.inset}px`,
              fontFamily: UI_FONT_FAMILY.ui,
              fontSize: UI_TYPE.md,
              justifyContent: "space-between",
              gap: uiSize(12),
              "&.Mui-selected": { bgcolor: tokens.accent.softBg, color: tokens.accent.fg },
            }}
          >
            {label(option)}
            {!coarse && index < 9 && (
              <KeyScope focused>
                <Keycap keys={String(index + 1)} size="xs" />
              </KeyScope>
            )}
          </MenuItem>
        ))}
      </Menu>
    </>
  );
}
