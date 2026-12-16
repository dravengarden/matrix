import { Box } from "@mui/material";
import type { ReactNode } from "react";
import { ScrollEdges } from "@cowboy/app-shell";
import {
  UI_FONT_FAMILY,
  UI_RADIUS,
  type MatrixUiTokens,
  type UiTone,
  uiSize,
  UI_TYPE,
  UI_WEIGHT,
  UI_CHIP_LABEL,
} from "../tokens/designTokens";
import { Action } from "../primitives/Action";
import { Keycap } from "../primitives/Keycap";
import { KeyScope } from "../primitives/KeyScope";
import { Surface, Text } from "../primitives/layout";
import { FirstLineGlyph } from "../primitives/FirstLineGlyph";
import { RowLeadingGlyph, RowTrailingBadge } from "../primitives/RowBadge";
import type { FuzzyTerm } from "./fuzzyQuery";
import { formatRecentAge } from "./fuzzyScore";
import { queryChips, type PickerSearchState } from "./fuzzyPickerSearch";

import type { FuzzyPickerItem, FuzzyPickerScope, PickerResult } from "./FuzzyPicker";
/** Query syntax shown while the query is empty (the picker teaches itself). */
const SYNTAX_HINTS: readonly { keys: string; label: string }[] = [
  { keys: ">", label: "commands" },
  { keys: "@", label: "sessions" },
  { keys: "#", label: "docs" },
  { keys: ":", label: "settings" },
  { keys: "p:", label: "provider" },
  { keys: "m:", label: "machine" },
  { keys: "is:", label: "running · approval · failed" },
  { keys: "'", label: "exact" },
  { keys: "!", label: "exclude" },
  { keys: "|", label: "or" },
];

export function Highlighted({
  text,
  indices,
  tokens,
}: {
  text: string;
  indices: readonly number[] | undefined;
  tokens: MatrixUiTokens;
}): React.JSX.Element {
  if (!indices || indices.length === 0) return <>{text}</>;
  const hit = new Set(indices);
  const runs: { text: string; hit: boolean }[] = [];
  Array.from(text).forEach((ch, idx) => {
    const isHit = hit.has(idx);
    const last = runs[runs.length - 1];
    if (last && last.hit === isHit) last.text += ch;
    else runs.push({ text: ch, hit: isHit });
  });
  return (
    <>
      {runs.map((run, i) =>
        run.hit ? (
          <Box
            key={i}
            component="mark"
            sx={{
              color: tokens.accent.fg,
              bgcolor: tokens.accent.softBg,
              fontWeight: UI_WEIGHT.heading,
              borderRadius: "2px",
              px: "1px",
            }}
          >
            {run.text}
          </Box>
        ) : (
          <span key={i}>{run.text}</span>
        ),
      )}
    </>
  );
}

export function matchesFor(result: PickerResult, field: string): readonly number[] | undefined {
  return result.matches.find((m) => m.field === field)?.indices;
}

export function fieldText(item: FuzzyPickerItem, field: string): string | undefined {
  if (field === "title") return item.title;
  if (field === "subtitle") return item.subtitle;
  if (field.startsWith("meta:")) {
    const label = field.slice(5);
    return item.previewMeta?.find((m) => m.label.toLowerCase() === label)?.value;
  }
  if (field === "body") return item.previewBody;
  if (field === "shortcut") return item.shortcut;
  return item.searchFields?.find((f) => f.name === field)?.text;
}

const CHIP_TONE: Record<FuzzyTerm["kind"], UiTone> = {
  term: "neutral",
  exact: "info",
  prefix: "info",
  suffix: "info",
  negate: "error",
  facet: "accent",
  or: "neutral",
};

function chipLabel(term: FuzzyTerm): string {
  if (term.kind === "facet") return `${term.key ?? "facet"}: ${term.value}`;
  if (term.kind === "negate") return `not ${term.value}`;
  if (term.kind === "exact") return `“${term.value}”`;
  if (term.kind === "prefix") return `starts ${term.value}`;
  if (term.kind === "suffix") return `ends ${term.value}`;
  return term.value;
}

export function QueryChips({
  state,
  scopes,
  tokens,
  typing = true,
}: {
  /** R3-13: syntax keys only type in Insert; in Normal their caps are dimmed. */
  typing?: boolean;
  state: PickerSearchState<FuzzyPickerItem>;
  scopes: readonly FuzzyPickerScope[];
  tokens: MatrixUiTokens;
}): React.JSX.Element {
  const chips = queryChips(state.query);
  const scopeLabel = state.prefixTab
    ? (scopes.find((s) => s.id === state.prefixTab)?.label ?? state.prefixTab)
    : null;
  if (!chips.length && !scopeLabel) {
    return (
      <Box
        data-ui-fuzzy-syntax=""
        sx={{
          display: "flex",
          alignItems: "center",
          gap: uiSize(10),
          flexWrap: "wrap",
          minWidth: 0,
        }}
      >
        {SYNTAX_HINTS.map((hint) => (
          <Box
            key={hint.keys}
            sx={{ display: "inline-flex", alignItems: "center", gap: uiSize(3) }}
          >
            <Keycap keys={hint.keys} size="xs" state={typing ? "available" : "inactive"} />
            <Text role="micro" tone="muted">
              {hint.label}
            </Text>
          </Box>
        ))}
      </Box>
    );
  }
  return (
    <Box
      data-ui-fuzzy-chips=""
      sx={{ display: "flex", alignItems: "center", gap: uiSize(4), flexWrap: "wrap", minWidth: 0 }}
    >
      {scopeLabel ? (
        <Box
          component="span"
          sx={{
            display: "inline-flex",
            alignItems: "center",
            height: uiSize(20),
            px: uiSize(7),
            borderRadius: `${String(UI_RADIUS.inset)}px`,
            bgcolor: tokens.accent.main,
            color: tokens.accent.contrastText,
            ...UI_CHIP_LABEL,
          }}
        >
          {`in ${scopeLabel}`}
        </Box>
      ) : null}
      {chips.map((term, i) => {
        const tone = tokens.tones[CHIP_TONE[term.kind]];
        return (
          <Box
            key={`${term.raw}-${String(i)}`}
            component="span"
            data-ui-fuzzy-chip={term.kind}
            sx={{
              display: "inline-flex",
              alignItems: "center",
              height: uiSize(20),
              px: uiSize(7),
              borderRadius: `${String(UI_RADIUS.inset)}px`,
              bgcolor: tone.bg,
              border: `1px solid ${tone.border}`,
              color: tone.fg,
              fontFamily: term.kind === "term" ? UI_FONT_FAMILY.ui : UI_FONT_FAMILY.mono,
              ...UI_CHIP_LABEL,
              textDecoration: term.kind === "negate" ? "line-through" : "none",
              whiteSpace: "nowrap",
            }}
          >
            {chipLabel(term)}
          </Box>
        );
      })}
    </Box>
  );
}

/** Compact palettes keep activation hints in the shared footer. Extra
 * excerpts are typed, read-only sections rather than another action dock. */
export interface CompactPreviewDetails {
  readonly status?: ReactNode;
  readonly sections?: readonly { readonly label: string; readonly text: string }[];
  readonly loading?: boolean;
  readonly message?: string | undefined;
}

export function FuzzyPickerPreview({
  result,
  tokens,
  now,
  onSelect,
  onSelectSplit,
  onInspectItem,
  normalKeysLive,
  compactDetails,
}: {
  result: PickerResult | undefined;
  tokens: MatrixUiTokens;
  now: number;
  onSelect: (item: FuzzyPickerItem) => void;
  onSelectSplit: ((item: FuzzyPickerItem) => void) | undefined;
  onInspectItem: ((item: FuzzyPickerItem) => void) | undefined;
  normalKeysLive: boolean;
  compactDetails?: CompactPreviewDetails | undefined;
}): React.JSX.Element {
  if (!result) {
    return (
      <Box
        data-ui-fuzzy-preview={compactDetails ? "empty" : undefined}
        sx={{ flex: 1, display: "grid", placeItems: "center", p: uiSize(20) }}
      >
        <Text role="caption" tone="muted">
          No matching items to preview
        </Text>
      </Box>
    );
  }
  const item = result.item.payload;
  return (
    <Box
      data-ui-fuzzy-preview={item.id}
      aria-busy={compactDetails?.loading || undefined}
      sx={{
        flex: 1,
        minWidth: 0,
        ...(compactDetails && { minHeight: 0 }),
        display: "flex",
        flexDirection: "column",
        gap: uiSize(compactDetails ? 8 : 12),
        p: compactDetails ? uiSize(12) : `${uiSize(14)} ${uiSize(16)}`,
        bgcolor: tokens.surface.canvas,
        overflowY: "auto",
      }}
    >
      <Box
        sx={{
          display: "flex",
          alignItems: "flex-start",
          justifyContent: "space-between",
          gap: uiSize(8),
        }}
      >
        <Box sx={{ display: "flex", alignItems: "flex-start", gap: uiSize(7), minWidth: 0 }}>
          <FirstLineGlyph sx={{ width: uiSize(16), color: tokens.text.muted }}>
            <RowLeadingGlyph row={item} />
          </FirstLineGlyph>
          <Text role="section" sx={{ overflowWrap: "anywhere" }}>
            <Highlighted text={item.title} indices={matchesFor(result, "title")} tokens={tokens} />
          </Text>
        </Box>
        {compactDetails?.status ?? <RowTrailingBadge row={item} />}
      </Box>

      <PreviewMatches result={result} tokens={tokens} compact={!!compactDetails} />

      <PreviewMetadata item={item} now={now} compact={!!compactDetails} />

      <PreviewBody item={item} result={result} tokens={tokens} compact={!!compactDetails} />
      {compactDetails ? (
        <CompactPreviewContent details={compactDetails} />
      ) : (
        <PreviewActions
          item={item}
          onSelect={onSelect}
          onSelectSplit={onSelectSplit}
          onInspectItem={onInspectItem}
          normalKeysLive={normalKeysLive}
        />
      )}
    </Box>
  );
}

function compactMatchAlreadyShown(item: FuzzyPickerItem, field: string): boolean {
  // The compact metadata and description are already visible. Keep a
  // separate "Matched in" reading only for genuinely hidden search fields.
  if (field === "body" || field.startsWith("meta:")) return true;
  if (field === "shortcut") return !!item.previewMeta?.some((meta) => meta.label === "Shortcut");
  return field === "subtitle" && !!item.previewBody && item.previewBody === item.subtitle;
}

function PreviewMatches({
  result,
  tokens,
  compact,
}: {
  result: PickerResult;
  tokens: MatrixUiTokens;
  compact: boolean;
}) {
  const item = result.item.payload;
  const matchedFields = result.matches
    .filter(
      (m) =>
        m.field !== "title" &&
        fieldText(item, m.field) &&
        !(compact && compactMatchAlreadyShown(item, m.field)),
    )
    .map((m) => ({
      field: m.field,
      indices: m.indices,
      label:
        m.field === "subtitle"
          ? "Details"
          : (result.item.fields.find((f) => f.name === m.field)?.label ?? m.field),
      text: fieldText(item, m.field) ?? "",
    }));
  return matchedFields.length ? (
    <Box data-ui-fuzzy-matched="" sx={{ display: "flex", flexDirection: "column", gap: uiSize(4) }}>
      <Text role="overline" tone="muted">
        Matched in
      </Text>
      {matchedFields.map((m) => (
        <Box
          key={m.field}
          sx={{
            display: "grid",
            gridTemplateColumns: `minmax(${uiSize(64)}, max-content) minmax(0, 1fr)`,
            columnGap: uiSize(10),
            alignItems: "baseline",
          }}
        >
          <Text role="micro" tone="muted">
            {m.label}
          </Text>
          <Text role="mono" sx={{ fontSize: UI_TYPE.sm, overflowWrap: "anywhere" }}>
            <Highlighted text={m.text.slice(0, 240)} indices={m.indices} tokens={tokens} />
          </Text>
        </Box>
      ))}
    </Box>
  ) : null;
}

function PreviewBody({
  item,
  result,
  tokens,
  compact,
}: {
  item: FuzzyPickerItem;
  result: PickerResult;
  tokens: MatrixUiTokens;
  compact: boolean;
}) {
  return item.previewBody ? (
    <Surface
      variant="panel"
      radius="control"
      padding="sm"
      sx={compact ? { flexShrink: 0 } : { flex: 1, minHeight: uiSize(100) }}
    >
      <Text role="overline" tone="muted" as="div" sx={{ mb: uiSize(6) }}>
        Preview
      </Text>
      <Text
        role={compact ? "caption" : "reading"}
        tone="secondary"
        sx={{
          fontSize: compact ? UI_TYPE.md : UI_TYPE.base,
          whiteSpace: "pre-wrap",
          ...(compact && { overflowWrap: "anywhere" }),
        }}
      >
        <Highlighted text={item.previewBody} indices={matchesFor(result, "body")} tokens={tokens} />
      </Text>
    </Surface>
  ) : null;
}

function CompactPreviewContent({ details }: { details: CompactPreviewDetails }) {
  return (
    <>
      {details.sections?.map((section) => (
        <Surface
          key={section.label}
          variant="panel"
          radius="control"
          padding="sm"
          sx={{ flexShrink: 0 }}
        >
          <Text role="overline" tone="muted" as="div" sx={{ mb: uiSize(4) }}>
            {section.label}
          </Text>
          <Text
            role="caption"
            tone="secondary"
            sx={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}
          >
            {section.text}
          </Text>
        </Surface>
      ))}
      {details.message && (
        <Text role="micro" tone="muted">
          {details.message}
        </Text>
      )}
      <ScrollEdges />
    </>
  );
}

function PreviewActions({
  item,
  onSelect,
  onSelectSplit,
  onInspectItem,
  normalKeysLive,
}: {
  item: FuzzyPickerItem;
  onSelect: (item: FuzzyPickerItem) => void;
  onSelectSplit: ((item: FuzzyPickerItem) => void) | undefined;
  onInspectItem: ((item: FuzzyPickerItem) => void) | undefined;
  normalKeysLive: boolean;
}) {
  return (
    <Box
      sx={{ display: "flex", alignItems: "center", gap: uiSize(6), flexWrap: "wrap", mt: "auto" }}
    >
      <Action variant="primary" shortcut="↵" onClick={() => onSelect(item)}>
        Open
      </Action>
      {onSelectSplit ? (
        <Action variant="secondary" shortcut="⌘↵" onClick={() => onSelectSplit(item)}>
          Open in split
        </Action>
      ) : null}
      {onInspectItem ? (
        <KeyScope focused={normalKeysLive}>
          <Action variant="secondary" shortcut="S" onClick={() => onInspectItem(item)}>
            Settings
          </Action>
        </KeyScope>
      ) : null}
    </Box>
  );
}

function PreviewMetadata({
  item,
  now,
  compact,
}: {
  item: FuzzyPickerItem;
  now: number;
  compact: boolean;
}) {
  return (
    <Surface
      variant="subtle"
      radius="control"
      padding="sm"
      sx={compact ? { flexShrink: 0 } : undefined}
    >
      <Box
        sx={{
          display: "grid",
          gridTemplateColumns: "auto minmax(0, 1fr)",
          rowGap: uiSize(5),
          columnGap: uiSize(12),
        }}
      >
        {!compact && (
          <>
            <Text role="micro" tone="muted">
              Kind
            </Text>
            <Text role="mono" sx={{ fontSize: UI_TYPE.sm }}>
              {item.category ?? item.scope}
            </Text>
            <Text role="micro" tone="muted">
              Last used
            </Text>
            <Text role="mono" sx={{ fontSize: UI_TYPE.sm }}>
              {formatRecentAge(item.lastUsedAt, now)}
            </Text>
          </>
        )}
        {item.previewMeta?.map((meta) => (
          <Box key={meta.label} sx={{ display: "contents" }}>
            <Text role="micro" tone="muted">
              {meta.label}
            </Text>
            <Text role="mono" sx={{ fontSize: UI_TYPE.sm, overflowWrap: "anywhere" }}>
              {meta.value}
            </Text>
          </Box>
        ))}
      </Box>
    </Surface>
  );
}
