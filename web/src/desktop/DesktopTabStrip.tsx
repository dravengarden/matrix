import { RenameLabel, renameSlot, renameSlotSx } from "../rename/renameSlots";
import { tokenVar } from "../ui/themes/variables";
import { type MatrixUiTokens, UI_ICON, UI_RADIUS, uiSize } from "../ui/tokens/designTokens";
import {
  DESKTOP_TAB_ACTIVE_MIN_WIDTH,
  DESKTOP_TAB_MAX_WIDTH,
  DESKTOP_TAB_MIN_WIDTH,
  DESKTOP_TAB_PINNED_MAX_WIDTH,
  type DesktopTabWidthAllocation,
  desktopTabCardSx,
  type TabMenuAnchor as TabMenu,
  TabStripActionsButton,
  TabStripContextMenu,
} from "./DesktopTabStripMenus";
import { allocateVisibleTabWidths } from "../ui/workbench/tabStripLayout";
import { Box } from "@mui/material";
import { Close, PushPin } from "@mui/icons-material";
import {
  memo,
  type ReactNode,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { HintTooltip } from "../HintTooltip";
import { EntityTooltipWidget } from "../ui/tooltip";
import { SessionIdentityTooltip } from "../SessionRowTitle";
import { useSessionById, useSessionModelOption } from "../useSessionMetaStore";
import { DESKTOP_TOP_STRIP_HEIGHT } from "./DesktopEmbeddedControl";
import { useTabActions, useTabCommands } from "./shell/useDesktopTabActions";
import { LeaderKeycap } from "./commands/DesktopKeycap";
import { useDesktopLeaderOptional } from "./commands/leaderContext";
import { useDesktopCommand } from "./commands/DesktopCommandProvider";
import {
  DESKTOP_WORKSPACE_KEYS,
  desktopLeaderLabel,
  desktopLeaderSequence,
} from "./commands/workspaceShortcuts";
import { useUiScale } from "../ui/primitives/useUiScale";
import { useUiTokens } from "../ui/primitives/useUiTokens";
import { uiHoverGhost, uiHoverRow } from "../ui/primitives/hoverStyles";
import {
  DESKTOP_OPEN_TAB_OVERFLOW_EVENT,
  TabStripOverflowButton,
  TabStripOverflowEdges,
} from "./DesktopTabOverflowButton";
import {
  type DesktopTabSlots,
  MAX_VISIBLE_DESKTOP_TABS,
  partitionDesktopTabWorkingSet,
} from "./desktopTabWorkingSet";
import { type DesktopTab as StoredDesktopTab, useDesktopTabWorkingItems } from "./workspaceTabs";

const TAB_DRAG_TYPE = "application/x-cowboy-workspace-tab";
const TAB_LIMIT = MAX_VISIBLE_DESKTOP_TABS;
const TAB_GAP = 3;
// Keep the overflow and group buttons outside the scrolling tab rail.
const GROUP_RESERVE = 56;
const OVERFLOW_RESERVE = 88;

function useVisibleTabLimit(count: number) {
  const root = useRef<HTMLDivElement | null>(null);
  const scale = useUiScale();
  const [width, setWidth] = useState<number | null>(null);
  useLayoutEffect(() => {
    const element = root.current;
    if (!element) return;
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry) setWidth(entry.contentRect.width);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  if (width === null) return { root, limit: TAB_LIMIT, availableWidth: 0 };
  const room = width / scale - GROUP_RESERVE;
  const activeExtra = Math.max(0, DESKTOP_TAB_ACTIVE_MIN_WIDTH - DESKTOP_TAB_MIN_WIDTH);
  const visibleCount = Math.min(count, TAB_LIMIT);
  const need =
    visibleCount > 0
      ? visibleCount * DESKTOP_TAB_MIN_WIDTH + activeExtra + Math.max(0, visibleCount - 1) * TAB_GAP
      : 0;
  const hasOverflow = count > TAB_LIMIT || need > room;
  const availableWidth = Math.max(0, room - (hasOverflow ? OVERFLOW_RESERVE : 0));
  const limit = Math.min(
    TAB_LIMIT,
    Math.max(
      1,
      Math.floor((availableWidth - activeExtra + TAB_GAP) / (DESKTOP_TAB_MIN_WIDTH + TAB_GAP)),
    ),
  );
  return { root, limit, availableWidth };
}

/** A tab resolved against the live Sessions and Drafts. */
export interface DesktopTabItem extends StoredDesktopTab {
  readonly title: string;
  readonly kind: "session" | "draft" | "pinned_doc" | "evals" | "browser";
  /** Status dot and Provider icon, or the Draft glyph. */
  readonly leading: ReactNode;
}

function useStableWorkingSet(
  items: readonly DesktopTabItem[],
  currentKey: string | null,
  visits: readonly string[],
  limit: number,
) {
  const workingItems = useDesktopTabWorkingItems(items);
  const previous = useRef<DesktopTabSlots | undefined>(undefined);
  const workingSet = useMemo(
    () => partitionDesktopTabWorkingSet(workingItems, currentKey, visits, limit, previous.current),
    [workingItems, currentKey, visits, limit],
  );
  // Only a committed strip owns the digit slots. An abandoned/concurrent
  // render must not become the baseline for the next promotion.
  useLayoutEffect(() => {
    previous.current = {
      visibleKeys: workingSet.visible.map((tab) => tab.key),
      itemKeys: items.map((tab) => tab.key),
    };
  }, [workingSet.visible, items]);
  return workingSet;
}

function useFocusedTabRename(live: React.RefObject<{ items: readonly DesktopTabItem[]; onRename: (key: string) => void }>) {
  const command = useMemo(() => {
    const focused = () => {
      const key = document.activeElement?.closest<HTMLElement>("[data-desktop-tab]")?.dataset.desktopTab;
      return live.current.items.find((item) => item.key === key && (item.kind === "session" || item.kind === "draft"));
    };
    return {
      id: "tabs.renameFocused",
      title: "Rename focused tab",
      group: "Tabs",
      regions: ["topbar.controls"],
      shortcut: "i",
      when: () => focused() !== undefined,
      run: () => {
        const item = focused();
        if (item) live.current.onRename(item.key);
      },
    };
  }, [live]);
  useDesktopCommand(command);
}

/**
 * The Desktop tab strip (FOCUS.md "Tabs"). It owns every tab command: the
 * pointer (click, middle click, double click, drag, context menu) and the
 * leader (`␣[` `␣]`, `␣P`, the `␣B` group) run the same functions.
 */
export const DesktopTabStrip = memo(function DesktopTabStrip({
  items,
  currentKey,
  visits,
  exists,
  onOpen,
  onRename,
  unified = false,
  sx,
}: {
  items: readonly DesktopTabItem[];
  currentKey: string | null;
  /** Most recently visited keys first: where closing the current tab goes. */
  visits: readonly string[];
  exists: (key: string) => boolean;
  onOpen: (key: string) => void;
  /** Rename a Session; a Draft's name is its title. */
  onRename: (key: string) => void;
  /** The cockpit owns the full-width bar's height, surface and divider. */
  unified?: boolean;
  sx?: object;
}): React.JSX.Element {
  const [menu, setMenu] = useState<TabMenu | null>(null);
  const [drop, setDrop] = useState<{ key: string; after: boolean } | null>(null);
  const [overflow, setOverflow] = useState({ left: false, right: false });
  const strip = useRef<HTMLDivElement | null>(null);
  const updateOverflow = useCallback((): void => {
    const el = strip.current;
    if (!el) return;
    const left = el.scrollLeft > 2;
    const right = el.scrollLeft + el.clientWidth < el.scrollWidth - 2;
    setOverflow((prev) => (prev.left === left && prev.right === right ? prev : { left, right }));
  }, []);
  const { root, limit, availableWidth } = useVisibleTabLimit(items.length);
  const workingSet = useStableWorkingSet(items, currentKey, visits, limit);
  const allocations = useMemo(() => {
    if (availableWidth <= 0 || workingSet.visible.length === 0) return null;
    const closable = items.length > 1;
    const specs = workingSet.visible.map((item, index) => ({
      id: item.key,
      label: item.title,
      active: item.key === currentKey,
      pinned: item.pinned,
      maxWidth: item.pinned ? DESKTOP_TAB_PINNED_MAX_WIDTH : DESKTOP_TAB_MAX_WIDTH,
      hasLeadingDot: false,
      hasIcon: true,
      hasDirty: false,
      shortcut: index < TAB_LIMIT ? `␣${index + 1}` : undefined,
      showClose: item.pinned || closable,
    }));
    const list = allocateVisibleTabWidths({
      items: specs,
      availableWidth,
      level: "t1",
      gap: TAB_GAP,
    });
    return new Map(list.map((alloc) => [alloc.id, alloc]));
  }, [availableWidth, workingSet.visible, currentKey, items.length]);
  const live = useRef({
    items,
    visible: workingSet.visible,
    overflow: workingSet.overflow,
    currentKey,
    visits,
    exists,
    onOpen,
    onRename,
  });
  live.current = {
    items,
    visible: workingSet.visible,
    overflow: workingSet.overflow,
    currentKey,
    visits,
    exists,
    onOpen,
    onRename,
  };

  const actions = useTabActions(live);
  useTabCommands(live, actions);
  useFocusedTabRename(live);
  // Complete the existing overflow command with its visible leader slot.
  // Same ID, same event path: the registry keeps just one palette entry.
  const overflowCommand = useMemo(
    () => ({
      id: "tabs.overflow",
      title: "Open Overflow Tabs Menu",
      group: "Tabs",
      description: "Inspect or close open tabs that do not fit in the bar",
      sequence: desktopLeaderSequence("BB"),
      leaderAnywhere: true,
      when: () => live.current.overflow.length > 0,
      run: () => globalThis.dispatchEvent(new CustomEvent(DESKTOP_OPEN_TAB_OVERFLOW_EVENT)),
    }),
    [],
  );
  useDesktopCommand(overflowCommand);

  // Typing in the item makes its preview tab permanent, as editing a file
  // does in VS Code.
  useEffect(() => {
    const keep = (event: Event): void => {
      const { currentKey: current, items: tabs } = live.current;
      if (!current || !tabs.some((tab) => tab.key === current && tab.preview)) {
        return;
      }
      const target = event.target instanceof Element ? event.target : null;
      if (target?.closest("[data-desktop-pane='prompt'], [data-workspace-document]"))
        actions.keep(current);
    };
    document.addEventListener("beforeinput", keep, true);
    document.addEventListener("input", keep, true);
    return () => {
      document.removeEventListener("beforeinput", keep, true);
      document.removeEventListener("input", keep, true);
    };
  }, [actions]);

  useEffect(() => {
    const frame = requestAnimationFrame(() => {
      const el = strip.current;
      if (!el) return;
      if (el.scrollWidth > el.clientWidth)
        el.querySelector<HTMLElement>("[aria-selected='true']")
          ?.scrollIntoView({ block: "nearest", inline: "nearest" });
      updateOverflow();
    });
    return () => cancelAnimationFrame(frame);
  }, [currentKey, workingSet.visible.length, limit, updateOverflow]);

  useEffect(() => {
    const el = strip.current;
    if (!el) return undefined;
    if (typeof ResizeObserver === "undefined") return undefined;
    const observer = new ResizeObserver(updateOverflow);
    observer.observe(el);
    return () => observer.disconnect();
  }, [updateOverflow]);

  return (
    <Box
      ref={root}
      data-desktop-tabs-shell
      sx={{
        display: "flex",
        alignItems: "center",
        gap: uiSize(TAB_GAP),
        height: unified ? "100%" : DESKTOP_TOP_STRIP_HEIGHT,
        minHeight: unified ? 0 : DESKTOP_TOP_STRIP_HEIGHT,
        boxSizing: "border-box",
        minWidth: unified ? uiSize(items.length > 1 ? 298 : items.length ? 206 : GROUP_RESERVE) : 0,
        flex: unified ? "1 1 0" : "0 0 auto",
        ...(!unified && {
          px: uiSize(4),
          borderBottom: 1,
          borderColor: "divider",
          bgcolor: tokenVar("surface.subtle"),
        }),
        ...sx,
      }}
    >
      <Box sx={{ position: "relative", flex: 1, minWidth: 0, height: "100%" }}>
        <Box
          ref={strip}
          role="tablist"
          aria-label="Open Sessions and Drafts"
          data-desktop-tabs
          // Every tab is reached by its digit slot or the group slot at the end.
          data-desktop-shortcut-owner
          onScroll={updateOverflow}
          onWheel={(event): void => {
            if (event.deltaY !== 0 && event.deltaX === 0) {
              event.currentTarget.scrollLeft += event.deltaY;
            }
          }}
          sx={{
            display: "flex",
            alignItems: "center",
            gap: uiSize(TAB_GAP),
            height: "100%",
            minWidth: 0,
            overflowX: "auto",
            overflowY: "hidden",
            scrollbarWidth: "none",
            "&::-webkit-scrollbar": { display: "none" },
          }}
        >
          {workingSet.visible.map((item, index) => (
            <DesktopTab
              key={item.key}
              item={item}
              index={index}
              selected={item.key === currentKey}
              closable={items.length > 1}
              digits={true}
              allocation={allocations?.get(item.key)}
              onOpen={onOpen}
              actions={actions}
              drop={drop}
              setDrop={setDrop}
              setMenu={setMenu}
            />
          ))}
        </Box>
        <TabStripOverflowEdges overflow={overflow} />
      </Box>
      <TabStripOverflowButton
        overflow={workingSet.overflow}
        onOpen={onOpen}
        onCloseAllOverflow={actions.closeKeys}
      />
      <TabStripActionsButton
        disabled={items.length === 0}
        onOpenMenu={(rect): void => {
          const targetKey = currentKey ?? items[0]?.key;
          if (!targetKey) return;
          setMenu({ key: targetKey, left: rect.left, top: rect.bottom });
        }}
      />
      <TabStripContextMenu
        menu={menu}
        items={items}
        currentKey={currentKey}
        actions={actions}
        onClose={(): void => setMenu(null)}
        onRename={onRename}
      />
    </Box>
  );
});

type TabDrop = { key: string; after: boolean } | null;
interface DesktopTabProps {
  item: DesktopTabItem;
  index: number;
  selected: boolean;
  closable: boolean;
  digits: boolean;
  allocation?: DesktopTabWidthAllocation | undefined;
  onOpen: (key: string) => void;
  actions: ReturnType<typeof useTabActions>;
  drop: TabDrop;
  setDrop: (drop: TabDrop) => void;
  setMenu: (menu: TabMenu) => void;
}
type TabPointerProps = Omit<DesktopTabProps, "index" | "closable" | "digits" | "allocation">;
function tabPointerHandlers({
  item,
  selected,
  onOpen,
  actions,
  drop,
  setDrop,
  setMenu,
}: TabPointerProps): React.HTMLAttributes<HTMLDivElement> {
  return {
    onClick: () => {
      if (!selected) onOpen(item.key);
    },
    onDoubleClick: () => actions.keep(item.key),
    onAuxClick: (event) => {
      if (event.button !== 1) return;
      event.preventDefault();
      actions.close(item.key, "one");
    },
    onMouseDown: (event) => {
      if (event.button === 1) event.preventDefault();
    },
    onContextMenu: (event) => {
      event.preventDefault();
      setMenu({ key: item.key, left: event.clientX, top: event.clientY });
    },
    onDragStart: (event) => {
      event.dataTransfer.setData(TAB_DRAG_TYPE, item.key);
      event.dataTransfer.effectAllowed = "move";
    },
    onDragOver: (event) => {
      if (!event.dataTransfer.types.includes(TAB_DRAG_TYPE)) return;
      event.preventDefault();
      event.dataTransfer.dropEffect = "move";
      const box = event.currentTarget.getBoundingClientRect();
      const after = event.clientX > box.left + box.width / 2;
      if (drop?.key !== item.key || drop.after !== after) setDrop({ key: item.key, after });
    },
    onDragLeave: () => {
      if (drop?.key === item.key) setDrop(null);
    },
    onDragEnd: () => setDrop(null),
    onDrop: (event) => {
      const moved = event.dataTransfer.getData(TAB_DRAG_TYPE);
      const after = drop?.key === item.key && drop.after;
      setDrop(null);
      if (!moved || moved === item.key) return;
      event.preventDefault();
      actions.moveRelative(moved, item.key, !!after);
    },
  };
}
/** Only the open tooltip subscribes to the live session model/metadata. */
function DesktopTabTooltipContent({
  item,
  index,
  digits,
  selected,
}: Pick<DesktopTabProps, "item" | "index" | "digits" | "selected">) {
  const session = useSessionById(item.key);
  const model = useSessionModelOption(item.kind === "session" ? item.key : undefined);
  const shortcut = index < TAB_LIMIT && digits ? `␣${index + 1}` : undefined;
  const state = item.pinned
    ? "Pinned tab"
    : item.preview
      ? "Preview tab · double-click to keep open"
      : "Switch to tab";
  const footer = selected
    ? `${state} · ${desktopLeaderLabel(DESKTOP_WORKSPACE_KEYS.pinTab)} ${item.pinned ? "unpins" : "pins"}`
    : state;
  return session && item.kind === "session" ? (
    <SessionIdentityTooltip session={session} model={model} shortcut={shortcut} footer={footer} />
  ) : (
    <EntityTooltipWidget
      title={item.title}
      subtitle={item.kind === "pinned_doc" ? "Pinned document" : item.kind === "draft" ? "Draft" : item.kind === "evals" ? "Read-only workspace" : "Session"}
      leading={item.leading}
      shortcut={shortcut}
      footer={footer}
    />
  );
}

/** The shared card supplies the established geometry. Replace its legacy
 * hover/display rules; revealing the preallocated close slot never reflows
 * a tab title or downgrades the selected tint. */
function tabHoverCardSx(
  tokens: MatrixUiTokens,
  pinned: boolean,
  selected: boolean,
  allocation?: DesktopTabWidthAllocation | undefined,
) {
  const {
    "&:hover": _legacyHover,
    "&:hover [data-desktop-tab-close], &:focus-within [data-desktop-tab-close]": _legacyClose,
    ...base
  } = desktopTabCardSx(pinned, selected, allocation);
  const hover = uiHoverRow(tokens, selected);
  return {
    ...base,
    bgcolor: selected ? tokens.surface.selected : "transparent",
    ...hover,
    "@media (hover: hover)": {
      ...hover["@media (hover: hover)"],
      "&:hover:not(:disabled) [data-desktop-tab-close]": { visibility: "visible" },
    },
    "&:focus-within [data-desktop-tab-close]": { visibility: "visible" },
  } as const;
}

function DesktopTab({
  item,
  index,
  selected,
  closable,
  digits,
  allocation,
  onOpen,
  actions,
  drop,
  setDrop,
  setMenu,
}: DesktopTabProps) {
  const leader = useDesktopLeaderOptional();
  const tokens = useUiTokens();
  const leaderArmed = leader?.armed === true && leader.layer === "root";
  return (
    <HintTooltip
      title={item.title}
      density="card"
      tooltipGroup="list"
      widget={
        <DesktopTabTooltipContent item={item} index={index} digits={digits} selected={selected} />
      }
    >
      <Box
        role="tab"
        aria-selected={selected}
        tabIndex={-1}
        data-desktop-tab={item.key}
        data-desktop-item={`tab:${item.key}`}
        data-desktop-current={selected ? "true" : undefined}
        data-desktop-tab-digit={index < TAB_LIMIT ? String(index + 1) : undefined}
        data-desktop-tab-state={item.pinned ? "pinned" : item.preview ? "preview" : "kept"}
        draggable
        {...tabPointerHandlers({ item, selected, onOpen, actions, drop, setDrop, setMenu })}
        sx={{
          ...tabHoverCardSx(tokens, item.pinned, selected, allocation),
          ...(drop?.key === item.key && {
            "&::after": {
              content: '""',
              position: "absolute",
              top: uiSize(2.6),
              bottom: uiSize(2.6),
              width: "2px",
              bgcolor: "primary.main",
              ...(drop.after ? { right: "-1px" } : { left: "-1px" }),
            },
          }),
        }}
      >
        <Box
          component="span"
          sx={{
            display: "inline-flex",
            alignItems: "center",
            gap: uiSize(2.6),
            flexShrink: 0,
            // The tab owns the identity hint; its decorative status glyph
            // must not open a second, nested hover tooltip.
            pointerEvents: "none",
            // The Provider or Draft glyph only: the status dot keeps
            // its own, smaller size.
            "& [data-desktop-tab-icon]": { fontSize: UI_ICON.xs },
          }}
        >
          {item.leading}
        </Box>
        <Box
          component="span"
          {...(item.kind === "session" || item.kind === "draft" ? renameSlot(item.key, "tab") : {})}
          sx={{
            ...renameSlotSx,
            flex: 1,
            minWidth: 0,
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
            fontStyle: item.preview ? "italic" : "normal",
          }}
        >
          <RenameLabel>{item.title}</RenameLabel>
        </Box>
        {index < TAB_LIMIT && (
          <LeaderKeycap
            leaderKey={String(index + 1)}
            scopeAvailable={digits}
            availability={leaderArmed ? "active" : selected && digits ? "available" : "inactive"}
          />
        )}
        {(item.pinned || closable) && (
          <Box
            component="button"
            type="button"
            data-desktop-tab-close
            aria-label={item.pinned ? `Unpin ${item.title}` : `Close ${item.title}`}
            tabIndex={-1}
            onClick={(event): void => {
              event.stopPropagation();
              if (item.pinned) actions.pin(item.key);
              else actions.close(item.key, "one");
            }}
            onDoubleClick={(event): void => event.stopPropagation()}
            sx={{
              display: "inline-flex",
              visibility: item.pinned || selected ? "visible" : "hidden",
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
              // The active tab and hovered/focused tabs reveal the close action.
              opacity: item.pinned ? 0.7 : 1,
              ...uiHoverGhost(tokens),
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
