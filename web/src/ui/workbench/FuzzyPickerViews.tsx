import { Box, ButtonBase } from "@mui/material";
import { useEffect, useRef, useState } from "react";
import {
  UI_FONT_FAMILY,
  UI_MOTION,
  UI_RADIUS,
  type MatrixUiTokens,
  uiSize,
  UI_TYPE,
  UI_WEIGHT,
} from "../tokens/designTokens";
import { Keycap } from "../primitives/Keycap";
import { Divider, Text } from "../primitives/layout";
import { FirstLineGlyph } from "../primitives/FirstLineGlyph";
import { RowLeadingGlyph, RowTrailingBadge } from "../primitives/RowBadge";
import { useUiTokens } from "../primitives/useUiTokens";
import { CloseAction } from "./CloseAction";
import { formatRecentAge } from "./fuzzyScore";
import { type PickerSearchState } from "./fuzzyPickerSearch";

import type { FuzzyPickerItem, FuzzyPickerScope, PickerResult } from "./FuzzyPicker";
import { fieldText, Highlighted, matchesFor, QueryChips } from "./FuzzyPickerPreview";
export function FuzzyPickerFooter({
  vimMode,
  sortMode,
  count,
  total,
  canSplit = false,
  canInspect = false,
  hasPreview = false,
}: {
  vimMode: "insert" | "normal";
  sortMode: "recent" | "fuzzy";
  count: number;
  total: number;
  /** R3-13: optional actions list their keys only when wired. */
  canSplit?: boolean;
  canInspect?: boolean;
  /** A result is selected: its preview pane draws the `↵` / `⌘↵` actions. */
  hasPreview?: boolean;
}): React.JSX.Element {
  const tokens = useUiTokens();
  // R3-13/L79: one live `Esc` on screen. In Normal, Close's `Esc` is the
  // header CloseAction's — the footer does not repeat it.
  // `↵` Open and `⌘↵` Split are drawn once, on the preview's actions (L74
  // one live binding per key); the footer lists them only with no preview.
  const hints = (
    vimMode === "insert"
      ? [
          { keys: "⌃J/⌃K", label: "Move" },
          { keys: "Tab", label: "Scope" },
          hasPreview ? null : { keys: "↵", label: "Open" },
          canSplit && !hasPreview ? { keys: "⌘↵", label: "Split" } : null,
          { keys: "⌃U", label: "Clear" },
          { keys: "Esc", label: "Normal" },
        ]
      : [
          { keys: "J/K", label: "Move" },
          { keys: "1–9", label: "Open nth" },
          { keys: "/", label: "Search" },
          { keys: hasPreview ? "L" : "L/↵", label: "Open" },
          canInspect && !hasPreview ? { keys: "S", label: "Settings" } : null,
        ]
  ).filter((h): h is { keys: string; label: string } => h !== null);
  return (
    <Box
      sx={{
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: uiSize(10),
        flexWrap: "wrap",
        px: uiSize(14),
        py: uiSize(8),
        bgcolor: tokens.surface.subtle,
      }}
    >
      <Box sx={{ display: "flex", alignItems: "center", gap: uiSize(10), flexWrap: "wrap" }}>
        {hints.map((h) => (
          <Box key={h.keys} sx={{ display: "inline-flex", alignItems: "center", gap: uiSize(4) }}>
            <Keycap keys={h.keys} size="xs" />
            <Text role="micro" tone="muted">
              {h.label}
            </Text>
          </Box>
        ))}
      </Box>
      <Text role="mono" tone="muted" sx={{ fontSize: UI_TYPE.sm }}>
        {`${String(count)}/${String(total)} · ${sortMode === "recent" ? "frequent & recent" : "best match"}`}
      </Text>
    </Box>
  );
}

function ResultRow({
  result,
  idx,
  selected,
  fuzzy,
  now,
  tokens,
  onHover,
  onSelect,
  normalKeysLive = true,
}: {
  result: PickerResult;
  idx: number;
  selected: boolean;
  fuzzy: boolean;
  now: number;
  tokens: MatrixUiTokens;
  onHover: (idx: number) => void;
  onSelect: (item: FuzzyPickerItem) => void;
  /** Bare digit caps only fire in Normal mode (L70/L74). */
  normalKeysLive?: boolean;
}): React.JSX.Element {
  const item = result.item.payload;
  const titleHit = matchesFor(result, "title");
  const reasonText =
    fuzzy && result.reason.field !== "title" && result.reason.field !== "subtitle"
      ? fieldText(item, result.reason.field)
      : undefined;
  return (
    <ButtonBase
      role="option"
      aria-selected={selected}
      data-ui-fuzzy-row={item.id}
      onMouseEnter={() => onHover(idx)}
      onClick={() => onSelect(item)}
      sx={{
        width: "100%",
        display: "flex",
        alignItems: "flex-start",
        gap: uiSize(8),
        px: uiSize(8),
        py: uiSize(6),
        borderRadius: `${String(UI_RADIUS.inset)}px`,
        bgcolor: selected ? tokens.surface.selected : "transparent",
        boxShadow: selected ? `inset 0 0 0 1px ${tokens.border.focusItem}` : "none",
        textAlign: "left",
        transition: `background-color ${UI_MOTION.instant}`,
      }}
    >
      <FirstLineGlyph
        sx={{ width: uiSize(16), color: selected ? tokens.accent.fg : tokens.text.muted }}
      >
        <RowLeadingGlyph row={item} />
      </FirstLineGlyph>
      <Box sx={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column", gap: "1px" }}>
        <Box
          component="span"
          sx={{
            fontSize: UI_TYPE.md,
            lineHeight: 1.38,
            fontWeight: selected ? UI_WEIGHT.strong : UI_WEIGHT.medium,
            color: tokens.text.primary,
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
          }}
        >
          <Highlighted text={item.title} indices={titleHit} tokens={tokens} />
        </Box>
        {item.subtitle ? (
          <Text role="micro" tone="muted" truncate>
            <Highlighted
              text={item.subtitle}
              indices={matchesFor(result, "subtitle")}
              tokens={tokens}
            />
          </Text>
        ) : null}
        {reasonText ? (
          <Box
            component="span"
            data-ui-fuzzy-reason={result.reason.field}
            sx={{
              display: "flex",
              alignItems: "baseline",
              gap: uiSize(5),
              minWidth: 0,
              fontSize: UI_TYPE.xs,
              color: tokens.text.muted,
            }}
          >
            <Box component="span" sx={{ flexShrink: 0, fontWeight: UI_WEIGHT.strong }}>
              {`↳ ${result.reason.label}`}
            </Box>
            <Box
              component="span"
              sx={{
                fontFamily: UI_FONT_FAMILY.mono,
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
                minWidth: 0,
              }}
            >
              <Highlighted
                text={reasonText}
                indices={matchesFor(result, result.reason.field)}
                tokens={tokens}
              />
            </Box>
          </Box>
        ) : null}
      </Box>
      <Box
        sx={{
          display: "inline-flex",
          alignItems: "center",
          gap: uiSize(6),
          flexShrink: 0,
          alignSelf: "center",
        }}
      >
        <RowTrailingBadge row={item} />
        {item.shortcut ? <Keycap keys={item.shortcut} size="xs" /> : null}
        {!fuzzy ? (
          <Text role="mono" tone="muted" sx={{ fontSize: UI_TYPE.xs, textAlign: "right" }}>
            {formatRecentAge(item.lastUsedAt, now)}
          </Text>
        ) : null}
        {idx < 9 ? (
          <Keycap
            keys={String(idx + 1)}
            size="xs"
            state={!normalKeysLive ? "inactive" : selected ? "active" : "available"}
          />
        ) : null}
      </Box>
    </ButtonBase>
  );
}

/** Progressive prefix rendering: keep keyboard destinations mounted and
 * extend the prefix before the scroll reader reaches its end. */
export function progressiveRowLimit(previous: number, selected: number, reset: boolean): number {
  return Math.max(reset ? 60 : previous, selected + 20);
}

export function useProgressiveRows(resetKey: unknown, selected: number) {
  const [window, setWindow] = useState({ resetKey, limit: 60 });
  const limit = progressiveRowLimit(window.limit, selected, window.resetKey !== resetKey);
  if (window.limit !== limit) {
    setWindow({ resetKey, limit });
  }
  return {
    limit,
    onScroll: (event: React.UIEvent<HTMLElement>) => {
      const el = event.currentTarget;
      if (el.scrollHeight - el.scrollTop - el.clientHeight < 240) {
        setWindow((current) => ({
          resetKey,
          limit: current.resetKey === resetKey ? current.limit + 60 : 120,
        }));
      }
    },
  };
}

export function FuzzyPickerResultsList({
  results,
  activeIndex,
  query,
  fuzzy,
  now,
  tokens,
  onHover,
  onSelect,
  normalKeysLive,
}: {
  results: readonly PickerResult[];
  activeIndex: number;
  query: string;
  fuzzy: boolean;
  now: number;
  tokens: MatrixUiTokens;
  onHover: (idx: number) => void;
  onSelect: (item: FuzzyPickerItem) => void;
  normalKeysLive: boolean;
}): React.JSX.Element {
  const listRef = useRef<HTMLDivElement | null>(null);
  const { limit, onScroll } = useProgressiveRows(results, activeIndex);
  useEffect(() => {
    listRef.current
      ?.querySelector<HTMLElement>(`[role="option"][aria-selected="true"]`)
      ?.scrollIntoView({ block: "nearest" });
  }, [activeIndex]);
  return (
    <Box
      ref={listRef}
      onScroll={onScroll}
      role="listbox"
      aria-label="Picker results"
      sx={{
        width: "52%",
        minWidth: uiSize(280),
        flexShrink: 0,
        borderRight: `1px solid ${tokens.border.subtle}`,
        overflowY: "auto",
        p: uiSize(6),
        display: "flex",
        flexDirection: "column",
        gap: "2px",
      }}
    >
      {results.length === 0 ? (
        <Box
          sx={{
            py: uiSize(32),
            px: uiSize(16),
            display: "flex",
            flexDirection: "column",
            gap: uiSize(6),
            alignItems: "center",
          }}
        >
          <Text role="caption" tone="muted">{`No results for “${query}”`}</Text>
          <Text role="micro" tone="muted">
            Try fewer words, another scope (Tab), or remove a filter
          </Text>
        </Box>
      ) : (
        results
          .slice(0, limit)
          .map((result, idx) => (
            <ResultRow
              key={result.item.id}
              result={result}
              idx={idx}
              selected={idx === activeIndex}
              fuzzy={fuzzy}
              now={now}
              tokens={tokens}
              onHover={onHover}
              onSelect={onSelect}
              normalKeysLive={normalKeysLive}
            />
          ))
      )}
    </Box>
  );
}

/** The search field (R2-12: leaving it, e.g. a click on a tab, is Normal mode). */
function FuzzyPickerInput({
  inputRef,
  query,
  placeholder,
  onFocusInput,
  onBlurInput,
  onQueryChange,
}: {
  inputRef: React.RefObject<HTMLInputElement | null>;
  query: string;
  placeholder: string;
  onFocusInput: () => void;
  onBlurInput: (next: Element | null) => void;
  onQueryChange: (next: string) => void;
}): React.JSX.Element {
  const tokens = useUiTokens();
  return (
    <input
      ref={inputRef}
      type="text"
      value={query}
      onFocus={onFocusInput}
      onBlur={(e) => onBlurInput(e.relatedTarget instanceof Element ? e.relatedTarget : null)}
      onChange={(e) => onQueryChange(e.target.value)}
      placeholder={placeholder}
      aria-label="Fuzzy search"
      spellCheck={false}
      autoComplete="off"
      style={{
        flex: 1,
        minWidth: 0,
        border: 0,
        outline: "none",
        background: "transparent",
        color: tokens.text.primary,
        fontFamily: UI_FONT_FAMILY.ui,
        // Every single-line search / command field is `base`.
        fontSize: UI_TYPE.base,
      }}
    />
  );
}

export function FuzzyPickerHeader({
  vimMode,
  query,
  placeholder,
  scope,
  scopes,
  state,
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
  inputRef: React.RefObject<HTMLInputElement | null>;
  onFocusInput: () => void;
  onBlurInput: (next: Element | null) => void;
  onQueryChange: (next: string) => void;
  onScopeChange: (next: string) => void;
  onClose?: (() => void) | undefined;
}): React.JSX.Element {
  const tokens = useUiTokens();
  const activeTab = state.prefixTab ?? scope;
  return (
    <>
      <Box
        sx={{
          display: "flex",
          alignItems: "center",
          gap: uiSize(8),
          px: uiSize(14),
          pt: uiSize(10),
          pb: uiSize(6),
          bgcolor: tokens.surface.panel,
          flexShrink: 0,
        }}
      >
        {/* The Vim mode is a label, not a key: no keycap (it is never pressed). */}
        <Text
          role="micro"
          tone={vimMode === "insert" ? "accent" : "muted"}
          data-ui-fuzzy-mode-badge={vimMode}
          sx={{ fontFamily: UI_FONT_FAMILY.mono, flexShrink: 0, letterSpacing: "0.04em" }}
        >
          {vimMode === "insert" ? "INSERT" : "NORMAL"}
        </Text>
        <FuzzyPickerInput
          inputRef={inputRef}
          query={query}
          placeholder={placeholder}
          onFocusInput={onFocusInput}
          onBlurInput={onBlurInput}
          onQueryChange={onQueryChange}
        />
        {/* One live Esc: in Insert it returns to Normal, so Close's Esc is dimmed. */}
        {onClose ? (
          <CloseAction subject="search" inScope={vimMode === "normal"} onClick={onClose} />
        ) : null}
      </Box>
      <Box
        sx={{
          px: uiSize(14),
          pb: uiSize(9),
          bgcolor: tokens.surface.panel,
          flexShrink: 0,
          minHeight: uiSize(20),
        }}
      >
        <QueryChips state={state} scopes={scopes} tokens={tokens} typing={vimMode === "insert"} />
      </Box>
      <Divider />
      <Box
        sx={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: uiSize(8),
          px: uiSize(12),
          py: uiSize(6),
          bgcolor: tokens.surface.subtle,
          flexShrink: 0,
        }}
      >
        <Box
          role="tablist"
          sx={{ display: "flex", alignItems: "center", gap: uiSize(4), flexWrap: "wrap" }}
        >
          {scopes.map((s) => {
            const active = s.id === activeTab;
            const count = state.counts[s.id] ?? 0;
            return (
              <ButtonBase
                key={s.id}
                role="tab"
                aria-selected={active}
                data-ui-fuzzy-scope={s.id}
                onClick={() => onScopeChange(s.id)}
                sx={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: uiSize(5),
                  height: uiSize(24),
                  px: uiSize(8),
                  borderRadius: `${String(UI_RADIUS.inset)}px`,
                  bgcolor: active ? tokens.accent.softBg : "transparent",
                  border: `1px solid ${active ? tokens.accent.softBorder : "transparent"}`,
                  color: active
                    ? tokens.accent.fg
                    : count === 0
                      ? tokens.text.muted
                      : tokens.text.secondary,
                  fontSize: UI_TYPE.sm,
                  fontWeight: active ? UI_WEIGHT.strong : UI_WEIGHT.medium,
                  opacity: count === 0 && !active ? 0.6 : 1,
                  transition: `background-color ${UI_MOTION.instant}`,
                }}
              >
                {s.label}
                <Box
                  component="span"
                  sx={{ fontFamily: UI_FONT_FAMILY.mono, fontSize: UI_TYPE.xs, opacity: 0.8 }}
                >
                  {String(count)}
                </Box>
              </ButtonBase>
            );
          })}
        </Box>
        <Box sx={{ display: "inline-flex", alignItems: "center", gap: uiSize(5) }}>
          <Keycap keys="Tab" size="xs" />
          <Text role="micro" tone="muted">
            Scope
          </Text>
        </Box>
      </Box>
    </>
  );
}
