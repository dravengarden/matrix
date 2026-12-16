import { Box, ButtonBase, type SxProps, type Theme } from "@mui/material";
import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import {
  UI_FONT_FAMILY,
  UI_RADIUS,
  UI_TYPE,
  UI_WEIGHT,
  type MatrixUiTokens,
  type UiTone,
  uiSize,
} from "../tokens/designTokens";
import { KeyClaim } from "../primitives/KeyClaim";
import { Divider, Text } from "../primitives/layout";
import { useUiTokens } from "../primitives/useUiTokens";
import { type FuzzyRankableItem, type FuzzySearchResult } from "./fuzzyScore";
import {
  createPickerSearch,
  loadFrecency,
  rememberUse,
  type PickerSearchState,
} from "./fuzzyPickerSearch";

import { CloseAction } from "./CloseAction";
import { FuzzyPickerPreview, QueryChips } from "./FuzzyPickerPreview";
import { FuzzyPickerResultsList } from "./FuzzyPickerViews";
import {
  consumeInputPickerKey,
  INPUT_PICKER_CLAIMS,
  InputPickerFooter,
  inputPickerMotionDelta,
  type InputPickerKeymap,
  useStandaloneInputPickerKeymap,
  InputPickerSearchBar,
  inputPickerRowSx,
  type InputPickerHint,
} from "./InputPickerChrome";
export interface FuzzyPickerItem extends FuzzyRankableItem {
  readonly scope: string;
  readonly icon?: ReactNode | undefined;
  readonly badge?: string | undefined;
  readonly badgeTone?: UiTone | undefined;
  readonly statusTone?: UiTone | undefined;
  readonly running?: boolean | undefined;
  /** Leader slot of a command, also searchable as `tr` / `space tr`. */
  readonly shortcut?: string | undefined;
  readonly previewMeta?: readonly { readonly label: string; readonly value: string }[] | undefined;
  readonly previewBody?: string | undefined;
  /** Extra searchable fields (branch, worktree, session id, headings…). */
  readonly searchFields?:
    | readonly { name: string; label: string; text: string; weight: number }[]
    | undefined;
  /** Facets for `p:` `m:` `a:` `f:` `is:` `k:` filters. */
  readonly facets?: Readonly<Record<string, string | readonly string[]>> | undefined;
}

export interface FuzzyPickerScope {
  readonly id: string;
  readonly label: string;
}

export interface FuzzyPickerProps {
  items: readonly FuzzyPickerItem[];
  scopes?: readonly FuzzyPickerScope[] | undefined;
  initialScope?: string | undefined;
  placeholder?: string | undefined;
  now?: number | undefined;
  onSelect: (item: FuzzyPickerItem) => void;
  onSelectSplit?: ((item: FuzzyPickerItem) => void) | undefined;
  onInspectItem?: ((item: FuzzyPickerItem) => void) | undefined;
  onClose: () => void;
  sx?: SxProps<Theme> | undefined;
  /** Live Desktop callers supply desktopInputPickerKeymap. Standalone scenes track their own search composition. */
  keymap?: InputPickerKeymap | undefined;
}

export type PickerResult = FuzzySearchResult<FuzzyPickerItem>;

function handleFuzzyPickerKeyDown(
  event: React.KeyboardEvent<HTMLDivElement>,
  ctx: {
    keymap: InputPickerKeymap;
    vimMode: "insert" | "normal";
    query: string;
    results: readonly PickerResult[];
    activeIndex: number;
    rootRef: React.RefObject<HTMLDivElement | null>;
    pendingG: React.MutableRefObject<number>;
    cycleScope: (dir: 1 | -1) => void;
    canCycleScope: boolean;
    setQuery: (q: string) => void;
    setVimMode: (m: "insert" | "normal") => void;
    setActiveIndex: React.Dispatch<React.SetStateAction<number>>;
    select: (item: FuzzyPickerItem, split?: boolean) => void;
    onInspectItem: ((item: FuzzyPickerItem) => void) | undefined;
    onClose: () => void;
  },
): void {
  const { desktopImeOwnsKey, shortcutKey, inputPickerMotionKey } = ctx.keymap;
  if (desktopImeOwnsKey(event.nativeEvent)) {
    event.stopPropagation();
    return;
  }
  const key = shortcutKey(event.nativeEvent);
  if (key === null) return;
  const last = Math.max(0, ctx.results.length - 1);
  const anyMod = event.metaKey || event.ctrlKey || event.altKey;
  const move = (delta: number): void => {
    ctx.setActiveIndex((i) => Math.min(last, Math.max(0, i + delta)));
  };
  const leaveSearch = () => {
    ctx.setVimMode("normal");
    ctx.rootRef.current?.focus({ preventScroll: true });
  };
  const current = ctx.results[ctx.activeIndex]?.item.payload;
  const motion = inputPickerMotionKey(event.nativeEvent);
  if (motion) {
    consumeInputPickerKey(event);
    ctx.pendingG.current = 0;
    if (motion === "h" || motion === "l") {
      if (event.repeat) return;
      if (ctx.canCycleScope) ctx.cycleScope(motion === "h" ? -1 : 1);
      else if (motion === "l") {
        if (current) ctx.select(current);
      } else if (ctx.query) ctx.setQuery("");
      else if (ctx.vimMode === "insert") leaveSearch();
      else ctx.onClose();
    } else move(inputPickerMotionDelta(motion));
    return;
  }
  // `⌃⇥` / `⌘⇥` stay with the browser / OS (R3-13); bare `Tab` / `⇧Tab` cycle scope.
  if (key === "Tab" && !anyMod && ctx.canCycleScope) {
    event.preventDefault();
    ctx.cycleScope(event.shiftKey ? -1 : 1);
    return;
  }
  // R3-16: a modified `Esc` (`⇧Esc` Task Manager, `⌘⇧Esc`) is not ours; a
  // held `Esc` never closes the picker it just switched to Normal.
  if (key === "Escape" && !anyMod && !event.shiftKey) {
    consumeInputPickerKey(event);
    if (event.repeat) return;
    if (ctx.vimMode === "insert") {
      // Keep focus inside the picker (K-01): its root owns Normal-mode keys.
      leaveSearch();
    } else {
      ctx.onClose();
    }
    return;
  }
  if (key === "Enter" && current && !event.altKey && !event.shiftKey) {
    event.preventDefault();
    if (event.repeat) return; // a held Enter never opens twice
    ctx.select(current, event.metaKey || event.ctrlKey);
    return;
  }
  // Bare Normal-mode keys never claim a modified chord (⌘S, ⌘D, ⌘L…).
  if (anyMod) return;
  if (key === "ArrowDown") return void (event.preventDefault(), move(1));
  if (key === "ArrowUp") return void (event.preventDefault(), move(-1));
  if (ctx.vimMode !== "normal") return;
  // A bare modifier never completes or cancels `gg` (R2-12).
  if (key === "Shift" || key === "Control" || key === "Alt" || key === "Meta") return;
  const gArmed = ctx.pendingG.current > 0 && Date.now() - ctx.pendingG.current < 1000;
  ctx.pendingG.current = 0;
  if (gArmed) {
    // `gg` jumps to the top; any other continuation is consumed (FOCUS.md
    // "Sequential chords").
    event.preventDefault();
    if (key === "g") ctx.setActiveIndex(0);
    return;
  }
  if (key === "j" || key === "J") return void (event.preventDefault(), move(1));
  if (key === "k" || key === "K") return void (event.preventDefault(), move(-1));
  if (key === "g") {
    event.preventDefault();
    if (!event.repeat) ctx.pendingG.current = Date.now();
    return;
  }
  if (key === "G") return void (event.preventDefault(), ctx.setActiveIndex(last));
  if (key === "/" || key === "i" || key === "a") {
    event.preventDefault();
    ctx.setVimMode("insert");
    return;
  }
  if ((key === "l" || key === "L") && current)
    return void (event.preventDefault(), ctx.select(current));
  if ((key === "s" || key === "S") && current && ctx.onInspectItem) {
    event.preventDefault();
    ctx.onInspectItem(current);
    return;
  }
  if (key >= "1" && key <= "9") {
    const picked = ctx.results[Number(key) - 1]?.item.payload;
    if (picked) {
      event.preventDefault();
      ctx.select(picked);
    }
  }
}

/**
 * R2-12: focus left the search field — Normal mode, and the picker keeps the
 * keys: a click that focused nothing hands them to the root (no Insert trap).
 */
function leaveInsert(
  rootRef: React.RefObject<HTMLDivElement | null>,
  next: Element | null,
  setVimMode: (mode: "insert" | "normal") => void,
): void {
  setVimMode("normal");
  if (next && rootRef.current?.contains(next)) return;
  // R3-13: only a click that focused nothing (focus fell to <body>) hands the
  // keys to the root. Focus that legitimately moved elsewhere (another
  // window, a host control, DevTools) is never pulled back.
  if (next) return;
  requestAnimationFrame(() => {
    const active = document.activeElement;
    if (active === null || active === document.body)
      rootRef.current?.focus({ preventScroll: true });
  });
}

/**
 * Global fuzzy picker (FOCUS.md "Recent" / `␣␣`): sessions, docs, surfaces,
 * commands and settings in one searchable list. Empty query ranks by
 * frecency; typing runs `searchFuzzy` (optimal alignment, acronyms, typo
 * tolerance, pinyin, facets, fzf operators, scope prefixes). The query is
 * echoed as chips, each tab counts its matches, and a row that matched in a
 * non-title field says where (`↳ Branch feat/…`).
 */
const DEFAULT_SCOPES: readonly FuzzyPickerScope[] = [
  { id: "all", label: "All" },
  { id: "sessions", label: "Sessions" },
  { id: "docs", label: "Docs" },
  { id: "surfaces", label: "Surfaces" },
  { id: "commands", label: "Commands" },
];

function fuzzyPickerRootSx(tokens: MatrixUiTokens, sx: SxProps<Theme> | undefined): SxProps<Theme> {
  return [
    {
      display: "flex",
      flexDirection: "column",
      width: `min(${uiSize(1060)}, calc(100vw - 48px))`,
      height: `min(${uiSize(680)}, calc(100vh - 72px))`,
      bgcolor: tokens.surface.elevated,
      border: `1px solid ${tokens.border.strong}`,
      borderRadius: `${String(UI_RADIUS.panel)}px`,
      boxShadow: tokens.shadow.overlay,
      overflow: "hidden",
      outline: "none",
      "& [data-ui-fuzzy-row]": inputPickerRowSx(tokens, false),
      "& [data-ui-fuzzy-row][aria-selected='true']": inputPickerRowSx(tokens, true),
    },
    ...(Array.isArray(sx) ? sx : sx ? [sx] : []),
  ] as SxProps<Theme>;
}

function PickerHeader({
  vimMode,
  query,
  placeholder,
  scope,
  scopes,
  state,
  tokens,
  inputRef,
  onFocusInput,
  onBlurInput,
  onQueryChange,
  onScopeChange,
  onClose,
}: {
  vimMode: "insert" | "normal";
  query: string;
  placeholder: string;
  scope: string;
  scopes: readonly FuzzyPickerScope[];
  state: PickerSearchState<FuzzyPickerItem>;
  tokens: MatrixUiTokens;
  inputRef: React.RefObject<HTMLInputElement | null>;
  onFocusInput: () => void;
  onBlurInput: (next: Element | null) => void;
  onQueryChange: (next: string) => void;
  onScopeChange: (next: string) => void;
  onClose: () => void;
}) {
  return (
    <Box
      sx={{ display: "flex", flexDirection: "column", gap: uiSize(6), p: uiSize(8), flexShrink: 0 }}
    >
      <Box sx={{ display: "flex", alignItems: "center", gap: uiSize(8) }}>
        <Text
          role="micro"
          tone={vimMode === "insert" ? "accent" : "muted"}
          data-ui-fuzzy-mode-badge={vimMode}
          sx={{ fontFamily: UI_FONT_FAMILY.mono, flexShrink: 0 }}
        >
          {vimMode === "insert" ? "INSERT" : "NORMAL"}
        </Text>
        <InputPickerSearchBar
          sx={{ flex: 1 }}
          inputRef={inputRef}
          value={query}
          placeholder={placeholder}
          onFocus={onFocusInput}
          onBlur={(event) =>
            onBlurInput(event.relatedTarget instanceof Element ? event.relatedTarget : null)
          }
          onChange={(event) => onQueryChange(event.target.value)}
          inputProps={{ "aria-label": "Fuzzy search", spellCheck: false, autoComplete: "off" }}
        />
        <CloseAction subject="search" inScope={vimMode === "normal"} onClick={onClose} />
      </Box>
      <QueryChips state={state} scopes={scopes} tokens={tokens} typing={vimMode === "insert"} />
      <Box
        role="tablist"
        sx={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: uiSize(4) }}
      >
        {scopes.map((item) => {
          const active = item.id === (state.prefixTab ?? scope);
          return (
            <ButtonBase
              key={item.id}
              role="tab"
              aria-selected={active}
              data-ui-fuzzy-scope={item.id}
              onClick={() => onScopeChange(item.id)}
              sx={{
                ...inputPickerRowSx(tokens, active),
                minHeight: uiSize(24),
                gap: uiSize(5),
                px: uiSize(8),
                fontSize: UI_TYPE.sm,
                fontWeight: active ? UI_WEIGHT.strong : UI_WEIGHT.medium,
                color: active ? tokens.accent.fg : tokens.text.secondary,
              }}
            >
              {item.label}
              <Text role="mono" tone="muted" sx={{ fontSize: UI_TYPE.xs }}>
                {state.counts[item.id] ?? 0}
              </Text>
            </ButtonBase>
          );
        })}
      </Box>
    </Box>
  );
}

function PickerFooter({
  vimMode,
  fuzzy,
  count,
  total,
  canCycleScope,
  query,
  hasPreview,
  canSplit,
  canInspect,
}: {
  vimMode: "insert" | "normal";
  fuzzy: boolean;
  count: number;
  total: number;
  canCycleScope: boolean;
  query: string;
  hasPreview: boolean;
  canSplit: boolean;
  canInspect: boolean;
}) {
  const hints: InputPickerHint[] = [
    { keys: vimMode === "normal" ? "J/K" : "⌃J/K", label: "Move" },
    { keys: "⌃D/U", label: "Half page" },
    ...(canCycleScope
      ? [{ keys: "⌃H/L", label: "Scope" }]
      : [
          {
            keys: "⌃H/L",
            label: query ? "Clear/Open" : vimMode === "insert" ? "Normal/Open" : "Close/Open",
          },
        ]),
  ];
  if (vimMode === "normal") {
    hints.push({ keys: "⌃J/K", label: "Move" });
    hints.push({ keys: "1–9", label: "Open nth" }, { keys: "/", label: "Search" });
    hints.push({ keys: "L", label: "Open" });
    if (canInspect && !hasPreview) hints.push({ keys: "S", label: "Settings" });
  } else hints.push({ keys: "Esc", label: "Normal" });
  if (canCycleScope) hints.push({ keys: "Tab", label: "Scope" });
  if (!hasPreview) {
    hints.push({ keys: "↵", label: "Open" });
    if (canSplit) hints.push({ keys: "⌘↵", label: "Split" });
  }
  return (
    <KeyClaim keys={["Esc"]} active={vimMode === "insert"}>
      <InputPickerFooter
        hints={hints}
        trailing={
          <Text role="mono" tone="muted" sx={{ fontSize: UI_TYPE.xs }}>
            {count}/{total} · {fuzzy ? "best match" : "frequent & recent"}
          </Text>
        }
      />
    </KeyClaim>
  );
}

function nextPickerScope(scopes: readonly FuzzyPickerScope[], current: string, direction: 1 | -1) {
  const index = Math.max(
    0,
    scopes.findIndex((scope) => scope.id === current),
  );
  return scopes[(index + direction + scopes.length) % scopes.length];
}

export function FuzzyPicker({
  items,
  scopes = DEFAULT_SCOPES,
  initialScope = "all",
  placeholder = "Search sessions, docs, commands and settings…",
  now = Date.now(),
  onSelect,
  onSelectSplit,
  onInspectItem,
  onClose,
  sx,
  keymap,
}: FuzzyPickerProps): React.JSX.Element {
  const tokens = useUiTokens();
  const inputRef = useRef<HTMLInputElement | null>(null);
  const standalone = useStandaloneInputPickerKeymap(inputRef);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const pendingG = useRef(0);
  const [query, setQuery] = useState("");
  const [scope, setScope] = useState(initialScope);
  const [vimMode, setVimMode] = useState<"insert" | "normal">("insert");
  const [activeIndex, setActiveIndex] = useState(0);

  const search = useMemo(
    () => createPickerSearch(items, { now, frecency: loadFrecency() }),
    [items, now],
  );
  const state = useMemo(() => search(query, scope), [search, query, scope]);
  const fuzzy = state.query.groups.length > 0;
  const changeScope = (next: string) => {
    // An explicit scope choice supersedes the query's one-character prefix.
    if (state.prefixTab) setQuery(query.slice(1));
    setScope(next);
  };

  useEffect(() => {
    setActiveIndex(0);
  }, [query, scope]);

  useEffect(() => {
    if (vimMode === "insert") inputRef.current?.focus();
  }, [vimMode]);

  const cycleScope = (dir: 1 | -1): void => {
    const next = nextPickerScope(scopes, state.prefixTab ?? scope, dir);
    if (next) changeScope(next.id);
  };

  const select = (item: FuzzyPickerItem, split = false): void => {
    rememberUse(item.id, now);
    if (split && onSelectSplit) onSelectSplit(item);
    else onSelect(item);
  };

  const handleKeyDown = (event: React.KeyboardEvent<HTMLDivElement>): void => {
    handleFuzzyPickerKeyDown(event, {
      keymap: keymap ?? standalone.keymap,
      vimMode,
      query,
      results: state.results,
      activeIndex,
      rootRef,
      pendingG,
      cycleScope,
      canCycleScope: scopes.length > 1,
      setQuery,
      setVimMode,
      setActiveIndex,
      select,
      onInspectItem,
      onClose,
    });
  };

  return (
    <Box
      ref={rootRef}
      role="dialog"
      aria-modal="true"
      aria-label="Search"
      tabIndex={-1}
      data-ui-fuzzy-picker={fuzzy ? "fuzzy" : "recent"}
      data-ui-fuzzy-mode={vimMode}
      // R3-13/L82: the one exclusive-layer marker — no router acts behind it.
      data-ui-exclusive-layer=""
      data-desktop-claims={INPUT_PICKER_CLAIMS}
      onKeyDownCapture={handleKeyDown}
      onCompositionStartCapture={standalone.onCompositionStartCapture}
      onCompositionEndCapture={standalone.onCompositionEndCapture}
      onBlurCapture={standalone.onBlurCapture}
      sx={fuzzyPickerRootSx(tokens, sx)}
    >
      <PickerHeader
        vimMode={vimMode}
        query={query}
        placeholder={placeholder}
        scope={scope}
        scopes={scopes}
        state={state}
        tokens={tokens}
        inputRef={inputRef}
        onFocusInput={() => setVimMode("insert")}
        onBlurInput={(next) => leaveInsert(rootRef, next, setVimMode)}
        onClose={onClose}
        onQueryChange={setQuery}
        onScopeChange={changeScope}
      />

      <Divider />

      <Box sx={{ display: "flex", flex: 1, minHeight: 0, overflow: "hidden" }}>
        <FuzzyPickerResultsList
          results={state.results}
          activeIndex={activeIndex}
          query={query}
          fuzzy={fuzzy}
          now={now}
          tokens={tokens}
          onHover={setActiveIndex}
          onSelect={(item) => select(item)}
          normalKeysLive={vimMode === "normal"}
        />

        <FuzzyPickerPreview
          result={state.results[activeIndex]}
          tokens={tokens}
          now={now}
          onSelect={(item) => select(item)}
          onSelectSplit={onSelectSplit ? (item) => select(item, true) : undefined}
          onInspectItem={onInspectItem}
          normalKeysLive={vimMode === "normal"}
        />
      </Box>

      <PickerFooter
        vimMode={vimMode}
        fuzzy={fuzzy}
        count={state.results.length}
        total={items.length}
        canCycleScope={scopes.length > 1}
        query={query}
        canSplit={onSelectSplit !== undefined}
        canInspect={onInspectItem !== undefined}
        hasPreview={state.results[activeIndex] !== undefined}
      />
    </Box>
  );
}
