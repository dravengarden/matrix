import { serviceMark } from "../service/serviceFunctions";
import { uiSize, UI_ICON, UI_TYPE, UI_WEIGHT, UI_RADIUS } from "../ui/tokens/designTokens";
import { tokenVar } from "../ui/themes/variables";
import { Close, PushPin, TabOutlined } from "@mui/icons-material";
import { Box, Divider, ListItemText, Menu, MenuItem } from "@mui/material";
import { type ReactNode, useRef } from "react";
import { HintTooltip } from "../HintTooltip";
import { ShortcutKeycap } from "../ShortcutKeycap";
import { ChromeAction } from "../ui";
import { LeaderKeycap } from "./commands/DesktopKeycap";
import {
  DESKTOP_TAB_GROUP,
  DESKTOP_TAB_KEYS,
  DESKTOP_WORKSPACE_KEYS,
  desktopLeaderLabel,
} from "./commands/workspaceShortcuts";
import type { DesktopTabCloseScope } from "./workspaceTabs";

export interface DesktopTabItemView {
  readonly key: string;
  readonly kind: "session" | "draft" | "pinned_doc" | "evals" | "browser";
  readonly title: string;
  readonly leading: ReactNode;
  readonly pinned: boolean;
  readonly preview: boolean;
}

export interface TabMenuAnchor {
  readonly key: string;
  readonly left: number;
  readonly top: number;
}

export interface TabStripMenuActions {
  close: (key: string | null, scope: DesktopTabCloseScope) => void;
  pin: (key: string | null) => void;
  keep: (key: string | null) => void;
  move?: (key: string | null, delta: number) => void;
  reopen: () => void;
  canReopen: () => boolean;
}

export const DESKTOP_TAB_MIN_WIDTH = 108;
export const DESKTOP_TAB_ACTIVE_MIN_WIDTH = 148;
export const DESKTOP_TAB_MAX_WIDTH = 320;
export const DESKTOP_TAB_PINNED_MAX_WIDTH = 240;

export interface DesktopTabWidthAllocation {
  readonly width: number;
  readonly maxWidth: number;
  readonly compressed: boolean;
}

/** A raised active card against the quiet, recessed tab rail. Both production
 * and the presentational strip share the same dynamic-adaptive geometry: tabs
 * expand up to an aesthetic visual ceiling when space is ample so full titles
 * remain legible, and compress smoothly down to their readable floor as more
 * tabs open. */
export function desktopTabCardSx(
  pinned: boolean,
  selected: boolean,
  allocation?: DesktopTabWidthAllocation | undefined,
) {
  const floor = selected ? DESKTOP_TAB_ACTIVE_MIN_WIDTH : DESKTOP_TAB_MIN_WIDTH;
  const fallbackCap = pinned ? DESKTOP_TAB_PINNED_MAX_WIDTH : DESKTOP_TAB_MAX_WIDTH;
  const widthStyles = allocation
    ? allocation.compressed
      ? {
          flex: `0 1 ${uiSize(allocation.width)}`,
          width: uiSize(allocation.width),
          minWidth: uiSize(Math.min(allocation.width, floor)),
          maxWidth: uiSize(allocation.width),
        }
      : {
          flex: "0 1 auto",
          minWidth: uiSize(Math.min(allocation.width, DESKTOP_TAB_MIN_WIDTH)),
          maxWidth: uiSize(allocation.maxWidth),
        }
    : {
        flex: "0 1 auto",
        minWidth: uiSize(floor),
        maxWidth: uiSize(fallbackCap),
      };
  return {
    position: "relative",
    display: "flex",
    alignItems: "center",
    gap: uiSize(5),
    height: `min(${uiSize(26)}, calc(100% - ${uiSize(4)}))`,
    ...widthStyles,
    boxSizing: "border-box",
    pl: uiSize(7),
    pr: uiSize(4),
    borderRadius: `${UI_RADIUS.inset}px`,
    border: `1px solid ${selected ? tokenVar("border.strong") : "transparent"}`,
    bgcolor: selected ? tokenVar("surface.panel") : "transparent",
    boxShadow: selected ? tokenVar("shadow.control") : "none",
    cursor: "pointer",
    userSelect: "none",
    fontSize: UI_TYPE.sm,
    fontWeight: selected ? UI_WEIGHT.strong : UI_WEIGHT.medium,
    color: selected ? tokenVar("text.primary") : tokenVar("text.secondary"),
    "&:hover": {
      bgcolor: selected ? tokenVar("surface.panel") : tokenVar("element.hover"),
      color: tokenVar("text.primary"),
    },
    "&:hover [data-desktop-tab-close], &:focus-within [data-desktop-tab-close]": {
      display: "inline-flex",
    },
  } as const;
}

export function TabStripActionsButton({
  disabled,
  onOpenMenu,
}: {
  disabled: boolean;
  onOpenMenu: (rect: DOMRect) => void;
}): React.JSX.Element {
  const anchor = useRef<HTMLSpanElement>(null);
  const shortcut = desktopLeaderLabel(DESKTOP_TAB_GROUP);
  const hint = `Tab actions (${shortcut})`;
  return (
    <HintTooltip title={hint} enterDelay={350}>
      <Box
        component="span"
        ref={anchor}
        data-desktop-tab-actions
        data-desktop-item={disabled ? undefined : "tabs-group"}
        tabIndex={disabled ? undefined : -1}
        onFocus={(event) => {
          if (event.target === event.currentTarget)
            anchor.current?.querySelector("button")?.focus({ preventScroll: true });
        }}
        onClick={(event) => {
          // The labelled anchor remains the tab-strip item/automation target;
          // the shared chip owns its actual native button.
          if (!disabled && event.target === event.currentTarget)
            anchor.current?.querySelector("button")?.click();
        }}
        sx={{ display: "inline-flex", flexShrink: 0 }}
      >
        <ChromeAction
          label="Tab actions"
          shortcut={shortcut}
          icon={<TabOutlined />}
          dropdown
          disabled={disabled}
          nativeTitle={false}
          onClick={() => {
            if (anchor.current) onOpenMenu(anchor.current.getBoundingClientRect());
          }}
        />
      </Box>
    </HintTooltip>
  );
}

export function TabStripContextMenu({
  menu,
  items,
  currentKey,
  actions,
  onClose,
  onRename,
}: {
  menu: TabMenuAnchor | null;
  items: readonly DesktopTabItemView[];
  currentKey: string | null;
  actions: TabStripMenuActions;
  onClose: () => void;
  onRename: (key: string) => void;
}): React.JSX.Element | null {
  const shown = useRef<TabMenuAnchor | null>(null);
  if (menu) shown.current = menu;
  const menuKey = shown.current?.key ?? "";
  const menuItem = items.find((item) => item.key === menuKey);
  const menuIndex = items.findIndex((item) => item.key === menuKey);
  if (menu === null || menuItem === undefined) return null;
  const unpinnedBeside = (from: number, to: number): boolean =>
    items.slice(from, to).some((item) => !item.pinned);
  const run = (action: () => void) => (): void => {
    onClose();
    action();
  };
  const slot = (key: string, group: string = DESKTOP_TAB_GROUP): React.JSX.Element | null =>
    menuKey === currentKey ? (
      <ShortcutKeycap
        keyLabel={desktopLeaderLabel(`${group}${key}`)}
        variant="global"
        sx={{ ml: uiSize(15.6) }}
      />
    ) : null;
  return (
    <Menu
      open
      onClose={onClose}
      anchorReference="anchorPosition"
      anchorPosition={{ left: menu.left, top: menu.top }}
      slotProps={{ list: { dense: true } }}
    >
      <MenuItem
        disabled={items.length < 2 || menuItem.pinned}
        onClick={run(() => actions.close(menuKey, "one"))}
      >
        <ListItemText>Close</ListItemText>
        {slot(DESKTOP_TAB_KEYS.close)}
      </MenuItem>
      <MenuItem
        disabled={!unpinnedBeside(0, menuIndex) && !unpinnedBeside(menuIndex + 1, items.length)}
        onClick={run(() => actions.close(menuKey, "others"))}
      >
        <ListItemText>Close Others</ListItemText>
        {slot(DESKTOP_TAB_KEYS.closeOthers)}
      </MenuItem>
      <MenuItem
        disabled={!unpinnedBeside(menuIndex + 1, items.length)}
        onClick={run(() => actions.close(menuKey, "right"))}
      >
        <ListItemText>Close to the Right</ListItemText>
        {slot(DESKTOP_TAB_KEYS.closeRight)}
      </MenuItem>
      <MenuItem
        disabled={!unpinnedBeside(0, menuIndex)}
        onClick={run(() => actions.close(menuKey, "left"))}
      >
        <ListItemText>Close to the Left</ListItemText>
        {slot(DESKTOP_TAB_KEYS.closeLeft)}
      </MenuItem>
      <MenuItem
        disabled={!unpinnedBeside(0, items.length) || items.length < 2}
        onClick={run(() => actions.close(menuKey, "all"))}
      >
        <ListItemText>Close All</ListItemText>
        {slot(DESKTOP_TAB_KEYS.closeAll)}
      </MenuItem>
      <Divider />
      <MenuItem onClick={run(() => actions.pin(menuKey))}>
        <ListItemText>{menuItem.pinned ? "Unpin" : "Pin"}</ListItemText>
        {slot(DESKTOP_WORKSPACE_KEYS.pinTab, "")}
      </MenuItem>
      {menuItem.preview && (
        <MenuItem onClick={run(() => actions.keep(menuKey))}>
          <ListItemText>Keep Open</ListItemText>
          {slot(DESKTOP_TAB_KEYS.keep)}
        </MenuItem>
      )}
      <MenuItem disabled={!actions.canReopen()} onClick={run(actions.reopen)}>
        <ListItemText>Reopen Closed Tab</ListItemText>
        <ShortcutKeycap
          keyLabel={desktopLeaderLabel(`${DESKTOP_TAB_GROUP}${DESKTOP_TAB_KEYS.reopen}`)}
          variant="global"
          sx={{ ml: uiSize(15.6) }}
        />
      </MenuItem>
      {actions.move && (
        <MenuItem disabled={menuIndex === 0} onClick={run(() => actions.move?.(menuKey, -1))}>
          <ListItemText>Move Left</ListItemText>
          {slot(DESKTOP_TAB_KEYS.moveLeft)}
        </MenuItem>
      )}
      {actions.move && (
        <MenuItem
          disabled={menuIndex === items.length - 1}
          onClick={run(() => actions.move?.(menuKey, 1))}
        >
          <ListItemText>Move Right</ListItemText>
          {slot(DESKTOP_TAB_KEYS.moveRight)}
        </MenuItem>
      )}
      {(menuItem.kind === "session" || menuItem.kind === "draft") && <Divider />}
      {(menuItem.kind === "session" || menuItem.kind === "draft") && (
        <MenuItem {...serviceMark("session.rename", menuKey)} onClick={run(() => onRename(menuKey))}>
          <ListItemText>Rename…</ListItemText>
        </MenuItem>
      )}
    </Menu>
  );
}

function DesktopTabPill({
  item,
  index,
  selected,
  leaderDigitsVisible,
  onOpen,
  onClose,
  onTogglePin,
  onKeep,
}: {
  item: DesktopTabItemView;
  index: number;
  selected: boolean;
  leaderDigitsVisible: boolean;
  onOpen: (key: string) => void;
  onClose?: ((key: string) => void) | undefined;
  onTogglePin?: ((key: string) => void) | undefined;
  onKeep?: ((key: string) => void) | undefined;
}): React.JSX.Element {
  return (
    <HintTooltip
      title={item.preview ? `${item.title} (preview — double-click to keep)` : item.title}
      enterDelay={450}
    >
      <Box
        role="tab"
        aria-selected={selected}
        tabIndex={-1}
        data-desktop-tab={item.key}
        data-desktop-tab-digit={index < 10 ? String((index + 1) % 10) : undefined}
        data-desktop-tab-state={item.pinned ? "pinned" : item.preview ? "preview" : "kept"}
        onClick={(): void => {
          if (!selected) onOpen(item.key);
        }}
        onDoubleClick={(): void => onKeep?.(item.key)}
        sx={desktopTabCardSx(item.pinned, selected)}
      >
        <Box
          component="span"
          sx={{
            display: "inline-flex",
            alignItems: "center",
            gap: uiSize(2.6),
            flexShrink: 0,
            "& [data-desktop-tab-icon]": { fontSize: UI_ICON.xs },
          }}
        >
          {item.leading}
        </Box>
        <Box
          component="span"
          sx={{
            flex: 1,
            minWidth: 0,
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
            fontStyle: item.preview ? "italic" : "normal",
          }}
        >
          {item.title}
        </Box>
        {index < 10 && leaderDigitsVisible && <LeaderKeycap leaderKey={String((index + 1) % 10)} />}
        {(item.pinned ? onTogglePin : selected && onClose) && (
          <Box
            component="button"
            type="button"
            data-desktop-tab-close
            aria-label={item.pinned ? `Unpin ${item.title}` : `Close ${item.title}`}
            tabIndex={-1}
            onClick={(event): void => {
              event.stopPropagation();
              if (item.pinned) onTogglePin?.(item.key);
              else onClose?.(item.key);
            }}
            sx={{
              display: item.pinned || selected ? "inline-flex" : "none",
              alignItems: "center",
              justifyContent: "center",
              flexShrink: 0,
              width: uiSize(18),
              height: uiSize(18),
              p: 0,
              border: 0,
              borderRadius: `${UI_RADIUS.tail}px`,
              bgcolor: "transparent",
              color: "inherit",
              cursor: "pointer",
              opacity: item.pinned ? 0.7 : 1,
              "&:hover": { bgcolor: "action.selected", opacity: 1 },
              "& .MuiSvgIcon-root": { fontSize: UI_ICON.xs },
            }}
          >
            {item.pinned ? <PushPin /> : <Close />}
          </Box>
        )}
      </Box>
    </HintTooltip>
  );
}

/** Pure presentational Desktop tab strip for Storybook and interactive prototypes. */
export function DesktopTabStripView({
  items,
  currentKey,
  leaderDigitsVisible = true,
  onOpen,
  onClose,
  onTogglePin,
  onKeep,
  height = uiSize(32),
}: {
  items: readonly DesktopTabItemView[];
  currentKey: string | null;
  leaderDigitsVisible?: boolean;
  onOpen: (key: string) => void;
  onClose?: (key: string) => void;
  onTogglePin?: (key: string) => void;
  onKeep?: (key: string) => void;
  height?: string;
}): React.JSX.Element {
  return (
    <Box
      role="tablist"
      aria-label="Open tabs"
      sx={{
        display: "flex",
        alignItems: "center",
        height,
        minHeight: height,
        px: uiSize(5.2),
        gap: uiSize(3),
        overflowX: "auto",
        borderBottom: 1,
        borderColor: "divider",
        bgcolor: tokenVar("surface.subtle"),
        scrollbarWidth: "none",
        "&::-webkit-scrollbar": { display: "none" },
      }}
    >
      {items.map((item, index) => (
        <DesktopTabPill
          key={item.key}
          item={item}
          index={index}
          selected={item.key === currentKey}
          leaderDigitsVisible={leaderDigitsVisible}
          onOpen={onOpen}
          onClose={items.length > 1 ? onClose : undefined}
          onTogglePin={onTogglePin}
          onKeep={onKeep}
        />
      ))}
    </Box>
  );
}
