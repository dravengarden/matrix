import { useSessionChrome } from "../../app/useAppChromeStore";
import { UI_ICON, UI_TYPE, UI_WEIGHT, uiSize } from "../../ui/tokens/designTokens";
import { tokenVar } from "../../ui/themes/variables";
import { ScrollEdges } from "@cowboy/app-shell";
import { Fragment, type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Box, ButtonBase, Typography, Unstable_TrapFocus as FocusTrap } from "@mui/material";
import { ChatBubbleOutline, DescriptionOutlined } from "@mui/icons-material";
import { ProviderIcon } from "../../ProviderIcon";
import type { SessionMeta } from "../../protocol";
import { DesktopSessionStateGlyph } from "../../SessionRowTitle";
import { compactDesktopSessionMeta } from "../../sessions/desktopSessionMeta";
import { DesktopSessionFactLine, desktopSessionFacts } from "../../sessions/DesktopSessionRowFacts";
import { DesktopRowProviderIcon } from "../../sessions/DesktopSidebarRowChrome";
import { useDesktopSessionRowFacts } from "../../sessions/useDesktopSessionRowFacts";
import { type SubscriptionSnapshot, useSubscriptionAccounts } from "../../subscriptionAccounts";
import { useSessionModelOption } from "../../useSessionMetaStore";
import { useUiTokens } from "../../ui/primitives/useUiTokens";
import { InputPickerSearchBar, inputPickerRowSx } from "../../ui/workbench/InputPickerChrome";
import {
  ModalLayer,
  Overlay,
  useModalCockpit,
  type ModalCockpitFocus,
} from "../../ui/workbench/Overlay";
import { ModalPane, modalPaneActive } from "../modalCockpitViews";
import { modalItemPaint } from "../modalCockpit";
import { SegmentedTabs } from "../../SegmentedTabs";
import type { DesktopRecentItem } from "../sessionVisits";
import { DesktopKeycap } from "./DesktopKeycap";
import { isBrowserChord } from "./desktopKeyOwnership";
import { desktopImeOwnsKey, shortcutKey } from "./imeShortcut";
import {
  consumeInputPickerKey,
  inputPickerMotionDelta,
  inputPickerMotionKey,
} from "./inputPickerNavigation";

/** `now`, `5m`, `3h`, `2d`: how long ago the item was last opened. */
export function desktopRecentAge(at: number, now: number): string {
  const minutes = Math.floor(Math.max(0, now - at) / 60_000);
  if (minutes < 1) return "now";
  if (minutes < 60) return `${String(minutes)}m`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${String(hours)}h`;
  return `${String(Math.floor(hours / 24))}d`;
}

/** The digit a physical key selects (`1`…`9`, top row or keypad), else null. */
export function desktopRecentDigit(code: string): number | null {
  const match = /^(?:Digit|Numpad)([1-9])$/.exec(code);
  return match ? Number(match[1]) : null;
}

/** Multi-token case-insensitive filter over recent items' title and detail. */
export function filterRecentItems(
  items: readonly DesktopRecentItem[],
  query: string,
): DesktopRecentItem[] {
  const tokens = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (tokens.length === 0) return [...items];
  return items.filter((item) => {
    const haystack = `${item.title} ${item.detail ?? ""} ${item.kind}`.toLowerCase();
    return tokens.every((token) => haystack.includes(token));
  });
}

/** Safe index stepping that never produces `-1` on an empty list. */
export function stepRecentIndex(
  count: number,
  current: number,
  action: "next" | "prev" | "first" | "last",
): number {
  if (count <= 0) return 0;
  const last = count - 1;
  if (action === "first") return 0;
  if (action === "last") return last;
  if (action === "next") return current >= last ? 0 : current + 1;
  return current <= 0 ? last : current - 1;
}

/** A step wraps like the existing Recent list; paging clamps at its ends. */
export function moveRecentIndex(count: number, current: number, delta: number): number {
  if (Math.abs(delta) === 1) return stepRecentIndex(count, current, delta > 0 ? "next" : "prev");
  return Math.max(0, Math.min(count - 1, current + delta));
}

export function recentFilterKeyAction(event: KeyboardEvent): number | "cancel" | "choose" | null {
  const motion = inputPickerMotionKey(event);
  if (motion === "h") return "cancel";
  if (motion === "l") return "choose";
  if (motion) return inputPickerMotionDelta(motion);
  if (isBrowserChord(event)) return null;
  const key = shortcutKey(event);
  if (key === null || event.metaKey || event.altKey || event.shiftKey) return null;
  if (event.ctrlKey) {
    if (key === "n") return 1;
    if (key === "p") return -1;
    return null;
  }
  if (key === "Escape") return "cancel";
  if (key === "Enter") return "choose";
  if (key === "ArrowDown") return 1;
  if (key === "ArrowUp") return -1;
  return null;
}

/**
 * Recent (`␣O`): the jump list of Sessions and Drafts this device opened,
 * newest first (FOCUS.md "Recent"). It opens on the previous item, so
 * `␣O` `Enter` equals `␣⇥`. Digits open a row at once; `J/K` move, `/` filters,
 * `L` or `Enter` open, `H` or `Esc` close.
 *
 * `switcher` (Shift Shift) is the same list without filter or scopes, with
 * the sessions that wait for the user first. `initial` keeps `Enter` on the
 * previous item.
 */
export function DesktopRecentDialog({
  open,
  items,
  switcher = false,
  initial = 0,
  onClose,
  onOpen,
}: {
  open: boolean;
  items: readonly DesktopRecentItem[];
  switcher?: boolean;
  initial?: number;
  onClose: () => void;
  onOpen: (key: string) => void;
}): React.JSX.Element | null {
  if (!open) return null;
  return (
    <DesktopRecentDialogContent
      items={items}
      switcher={switcher}
      initial={initial}
      onClose={onClose}
      onOpen={onOpen}
    />
  );
}

function handleRecentDialogKeyDown(
  event: React.KeyboardEvent<HTMLDivElement>,
  count: number,
  selected: number,
  setSelected: React.Dispatch<React.SetStateAction<number>>,
  choose: (index: number) => void,
  onClose: () => void,
  onStartFilter: () => void,
  pendingGo: React.MutableRefObject<number>,
): void {
  const native = event.nativeEvent;
  if (desktopImeOwnsKey(native)) {
    event.stopPropagation();
    return;
  }
  const motion = inputPickerMotionKey(native);
  if (motion) {
    consumeInputPickerKey(event);
    pendingGo.current = 0;
    if (motion === "h") {
      if (!event.repeat) onClose();
    } else if (motion === "l") {
      if (!event.repeat) choose(selected);
    } else setSelected((index) => moveRecentIndex(count, index, inputPickerMotionDelta(motion)));
    return;
  }
  if (event.metaKey || event.ctrlKey || event.altKey) return;
  const digit = desktopRecentDigit(event.code);
  const key = shortcutKey(native);
  if (key === null) return;
  const now = Date.now();
  const armed = pendingGo.current > 0 && now - pendingGo.current <= 1200;
  if (armed) {
    if (["Shift", "Control", "Meta", "Alt", "AltGraph"].includes(key)) return;
    pendingGo.current = 0;
    event.preventDefault();
    event.stopPropagation();
    if (!event.repeat && key === "g" && count > 0) setSelected(0);
    return;
  }
  pendingGo.current = 0;
  if (key === "g") {
    event.preventDefault();
    event.stopPropagation();
    if (!event.repeat) pendingGo.current = now;
    return;
  }
  let handled = true;
  if (key === "/") onStartFilter();
  else if (key === "h" || (key === "Escape" && !event.shiftKey)) {
    if (!event.repeat) onClose();
  } else if (count <= 0) {
    handled =
      digit !== null ||
      key === "j" ||
      key === "k" ||
      key === "ArrowDown" ||
      key === "ArrowUp" ||
      key === "Home" ||
      key === "End" ||
      key === "Tab" ||
      key === "G" ||
      key === "l" ||
      key === "Enter";
  } else if (digit !== null) choose(digit - 1);
  else if (key === "j" || key === "ArrowDown" || (key === "Tab" && !event.shiftKey)) {
    setSelected((index) => stepRecentIndex(count, index, "next"));
  } else if (key === "k" || key === "ArrowUp" || key === "Tab") {
    setSelected((index) => stepRecentIndex(count, index, "prev"));
  } else if (key === "Home") setSelected(0);
  else if (key === "End" || key === "G") setSelected(stepRecentIndex(count, selected, "last"));
  else if (key === "l" || key === "Enter") choose(selected);
  else handled = false;
  if (handled) {
    event.preventDefault();
    event.stopPropagation();
  }
}

function RecentFilterBar({
  inputRef,
  query,
  selected,
  onQueryChange,
  onStep,
  onChoose,
  onCancel,
}: {
  inputRef: React.RefObject<HTMLInputElement | null>;
  query: string;
  selected: number;
  onQueryChange: (value: string) => void;
  onStep: (delta: number) => void;
  onChoose: (index: number) => void;
  onCancel: () => void;
}): React.JSX.Element {
  return (
    <ModalPane
      pane="filter"
      label="Filter"
      order={0}
      entry="input"
      entryMode="input"
      sx={{ p: uiSize(5), flexShrink: 0 }}
    >
      <InputPickerSearchBar
        inputRef={inputRef}
        fullWidth
        value={query}
        onChange={(event): void => onQueryChange(event.target.value)}
        onKeyDown={(event): void => {
          if (desktopImeOwnsKey(event.nativeEvent)) {
            event.stopPropagation();
            return;
          }
          const action = recentFilterKeyAction(event.nativeEvent);
          if (action === null) return;
          consumeInputPickerKey(event);
          if (typeof action === "number") onStep(action);
          else if (!event.repeat && action === "cancel") onCancel();
          else if (!event.repeat && action === "choose") onChoose(selected);
        }}
        placeholder="Filter recent Sessions and Drafts…"
        inputProps={{
          "aria-label": "Filter recent items",
          "data-desktop-escape": "close",
          "data-desktop-vim": "off",
          "data-desktop-claims": "j k d u",
          "data-modal-escape-claim": "",
        }}
      />
    </ModalPane>
  );
}

const FACTS_WIDTH = 190;
/** Reason and age share one slot, so the fact column never moves. */
const TRAILING_WIDTH = 88;
const STATE_SLOT = {
  display: "inline-flex",
  justifyContent: "center",
  width: UI_ICON.sm,
  flexShrink: 0,
} as const;

function RecentTitle({ item, active }: { item: DesktopRecentItem; active: boolean }) {
  return (
    <Box sx={{ display: "flex", alignItems: "baseline", gap: uiSize(8), minWidth: 0, flex: 1 }}>
      <Typography
        variant="body2"
        fontWeight={active ? UI_WEIGHT.strong : UI_WEIGHT.medium}
        noWrap
        sx={{ minWidth: 0 }}
      >
        {item.title}
      </Typography>
      {item.detail && (
        <Typography
          variant="caption"
          color="text.secondary"
          noWrap
          sx={{ minWidth: 0, maxWidth: "40%", flexShrink: 0 }}
        >
          {item.detail}
        </Typography>
      )}
    </Box>
  );
}

/** The sidebar row's state glyph, badges and run metadata on one line. */
function RecentSessionBody({
  item,
  session,
  accounts,
  active,
}: {
  item: DesktopRecentItem;
  session: SessionMeta;
  accounts: SubscriptionSnapshot | undefined;
  active: boolean;
}): React.JSX.Element {
  const facts = useDesktopSessionRowFacts({
    session,
    active: false,
    accounts,
    foldedChildren: undefined,
  });
  const model = useSessionModelOption(session.id);
  // The glyph already says "not cached"; a waiting row spells its reason out.
  const badges = desktopSessionFacts(session, facts, false).filter(
    (badge) => badge.id !== "offline" && !(badge.id === "attention" && item.waiting),
  );
  return (
    <>
      <Box component="span" data-desktop-recent-state sx={STATE_SLOT}>
        <DesktopSessionStateGlyph session={session} facts={facts} />
      </Box>
      <DesktopRowProviderIcon session={session} />
      <RecentTitle item={item} active={active} />
      <Box data-desktop-recent-facts sx={{ width: uiSize(FACTS_WIDTH), flexShrink: 0 }}>
        <DesktopSessionFactLine
          badges={badges}
          meta={compactDesktopSessionMeta(session, model)}
          identity={{ session, model, account: facts.account }}
        />
      </Box>
    </>
  );
}

function RecentPlainBody({ item, active }: { item: DesktopRecentItem; active: boolean }) {
  return (
    <>
      <Box component="span" sx={STATE_SLOT} />
      <Box
        component="span"
        sx={{ display: "inline-flex", color: "text.secondary", fontSize: UI_ICON.sm }}
      >
        {item.kind !== "session" ? (
          <DescriptionOutlined fontSize="inherit" />
        ) : item.provider ? (
          <ProviderIcon provider={item.provider} fontSize="inherit" />
        ) : (
          <ChatBubbleOutline fontSize="inherit" />
        )}
      </Box>
      <RecentTitle item={item} active={active} />
    </>
  );
}

function RecentRow({
  item,
  accounts,
  index,
  active,
  now,
  onPointerHover,
  onSelect,
}: {
  item: DesktopRecentItem;
  accounts: SubscriptionSnapshot | undefined;
  index: number;
  active: boolean;
  now: number;
  onPointerHover: (x: number, y: number, index: number) => void;
  onSelect: (index: number) => void;
}): React.JSX.Element {
  const tokens = useUiTokens();
  const session = useSessionChrome(item.kind === "session" ? item.key : undefined);
  const focused = active && modalPaneActive(useModalCockpit(), "results");
  const age = desktopRecentAge(item.at, now);
  return (
    <ButtonBase
      id={`desktop-recent-${String(index)}`}
      role="option"
      aria-selected={active}
      data-modal-cursor={focused ? "true" : undefined}
      tabIndex={-1}
      data-desktop-recent-index={index}
      data-desktop-recent-key={item.key}
      onMouseMove={(event): void => onPointerHover(event.clientX, event.clientY, index)}
      onClick={(): void => onSelect(index)}
      sx={{
        ...inputPickerRowSx(tokens, active),
        ...modalItemPaint(tokens, focused, active),
        width: "100%",
        justifyContent: "flex-start",
        gap: uiSize(8),
        minHeight: uiSize(36),
        px: 1.25,
        py: uiSize(4),
        textAlign: "left",
      }}
    >
      {index < 9 ? (
        <DesktopKeycap keyLabel={String(index + 1)} accent={active} />
      ) : (
        <Box sx={{ width: uiSize(15.6) }} />
      )}
      {session ? (
        <RecentSessionBody item={item} session={session} accounts={accounts} active={active} />
      ) : (
        <RecentPlainBody item={item} active={active} />
      )}
      <Box
        sx={{
          width: uiSize(TRAILING_WIDTH),
          flexShrink: 0,
          display: "flex",
          justifyContent: "flex-end",
          gap: uiSize(6),
        }}
      >
        {item.waiting && (
          <Typography
            variant="caption"
            noWrap
            sx={{ color: tokenVar("status.warning.fg"), fontWeight: UI_WEIGHT.medium }}
          >
            {item.waiting}
          </Typography>
        )}
        {/* The order already says "just now"; only a real age earns ink. */}
        <Typography
          variant="caption"
          color="text.secondary"
          sx={{
            minWidth: uiSize(26),
            flexShrink: 0,
            textAlign: "right",
            fontVariantNumeric: "tabular-nums",
          }}
        >
          {age === "now" ? "" : age}
        </Typography>
      </Box>
    </ButtonBase>
  );
}

function recentHints(focus: ModalCockpitFocus) {
  if (focus.pane === "filter")
    return [
      { keys: "⌃J/K", label: "Move list" },
      { keys: "⌃D/U", label: "Half page" },
      { keys: "↵", label: "Open" },
      { keys: "Esc", label: "Stop filter" },
    ];
  if (focus.pane === "scope") return [{ keys: "h/l", label: "Scope" }];
  return [
    { keys: "1…9", label: "Open row" },
    { keys: "J/K", label: "Move" },
    { keys: "⌃D/U", label: "Half page" },
    { keys: "L/↵", label: "Open" },
    { keys: "/", label: "Filter" },
    { keys: "H", label: "Close" },
  ];
}

const switcherHints = (focus: ModalCockpitFocus) =>
  recentHints(focus).filter((hint) => !["Filter", "Half page"].includes(hint.label));

function RecentHeading({ children }: { children: string }) {
  return (
    <Typography
      role="presentation"
      sx={{
        px: 1.25,
        pt: uiSize(6),
        pb: uiSize(3),
        fontSize: UI_TYPE.sm,
        fontWeight: UI_WEIGHT.medium,
        color: "text.secondary",
      }}
    >
      {children}
    </Typography>
  );
}

function RecentOverlay({
  onClose,
  switcher,
  detail,
  children,
}: {
  onClose: () => void;
  switcher: boolean;
  detail: string;
  children: ReactNode;
}) {
  return createPortal(
    <Box sx={{ position: "fixed", inset: 0, zIndex: (theme) => theme.zIndex.modal + 1 }}>
      <ModalLayer onDismiss={onClose} closeOnEscape>
        <FocusTrap open>
          <Box tabIndex={-1} sx={{ minHeight: 0, maxWidth: "100%", outline: "none" }}>
            <Overlay
              intent="picker"
              title={switcher ? "Switch" : "Recent"}
              subtitle={
                switcher
                  ? undefined
                  : "Sessions and Drafts you opened on this device, newest first."
              }
              onClose={onClose}
              bodyPadding={false}
              shortcuts={switcher ? switcherHints : recentHints}
              statusDetail={detail}
              sx={{ width: `min(${uiSize(720)}, calc(100vw - 48px))` }}
            >
              <Box
                data-desktop-modal-keys="own"
                data-desktop-keys="own"
                sx={{
                  display: "flex",
                  flexDirection: "column",
                  minHeight: 0,
                  gap: uiSize(6),
                  p: uiSize(8),
                }}
              >
                {children}
              </Box>
            </Overlay>
          </Box>
        </FocusTrap>
      </ModalLayer>
    </Box>,
    document.body,
  );
}

const RECENT_SCOPES = [
  { value: "all", label: "All" },
  { value: "session", label: "Sessions" },
  { value: "draft", label: "Drafts" },
] as const;

function RecentRows({
  items,
  switcher,
  selected,
  onHover,
  onSelect,
}: {
  items: readonly DesktopRecentItem[];
  switcher: boolean;
  selected: number;
  onHover: (index: number) => void;
  onSelect: (index: number) => void;
}): React.JSX.Element {
  const [now] = useState(() => Date.now());
  const { data: accounts } = useSubscriptionAccounts();
  const lastPointer = useRef<{ x: number; y: number } | null>(null);
  return (
    <>
      {items.map((item, index) => (
        <Fragment key={item.key}>
          {switcher && index === 0 && item.waiting && <RecentHeading>Needs you</RecentHeading>}
          {switcher && !item.waiting && (index === 0 || items[index - 1]?.waiting) && (
            <RecentHeading>Recent</RecentHeading>
          )}
          <RecentRow
            item={item}
            accounts={accounts}
            index={index}
            active={index === selected}
            now={now}
            onPointerHover={(x, y, rowIndex): void => {
              const prev = lastPointer.current;
              if (prev && prev.x === x && prev.y === y) return;
              lastPointer.current = { x, y };
              onHover(rowIndex);
            }}
            onSelect={onSelect}
          />
        </Fragment>
      ))}
    </>
  );
}

function DesktopRecentDialogContent({
  items: liveItems,
  switcher,
  initial,
  onClose,
  onOpen,
}: {
  items: readonly DesktopRecentItem[];
  switcher: boolean;
  initial: number;
  onClose: () => void;
  onOpen: (key: string) => void;
}): React.JSX.Element {
  // Requests arrive and settle while the switcher is open. Its rows and
  // digits must not move under the user's finger.
  const [opened] = useState(liveItems);
  const items = switcher ? opened : liveItems;
  const [selected, setSelected] = useState(initial);
  const filtered = useRef({ query: "", scope: "all" });
  const [scope, setScope] = useState<"all" | "session" | "draft">("all");
  const [query, setQuery] = useState("");
  const listRef = useRef<HTMLDivElement>(null);
  const filterRef = useRef<HTMLInputElement>(null);
  const pendingGo = useRef(0);
  const visible = useMemo(
    () => filterRecentItems(items, query).filter((item) => scope === "all" || item.kind === scope),
    [items, query, scope],
  );

  useEffect(() => {
    const frame = requestAnimationFrame(() => listRef.current?.focus({ preventScroll: true }));
    return () => cancelAnimationFrame(frame);
  }, []);
  useEffect(() => {
    if (filtered.current.query === query && filtered.current.scope === scope) return;
    filtered.current = { query, scope };
    setSelected(0);
  }, [query, scope]);
  useEffect(() => {
    if (selected >= visible.length) {
      setSelected(Math.max(0, visible.length - 1));
    }
  }, [visible.length, selected]);
  useEffect(() => {
    listRef.current
      ?.querySelector<HTMLElement>(`[data-desktop-recent-index="${String(selected)}"]`)
      ?.scrollIntoView({ block: "nearest" });
  }, [selected, visible.length]);

  const startFilter = (): void => {
    filterRef.current?.focus();
  };
  const stopFilter = (): void => {
    setQuery("");
    listRef.current?.focus({ preventScroll: true });
  };
  const choose = (index: number): void => {
    const item = visible[index];
    if (!item) return;
    onClose();
    onOpen(item.key);
  };
  const onKeyDown = (event: React.KeyboardEvent<HTMLDivElement>): void => {
    if (document.activeElement === filterRef.current) return;
    handleRecentDialogKeyDown(
      event,
      visible.length,
      selected,
      setSelected,
      choose,
      onClose,
      startFilter,
      pendingGo,
    );
  };
  return (
    <RecentOverlay
      onClose={onClose}
      switcher={switcher}
      detail={
        switcher
          ? `${visible.length} results`
          : `${RECENT_SCOPES.find((option) => option.value === scope)?.label} · ${visible.length} results`
      }
    >
      {!switcher && (
        <RecentFilterBar
          inputRef={filterRef}
          query={query}
          selected={selected}
          onQueryChange={setQuery}
          onStep={(delta) => setSelected((index) => moveRecentIndex(visible.length, index, delta))}
          onChoose={choose}
          onCancel={stopFilter}
        />
      )}
      {!switcher && (
        <ModalPane
          pane="scope"
          label="Scope"
          order={1}
          entry="[aria-selected='true']"
          sx={{ p: uiSize(4), flexShrink: 0 }}
        >
          <SegmentedTabs
            value={scope}
            onChange={setScope}
            aria-label="Recent scope"
            vimKeys
            options={RECENT_SCOPES}
          />
        </ModalPane>
      )}
      <ModalPane
        pane="results"
        label="Results"
        order={2}
        initial
        entry="self"
        ref={listRef}
        onKeyDownCapture={onKeyDown}
        role="listbox"
        aria-label="Recent sessions and drafts"
        aria-activedescendant={visible[selected] ? `desktop-recent-${String(selected)}` : undefined}
        tabIndex={-1}
        data-desktop-recent
        data-desktop-keys="own"
        data-desktop-modal-keys="own"
        sx={{ p: uiSize(5), overflowY: "auto", minHeight: uiSize(80) }}
      >
        {visible.length === 0 && (
          <Typography color="text.secondary" sx={{ px: 1.5, py: 3 }}>
            {items.length === 0
              ? "Open another Session or Draft and it will appear here."
              : `No recent items match “${query.trim()}”.`}
          </Typography>
        )}
        <RecentRows
          items={visible}
          switcher={switcher}
          selected={selected}
          onHover={setSelected}
          onSelect={choose}
        />
        <ScrollEdges />
      </ModalPane>
    </RecentOverlay>
  );
}
