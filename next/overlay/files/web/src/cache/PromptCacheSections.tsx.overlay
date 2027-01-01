import { cssTint, tokenVar } from "../ui/themes/variables";
import { uiSize, UI_TYPE } from "../ui/tokens/designTokens";
import { ExpandLess, ExpandMore, OpenInNew } from "@mui/icons-material";
import {
  Box,
  Button,
  ButtonBase,
  Chip,
  Collapse,
  LinearProgress,
  Stack,
  Tooltip,
  Typography,
} from "@mui/material";
import { type ReactNode, useEffect, useState } from "react";
import { openAppSettings } from "../appSettings";
import {
  formatCompactTokens,
  formatCoverageSummary,
  formatIdleGap,
  formatSharePercent,
  type SessionCacheMetricsResponse,
  type TurnCacheFact,
} from "../cacheMetricsApi";
import type { DeepseekCacheProtectionStatus } from "../ComposerSheet";
import { ContextRolloverSettings } from "../ContextRolloverSettings";
import {
  MetricDistribution,
  MetricFacts,
  type MetricSegment,
  type MetricTone,
} from "../InfoMetricVisuals";
import {
  type CacheWindowView,
  type SessionCacheStrategyBadge,
  shareMetricTone,
  type TelemetryBadge,
} from "../sessionCacheUi";
import { BuiltInKeepaliveStatus } from "../SessionKeepaliveStatus";

function chipColor(tone: MetricTone): "success" | "info" | "warning" | "default" {
  if (tone === "success" || tone === "info" || tone === "warning") return tone;
  return "default";
}

function toneDotColor(tone: MetricTone): string {
  return tone === "neutral" ? "text.disabled" : `${tone}.main`;
}


export function PromptCacheHeader({
  badge,
  telemetry,
  readOnly,
  onNavigateToDefaults,
}: {
  badge: SessionCacheStrategyBadge;
  telemetry: TelemetryBadge;
  readOnly: boolean;
  onNavigateToDefaults?: () => void;
}): React.JSX.Element {
  return (
    <>
      <Stack
        direction="row"
        alignItems="center"
        justifyContent="space-between"
        spacing={1}
        flexWrap="wrap"
        useFlexGap
      >
        <Stack direction="row" alignItems="center" spacing={0.75} flexWrap="wrap" useFlexGap>
          <Typography
            variant="caption"
            color="text.secondary"
            fontWeight={700}
            sx={{ letterSpacing: "0.04em", textTransform: "uppercase" }}
          >
            Prompt cache
          </Typography>
          <Chip
            size="small"
            data-cache-strategy-pill
            color={chipColor(badge.tone)}
            variant={badge.tone === "neutral" ? "outlined" : "filled"}
            label={badge.label}
            sx={{ height: uiSize(20), fontSize: UI_TYPE.xs, fontWeight: 600 }}
          />
          {badge.paid && (
            <Chip
              size="small"
              label="Paid"
              color="warning"
              variant="outlined"
              sx={{ height: uiSize(18), fontSize: UI_TYPE.xs, fontWeight: 600 }}
            />
          )}
        </Stack>
        <Tooltip title={telemetry.tooltip}>
          <Typography variant="caption" color="text.secondary" sx={{ fontSize: UI_TYPE.xs, cursor: "help" }}>
            {telemetry.label}
          </Typography>
        </Tooltip>
      </Stack>

      {(badge.provenance || (!readOnly && badge.canJumpToDefaults)) && (
        <Stack
          direction="row"
          alignItems="center"
          justifyContent="space-between"
          spacing={1}
          flexWrap="wrap"
          useFlexGap
        >
          <Typography variant="caption" color="text.secondary">
            {badge.provenance}
          </Typography>
          {!readOnly && badge.canJumpToDefaults && (
            <Button
              size="small"
              variant="text"
              endIcon={<OpenInNew sx={{ fontSize: `${uiSize(12)} !important` }} />}
              onClick={(): void => {
                onNavigateToDefaults?.();
                openAppSettings({ tab: "settings", section: "agent" });
              }}
              sx={{
                minWidth: 0,
                px: 0.5,
                py: 0,
                fontSize: UI_TYPE.sm,
                textTransform: "none",
                lineHeight: 1.5,
              }}
            >
              Change default
            </Button>
          )}
        </Stack>
      )}
    </>
  );
}

export function LiveCacheWindowBox({
  windowState,
}: {
  windowState: CacheWindowView;
}): React.JSX.Element {
  return (
    <Stack
      spacing={0.5}
      data-cache-window-state={windowState.kind}
      sx={{
        px: 1.1,
        py: 0.85,
        borderRadius: 1.25,
        border: 1,
        borderColor: "divider",
        bgcolor: cssTint(tokenVar("text.primary"), 0.025),
      }}
    >
      <Stack
        direction="row"
        alignItems="center"
        justifyContent="space-between"
        spacing={1}
        flexWrap="wrap"
        useFlexGap
      >
        <Stack direction="row" alignItems="center" spacing={0.65}>
          <Box
            aria-hidden="true"
            sx={{
              width: uiSize(7),
              height: uiSize(7),
              borderRadius: "50%",
              bgcolor: toneDotColor(windowState.tone),
              flexShrink: 0,
            }}
          />
          <Typography variant="caption" fontWeight={650}>
            {windowState.stateLabel}
          </Typography>
        </Stack>
        {windowState.timingLabel && (
          <Typography
            variant="caption"
            color="text.secondary"
            sx={{ fontVariantNumeric: "tabular-nums" }}
          >
            {windowState.timingLabel}
          </Typography>
        )}
      </Stack>
      {windowState.progressPercent !== null && (
        <LinearProgress
          variant="determinate"
          value={windowState.progressPercent}
          aria-label="Prompt cache idle expiry window"
          sx={{
            height: uiSize(6),
            borderRadius: 99,
            bgcolor: "action.selected",
            "& .MuiLinearProgress-bar": {
              bgcolor: toneDotColor(windowState.tone),
              borderRadius: 99,
              transition: "none",
            },
          }}
        />
      )}
      {windowState.thresholdSummary && (
        <Typography variant="caption" color="text.secondary" sx={{ lineHeight: 1.35 }}>
          {windowState.thresholdSummary}
        </Typography>
      )}
    </Stack>
  );
}

export function PromptCacheEfficiency({
  data,
  segments,
  compact,
  syncPending,
}: {
  data: SessionCacheMetricsResponse;
  segments: readonly MetricSegment[];
  compact: boolean;
  syncPending: boolean;
}): React.JSX.Element {
  const { totals, coverage } = data;
  if (totals.total_turns === 0) {
    return (
      <Typography variant="caption" color="text.secondary">
        No completed turns recorded for this session yet.
      </Typography>
    );
  }
  const cachedTone = shareMetricTone(totals.cached_input_share);
  return (
    <>
      {segments.length > 0 && (
        <MetricDistribution label="Session input breakdown" segments={segments} />
      )}
      <MetricFacts
        columns={compact ? 2 : 3}
        items={[
          {
            label: "Cached input share",
            value: formatSharePercent(totals.cached_input_share),
            ...(cachedTone !== "neutral" ? { tone: cachedTone } : {}),
          },
          {
            label: "Uncached input",
            value: formatCompactTokens(totals.uncached_input_tokens, totals.totals_saturated),
          },
          {
            label: "Coverage",
            value:
              totals.eligible_turns > 0
                ? `${totals.observed_cache_turns}/${totals.eligible_turns} turns`
                : "0 turns",
          },
        ]}
      />
      <Typography variant="caption" color="text.secondary">
        Turn-level totals · {formatCoverageSummary(totals, coverage)}
        {syncPending ? " · latest turn syncing…" : ""}
      </Typography>
    </>
  );
}

export function RecentTurnsDisclosure({
  turns,
}: {
  turns: readonly TurnCacheFact[];
}): React.JSX.Element | null {
  const [open, setOpen] = useState(false);
  if (turns.length === 0) return null;
  return (
    <Box>
      <ButtonBase
        aria-expanded={open}
        onClick={(): void => setOpen((prev) => !prev)}
        sx={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          width: "100%",
          py: 0.35,
          borderRadius: 1,
          color: "text.secondary",
        }}
      >
        <Typography variant="caption" fontWeight={600}>
          Recent turns ({turns.length})
        </Typography>
        {open ? <ExpandLess fontSize="small" /> : <ExpandMore fontSize="small" />}
      </ButtonBase>
      <Collapse in={open} unmountOnExit>
        <Stack spacing={0.5} sx={{ pt: 0.5 }}>
          {turns.map((turn) => (
            <Stack
              key={turn.turn_end_seq}
              direction="row"
              alignItems="center"
              justifyContent="space-between"
              spacing={1}
              sx={{
                py: 0.35,
                px: 0.75,
                borderRadius: 1,
                bgcolor: "action.hover",
                fontVariantNumeric: "tabular-nums",
              }}
            >
              <Stack
                direction="row"
                alignItems="center"
                spacing={0.6}
                sx={{ minWidth: 0, flexWrap: "wrap" }}
              >
                <Typography variant="caption" color="text.secondary">
                  #{turn.turn_end_seq}
                </Typography>
                <Typography variant="caption" fontWeight={650}>
                  {formatSharePercent(turn.cached_input_share)}
                </Typography>
                {turn.inclusive_input_tokens !== null && (
                  <Typography variant="caption" color="text.secondary">
                    {formatCompactTokens(turn.uncached_input_tokens)} uncached /{" "}
                    {formatCompactTokens(turn.inclusive_input_tokens)} in
                  </Typography>
                )}
                {turn.renewed && (
                  <Chip
                    size="small"
                    label="Renewed"
                    color="info"
                    variant="outlined"
                    sx={{ height: uiSize(18), fontSize: UI_TYPE.xs }}
                  />
                )}
                {turn.compacted && (
                  <Chip
                    size="small"
                    label="Compacted"
                    variant="outlined"
                    sx={{ height: uiSize(18), fontSize: UI_TYPE.xs }}
                  />
                )}
              </Stack>
              <Typography
                variant="caption"
                color="text.secondary"
                sx={{ flexShrink: 0, whiteSpace: "nowrap" }}
              >
                {formatIdleGap(turn.idle_gap_ms)}
              </Typography>
            </Stack>
          ))}
        </Stack>
      </Collapse>
    </Box>
  );
}

export function useVisibleClockMs(intervalMs: number): number {
  const [clockMs, setClockMs] = useState(() => Date.now());
  useEffect(() => {
    const syncClock = (): void => {
      if (document.visibilityState === "visible") setClockMs(Date.now());
    };
    document.addEventListener("visibilitychange", syncClock);
    const id = globalThis.setInterval(syncClock, intervalMs);
    return (): void => {
      document.removeEventListener("visibilitychange", syncClock);
      globalThis.clearInterval(id);
    };
  }, [intervalMs]);
  return clockMs;
}

export function PromptCacheControls({
  sessionId,
  keepaliveSlot,
  pollOwnKeepalive,
  ownKeepaliveStatus,
  ownKeepaliveUnavailable,
  effectiveKeepalive,
  clockMs,
  metrics,
  onPolicyChange,
}: {
  sessionId: string;
  keepaliveSlot?: ReactNode;
  pollOwnKeepalive: boolean;
  ownKeepaliveStatus: DeepseekCacheProtectionStatus | null;
  ownKeepaliveUnavailable: boolean;
  effectiveKeepalive?: DeepseekCacheProtectionStatus | null | undefined;
  clockMs: number;
  metrics?: SessionCacheMetricsResponse | null | undefined;
  onPolicyChange: () => void;
}): React.JSX.Element {
  const rolloverIdleMinutes = metrics?.strategy.rollover.enabled
    ? metrics.strategy.rollover.idle_minutes
    : null;
  const handoffSupported = metrics?.strategy.gateway_keepalive.handoff_supported;
  return (
    <Stack spacing={0.75}>
      {keepaliveSlot !== undefined ? (
        keepaliveSlot
      ) : pollOwnKeepalive ? (
        <BuiltInKeepaliveStatus
          sessionId={sessionId}
          status={ownKeepaliveStatus}
          unavailable={ownKeepaliveUnavailable}
          clockMs={clockMs}
          rolloverIdleMinutes={rolloverIdleMinutes}
          handoffSupported={handoffSupported}
          pendingWork={metrics?.pending_work}
          onRevoked={onPolicyChange}
        />
      ) : null}
      <ContextRolloverSettings
        sessionId={sessionId}
        dormant={metrics?.dormant}
        pendingWork={metrics?.pending_work}
        keepaliveStatus={effectiveKeepalive}
        handoffSupported={handoffSupported}
        onPolicyChange={onPolicyChange}
      />
    </Stack>
  );
}

/** Unified Prompt Cache strategy, live cache window, breakdown, and turn sparkline card. */



