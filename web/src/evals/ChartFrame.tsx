// The frame around every Evals chart and table: title, observational label,
// aligned-window note, then Query (resolved query, n, as_of_ms), Copy link,
// Copy MCP read and, for tables, CSV export. The table fallback is native
// <details> so it is reachable by keyboard and screen readers.
import { DownloadOutlined, LinkOutlined, TerminalOutlined } from "@mui/icons-material";
import { Box } from "@mui/material";
import type { ReactNode } from "react";
import type { EvalsReadName, EvalsResolvedQuery } from "./api/evalsApi";
import type { CsvTable } from "./csv";
import { formatCount, formatTimestamp } from "./model";
import { Action, Stack, Tag, Text, useUiTokens } from "../ui/primitives";
import { UI_RADIUS, UI_TYPE, UI_WEIGHT, uiSize } from "../ui/tokens/designTokens";

export interface FrameActions {
  copyLink: (chart: string) => void;
  copyMcp: (chart: string, read: EvalsReadName, query: Readonly<Record<string, unknown>>) => void;
  exportCsv: (table: CsvTable, asOfMs: number | undefined) => void;
  /** The last copy outcome, shown on the frame that asked for it. */
  feedback: { chart: string; text: string } | null;
}

export interface FrameSource {
  read: EvalsReadName;
  query: Readonly<Record<string, unknown>>;
  resolved: EvalsResolvedQuery | undefined;
  n?: { units?: number | undefined; events?: number | undefined } | undefined;
}

export function alignedNote(resolved: EvalsResolvedQuery | undefined): string | null {
  const window = resolved?.window;
  if (!window?.aligned) return null;
  return `Window expanded to whole UTC buckets: ${formatTimestamp(window.from_ms)} – ${formatTimestamp(window.to_ms)}${window.partial ? " (current bucket partial)" : ""}`;
}

function Disclosure({
  summary,
  children,
  data,
}: {
  summary: string;
  children: ReactNode;
  data: string;
}) {
  const tokens = useUiTokens();
  return (
    <Box
      component="details"
      data-evals-disclosure={data}
      sx={{
        minWidth: 0,
        "& > summary": {
          cursor: "pointer",
          fontSize: UI_TYPE.md,
          fontWeight: UI_WEIGHT.medium,
          color: tokens.text.secondary,
          py: uiSize(2),
          "&:focus-visible": { outline: `2px solid ${tokens.border.focus}`, outlineOffset: 2 },
        },
      }}
    >
      <summary>{summary}</summary>
      <Box sx={{ mt: uiSize(6), minWidth: 0 }}>{children}</Box>
    </Box>
  );
}

export function QueryJson({ source }: { source: FrameSource }) {
  const tokens = useUiTokens();
  const body = {
    read: `evals.${source.read}`,
    query: source.query,
    resolved_query: source.resolved ?? null,
    n_units: source.n?.units ?? null,
    n_events: source.n?.events ?? null,
    as_of_ms: source.resolved?.as_of_ms ?? null,
  };
  return (
    <Box
      component="pre"
      data-evals-query-json
      sx={{
        m: 0,
        p: uiSize(8),
        maxHeight: uiSize(260),
        overflow: "auto",
        fontSize: UI_TYPE.sm,
        fontFamily: "var(--matrix-font-mono, ui-monospace, SFMono-Regular, monospace)",
        bgcolor: tokens.surface.inset,
        border: `1px solid ${tokens.border.subtle}`,
        borderRadius: `${UI_RADIUS.control}px`,
        whiteSpace: "pre-wrap",
        overflowWrap: "anywhere",
      }}
    >
      {JSON.stringify(body, null, 2)}
    </Box>
  );
}

export function ChartFrame({
  id,
  title,
  subtitle,
  observational = false,
  source,
  actions,
  csv,
  table,
  notes,
  compact,
  children,
}: {
  id: string;
  title: string;
  subtitle?: ReactNode;
  observational?: boolean;
  source: FrameSource;
  actions: FrameActions;
  csv?: CsvTable | undefined;
  table?: ReactNode;
  notes?: ReactNode;
  compact: boolean;
  children?: ReactNode;
}) {
  const tokens = useUiTokens();
  const aligned = alignedNote(source.resolved);
  const feedback = actions.feedback?.chart === id ? actions.feedback.text : null;
  const density = compact ? "touch" : "comfortable";
  const n = source.n;
  return (
    <Box
      data-evals-frame={id}
      id={`evals-chart-${id}`}
      sx={{
        display: "flex",
        flexDirection: "column",
        gap: uiSize(8),
        p: uiSize(12),
        minWidth: 0,
        border: `1px solid ${tokens.border.subtle}`,
        borderRadius: `${UI_RADIUS.panel}px`,
        bgcolor: tokens.surface.panel,
        overflowWrap: "anywhere",
        scrollMarginTop: uiSize(12),
      }}
    >
      <Stack direction="row" align="flex-start" justify="space-between" gap="sm" wrap>
        <Stack gap="xs" sx={{ minWidth: 0, flex: "1 1 240px" }}>
          <Stack direction="row" align="center" gap="xs" wrap>
            <Text role="section" as="h3">
              {title}
            </Text>
            {observational && <Tag tone="neutral" label="observational" />}
          </Stack>
          {subtitle && (
            <Text role="caption" tone="secondary">
              {subtitle}
            </Text>
          )}
          {n && (n.units !== undefined || n.events !== undefined) && (
            <Text role="micro" tone="secondary" tabular>
              n = {formatCount(n.units)} sessions · {formatCount(n.events)} events
              {source.resolved?.as_of_ms !== undefined &&
                ` · as of ${formatTimestamp(source.resolved.as_of_ms)}`}
            </Text>
          )}
          {aligned && (
            <Text role="micro" tone="secondary" tabular>
              {aligned}
            </Text>
          )}
        </Stack>
        <Stack direction="row" gap="xs" wrap align="center">
          <Action
            variant="subtle"
            density={density}
            icon={<LinkOutlined />}
            onClick={() => actions.copyLink(id)}
            ariaLabel={`Copy link to ${title}`}
          >
            Copy link
          </Action>
          <Action
            variant="subtle"
            density={density}
            icon={<TerminalOutlined />}
            onClick={() => actions.copyMcp(id, source.read, source.query)}
            ariaLabel={`Copy MCP read for ${title}`}
          >
            Copy MCP read
          </Action>
          {csv && (
            <Action
              variant="subtle"
              density={density}
              icon={<DownloadOutlined />}
              onClick={() => actions.exportCsv(csv, source.resolved?.as_of_ms)}
              ariaLabel={`Export ${title} as CSV`}
            >
              CSV
            </Action>
          )}
        </Stack>
      </Stack>
      {feedback && (
        <Box role="status">
          <Text role="micro" tone="secondary">
            {feedback}
          </Text>
        </Box>
      )}
      {notes}
      {children}
      {table && (
        <Disclosure summary="Table" data="table">
          {table}
        </Disclosure>
      )}
      <Disclosure summary="Query" data="query">
        <QueryJson source={source} />
      </Disclosure>
    </Box>
  );
}

/** A plain accessible table; numbers are right-aligned and tabular. */
export function DataTable({
  caption,
  header,
  rows,
  numeric = [],
  onRow,
  rowLabel,
}: {
  caption: string;
  header: readonly string[];
  rows: readonly (readonly ReactNode[])[];
  numeric?: readonly number[];
  onRow?: ((index: number) => void) | undefined;
  rowLabel?: ((index: number) => string) | undefined;
}) {
  const tokens = useUiTokens();
  return (
    <Box sx={{ overflowX: "auto", minWidth: 0 }}>
      <Box
        component="table"
        sx={{
          width: "100%",
          borderCollapse: "collapse",
          // Keep words whole; a narrow pane scrolls the table, never splits "Daily".
          overflowWrap: "normal",
          wordBreak: "normal",
          fontSize: UI_TYPE.md,
          fontVariantNumeric: "tabular-nums",
          "& caption": {
            textAlign: "left",
            color: tokens.text.secondary,
            fontSize: UI_TYPE.sm,
            pb: uiSize(4),
          },
          "& th, & td": {
            textAlign: "left",
            px: uiSize(6),
            py: uiSize(4),
            borderBottom: `1px solid ${tokens.border.subtle}`,
            verticalAlign: "top",
          },
          "& th": {
            color: tokens.text.secondary,
            fontWeight: UI_WEIGHT.medium,
            whiteSpace: "nowrap",
          },
          "& [data-numeric]": { textAlign: "right" },
        }}
      >
        <caption>{caption}</caption>
        <thead>
          <tr>
            {header.map((cell, column) => (
              <th
                key={`${column}-${cell}`}
                scope="col"
                data-numeric={numeric.includes(column) || undefined}
              >
                {cell}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((row, index) => (
            <tr key={index}>
              {row.map((cell, column) =>
                column === 0 && onRow ? (
                  <th key={column} scope="row">
                    <Box
                      component="button"
                      type="button"
                      onClick={() => onRow(index)}
                      aria-label={rowLabel?.(index)}
                      sx={{
                        all: "unset",
                        cursor: "pointer",
                        color: tokens.text.link,
                        fontWeight: UI_WEIGHT.medium,
                        "&:hover": { textDecoration: "underline" },
                        "&:focus-visible": {
                          outline: `2px solid ${tokens.border.focus}`,
                          outlineOffset: 2,
                        },
                      }}
                    >
                      {cell}
                    </Box>
                  </th>
                ) : (
                  <td key={column} data-numeric={numeric.includes(column) || undefined}>
                    {cell}
                  </td>
                ),
              )}
            </tr>
          ))}
        </tbody>
      </Box>
    </Box>
  );
}
