import { uiSize } from "../ui/tokens/designTokens";
import { compactModelDisplayLabel } from "../modelPresentation";
import { cssTint, tokenVar } from "../ui/themes/variables";
import { Check, ContentCopy, ExpandLess, ExpandMore, Refresh } from "@mui/icons-material";
import {
  Box,
  Button,
  ButtonBase,
  Chip,
  CircularProgress,
  Divider,
  IconButton,
  Stack,
  Tooltip,
  Typography,
} from "@mui/material";
import { beginDecisionPress } from "../decisionPress";
import { decisionActionEmphasis } from "../decisionShelf";
import {
  DEFAULT_DIAGNOSTIC_LOG_FILTERS,
  diagnosticKindLabel,
  type DiagnosticLogDetail,
  type DiagnosticLogFilters,
  type DiagnosticLogSummary,
} from "../diagnosticLogs";
import { NetworkButton } from "../NetworkActionFeedback";
import {
  ActiveFilterChips,
  FilterButton,
  MultiSelectChipGroup,
  TimeRangeButton,
} from "../ObservabilityFilters";
import { Sheet } from "../Sheet";
import { desktopSize, glyphSize } from "../surface/desktopSize";
import {
  agentOptions,
  KIND_OPTIONS,
  LogDetail,
  optionLabel,
  SEVERITY_ACCENT,
  SEVERITY_OPTIONS,
  shortRef,
  STATE_OPTIONS,
  time,
} from "./UsageLogDetail";

export interface DiagnosticLogDetailState {
  loading: boolean;
  value?: DiagnosticLogDetail;
  error?: string;
}

export interface UsageLogsViewProps {
  dense?: boolean;
  filters: DiagnosticLogFilters;
  draftFilters: DiagnosticLogFilters;
  filterOpen: boolean;
  logs: readonly DiagnosticLogSummary[];
  nextCursor: string | null;
  loading: boolean;
  loadingMore: boolean;
  error: string | null;
  expandedId: string | null;
  details: Readonly<Record<string, DiagnosticLogDetailState>>;
  copiedKey: string | null;
  onRefresh: () => Promise<void> | void;
  onLoadMore: () => void;
  onFiltersChange: (updater: (current: DiagnosticLogFilters) => DiagnosticLogFilters) => void;
  onDraftFiltersChange: (updater: (current: DiagnosticLogFilters) => DiagnosticLogFilters) => void;
  onOpenFilters: () => void;
  onCloseFilters: () => void;
  onApplyFilters: () => void;
  onResetFilters: () => void;
  onToggleDetail: (entry: DiagnosticLogSummary) => void;
  onCopy: (key: string, value: string) => void;
}

function UsageLogsFilterSheet({
  open,
  draftFilters,
  runtimeOptions,
  onDraftFiltersChange,
  onClose,
  onApply,
  onReset,
}: {
  open: boolean;
  draftFilters: DiagnosticLogFilters;
  runtimeOptions: ReturnType<typeof agentOptions>;
  onDraftFiltersChange: (updater: (current: DiagnosticLogFilters) => DiagnosticLogFilters) => void;
  onClose: () => void;
  onApply: () => void;
  onReset: () => void;
}): React.JSX.Element {
  return (
    <Sheet
      open={open}
      onClose={onClose}
      portal
      title="Filter diagnostic logs"
      desktopMaxWidth={560}
      mobileDismiss="none"
      floatingActions={false}
    >
      <Stack spacing={2} sx={{ pt: 0.5, pb: 1 }}>
        <MultiSelectChipGroup
          label="Type"
          options={KIND_OPTIONS}
          value={draftFilters.kinds}
          onChange={(kinds) => onDraftFiltersChange((current) => ({ ...current, kinds }))}
        />
        <MultiSelectChipGroup
          label="Severity"
          options={SEVERITY_OPTIONS}
          value={draftFilters.severities}
          onChange={(severities) =>
            onDraftFiltersChange((current) => ({ ...current, severities }))}
        />
        <Typography variant="caption" color="text.secondary" sx={{ mt: -1.25 }}>
          Critical and Error are blocking or session-ending. Warning includes retryable provider
          attempts and cache disruption.
        </Typography>
        <MultiSelectChipGroup
          label="State"
          options={STATE_OPTIONS}
          value={draftFilters.states}
          onChange={(states) => onDraftFiltersChange((current) => ({ ...current, states }))}
        />
        <MultiSelectChipGroup
          label="Runtime"
          options={runtimeOptions}
          value={draftFilters.agents}
          onChange={(agents) => onDraftFiltersChange((current) => ({ ...current, agents }))}
        />
        <Stack
          direction="row"
          spacing={1}
          justifyContent="space-between"
          sx={(theme) => decisionActionEmphasis(theme)}
          onPointerDownCapture={beginDecisionPress}
        >
          <Stack direction="row" spacing={0.5}>
            <Button
              onClick={() =>
                onDraftFiltersChange((current) => ({
                  ...current,
                  kinds: [],
                  severities: [],
                  states: [],
                  agents: [],
                }))}
            >
              Clear selections
            </Button>
            <Button onClick={onReset}>Reset</Button>
          </Stack>
          <Stack direction="row" spacing={1}>
            <Button onClick={onClose}>Cancel</Button>
            <Button variant="contained" onClick={onApply}>
              Apply
            </Button>
          </Stack>
        </Stack>
      </Stack>
    </Sheet>
  );
}

function UsageLogRow({
  entry,
  dense,
  expanded,
  detailState,
  copiedKey,
  runtimeOptions,
  onToggleDetail,
  onCopy,
}: {
  entry: DiagnosticLogSummary;
  dense: boolean;
  expanded: boolean;
  detailState: DiagnosticLogDetailState | undefined;
  copiedKey: string | null;
  runtimeOptions: ReturnType<typeof agentOptions>;
  onToggleDetail: (entry: DiagnosticLogSummary) => void;
  onCopy: (key: string, value: string) => void;
}): React.JSX.Element {
  const meta = [
    diagnosticKindLabel(entry.kind),
    entry.agent
      ? runtimeOptions.find((option) => option.value === entry.agent)?.label ?? entry.agent
      : undefined,
    entry.model ? compactModelDisplayLabel(entry.model) : undefined,
    entry.session_ref ? `session ${shortRef(entry.session_ref)}` : undefined,
  ].filter((value): value is string => value !== undefined);

  return (
    <Box
      sx={{
        display: "grid",
        gridTemplateColumns: "10px minmax(0, 1fr)",
        gap: 1,
        p: dense ? 0.8 : 1.1,
        borderRadius: 1.5,
        bgcolor: cssTint(tokenVar("text.primary"), 0.035),
      }}
    >
      <Box
        sx={{
          width: uiSize(8),
          height: uiSize(8),
          mt: 0.65,
          borderRadius: "50%",
          bgcolor: SEVERITY_ACCENT[entry.severity],
        }}
      />
      <Box sx={{ minWidth: 0 }}>
        <Stack direction="row" spacing={0.5} alignItems="flex-start">
          <ButtonBase
            onClick={() => onToggleDetail(entry)}
            aria-expanded={expanded}
            sx={{
              display: "block",
              flex: 1,
              minWidth: 0,
              textAlign: "left",
              borderRadius: 1,
            }}
          >
            <Stack direction="row" justifyContent="space-between" spacing={1}>
              <Stack direction="row" spacing={0.6} alignItems="center" sx={{ minWidth: 0 }}>
                <Typography variant="body2" fontWeight={700} noWrap>
                  {entry.title}
                </Typography>
                <Chip label={entry.state} size="small" sx={{ height: uiSize(19), fontSize: "0.62rem" }} />
              </Stack>
              <Typography variant="caption" color="text.secondary" sx={{ flexShrink: 0 }}>
                {time(entry.occurred_at_ms)}
              </Typography>
            </Stack>
            <Typography
              variant="caption"
              color="text.secondary"
              title={entry.model ?? undefined}
              sx={{ display: "block", mt: 0.15, overflowWrap: "anywhere" }}
            >
              {meta.join(" · ")}
            </Typography>
            <Typography variant="body2" sx={{ mt: 0.35, overflowWrap: "anywhere" }}>
              {entry.summary}
            </Typography>
          </ButtonBase>
          <Tooltip title={copiedKey === entry.id ? "Copied" : "Copy log ID"}>
            <IconButton
              size="small"
              aria-label="Copy log ID"
              onClick={() => onCopy(entry.id, entry.id)}
              sx={{ mt: -0.35 }}
            >
              {copiedKey === entry.id
                ? <Check sx={{ fontSize: glyphSize(16) }} />
                : <ContentCopy sx={{ fontSize: glyphSize(15) }} />}
            </IconButton>
          </Tooltip>
          <IconButton
            size="small"
            aria-label={expanded ? "Collapse log detail" : "Expand log detail"}
            onClick={() => onToggleDetail(entry)}
            sx={{ mt: -0.35 }}
          >
            {expanded
              ? <ExpandLess sx={{ fontSize: glyphSize(18) }} />
              : <ExpandMore sx={{ fontSize: glyphSize(18) }} />}
          </IconButton>
        </Stack>
        {expanded && detailState && (
          <LogDetail state={detailState} copiedKey={copiedKey} onCopy={onCopy} />
        )}
      </Box>
    </Box>
  );
}

export function UsageLogsView({
  dense = false,
  filters,
  draftFilters,
  filterOpen,
  logs,
  nextCursor,
  loading,
  loadingMore,
  error,
  expandedId,
  details,
  copiedKey,
  onRefresh,
  onLoadMore,
  onFiltersChange,
  onDraftFiltersChange,
  onOpenFilters,
  onCloseFilters,
  onApplyFilters,
  onResetFilters,
  onToggleDetail,
  onCopy,
}: UsageLogsViewProps): React.JSX.Element {
  const runtimeOptions = agentOptions();
  const activeFilterCount =
    filters.kinds.length +
    filters.severities.length +
    filters.states.length +
    filters.agents.length;

  return (
    <Stack spacing={1.25} sx={{ mt: dense ? 0 : 1 }}>
      <Stack direction="row" alignItems="center" justifyContent="space-between" spacing={1}>
        <Box>
          <Typography variant={dense ? "subtitle2" : "overline"} fontWeight={750}>
            Diagnostic logs
          </Typography>
          <Typography variant="caption" color="text.secondary" display="block">
            Serious failures by default; include retryable and audit events from Filters
          </Typography>
        </Box>
        <NetworkButton
          size="small"
          disabled={loading}
          startIcon={<Refresh fontSize="small" />}
          networkAction={onRefresh}
        >
          Refresh
        </NetworkButton>
      </Stack>
      <Stack spacing={0.75}>
        <Stack direction="row" spacing={0.75} alignItems="center" sx={{ minWidth: 0 }}>
          <TimeRangeButton
            value={filters.timeRange}
            onChange={(timeRange) => onFiltersChange((current) => ({ ...current, timeRange }))}
            defaultValue={DEFAULT_DIAGNOSTIC_LOG_FILTERS.timeRange}
            maxDurationMs={365 * 86_400_000}
          />
          <FilterButton count={activeFilterCount} onClick={onOpenFilters} />
        </Stack>
        <ActiveFilterChips
          items={[
            ...filters.kinds.map((value) => ({
              key: `kind:${value}`,
              label: optionLabel(KIND_OPTIONS, value),
              color: KIND_OPTIONS.find((option) => option.value === value)?.color,
              onDelete: () =>
                onFiltersChange((current) => ({
                  ...current,
                  kinds: current.kinds.filter((item) => item !== value),
                })),
            })),
            ...filters.severities.map((value) => ({
              key: `severity:${value}`,
              label: optionLabel(SEVERITY_OPTIONS, value),
              color: SEVERITY_OPTIONS.find((option) => option.value === value)?.color,
              accent: SEVERITY_OPTIONS.find((option) => option.value === value)?.accent,
              onDelete: () =>
                onFiltersChange((current) => ({
                  ...current,
                  severities: current.severities.filter((item) => item !== value),
                })),
            })),
            ...filters.states.map((value) => ({
              key: `state:${value}`,
              label: optionLabel(STATE_OPTIONS, value),
              color: STATE_OPTIONS.find((option) => option.value === value)?.color,
              onDelete: () =>
                onFiltersChange((current) => ({
                  ...current,
                  states: current.states.filter((item) => item !== value),
                })),
            })),
            ...filters.agents.map((value) => ({
              key: `agent:${value}`,
              label: optionLabel(runtimeOptions, value),
              color: runtimeOptions.find((option) => option.value === value)?.color,
              onDelete: () =>
                onFiltersChange((current) => ({
                  ...current,
                  agents: current.agents.filter((item) => item !== value),
                })),
            })),
          ]}
        />
      </Stack>
      <UsageLogsFilterSheet
        open={filterOpen}
        draftFilters={draftFilters}
        runtimeOptions={runtimeOptions}
        onDraftFiltersChange={onDraftFiltersChange}
        onClose={onCloseFilters}
        onApply={onApplyFilters}
        onReset={onResetFilters}
      />
      <Divider />
      {error && (
        <Typography variant="caption" color="error.main">
          {error}
        </Typography>
      )}
      {!error && !loading && logs.length === 0 && (
        <Typography variant="body2" color="text.secondary">
          No diagnostic activity matches these filters.
        </Typography>
      )}
      <Stack spacing={0.75}>
        {logs.map((entry) => (
          <UsageLogRow
            key={entry.id}
            entry={entry}
            dense={dense}
            expanded={expandedId === entry.id}
            detailState={details[entry.id]}
            copiedKey={copiedKey}
            runtimeOptions={runtimeOptions}
            onToggleDetail={onToggleDetail}
            onCopy={onCopy}
          />
        ))}
      </Stack>
      {nextCursor && (
        <Button
          size="small"
          disabled={loadingMore}
          onClick={onLoadMore}
          startIcon={loadingMore ? <CircularProgress size={desktopSize(14)} /> : undefined}
        >
          Load more
        </Button>
      )}
      <Typography variant="caption" color="text.disabled">
        Lists and details load on demand. SQLite keeps the durable index; raw service evidence
        remains in local logs.
      </Typography>
    </Stack>
  );
}
