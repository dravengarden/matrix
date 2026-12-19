import { Box } from "@mui/material";
import {
  Fragment,
  memo,
  type ReactNode,
  type ReactElement,
  type ComponentType,
  type RefObject,
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
} from "react";
import { ScrollEdges } from "@cowboy/app-shell";
import { Keycap } from "../primitives/Keycap";
import { Text } from "../primitives/layout";
import { RowLeadingGlyph } from "../primitives/RowBadge";
import {
  type MatrixUiTokens,
  UI_RADIUS,
  UI_TYPE,
  UI_TYPOGRAPHY_VARIANTS,
  UI_WEIGHT,
  uiSize,
} from "../tokens/designTokens";
import { useUiTokens } from "../primitives/useUiTokens";
import type { FuzzyPickerItem } from "./FuzzyPicker";
import { matchesFor } from "./FuzzyPickerPreview";
import { useProgressiveRows } from "./FuzzyPickerViews";
import type { FuzzySearchResult } from "./fuzzyScore";

/** The shared workbench is below Layer T in the UI dependency graph. A
 * product embedding supplies its tooltip presentation through this port. */
export interface CompactPickerHintProps {
  readonly title: () => ReactNode;
  readonly group: "toolbar" | "list";
  readonly hasInformationGain?: ((anchor: Element) => boolean) | undefined;
  readonly children: ReactElement;
}
export type CompactPickerHint = ComponentType<CompactPickerHintProps>;

export interface CompactPickerEntry<T extends FuzzyPickerItem> {
  readonly result: FuzzySearchResult<T>;
  readonly group?: { readonly id: string; readonly label: string; readonly count: number };
}

export interface CompactPickerColumns {
  readonly icon?: ReactNode;
  readonly subtitle?: string | undefined;
  readonly branch?: string | undefined;
  readonly status?: ReactNode;
  readonly model?: { readonly label: string; readonly raw: string } | undefined;
  readonly reasoning?: string | undefined;
  readonly age?: string | undefined;
  readonly shortcut?: ReactNode;
  readonly tooltip?: readonly string[] | undefined;
}

const TRUNCATE_CSS = {
  display: "block",
  maxWidth: "100%",
  overflow: "hidden",
  textOverflow: "ellipsis",
  whiteSpace: "nowrap",
  minWidth: 0,
} as const;

const PICKER_LIST_CONTAINER_GRID = {
  "@container picker-list (max-width: 64rem)": {
    "& [data-ui-fuzzy-row]": {
      gridTemplateColumns: `${uiSize(18)} minmax(0, 1fr) minmax(0, 1fr) ${uiSize(20)} ${uiSize(70)} ${uiSize(78)} ${uiSize(22)}`,
    },
    "& [data-picker-column='reasoning']": { display: "none" },
  },
  "@container picker-list (max-width: 46rem)": {
    "& [data-ui-fuzzy-row]": {
      gridTemplateColumns: `${uiSize(18)} minmax(0, 1fr) minmax(0, 0.65fr) ${uiSize(20)} ${uiSize(78)} ${uiSize(22)}`,
    },
    "& [data-picker-column='model']": { display: "none" },
  },
  "@container picker-list (max-width: 36rem)": {
    "& [data-ui-fuzzy-row]": {
      gridTemplateColumns: `${uiSize(18)} minmax(0, 1fr) ${uiSize(20)} ${uiSize(78)} ${uiSize(22)}`,
    },
    "& [data-picker-column='secondary']": { display: "none" },
  },
  "@container picker-list (max-width: 26rem)": {
    "& [data-ui-fuzzy-row]": {
      gridTemplateColumns: `${uiSize(18)} minmax(0, 1fr) ${uiSize(20)} ${uiSize(22)}`,
    },
    "& [data-picker-column='ending']": { display: "none" },
  },
} as const;

/** Every row shares this one grid, scoped once on the list container so
 * typing never re-runs Emotion/MUI `sx` container-query merges per row.
 * The end slot holds either activity age or a shortcut (never both). At
 * smaller *list* widths metadata columns yield before icon/title/status. */
function compactResultsListSx(tokens: MatrixUiTokens) {
  return {
    position: "relative",
    flex: 1,
    minWidth: 0,
    outline: "none",
    overflowY: "auto",
    overflowX: "hidden",
    scrollbarGutter: "stable",
    p: uiSize(6),
    display: "flex",
    flexDirection: "column",
    containerType: "inline-size",
    containerName: "picker-list",
    "& [data-picker-group]": {
      display: "flex",
      alignItems: "center",
      gap: uiSize(6),
      px: uiSize(6),
      height: uiSize(23),
      flexShrink: 0,
    },
    "& [data-picker-group][data-picker-group-sep='true']": {
      borderTop: `1px solid ${tokens.border.subtle}`,
    },
    "& [data-picker-group-label]": {
      ...UI_TYPOGRAPHY_VARIANTS.overline,
      color: tokens.text.muted,
    },
    "& [data-picker-group-count]": {
      ...UI_TYPOGRAPHY_VARIANTS.mono,
      color: tokens.text.muted,
      fontSize: UI_TYPE.xs,
    },
    "& [data-ui-fuzzy-row]": {
      appearance: "none",
      border: 0,
      margin: 0,
      font: "inherit",
      boxSizing: "border-box",
      display: "grid",
      gridTemplateColumns: `${uiSize(18)} minmax(0, 1fr) minmax(0, 1fr) ${uiSize(20)} ${uiSize(80)} ${uiSize(48)} ${uiSize(78)} ${uiSize(22)}`,
      columnGap: uiSize(6),
      // A picker is a click-to-select option, not a toolbar target. Its
      // fixed, scaled 28px row never grows on selection, loading or labels.
      height: uiSize(28),
      minHeight: uiSize(28),
      flexShrink: 0,
      width: "100%",
      px: uiSize(6),
      borderRadius: uiSize(UI_RADIUS.control - 1),
      bgcolor: "transparent",
      boxShadow: "none",
      textAlign: "left",
      alignItems: "center",
      color: tokens.text.primary,
      cursor: "pointer",
      outline: "none",
      userSelect: "none",
      "&:hover": { bgcolor: tokens.surface.hover },
    },
    "& [data-ui-fuzzy-row][aria-selected='true']": {
      bgcolor: tokens.accent.softBg,
      boxShadow: `inset 0 0 0 1px ${tokens.accent.softBorder}`,
      "&:hover": { bgcolor: tokens.accent.softBg },
      "& [data-picker-column='title'] > span": { fontWeight: UI_WEIGHT.strong },
    },
    "& [data-ui-fuzzy-row][aria-disabled='true']": {
      color: tokens.text.muted,
      cursor: "default",
    },
    "& [data-picker-column='icon']": {
      display: "inline-flex",
      justifyContent: "center",
      alignItems: "center",
      color: tokens.text.secondary,
    },
    "& [data-picker-column='title']": { minWidth: 0 },
    "& [data-picker-column='title'] > span": {
      ...UI_TYPOGRAPHY_VARIANTS.body,
      ...TRUNCATE_CSS,
      fontWeight: UI_WEIGHT.medium,
      lineHeight: 1.35,
      color: "inherit",
    },
    "& [data-picker-column='secondary']": {
      display: "flex",
      alignItems: "center",
      gap: uiSize(4),
      minWidth: 0,
      overflow: "hidden",
    },
    "& [data-picker-column='secondary'] > span": {
      ...UI_TYPOGRAPHY_VARIANTS.caption,
      ...TRUNCATE_CSS,
      color: tokens.text.muted,
      flex: "0 1 auto",
    },
    "& [data-picker-column='branch']": { minWidth: 0, flex: "1 1 0" },
    "& [data-picker-column='branch'] > span": {
      ...UI_TYPOGRAPHY_VARIANTS.caption,
      ...TRUNCATE_CSS,
      color: tokens.text.muted,
    },
    "& [data-picker-column='status']": {
      display: "inline-flex",
      alignItems: "center",
      justifyContent: "center",
      minWidth: 0,
    },
    "& [data-picker-column='model']": { minWidth: 0 },
    "& [data-picker-column='model'] > span": {
      ...UI_TYPOGRAPHY_VARIANTS.caption,
      ...TRUNCATE_CSS,
      color: tokens.text.secondary,
    },
    "& [data-picker-column='reasoning']": { minWidth: 0 },
    "& [data-picker-column='reasoning'] > span": {
      ...UI_TYPOGRAPHY_VARIANTS.caption,
      ...TRUNCATE_CSS,
      color: tokens.text.muted,
    },
    "& [data-picker-column='ending']": {
      display: "flex",
      alignItems: "center",
      justifyContent: "flex-end",
      minWidth: 0,
      overflow: "hidden",
    },
    "& [data-picker-column='age'] > span": {
      ...UI_TYPOGRAPHY_VARIANTS.mono,
      color: tokens.text.muted,
      fontSize: UI_TYPE.sm,
    },
    "& [data-picker-column='label']": {
      display: "inline-flex",
      justifyContent: "flex-end",
    },
    "& mark[data-fuzzy-mark]": {
      color: tokens.accent.fg,
      bgcolor: tokens.accent.softBg,
      fontWeight: UI_WEIGHT.heading,
      borderRadius: "2px",
      px: "1px",
    },
    ...PICKER_LIST_CONTAINER_GRID,
  } as const;
}

function CompactHighlighted({
  text,
  indices,
}: {
  text: string;
  indices: readonly number[] | undefined;
}): React.JSX.Element {
  if (!indices || indices.length === 0) return <>{text}</>;
  const hit = new Set(indices);
  const runs: { text: string; hit: boolean }[] = [];
  let idx = 0;
  for (const ch of text) {
    const isHit = hit.has(idx++);
    const last = runs[runs.length - 1];
    if (last && last.hit === isHit) last.text += ch;
    else runs.push({ text: ch, hit: isHit });
  }
  return (
    <>
      {runs.map((run, i) =>
        run.hit ? (
          <mark key={i} data-fuzzy-mark="">
            {run.text}
          </mark>
        ) : (
          <Fragment key={i}>{run.text}</Fragment>
        ),
      )}
    </>
  );
}

interface CompactPickerRowProps<T extends FuzzyPickerItem> {
  result: FuzzySearchResult<T>;
  columns: CompactPickerColumns;
  Hint: CompactPickerHint;
  index: number;
  listId: string;
  selected: boolean;
  available: boolean;
  label?: string | undefined;
  onHover: (index: number, x: number, y: number) => void;
  onSelect: (item: T) => void;
}

function CompactPickerRowInner<T extends FuzzyPickerItem>({
  result,
  columns,
  Hint,
  index,
  listId,
  selected,
  available,
  label,
  onHover,
  onSelect,
}: CompactPickerRowProps<T>) {
  const item = result.item.payload;
  const titleMatches = matchesFor(result, "title");
  const subtitleMatches = matchesFor(result, "subtitle");
  return (
    <Hint
      group="list"
      title={() => (
        <Box sx={{ display: "flex", flexDirection: "column", gap: uiSize(2) }}>
          <Text role="micro" weight={UI_WEIGHT.strong} sx={{ overflowWrap: "anywhere" }}>
            {item.title}
          </Text>
          {columns.tooltip?.map((line, i) => (
            <Text key={i} role="micro" sx={{ overflowWrap: "anywhere" }}>
              {line}
            </Text>
          ))}
        </Box>
      )}
      hasInformationGain={(anchor) =>
        !!columns.tooltip?.length ||
        [...anchor.querySelectorAll<HTMLElement>("[data-picker-column] span")].some(
          (el) => el.scrollWidth > el.clientWidth,
        )
      }
    >
      <button
        type="button"
        id={`${listId}-${index}`}
        role="option"
        tabIndex={-1}
        aria-selected={selected}
        aria-disabled={!available}
        data-ui-fuzzy-row={item.id}
        data-palette-index={index}
        data-palette-scope={item.scope}
        data-modal-cursor={selected ? "true" : undefined}
        onMouseMove={(event) => {
          if (available) onHover(index, event.clientX, event.clientY);
        }}
        onClick={() => {
          if (available) onSelect(item);
        }}
      >
        <span data-picker-column="icon">{columns.icon ?? <RowLeadingGlyph row={item} />}</span>
        <span data-picker-column="title">
          <span>
            <CompactHighlighted text={item.title} indices={titleMatches} />
          </span>
        </span>
        <span data-picker-column="secondary">
          <span>
            {columns.subtitle === undefined || columns.subtitle === item.subtitle ? (
              <CompactHighlighted text={item.subtitle ?? ""} indices={subtitleMatches} />
            ) : (
              columns.subtitle
            )}
          </span>
          {columns.branch && (
            <span data-picker-column="branch">
              <span>· {columns.branch}</span>
            </span>
          )}
        </span>
        <span data-picker-column="status">{columns.status}</span>
        <span
          data-picker-column="model"
          data-picker-model-id={columns.model?.raw}
          aria-label={columns.model?.raw}
        >
          <span>{columns.model?.label}</span>
        </span>
        <span data-picker-column="reasoning">
          <span>{columns.reasoning}</span>
        </span>
        <span data-picker-column="ending">
          {columns.shortcut ??
            (columns.age ? (
              <span data-picker-column="age">
                <span>{columns.age}</span>
              </span>
            ) : null)}
        </span>
        <span data-picker-column="label">
          {label && <Keycap keys={label.toUpperCase()} size="xs" state="active" />}
        </span>
      </button>
    </Hint>
  );
}

const CompactPickerRow = memo(CompactPickerRowInner) as typeof CompactPickerRowInner;

export function CompactFuzzyPickerResults<T extends FuzzyPickerItem>({
  entries,
  query,
  resetKey,
  activeIndex,
  listId,
  listRef,
  labels,
  columns,
  Hint,
  available,
  onHover,
  onSelect,
  onScrollCancelLabels,
}: {
  entries: readonly CompactPickerEntry<T>[];
  query: string;
  resetKey: string;
  activeIndex: number;
  listId: string;
  listRef: RefObject<HTMLDivElement | null>;
  labels: ReadonlyMap<string, string>;
  columns: (item: T) => CompactPickerColumns;
  Hint: CompactPickerHint;
  available: (item: T) => boolean;
  onHover: (index: number) => void;
  onSelect: (item: T) => void;
  onScrollCancelLabels: () => void;
}) {
  const tokens = useUiTokens();
  const listSx = useMemo(() => compactResultsListSx(tokens), [tokens]);
  const { limit, onScroll } = useProgressiveRows(resetKey, activeIndex);
  const lastPointer = useRef<{ x: number; y: number } | null>(null);
  const hoverLatest = useRef({ labelsSize: labels.size, onHover });
  hoverLatest.current = { labelsSize: labels.size, onHover };
  const handleRowHover = useCallback((next: number, x: number, y: number) => {
    if (lastPointer.current?.x === x && lastPointer.current.y === y) return;
    lastPointer.current = { x, y };
    if (!hoverLatest.current.labelsSize) hoverLatest.current.onHover(next);
  }, []);
  const activeId = entries[activeIndex]?.result.item.id;
  const prevScroll = useRef({ activeIndex, resetKey });
  useLayoutEffect(() => {
    const list = listRef.current;
    const prev = prevScroll.current;
    prevScroll.current = { activeIndex, resetKey };
    if (!list) return;
    // Typing resets the cursor to row 0: avoid forcing a full-page
    // scrollIntoView layout when the list is already at the top.
    if (activeIndex === 0 && prev.resetKey !== resetKey) {
      if (list.scrollTop !== 0) list.scrollTop = 0;
      return;
    }
    if (activeIndex === 0 && list.scrollTop === 0) return;
    // The keyboard can move beyond the previous mounted prefix; the prefix
    // grows before this layout effect, so the new cursor is always reachable.
    const row = list.querySelector<HTMLElement>(`[data-palette-index="${activeIndex}"]`);
    if (!row) return;
    if (row.offsetParent === list) {
      const top = row.offsetTop;
      const bottom = top + row.offsetHeight;
      const viewTop = list.scrollTop;
      const viewBottom = viewTop + list.clientHeight;
      if (top < viewTop) list.scrollTop = top;
      else if (bottom > viewBottom) list.scrollTop = bottom - list.clientHeight;
    } else {
      row.scrollIntoView({ block: "nearest" });
    }
  }, [activeIndex, activeId, resetKey, listRef]);
  return (
    <Box
      ref={listRef}
      role="listbox"
      tabIndex={-1}
      id={listId}
      aria-label="Search results"
      aria-activedescendant={activeId ? `${listId}-${activeIndex}` : undefined}
      data-palette-results=""
      data-modal-pane="results"
      onScroll={(event) => {
        onScrollCancelLabels();
        onScroll(event);
      }}
      sx={listSx}
    >
      {entries.length === 0 ? (
        <Box
          data-palette-empty=""
          sx={{ display: "grid", placeItems: "center", gap: uiSize(6), p: uiSize(32) }}
        >
          <Text role="body" tone="muted">
            {query.trim() ? `No items match “${query.trim()}”.` : "No items available."}
          </Text>
          <Text role="micro" tone="muted">
            Try fewer words or another scope.
          </Text>
        </Box>
      ) : (
        entries.slice(0, limit).map(({ result, group }, index) => (
          <Fragment key={result.item.id}>
            {group && (
              <div
                data-picker-group={group.id}
                data-picker-group-sep={index ? "true" : undefined}
                role="presentation"
              >
                <span data-picker-group-label="">{group.label}</span>
                <span data-picker-group-count="">{group.count}</span>
              </div>
            )}
            <CompactPickerRow
              result={result}
              columns={columns(result.item.payload)}
              Hint={Hint}
              index={index}
              listId={listId}
              selected={activeIndex === index}
              available={available(result.item.payload)}
              label={labels.get(result.item.id)}
              onHover={handleRowHover}
              onSelect={onSelect}
            />
          </Fragment>
        ))
      )}
      <ScrollEdges />
    </Box>
  );
}
