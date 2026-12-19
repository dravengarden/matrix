import { Box, ButtonBase, Unstable_TrapFocus as FocusTrap } from "@mui/material";
import {
  type ReactNode,
  type RefObject,
  useContext,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import {
  UI_FONT_FAMILY,
  UI_RADIUS,
  UI_TYPE,
  UI_VIEWPORT_MARGIN_PX,
  UI_WEIGHT,
  uiSize,
} from "../tokens/designTokens";
import { Keycap } from "../primitives/Keycap";
import { KeyClaim } from "../primitives/KeyClaim";
import {
  ModalFocusHostContext,
  STATUS_CLEARANCE,
  useFocusLayer,
  useFocusLayerTop,
} from "../primitives/KeyScope";
import { Text } from "../primitives/layout";
import { useUiTokens } from "../primitives/useUiTokens";
import type { FuzzyPickerItem, FuzzyPickerScope } from "./FuzzyPicker";
import {
  CompactFuzzyPickerResults,
  type CompactPickerColumns,
  type CompactPickerEntry,
  type CompactPickerHint,
} from "./FuzzyPickerCompactRows";
import { CloseAction } from "./CloseAction";
import {
  INPUT_PICKER_CLAIMS,
  InputPickerFooter,
  InputPickerSearchBar,
  inputPickerRowSx,
  type InputPickerHint,
} from "./InputPickerChrome";
import type { PickerSearchState } from "./fuzzyPickerSearch";
import type { FuzzySearchResult } from "./fuzzyScore";

export interface CompactPickerScope extends FuzzyPickerScope {
  readonly prefix?: string;
}
export type CompactPickerMode = "insert" | "normal" | "labels";

function CompactScopeBar({
  scopes,
  scope,
  counts,
  mode,
  Hint,
  onScopeChange,
}: {
  scopes: readonly CompactPickerScope[];
  scope: string;
  counts: Readonly<Record<string, number>>;
  mode: CompactPickerMode;
  Hint: CompactPickerHint;
  onScopeChange: (scope: string) => void;
}) {
  const tokens = useUiTokens();
  const tabsRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const tabs = tabsRef.current;
    if (!tabs) return;
    const reveal = () => {
      if (tabs.scrollWidth <= tabs.clientWidth) return;
      const active = tabs.querySelector<HTMLElement>("[aria-selected='true']");
      if (!active) return;
      const host = tabs.getBoundingClientRect();
      const row = active.getBoundingClientRect();
      if (row.left < host.left) tabs.scrollLeft += row.left - host.left;
      else if (row.right > host.right) tabs.scrollLeft += row.right - host.right;
    };
    reveal();
    const observer = new ResizeObserver(reveal);
    observer.observe(tabs);
    return () => observer.disconnect();
  }, [scope]);

  return (
    <Box
      ref={tabsRef}
      role="tablist"
      aria-label="Search scope"
      data-modal-pane="scope"
      data-segmented-tabs=""
      sx={{
        display: "flex",
        alignItems: "center",
        gap: uiSize(2),
        minWidth: 0,
        // The search and Close retain their minimum hit boxes even at a
        // large configured font scale; only the scope strip may scroll.
        flexShrink: 1,
        overflowX: "auto",
        scrollbarWidth: "none",
        "@container picker (max-width: 55rem)": {
          "& [data-picker-scope-label]": {
            maxWidth: uiSize(36),
            textOverflow: "ellipsis",
            overflow: "hidden",
            whiteSpace: "nowrap",
          },
        },
      }}
    >
      {scopes.map((item, index) => {
        const active = item.id === scope;
        const prefixLive = mode === "insert" && !!item.prefix;
        return (
          <Hint
            key={item.id}
            group="toolbar"
            title={() =>
              `${item.label} · ${index + 1} in Normal${item.prefix ? ` · Type ${item.prefix} in Insert` : ""}`
            }
          >
            <ButtonBase
              role="tab"
              tabIndex={-1}
              aria-selected={active}
              aria-label={item.label}
              data-ui-fuzzy-scope={item.id}
              data-segmented-tab={item.id}
              data-selected={String(active)}
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => onScopeChange(item.id)}
              sx={{
                ...inputPickerRowSx(tokens, active),
                minHeight: uiSize(26),
                height: uiSize(26),
                gap: uiSize(4),
                px: uiSize(5),
                flexShrink: 0,
                whiteSpace: "nowrap",
                color: active ? tokens.accent.fg : tokens.text.secondary,
                fontSize: UI_TYPE.sm,
                fontWeight: UI_WEIGHT.medium,
              }}
            >
              <Box component="span" data-picker-scope-label="">
                {item.label}
              </Box>
              <Box
                component="span"
                data-picker-scope-count=""
                sx={{ width: "3ch", textAlign: "right" }}
              >
                <Text role="mono" tone="muted" sx={{ fontSize: UI_TYPE.xs }}>
                  {counts[item.id] ?? 0}
                </Text>
              </Box>
              <Keycap
                keys={prefixLive ? item.prefix! : String(index + 1)}
                size="xs"
                state={prefixLive || mode === "normal" ? "available" : "inactive"}
              />
            </ButtonBase>
          </Hint>
        );
      })}
    </Box>
  );
}

/** Width is reserved by CSS, including with zero matches. Mount the detail
 * controller only when that slot is visible (no invisible preview reads). */
function CompactPreviewSlot({ children }: { children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const [visible, setVisible] = useState(false);
  const tokens = useUiTokens();
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const update = () => setVisible(el.clientWidth > 0);
    update();
    const observer = new ResizeObserver(update);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  return (
    <Box
      ref={ref}
      data-picker-preview-slot=""
      sx={{
        display: "none",
        flexDirection: "column",
        minHeight: 0,
        flexShrink: 0,
        width: "30%",
        borderLeft: `1px solid ${tokens.border.subtle}`,
        bgcolor: tokens.surface.canvas,
        "@container picker (min-width: 900px)": { display: "flex" },
      }}
    >
      {visible ? children : null}
    </Box>
  );
}

export interface CompactFuzzyPickerProps<T extends FuzzyPickerItem> {
  readonly state: PickerSearchState<T>;
  readonly scopes: readonly CompactPickerScope[];
  readonly scope: string;
  readonly query: string;
  readonly resetKey: string;
  readonly mode: CompactPickerMode;
  readonly entries: readonly CompactPickerEntry<T>[];
  readonly activeIndex: number;
  readonly total: number;
  readonly labels: ReadonlyMap<string, string>;
  readonly rootRef: RefObject<HTMLDivElement | null>;
  readonly inputRef: RefObject<HTMLInputElement | null>;
  readonly listRef: RefObject<HTMLDivElement | null>;
  readonly hints: readonly InputPickerHint[];
  readonly columns: (item: T) => CompactPickerColumns;
  readonly Hint: CompactPickerHint;
  readonly available: (item: T) => boolean;
  readonly renderPreview: (result: FuzzySearchResult<T> | undefined) => ReactNode;
  readonly onKeyDown: (event: React.KeyboardEvent<HTMLDivElement>) => void;
  readonly onQueryChange: (query: string) => void;
  readonly onScopeChange: (scope: string) => void;
  readonly onInputFocus: () => void;
  readonly onInputBlur: (next: Element | null) => void;
  readonly onHover: (index: number) => void;
  readonly onSelect: (item: T) => void;
  readonly onClose: () => void;
  readonly onScrollCancelLabels: () => void;
}

/** Controlled compact variant of the shared fuzzy picker. The product owns
 * selection, key routing and side effects; the workbench owns the dense
 * search/scope header, aligned result grid, responsive preview and footer.
 * Other FuzzyPicker callers keep their original standalone layout/keymap. */
export function CompactFuzzyPicker<T extends FuzzyPickerItem>(props: CompactFuzzyPickerProps<T>) {
  const tokens = useUiTokens();
  const hostId = useContext(ModalFocusHostContext);
  const ownId = useId();
  const listId = useId();
  const id = hostId ?? ownId;
  const active = props.entries[props.activeIndex]?.result;
  const scope = props.state.prefixTab ?? props.scope;
  const scopeLabel = props.scopes.find((item) => item.id === scope)?.label ?? scope;
  const insert = props.mode === "insert";
  const live = useFocusLayerTop(id);
  const fuzzy = props.state.query.groups.length > 0;
  // ModalLayer already owns exclusive focus, the scrim and placement. The
  // picker publishes its actual mode and scope without churning the global
  // focus-layer store (StatusLine + every Keycap) on each keystroke count.
  useFocusLayer(
    {
      id,
      kind: "modal",
      label: "Search",
      subLabel: scopeLabel,
      mode: insert ? "INSERT" : "NORMAL",
      hints: [],
    },
    true,
  );
  return (
    <FocusTrap open isEnabled={() => live}>
      <Box
        ref={props.rootRef}
        role="dialog"
        aria-modal="true"
        aria-label="Search"
        tabIndex={-1}
        data-ui-fuzzy-picker={fuzzy ? "fuzzy" : "recent"}
        data-ui-fuzzy-mode={props.mode}
        data-ui-overlay="picker"
        data-ui-overlay-size="workspace"
        data-ui-overlay-surface="desktop"
        data-ui-exclusive-layer=""
        data-desktop-focus-layer={id}
        data-desktop-modal-keys="own"
        data-desktop-keys="own"
        data-desktop-claims={INPUT_PICKER_CLAIMS}
        onKeyDownCapture={(event) => {
          if (live) props.onKeyDown(event);
        }}
        sx={{
          display: "flex",
          flexDirection: "column",
          width: `min(${uiSize(1180)}, calc(100vw - ${UI_VIEWPORT_MARGIN_PX * 2}px))`,
          height: `min(${uiSize(900)}, calc(100dvh - ${UI_VIEWPORT_MARGIN_PX * 2}px - ${STATUS_CLEARANCE}))`,
          maxWidth: "100%",
          bgcolor: tokens.surface.elevated,
          border: `1px solid ${tokens.border.strong}`,
          borderRadius: `${UI_RADIUS.panel}px`,
          boxShadow: tokens.shadow.overlay,
          overflow: "hidden",
          outline: "none",
          containerType: "inline-size",
          containerName: "picker",
        }}
      >
        <KeyClaim keys={["Esc"]} active={props.mode === "labels"}>
          <CompactPickerHeader props={props} listId={listId} scope={scope} active={!!active} />
          <Box sx={{ flex: 1, minHeight: 0, display: "flex", overflow: "hidden" }}>
            <CompactFuzzyPickerResults
              entries={props.entries}
              query={props.query}
              resetKey={props.resetKey}
              activeIndex={props.activeIndex}
              listId={listId}
              listRef={props.listRef}
              labels={props.labels}
              columns={props.columns}
              Hint={props.Hint}
              available={props.available}
              onHover={props.onHover}
              onSelect={props.onSelect}
              onScrollCancelLabels={props.onScrollCancelLabels}
            />
            <CompactPreviewSlot>{props.renderPreview(active)}</CompactPreviewSlot>
          </Box>
          <InputPickerFooter
            hints={props.hints}
            trailing={
              <Text role="mono" tone="muted" sx={{ fontSize: UI_TYPE.xs }}>
                {props.entries.length}/{props.total} · {fuzzy ? "best match" : "frequent & recent"}
              </Text>
            }
          />
        </KeyClaim>
      </Box>
    </FocusTrap>
  );
}

function CompactPickerHeader<T extends FuzzyPickerItem>({
  props,
  listId,
  scope,
  active,
}: {
  props: CompactFuzzyPickerProps<T>;
  listId: string;
  scope: string;
  active: boolean;
}) {
  const tokens = useUiTokens();
  const insert = props.mode === "insert";
  return (
    <Box
      sx={{
        display: "flex",
        alignItems: "center",
        gap: uiSize(6),
        px: uiSize(8),
        py: uiSize(6),
        flexShrink: 0,
        borderBottom: `1px solid ${tokens.border.subtle}`,
      }}
    >
      <Box
        component="span"
        data-ui-fuzzy-mode-badge={props.mode}
        sx={{
          width: "6ch",
          flexShrink: 0,
          fontSize: UI_TYPE.xs,
          fontFamily: UI_FONT_FAMILY.mono,
        }}
      >
        <Text
          role="micro"
          tone={insert ? "accent" : "muted"}
          sx={{ fontFamily: UI_FONT_FAMILY.mono }}
        >
          {props.mode.toUpperCase()}
        </Text>
      </Box>
      <Box data-modal-pane="search" sx={{ flex: 1, minWidth: uiSize(76) }}>
        <InputPickerSearchBar
          inputRef={props.inputRef}
          value={props.query}
          autoFocus
          placeholder="Search…  p: m: a: f: is: k:"
          onFocus={props.onInputFocus}
          onBlur={(event) =>
            props.onInputBlur(event.relatedTarget instanceof Element ? event.relatedTarget : null)
          }
          onChange={(event) => props.onQueryChange(event.target.value)}
          inputProps={{
            "aria-label": "Search",
            "data-mui-focusable": "",
            tabIndex: 0,
            role: "combobox",
            "aria-autocomplete": "list",
            "aria-expanded": true,
            "aria-controls": listId,
            "aria-activedescendant": active ? `${listId}-${props.activeIndex}` : undefined,
            "data-desktop-claims": INPUT_PICKER_CLAIMS,
            "data-desktop-escape": "close",
            spellCheck: false,
            autoComplete: "off",
          }}
          sx={{ minWidth: 0 }}
        />
      </Box>
      <CompactScopeBar
        scopes={props.scopes}
        scope={scope}
        counts={props.state.counts}
        mode={props.mode}
        Hint={props.Hint}
        onScopeChange={props.onScopeChange}
      />
      <CloseAction subject="search" inScope={props.mode !== "labels"} onClick={props.onClose} />
    </Box>
  );
}
