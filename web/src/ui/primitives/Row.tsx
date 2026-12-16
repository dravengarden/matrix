import { Box, ButtonBase, type SxProps, type Theme } from "@mui/material";
import type { ReactNode } from "react";
import {
  UI_ICON,
  UI_RADIUS,
  UI_TOUCH_TARGET,
  type MatrixUiTokens,
  type UiDensity,
  uiSize,
  UI_TYPE,
  UI_WEIGHT,
} from "../tokens/designTokens";
import { FirstLineGlyph } from "./FirstLineGlyph";
import { uiFocusItemSx } from "./focusStyles";
import { uiHoverRow } from "./hoverStyles";
import { useUiTokens } from "./useUiTokens";

/** The title line the leading glyph aligns to (design px / line-height). */
const TITLE_PX = { desktop: 11.5, touch: 13.5 } as const;
const TITLE_LINE_HEIGHT = 1.3;

export type RowKind = "list" | "tree" | "kv";

export interface RowProps {
  kind?: RowKind | undefined;
  density?: UiDensity | undefined;
  leading?: ReactNode | undefined;
  title: ReactNode;
  subtitle?: ReactNode | undefined;
  trailing?: ReactNode | undefined;
  actions?: ReactNode | undefined;
  depth?: number | undefined;
  selected?: boolean | undefined;
  focused?: boolean | undefined;
  divided?: boolean | undefined;
  disabled?: boolean | undefined;
  onClick?: (() => void) | undefined;
  ariaLabel?: string | undefined;
  sx?: SxProps<Theme> | undefined;
}

function RowSlots({
  tokens,
  kind,
  isTouch,
  selected,
  leading,
  title,
  subtitle,
  trailing,
}: {
  tokens: MatrixUiTokens;
  kind: RowKind;
  isTouch: boolean;
  selected: boolean;
  leading: ReactNode | undefined;
  title: ReactNode;
  subtitle: ReactNode | undefined;
  trailing: ReactNode | undefined;
}): React.JSX.Element {
  return (
    <>
      {/* Leading glyph and text block centre in the row together; the glyph
          sits on the title line, never on the middle of a two-line block (D-07). */}
      <Box
        sx={{
          flex: 1,
          minWidth: 0,
          display: "flex",
          alignItems: "flex-start",
          gap: uiSize(8),
        }}
      >
        {leading ? (
          <FirstLineGlyph
            linePx={isTouch ? TITLE_PX.touch : TITLE_PX.desktop}
            lineHeight={TITLE_LINE_HEIGHT}
            sx={{
              color: selected ? tokens.accent.fg : tokens.text.secondary,
              // Keep the first-line height tied to the title, not the icon.
              "& .MuiSvgIcon-root": { fontSize: isTouch ? UI_ICON.md : UI_ICON.sm },
            }}
          >
            {leading}
          </FirstLineGlyph>
        ) : null}
        <Box
          sx={{
            flex: 1,
            minWidth: 0,
            display: "flex",
            flexDirection: "column",
            justifyContent: "center",
            gap: "2px",
            textAlign: "left",
          }}
        >
          <Box
            component="span"
            sx={{
              fontSize: isTouch ? UI_TYPE.lg : UI_TYPE.md,
              fontWeight: selected ? UI_WEIGHT.strong : UI_WEIGHT.medium,
              color: selected
                ? tokens.text.primary
                : kind === "kv"
                  ? tokens.text.secondary
                  : tokens.text.primary,
              lineHeight: TITLE_LINE_HEIGHT,
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
            }}
          >
            {title}
          </Box>
          {subtitle ? (
            <Box
              component="span"
              sx={{
                fontSize: isTouch ? UI_TYPE.md : UI_TYPE.sm,
                fontWeight: UI_WEIGHT.regular,
                color: tokens.text.muted,
                lineHeight: 1.25,
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {subtitle}
            </Box>
          ) : null}
        </Box>
      </Box>
      {trailing ? (
        <Box
          sx={{
            display: "inline-flex",
            alignItems: "center",
            gap: uiSize(6),
            flexShrink: 0,
            color: kind === "kv" ? tokens.text.primary : tokens.text.secondary,
            fontSize: UI_TYPE.md,
            fontVariantNumeric: "tabular-nums",
            // A bare trailing glyph uses the row's icon step. Composed
            // badges and controls in this slot retain their own glyph sizes.
            "& > .MuiSvgIcon-root": { fontSize: isTouch ? UI_ICON.md : UI_ICON.sm },
          }}
        >
          {trailing}
        </Box>
      ) : null}
    </>
  );
}

/**
 * Canonical composable Row primitive consolidating legacy InfoRow, DetailRow,
 * DesktopSettingsRow, AgentToolsRow, CallRow, PendingCallRow, BranchRow, and
 * Session rows while preserving distinct list, tree, and passive kv semantics.
 */
export function Row({
  kind = "list",
  density = "compact",
  leading,
  title,
  subtitle,
  trailing,
  actions,
  depth = 0,
  selected = false,
  focused = false,
  divided = false,
  disabled = false,
  onClick,
  ariaLabel,
  sx,
}: RowProps): React.JSX.Element {
  const tokens = useUiTokens();
  const isTouch = density === "touch";
  const isPassive = kind === "kv" || !onClick;
  const padLeft = 10 + (kind === "tree" ? depth * 14 : 0);
  const minHeight = isTouch
    ? `${String(UI_TOUCH_TARGET.frequent)}px`
    : density === "comfortable"
      ? uiSize(44)
      : subtitle
        ? uiSize(40)
        : uiSize(32); // L36: rows are ≥ 32 design px at every scale.

  const containerSx = {
    position: "relative",
    display: "flex",
    alignItems: "center",
    gap: uiSize(8),
    width: "100%",
    minWidth: 0,
    minHeight,
    boxSizing: "border-box",
    borderRadius: kind === "kv" ? `${String(UI_RADIUS.flush)}px` : `${String(UI_RADIUS.inset)}px`,
    bgcolor: focused ? tokens.accent.softBg : selected ? tokens.surface.selected : "transparent",
    borderBottom: divided ? `1px solid ${tokens.border.subtle}` : "none",
    opacity: disabled ? 0.45 : 1,
  };

  const slots = (
    <RowSlots
      tokens={tokens}
      kind={kind}
      isTouch={isTouch}
      selected={selected}
      leading={leading}
      title={title}
      subtitle={subtitle}
      trailing={trailing}
    />
  );

  if (isPassive) {
    return (
      <Box
        data-ui-row={kind}
        sx={[
          { ...containerSx, ...uiFocusItemSx(true, focused) },
          { pl: uiSize(padLeft), pr: uiSize(10), py: isTouch ? uiSize(8) : uiSize(5) },
          ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
        ]}
      >
        {slots}
        {actions ? (
          <Box sx={{ display: "inline-flex", alignItems: "center", gap: uiSize(4), flexShrink: 0 }}>
            {actions}
          </Box>
        ) : null}
      </Box>
    );
  }

  return (
    <Box
      data-ui-row={kind}
      data-ui-selected={selected ? "true" : undefined}
      data-ui-focused={focused ? "true" : undefined}
      sx={[
        containerSx,
        // A disabled Row owns a Box wrapper, so :disabled alone cannot gate it.
        ...(!disabled ? [uiHoverRow(tokens, selected || focused)] : []),
        uiFocusItemSx(true, focused),
        // The row, not its nested ButtonBase, owns the item perimeter.
        {
          "&:has(> button:focus-visible), &:has(> .Mui-focusVisible)": {
            ...uiFocusItemSx(true),
            bgcolor: tokens.accent.softBg,
          },
          "& > button:focus-visible, & > .Mui-focusVisible": {
            outline: "none",
            boxShadow: "none",
          },
        },
        ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
      ]}
    >
      <ButtonBase
        disabled={disabled}
        aria-label={ariaLabel}
        aria-current={selected ? "true" : undefined}
        onClick={onClick}
        sx={{
          flex: 1,
          minWidth: 0,
          minHeight,
          display: "flex",
          alignItems: "center",
          justifyContent: "flex-start",
          gap: uiSize(8),
          pl: uiSize(padLeft),
          pr: actions ? uiSize(4) : uiSize(10),
          py: isTouch ? uiSize(8) : uiSize(5),
          borderRadius: "inherit",
        }}
      >
        {slots}
      </ButtonBase>
      {actions ? (
        <Box
          sx={{
            display: "inline-flex",
            alignItems: "center",
            gap: uiSize(4),
            pr: uiSize(6),
            flexShrink: 0,
          }}
        >
          {actions}
        </Box>
      ) : null}
    </Box>
  );
}
