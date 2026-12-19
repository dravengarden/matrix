import { presentUiResponse } from "@cowboy/app-shell";
import { Box, ButtonBase, Popover, type SxProps, type Theme } from "@mui/material";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import {
  UI_FONT_FAMILY,
  UI_ICON,
  UI_RADIUS,
  type MatrixUiTokens,
  type UiTone,
  uiHitSlop,
  uiSize,
  UI_TYPE,
  UI_WEIGHT,
} from "../tokens/designTokens";
import { DropdownCaret } from "../primitives/DropdownCaret";
import { Keycap } from "../primitives/Keycap";
import {
  UI_FOCUS_ITEM_GUTTER,
  uiFocusControlChromeSx,
  uiFocusItemSx,
  uiFocusSurfaceSx,
} from "../primitives/focusStyles";
import { LoadingMark, StatusDot } from "../primitives/StatusBadge";
import { StatusGlyph, glyphStatusFromWord } from "../primitives/StatusGlyph";
import { ChromeAction } from "./ChromeAction";
import { AddRounded } from "@mui/icons-material";
import { useUiTokens } from "../primitives/useUiTokens";
import { uiHoverControl, uiHoverGhost, uiHoverRow } from "../primitives/hoverStyles";
import { useUiScale } from "../primitives/useUiScale";
import {
  computeAdaptiveTabLayout,
  TAB_LAYOUT_BOUNDS,
  type TabWidthSpec,
} from "./tabStripLayout";

export interface TabStripItem {
  readonly id: string;
  readonly label: string;
  readonly icon?: ReactNode | undefined;
  /**
   * Status or count. Counts (`"2"`) render as a quiet number; words
   * (`"Doing"`, `"Done"`, `"Fork"`) never render as text — the status is the
   * leading glyph (animated while `running`) tinted by `badgeTone`, and the
   * word goes to the tooltip (FOCUS.md "Status is a glyph").
   */
  readonly badge?: string | undefined;
  readonly badgeTone?: UiTone | undefined;
  readonly statusTone?: UiTone | undefined;
  readonly running?: boolean | undefined;
  readonly pinned?: boolean | undefined;
  readonly preview?: boolean | undefined;
  readonly dirty?: boolean | undefined;
  readonly shortcut?: string | undefined;
  readonly closable?: boolean | undefined;
}

export interface TabStripProps {
  level?: "t1" | "t2" | undefined;
  items: readonly TabStripItem[];
  activeId: string;
  onSelect: (id: string) => void;
  onClose?: ((id: string) => void) | undefined;
  /** Optional HTML5 drag-start hook (e.g. Track 4: drag T2 tab to Split Right). */
  onTabDragStart?: ((id: string, event: React.DragEvent) => void) | undefined;
  overflowCount?: number | undefined;
  overflowShortcut?: string | undefined;
  onOverflowClick?: (() => void) | undefined;
  onAdd?: (() => void) | undefined;
  addLabel?: string | undefined;
  /** Leader slot drawn on the add control (every control shows its key). */
  addShortcut?: string | undefined;
  trailing?: ReactNode | undefined;
  sx?: SxProps<Theme> | undefined;
}

/**
 * Room for the tabs, in design px (L50): measured CSS px divided by the font
 * scale, so `tabStripLayout`'s floors and caps (design px) mean the same at
 * 50% and 100% and the strip overflows into `+N` at the same tab count.
 */
function useAvailableTabWidth(
  rootRef: React.RefObject<HTMLDivElement | null>,
  trailingRef: React.RefObject<HTMLDivElement | null>,
  hasAdd: boolean,
  scale: number,
): number {
  const [width, setWidth] = useState(0);

  const measure = useCallback(() => {
    const root = rootRef.current;
    if (!root) return;
    const rootW = root.clientWidth / scale;
    const trailingW = (trailingRef.current?.offsetWidth ?? 0) / scale;
    const addW = hasAdd ? 58 : 0;
    const reserve = (trailingW > 0 ? trailingW + 8 : 0) + addW + 4;
    const next = Math.max(0, rootW - reserve);
    setWidth((prev) => (Math.abs(prev - next) <= 1 ? prev : next));
  }, [hasAdd, rootRef, trailingRef, scale]);

  useEffect(() => {
    measure();
    const root = rootRef.current;
    if (!root || typeof ResizeObserver === "undefined") return undefined;
    const observer = new ResizeObserver(() => measure());
    observer.observe(root);
    if (trailingRef.current) observer.observe(trailingRef.current);
    return () => observer.disconnect();
  }, [measure, rootRef, trailingRef]);

  return width;
}

const isCountBadge = (badge: string | undefined): badge is string =>
  Boolean(badge && /^\d+$/.test(badge));

function TabCount({ count, tokens }: { count: string; tokens: MatrixUiTokens }): React.JSX.Element {
  return (
    <Box
      component="span"
      sx={{
        fontFamily: UI_FONT_FAMILY.mono,
        fontSize: UI_TYPE.xs,
        fontWeight: UI_WEIGHT.strong,
        fontVariantNumeric: "tabular-nums",
        color: tokens.text.muted,
        flexShrink: 0,
      }}
    >
      {count}
    </Box>
  );
}

function TabStripTab({
  item,
  active,
  isT1,
  compact,
  allocatedWidth,
  maxWidth,
  compressed,
  tokens,
  onSelect,
  onClose,
  onDragStart,
}: {
  item: TabStripItem;
  active: boolean;
  isT1: boolean;
  compact: boolean;
  allocatedWidth: number;
  maxWidth: number;
  compressed: boolean;
  tokens: MatrixUiTokens;
  onSelect: (id: string) => void;
  onClose: ((id: string) => void) | undefined;
  onDragStart: ((id: string, event: React.DragEvent) => void) | undefined;
}): React.JSX.Element {
  // Only the selected (active) tab displays inline close `×`, saving horizontal
  // space across inactive tabs. Inactive tabs remain closeable via middle-click
  // or the overflow menu.
  const showInlineClose = Boolean(active && item.closable && onClose);

  const status =
    item.badge && !isCountBadge(item.badge) ? item.badge : item.running ? "Running" : undefined;
  const detail = [status, item.preview ? "Preview" : undefined, item.pinned ? "Pinned" : undefined]
    .filter(Boolean)
    .join(" · ");

  return (
    <Box
      data-ui-tab={item.id}
      data-ui-active={active ? "true" : undefined}
      draggable={Boolean(onDragStart)}
      onDragStart={onDragStart ? (e) => onDragStart(item.id, e) : undefined}
      onAuxClick={(e) => {
        if (e.button === 1 && item.closable && onClose) {
          e.preventDefault();
          onClose(item.id);
        }
      }}
      sx={{
        position: "relative",
        display: "inline-flex",
        alignItems: "center",
        flexShrink: 0,
        boxSizing: "border-box",
        height: isT1 ? uiSize(26) : uiSize(27),
        // Allocations are design px (tabStripLayout), so they follow the scale.
        // When uncompressed (ample space), let tabs size to their natural DOM
        // width up to `maxWidth` so font-metric variance never forces false
        // ellipsis; when compressed, lock to the exact allocated budget.
        width: allocatedWidth > 0 && compressed ? uiSize(allocatedWidth) : undefined,
        maxWidth:
          allocatedWidth > 0
            ? uiSize(compressed ? allocatedWidth : maxWidth)
            : uiSize(
                item.pinned
                  ? TAB_LAYOUT_BOUNDS[isT1 ? "t1" : "t2"].pinnedMaxWideCap
                  : TAB_LAYOUT_BOUNDS[isT1 ? "t1" : "t2"].maxWideCap,
              ),
        overflow: "hidden",
        borderRadius: `${String(UI_RADIUS.inset)}px`,
        bgcolor: active ? tokens.surface.selected : "transparent",
        border: "1px solid transparent",
        ...uiHoverRow(tokens, active),
      }}
    >
      <ButtonBase
        role="tab"
        aria-selected={active}
        title={detail ? `${item.label} · ${detail}` : item.label}
        onClick={() => onSelect(item.id)}
        sx={{
          flex: 1,
          display: "inline-flex",
          alignItems: "center",
          justifyContent: "flex-start",
          gap: compact ? uiSize(5) : uiSize(6),
          height: "100%",
          pl: compact ? uiSize(7) : uiSize(8),
          pr: showInlineClose ? uiSize(3) : compact ? uiSize(7) : uiSize(8),
          minWidth: 0,
          overflow: "hidden",
          borderRadius: "inherit",
          color: active ? tokens.text.primary : tokens.text.secondary,
          ...uiFocusControlChromeSx(true),
        }}
      >
        <TabLabel {...{ item, active, tokens }} />
      </ButtonBase>
      {showInlineClose && onClose ? (
        <ButtonBase
          data-ui-tab-close={item.id}
          aria-label={`Close ${item.label}`}
          onClick={() => onClose(item.id)}
          sx={{
            width: uiSize(18),
            height: uiSize(18),
            // L36 hit without growing the tab; no sideways slop over the keycap.
            ...uiHitSlop(18, "block"),
            mr: uiSize(3),
            borderRadius: "4px",
            color: tokens.text.muted,
            fontSize: UI_TYPE.sm,
            flexShrink: 0,
            ...uiHoverGhost(tokens),
            ...uiFocusControlChromeSx(true),
          }}
        >
          ×
        </ButtonBase>
      ) : null}
    </Box>
  );
}

function TabOverflowMenu({
  anchorEl,
  items,
  activeId,
  tokens,
  onSelect,
  onCloseTab,
  onDismiss,
}: {
  anchorEl: HTMLElement | null;
  items: readonly TabStripItem[];
  activeId: string;
  tokens: MatrixUiTokens;
  onSelect: (id: string) => void;
  onCloseTab: ((id: string) => void) | undefined;
  onDismiss: () => void;
}): React.JSX.Element {
  return (
    <Popover
      open={Boolean(anchorEl)}
      anchorEl={anchorEl}
      onClose={onDismiss}
      anchorOrigin={{ vertical: "bottom", horizontal: "right" }}
      transformOrigin={{ vertical: "top", horizontal: "right" }}
      slotProps={{
        root: { "data-ui-exclusive-layer": "" } as Record<string, unknown>,
        paper: {
          "data-ui-tab-overflow-menu": "true",
          sx: {
            mt: uiSize(4),
            minWidth: uiSize(220),
            maxWidth: uiSize(300),
            maxHeight: uiSize(340),
            p: UI_FOCUS_ITEM_GUTTER,
            borderRadius: `${String(UI_RADIUS.panel)}px`,
            bgcolor: tokens.surface.panel,
            ...uiFocusSurfaceSx(),
            backgroundImage: "none",
          },
        } as Record<string, unknown>,
      }}
    >
      <Box
        role="menu"
        aria-label="More tabs"
        data-desktop-option-list
        tabIndex={-1}
        sx={{ display: "flex", flexDirection: "column", gap: "2px" }}
      >
        {items.map((item) => {
          const active = item.id === activeId;
          return (
            <Box
              key={item.id}
              sx={{
                display: "flex",
                alignItems: "center",
                gap: uiSize(4),
                borderRadius: `${String(UI_RADIUS.inset)}px`,
                bgcolor: active ? tokens.accent.softBg : "transparent",
                ...uiHoverRow(tokens, active),
              }}
            >
              <ButtonBase
                role="menuitem"
                title={item.label}
                onClick={() => {
                  onSelect(item.id);
                  onDismiss();
                }}
                sx={{
                  flex: 1,
                  minWidth: 0,
                  display: "flex",
                  alignItems: "center",
                  gap: uiSize(7),
                  px: uiSize(8),
                  py: uiSize(6),
                  justifyContent: "flex-start",
                  textAlign: "left",
                  borderRadius: "inherit",
                  color: active ? tokens.accent.fg : tokens.text.primary,
                  ...uiFocusItemSx(false, false),
                  "&:focus-visible, &.Mui-focusVisible": uiFocusItemSx(),
                }}
              >
                {item.running ? (
                  <LoadingMark tone="accent" size={11} />
                ) : item.statusTone ? (
                  <StatusDot tone={item.statusTone} size={6} />
                ) : item.icon ? (
                  <Box
                    component="span"
                    sx={{
                      display: "inline-flex",
                      fontSize: UI_ICON.sm,
                      flexShrink: 0,
                      "& .MuiSvgIcon-root": { fontSize: "inherit" },
                    }}
                  >
                    {item.icon}
                  </Box>
                ) : null}
                <Box
                  component="span"
                  sx={{
                    flex: 1,
                    minWidth: 0,
                    fontSize: UI_TYPE.md,
                    fontWeight: active ? UI_WEIGHT.strong : UI_WEIGHT.medium,
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                >
                  {item.label}
                </Box>
                {isCountBadge(item.badge) ? <TabCount count={item.badge} tokens={tokens} /> : null}
                {item.shortcut ? (
                  <Keycap keys={item.shortcut} size="xs" state={active ? "active" : "available"} />
                ) : null}
              </ButtonBase>
              {item.closable && onCloseTab ? (
                <ButtonBase
                  role="menuitem"
                  aria-label={`Close ${item.label}`}
                  onClick={() => onCloseTab(item.id)}
                  sx={{
                    width: uiSize(22),
                    height: uiSize(22),
                    mr: uiSize(4),
                    borderRadius: `${String(UI_RADIUS.inset)}px`,
                    color: tokens.text.muted,
                    fontSize: UI_TYPE.md,
                    flexShrink: 0,
                    ...uiHoverGhost(tokens),
                    ...uiFocusControlChromeSx(true),
                  }}
                >
                  ×
                </ButtonBase>
              ) : null}
            </Box>
          );
        })}
      </Box>
    </Popover>
  );
}

function TabOverflowButton({
  level,
  totalOverflow,
  totalItems,
  shortcut,
  open,
  tokens,
  onClick,
}: {
  level: "t1" | "t2";
  totalOverflow: number;
  totalItems: number;
  shortcut?: string | undefined;
  open: boolean;
  tokens: MatrixUiTokens;
  onClick: (event: React.MouseEvent<HTMLButtonElement>) => void;
}): React.JSX.Element {
  return (
    <ButtonBase
      data-ui-tab-overflow={level}
      aria-label={`Show all ${String(totalItems)} tabs`}
      onClick={onClick}
      sx={{
        display: "inline-flex",
        alignItems: "center",
        gap: uiSize(4),
        height: uiSize(24),
        // L36: drawn as the 24px chip, hit as ≥ 28px — vertically only, it
        // sits right next to the tabs.
        ...uiHitSlop(24, "block"),
        px: uiSize(7),
        borderRadius: `${String(UI_RADIUS.inset)}px`,
        bgcolor: tokens.surface.panel,
        border: `1px solid ${tokens.border.subtle}`,
        color: tokens.text.secondary,
        fontFamily: UI_FONT_FAMILY.mono,
        fontSize: UI_TYPE.sm,
        fontWeight: UI_WEIGHT.strong,
        flexShrink: 0,
        ...uiHoverControl(tokens),
        ...uiFocusControlChromeSx(true),
      }}
    >
      <span>{`+${String(totalOverflow)}`}</span>
      {/* L68: `+N ▾ ␣WO` — the overflow list drops down in place, so it always
          carries the one caret, before the keycap. */}
      <DropdownCaret open={open} />
      {shortcut ? <Keycap keys={shortcut} size="xs" /> : null}
    </ButtonBase>
  );
}

/**
 * Unified T1 Workspace / T2 Heterogeneous Surface tab strip.
 *
 * Enforces the Adaptive Full-Width & Tight-Space contract:
 * - Wide screens grant tabs their intrinsic title width (longer titles breathe,
 *   short titles stay compact) and populate the full available width.
 * - Narrower screens compress tabs proportionally (protecting active tab legibility)
 *   before overflowing cleanly into `▾ +N` with zero half-clipped edge tabs.
 * - Only the selected (active) tab displays inline `×` to avoid wasting horizontal
 *   width on inactive tabs (middle-click & `+N` menu close any tab).
 */
export function TabStrip({
  level = "t2",
  items,
  activeId,
  onSelect,
  onClose,
  onTabDragStart,
  overflowCount = 0,
  overflowShortcut,
  onOverflowClick,
  onAdd,
  addLabel = "New tab",
  addShortcut = "␣WN",
  trailing,
  sx,
}: TabStripProps): React.JSX.Element {
  const tokens = useUiTokens();
  const isT1 = level === "t1";
  useLayoutEffect(() => { presentUiResponse("view"); }, [activeId]);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const trailingRef = useRef<HTMLDivElement | null>(null);
  const [menuAnchor, setMenuAnchor] = useState<HTMLElement | null>(null);

  const scale = useUiScale();
  const availableWidth = useAvailableTabWidth(rootRef, trailingRef, Boolean(onAdd), scale);
  const overflowBtnReserve = overflowShortcut ? 78 : 58;
  const effectiveBudget =
    overflowCount > 0 && availableWidth > 0
      ? Math.max(132, availableWidth - overflowBtnReserve - 4)
      : availableWidth;

  const widthSpecs = tabWidthSpecs(items, activeId, onClose);

  const layout = computeAdaptiveTabLayout({
    items: widthSpecs,
    availableWidth: effectiveBudget,
    level,
    overflowButtonWidth: overflowCount > 0 ? 0 : overflowBtnReserve,
    gap: 3,
  });

  const itemById = new Map(items.map((item) => [item.id, item]));
  const totalOverflow = overflowCount + layout.hiddenIds.length;

  return (
    <Box
      ref={rootRef}
      role="tablist"
      data-ui-tab-strip={level}
      data-ui-tab-compact={layout.compact ? "true" : undefined}
      sx={[
        {
          display: "flex",
          alignItems: "center",
          gap: uiSize(4),
          minWidth: 0,
          flex: 1,
          overflow: "hidden",
        },
        ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
      ]}
    >
      <Box
        data-ui-tab-track={level}
        sx={{
          display: "flex",
          alignItems: "center",
          gap: uiSize(3),
          flex: "0 1 auto",
          minWidth: 0,
          overflow: "hidden",
        }}
      >
        {layout.visible.map((alloc) => {
          const item = itemById.get(alloc.id);
          if (!item) return null;
          return (
            <TabStripTab
              key={item.id}
              item={item}
              active={item.id === activeId}
              isT1={isT1}
              compact={layout.compact}
              allocatedWidth={availableWidth > 0 ? alloc.width : 0}
              maxWidth={alloc.maxWidth}
              compressed={alloc.compressed}
              tokens={tokens}
              onSelect={onSelect}
              onClose={onClose}
              onDragStart={onTabDragStart}
            />
          );
        })}
      </Box>

      {totalOverflow > 0 ? (
        <TabOverflowButton
          level={level}
          totalOverflow={totalOverflow}
          totalItems={items.length + overflowCount}
          shortcut={overflowShortcut}
          open={Boolean(menuAnchor)}
          tokens={tokens}
          onClick={(e) => {
            if (onOverflowClick) onOverflowClick();
            else setMenuAnchor(e.currentTarget);
          }}
        />
      ) : null}

      {onAdd ? (
        <ChromeAction
          label={addLabel}
          icon={<AddRounded />}
          shortcut={addShortcut}
          onClick={onAdd}
        />
      ) : null}

      {trailing ? (
        <Box
          ref={trailingRef}
          sx={{
            ml: "auto",
            display: "inline-flex",
            alignItems: "center",
            gap: uiSize(4),
            flexShrink: 0,
          }}
        >
          {trailing}
        </Box>
      ) : null}

      {!onOverflowClick ? (
        <TabOverflowMenu
          anchorEl={menuAnchor}
          items={items}
          activeId={activeId}
          tokens={tokens}
          onSelect={onSelect}
          onCloseTab={onClose}
          onDismiss={() => setMenuAnchor(null)}
        />
      ) : null}
    </Box>
  );
}

function tabWidthSpecs(
  items: readonly TabStripItem[],
  activeId: TabStripProps["activeId"],
  onClose: TabStripProps["onClose"],
): TabWidthSpec[] {
  const widthSpecs: TabWidthSpec[] = items.map((item) => {
    const active = item.id === activeId;
    return {
      id: item.id,
      label: item.label,
      active,
      pinned: item.pinned,
      hasLeadingDot: Boolean(item.running || item.statusTone),
      hasIcon: Boolean(item.icon),
      hasDirty: Boolean(item.dirty),
      badge: isCountBadge(item.badge) ? item.badge : undefined,
      shortcut: item.shortcut,
      showClose: Boolean(active && item.closable && onClose),
    };
  });
  return widthSpecs;
}

function TabLabel({
  item,
  active,
  tokens,
}: {
  item: TabStripItem;
  active: boolean;
  tokens: MatrixUiTokens;
}) {
  const word =
    item.badge && !isCountBadge(item.badge) ? glyphStatusFromWord(item.badge) : undefined;
  const lifecycle = item.running
    ? "running"
    : word && word !== "fork" && word !== "spawned"
      ? word
      : undefined;
  const relation = word === "fork" || word === "spawned";
  return (
    <>
      {lifecycle ? (
        <Box component="span" sx={{ display: "inline-flex", pointerEvents: "none" }}>
          <StatusGlyph
            status={lifecycle}
            size={13}
            label={item.badge ? `${item.label} · ${item.badge}` : undefined}
          />
        </Box>
      ) : item.statusTone ? (
        <StatusDot tone={item.statusTone} size={6} />
      ) : null}
      {item.icon ? (
        <Box
          component="span"
          sx={{
            display: "inline-flex",
            alignItems: "center",
            fontSize: UI_ICON.sm,
            "& .MuiSvgIcon-root": { fontSize: "inherit" },
            // Relationship words (Fork, Spawned) tint the kind icon instead of a pill.
            color:
              relation && item.badgeTone
                ? tokens.tones[item.badgeTone].fg
                : active
                  ? tokens.accent.fg
                  : tokens.text.muted,
            flexShrink: 0,
          }}
        >
          {item.icon}
        </Box>
      ) : null}
      <Box
        component="span"
        sx={{
          flex: "1 1 auto",
          textAlign: "left",
          fontSize: UI_TYPE.md,
          fontWeight: active ? UI_WEIGHT.strong : UI_WEIGHT.medium,
          fontStyle: item.preview ? "italic" : "normal",
          overflow: "hidden",
          textOverflow: "ellipsis",
          whiteSpace: "nowrap",
          minWidth: 0,
        }}
      >
        {item.label}
      </Box>
      {item.dirty ? (
        <Box
          component="span"
          sx={{
            color: tokens.accent.fg,
            fontWeight: UI_WEIGHT.heading,
            fontSize: UI_TYPE.sm,
            flexShrink: 0,
          }}
        >
          •
        </Box>
      ) : null}
      {isCountBadge(item.badge) ? <TabCount count={item.badge} tokens={tokens} /> : null}
      {item.shortcut ? (
        // The full slot, also on compact tabs: a bare digit would read as a
        // region key and the leader spotlight (L67) could not reach the tab.
        <Keycap keys={item.shortcut} size="xs" state={active ? "active" : "available"} />
      ) : null}
    </>
  );
}
