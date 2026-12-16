import { cssTint, tokenVar } from "../ui/themes/variables";
import { ButtonBase, type SxProps, type Theme } from "@mui/material";
import { forwardRef, type ReactNode } from "react";
import { HintTooltip } from "../HintTooltip";
import { Keycap, UI_RADIUS, UI_ICON, UI_CHIP_LABEL, uiSize, uiHitSlop, useUiTokens } from "../ui";
import { desktopLeaderLabel, DESKTOP_WORKSPACE_PREFIX } from "./commands/workspaceShortcuts";

/**
 * Sx for a bar of sidebar entries: when the bar is narrower than `fitRem`
 * (everything scales with the global font size, so the fit is in rem) the
 * entries keep their glyphs and drop their slots instead of being clipped.
 */
export function sidebarSlotFitSx(fitRem: number) {
  return {
    containerType: "inline-size",
    [`@container (max-width: ${String(fitRem)}rem)`]: {
      "& .matrix-sidebar-slot": { display: "none !important" },
    },
  } as const;
}

/** `Mod+K → S → S` → `SS`: the leader path a slot draws. */
function leaderPath(shortcut: string): string {
  const [prefix, ...strokes] = shortcut.split(" → ");
  return prefix === DESKTOP_WORKSPACE_PREFIX ? strokes.join("") : shortcut;
}

/**
 * One entry of the Desktop Sessions bars (VS Code's activity bar on top and
 * its view title bar) or of the collapsed Sessions rail. It is the same
 * control as a pane header's fold button: a semantic glyph and its
 * leader slot side by side in a 24px framed chip, so every entry, the fold
 * included, shares one height, one gap and one keycap. All of it is sized in
 * `uiSize` units and follows the global font size.
 */
export const DesktopSidebarAction = forwardRef<HTMLButtonElement, {
  label: string;
  shortcut: string;
  onClick: () => void;
  disabled?: boolean | undefined;
  /** Tooltip detail, for example why the action is unavailable. */
  detail?: ReactNode | undefined;
  placement?: "bottom" | "right" | undefined;
  /** The view the bar is showing: VS Code's active activity item. */
  active?: boolean | undefined;
  sx?: SxProps<Theme> | undefined;
  children: ReactNode;
} & Record<`data-${string}`, string | undefined>>(function DesktopSidebarAction(
  {
    label,
    shortcut,
    onClick,
    disabled = false,
    detail,
    placement = "bottom",
    active = false,
    sx,
    children,
    ...data
  },
  ref,
): React.JSX.Element {
  const tokens = useUiTokens();
  return (
    <HintTooltip
      title={label}
      shortcut={shortcut}
      detail={detail}
      placement={placement}
      enterDelay={350}
    >
      {/* A disabled button fires no pointer events; the span keeps the hint. */}
      <span style={{ display: "inline-flex", flexShrink: 0 }}>
        <ButtonBase
          {...data}
          ref={ref}
          data-ui-chrome-action="neutral"
          aria-label={label}
          aria-keyshortcuts={shortcut}
          aria-current={active ? "page" : undefined}
          disabled={disabled}
          // Keep focus where it was: these act on the workspace, not on
          // themselves, exactly like their leader keys.
          onMouseDown={(event): void => event.preventDefault()}
          onClick={onClick}
          sx={[
            {
              position: "relative",
              height: uiSize(24),
              ...uiHitSlop(24),
              minWidth: uiSize(24),
              pl: uiSize(6),
              pr: uiSize(3),
              gap: uiSize(4),
              flexShrink: 0,
              ...UI_CHIP_LABEL,
              borderRadius: `${UI_RADIUS.control}px`,
              color: active ? tokens.accent.fg : tokens.text.secondary,
              bgcolor: active ? tokens.accent.softBg : tokens.surface.panel,
              border: 1,
              borderColor: active ? tokens.accent.softBorder : tokens.border.subtle,
              WebkitAppRegion: "no-drag",
              transition: "background-color 120ms ease, border-color 120ms ease, color 120ms ease",
              "& > .MuiSvgIcon-root": {
                fontSize: UI_ICON.sm,
                width: UI_ICON.sm,
                height: UI_ICON.sm,
                ...(active ? { color: "primary.main" } : {}),
              },
              "&:hover": {
                color: "text.primary",
                bgcolor: active ? tokens.accent.softBg : tokens.surface.hover,
                borderColor: active ? tokens.accent.softBorder : tokens.border.strong,
              },
              "&.Mui-disabled": { color: "text.disabled" },
              "&.Mui-focusVisible": {
                borderColor: "primary.main",
                boxShadow: `0 0 0 2px ${cssTint(tokenVar("accent.solid"), 0.16)}`,
              },
            },
            ...(Array.isArray(sx) ? sx : [sx]),
          ]}
        >
          {children}
          {/* A host too narrow for every slot at a large font size hides the
              slots (SIDEBAR_SLOT_FIT) rather than clip its entries; the
              tooltip, which-key and the palette still name every key. */}
          <span className="matrix-sidebar-slot" style={{ display: "inline-flex" }}>
            <Keycap
              keys={desktopLeaderLabel(leaderPath(shortcut))}
              size="xs"
              state={disabled ? "inactive" : active ? "active" : "available"}
            />
          </span>
        </ButtonBase>
      </span>
    </HintTooltip>
  );
});
