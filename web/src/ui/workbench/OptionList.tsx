import { glyphSize } from "../../surface/desktopSize";
import {
  CheckBoxOutlineBlankRounded,
  CheckBoxRounded,
  ExpandLessRounded,
  ExpandMoreRounded,
  RadioButtonCheckedRounded,
  RadioButtonUncheckedRounded,
} from "@mui/icons-material";
import { Box, ButtonBase, Checkbox, FormControlLabel, Radio, Typography } from "@mui/material";
import { type KeyboardEventHandler, type ReactNode, useId, useState } from "react";
import { Keycap } from "../primitives/Keycap";
import { KeyScope } from "../primitives/KeyScope";
import { Text } from "../primitives/layout";
import { uiFocusItemSx, uiFocusControlChromeSx } from "../primitives/focusStyles";
import { uiHoverGhost, uiHoverRow } from "../primitives/hoverStyles";
import { useUiTokens } from "../primitives/useUiTokens";
import {
  UI_BORDER,
  UI_CHIP_LABEL,
  UI_FONT_FAMILY,
  UI_ICON,
  UI_RADIUS,
  UI_SPACE,
  UI_TOUCH_TARGET,
  UI_WEIGHT,
  uiSize,
} from "../tokens/designTokens";
import { WidgetChip } from "./WidgetChip";
import { WidgetEvidence } from "./WidgetFrame";
import type { WidgetDensity } from "./WidgetField";

type DataAttributes = { [key: `data-${string}`]: string | boolean | undefined };
/** 1.3 times the text beside it. */
const TOUCH_MARK_SIZE = glyphSize(18);
const TOUCH_PREVIEW_MAX_HEIGHT = "220px";

export interface WidgetOption {
  value: string;
  title: ReactNode;
  description?: ReactNode;
  preview?: string | null | undefined;
  disabled?: boolean | undefined;
  data?: DataAttributes | undefined;
}

export interface OptionListProps {
  options: readonly WidgetOption[];
  selected: readonly string[];
  onToggle: (value: string) => void;
  multiple?: boolean | undefined;
  disabled?: boolean | undefined;
  density?: WidgetDensity | undefined;
  ariaLabel: string;
  showKeys?: boolean | undefined;
  onKeyDown?: KeyboardEventHandler<HTMLDivElement> | undefined;
  after?: ReactNode;
  data?: DataAttributes | undefined;
  /** Native input that the surrounding form uses as its entry target. */
  focusDefault?: string | undefined;
}

export function OptionList({
  options,
  selected,
  onToggle,
  multiple = false,
  disabled = false,
  density = "compact",
  ariaLabel,
  showKeys = density === "compact",
  onKeyDown,
  after,
  data,
  focusDefault,
}: OptionListProps) {
  const [cursorInList, setCursorInList] = useState(false);
  const ownsOption = (target: EventTarget | null, root: HTMLElement): boolean =>
    target instanceof HTMLElement &&
    target.matches("input[data-widget-option-input]") &&
    root.contains(target);
  return (
    <Box
      sx={{
        display: "flex",
        flexDirection: "column",
        gap: density === "touch" ? `${UI_SPACE.xxs}px` : uiSize(UI_SPACE.xxs),
        minWidth: 0,
        width: "100%",
        maxWidth: uiSize(760),
      }}
    >
      <KeyScope focused={cursorInList && !disabled}>
        <Box
          role={multiple ? "group" : "radiogroup"}
          aria-label={ariaLabel}
          {...data}
          data-widget-options=""
          onFocus={(event) => setCursorInList(ownsOption(event.target, event.currentTarget))}
          onBlur={(event) => setCursorInList(ownsOption(event.relatedTarget, event.currentTarget))}
          onKeyDown={density === "compact" ? onKeyDown : undefined}
          sx={{
            display: "flex",
            flexDirection: "column",
            minWidth: 0,
            gap: density === "touch" ? `${UI_SPACE.xxs}px` : uiSize(UI_SPACE.xxs),
            width: "100%",
            maxWidth: uiSize(760),
          }}
        >
          {options.map((option, index) => (
            <OptionRow
              key={option.value}
              option={option}
              selected={selected.includes(option.value)}
              multiple={multiple}
              disabled={disabled || option.disabled === true}
              density={density}
              digit={showKeys && density === "compact" && index < 9 ? String(index + 1) : undefined}
              focusDefault={option.value === focusDefault}
              onToggle={() => onToggle(option.value)}
            />
          ))}
        </Box>
      </KeyScope>
      {after}
    </Box>
  );
}

export interface OptionRowProps {
  option: WidgetOption;
  selected: boolean;
  multiple: boolean;
  disabled?: boolean | undefined;
  density: WidgetDensity;
  digit?: string | undefined;
  focusDefault?: boolean | undefined;
  onToggle: () => void;
}

function Preview({ preview, density }: { preview: string; density: WidgetDensity }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const tokens = useUiTokens();
  const touch = density === "touch";
  const toggle = () => setOpen((value) => !value);
  const icon = open ? <ExpandLessRounded /> : <ExpandMoreRounded />;
  return (
    <Box
      data-elicitation-preview={open ? "open" : "closed"}
      sx={{
        pl: touch ? `calc(12px + ${TOUCH_MARK_SIZE} + 10px)` : uiSize(6 + 13.5 + 8),
        minWidth: 0,
      }}
    >
      {touch ? (
        <ButtonBase
          disableRipple
          aria-expanded={open}
          aria-controls={id}
          onClick={toggle}
          sx={{
            minHeight: UI_TOUCH_TARGET.frequent,
            px: uiSize(UI_SPACE.xs),
            gap: uiSize(UI_SPACE.xs),
            color: tokens.text.secondary,
            ...UI_CHIP_LABEL,
            fontFamily: UI_FONT_FAMILY.ui,
            borderRadius: `${UI_RADIUS.control}px`,
            ...uiHoverGhost(tokens),
            ...uiFocusControlChromeSx(),
            "& .MuiSvgIcon-root": { fontSize: UI_ICON.xs },
          }}
        >
          {open ? "Hide preview" : "Show preview"}
          {icon}
        </ButtonBase>
      ) : (
        <WidgetChip
          variant="ghost"
          aria-expanded={open}
          aria-controls={id}
          onClick={toggle}
          trailingIcon={icon}
        >
          {open ? "Hide preview" : "Show preview"}
        </WidgetChip>
      )}
      {open ? (
        <WidgetEvidence id={id} mono maxHeight={touch ? TOUCH_PREVIEW_MAX_HEIGHT : uiSize(220)}>
          {preview}
        </WidgetEvidence>
      ) : null}
    </Box>
  );
}

export function OptionRow({
  option,
  selected,
  multiple,
  disabled = false,
  density,
  digit,
  focusDefault,
  onToggle,
}: OptionRowProps) {
  const tokens = useUiTokens();
  const touch = density === "touch";
  const markSize = touch ? TOUCH_MARK_SIZE : UI_ICON.sm;
  const Control = multiple ? Checkbox : Radio;
  const inputData = {
    tabIndex: 0,
    "data-widget-option-input": "",
    ...(focusDefault ? { "data-desktop-focus-default": "" } : {}),
  };
  return (
    <Box sx={{ minWidth: 0 }}>
      <FormControlLabel
        {...option.data}
        data-widget-option=""
        data-selected={selected ? "true" : undefined}
        disabled={disabled}
        control={
          <Control
            disableRipple
            checked={selected}
            onChange={onToggle}
            icon={multiple ? <CheckBoxOutlineBlankRounded /> : <RadioButtonUncheckedRounded />}
            checkedIcon={multiple ? <CheckBoxRounded /> : <RadioButtonCheckedRounded />}
            slotProps={{ input: inputData }}
          />
        }
        label={
          <Box
            sx={{
              display: "flex",
              alignItems: "center",
              minWidth: 0,
              gap: uiSize(UI_SPACE.sm),
            }}
          >
            <Box sx={{ minWidth: 0, flex: 1, overflowWrap: "anywhere" }}>
              {touch ? (
                <Typography
                  variant="body2"
                  sx={{
                    fontFamily: UI_FONT_FAMILY.ui,
                    fontWeight: 500,
                    color: disabled ? tokens.text.muted : tokens.text.primary,
                  }}
                >
                  {option.title}
                </Typography>
              ) : (
                <Text
                  role="body"
                  as="div"
                  weight={UI_WEIGHT.medium}
                  tone={disabled ? "muted" : "primary"}
                  sx={{ lineHeight: 1.4 }}
                >
                  {option.title}
                </Text>
              )}
              {option.description ? (
                touch ? (
                  <Typography
                    variant="caption"
                    sx={{
                      display: "block",
                      fontFamily: UI_FONT_FAMILY.ui,
                      color: disabled ? tokens.text.muted : tokens.text.secondary,
                    }}
                  >
                    {option.description}
                  </Typography>
                ) : (
                  <Text role="caption" as="div" tone={disabled ? "muted" : "secondary"}>
                    {option.description}
                  </Text>
                )
              ) : null}
            </Box>
            {digit ? (
              <Keycap keys={digit} size="xs" state={disabled ? "inactive" : "available"} />
            ) : null}
          </Box>
        }
        sx={{
          display: "flex",
          alignItems: "flex-start",
          m: 0,
          minWidth: 0,
          minHeight: touch ? UI_TOUCH_TARGET.frequent : uiSize(28),
          px: touch ? `${UI_SPACE.md}px` : uiSize(6),
          py: touch ? `${UI_SPACE.sm}px` : uiSize(UI_SPACE.xs),
          gap: touch ? `${UI_SPACE.sm + UI_SPACE.xxs}px` : uiSize(UI_SPACE.sm),
          borderRadius: touch ? `${UI_RADIUS.control}px` : uiSize(UI_RADIUS.control - 1),
          border: touch
            ? selected
              ? `1px solid ${tokens.accent.softBorder}`
              : UI_BORDER.subtle
            : "1px solid transparent",
          bgcolor: touch
            ? selected
              ? tokens.accent.softBg
              : tokens.surface.panel
            : selected
              ? tokens.surface.selected
              : "transparent",
          ...(!touch && !disabled ? uiHoverRow(tokens, selected) : {}),
          ...(!touch
            ? {
                "&&:has(input:focus-visible), &&:has(.Mui-focusVisible)": {
                  ...uiFocusItemSx(true),
                  bgcolor: tokens.accent.softBg,
                },
              }
            : {}),
          "& .MuiFormControlLabel-label": { flex: 1, minWidth: 0 },
          "& .MuiRadio-root, & .MuiCheckbox-root": {
            p: 0,
            flexShrink: 0,
            alignSelf: "flex-start",
            height: touch ? "1.43em" : uiSize(17.5),
            color: tokens.text.muted,
            "&.Mui-checked": { color: disabled ? tokens.text.muted : tokens.accent.fg },
            "&.Mui-disabled": { color: tokens.text.muted },
            "& .MuiSvgIcon-root": { fontSize: markSize, width: markSize, height: markSize },
          },
          "& input:focus": { boxShadow: "none", outline: "none" },
        }}
      />
      {option.preview ? <Preview preview={option.preview} density={density} /> : null}
    </Box>
  );
}
