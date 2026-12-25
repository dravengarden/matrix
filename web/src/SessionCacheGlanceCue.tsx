import { useEffect, useMemo, useState } from "react";
import { Box, ButtonBase } from "@mui/material";
import { PREFERENCES_CHANGED } from "./aboutPreferences";
import { fetchSessionCacheMetrics, type SessionCacheMetricsResponse } from "./cacheMetricsApi";
import { useCacheProtectionStatus } from "./ContextRolloverSettings";
import { HintTooltip } from "./HintTooltip";
import {
  UI_CHIP_LABEL,
  UI_FONT_FAMILY,
  UI_RADIUS,
  uiFocusControlChromeSx,
  uiHitSlop,
  uiSize,
  useUiTokens,
} from "./ui";
import {
  TooltipCard,
  TooltipFooter,
  TooltipHeader,
  TooltipKvList,
  TooltipSection,
  TooltipTag,
} from "./ui/tooltip";
import { currentProviderEntry, useProviderCatalog } from "./providerCatalog";
import { deriveCacheGlanceCue, useTurnModelActivity, type CacheGlanceCue } from "./sessionCacheUi";
import { openSessionSettings } from "./sessionSettingsOpen";
import { useSessionById, useSessionPendingWork } from "./useSessionMetaStore";
import { useLatestTurnEndSeq } from "./turnEndWatermark";

function CacheGlanceTooltip({ cue }: { cue: CacheGlanceCue }) {
  return (
    <TooltipCard>
      <TooltipHeader
        title="Prompt Cache"
        trailing={<TooltipTag tone={cue.tone}>{cue.status}</TooltipTag>}
      />
      <TooltipSection divider>
        <TooltipKvList
          rows={[
            { label: "Strategy", value: cue.strategy },
            { label: "Window", value: cue.window, mono: true },
            { label: "Last turn", value: cue.lastTurn, mono: true },
            ...(cue.advisory
              ? [{ label: "Note", value: cue.advisory, tone: "warning" as const }]
              : []),
          ]}
        />
      </TooltipSection>
      <TooltipFooter>Click to inspect strategy &amp; metrics</TooltipFooter>
    </TooltipCard>
  );
}

/** A live, framed reading beside Send. The inspector, not the tooltip,
 * owns the strategy's editable settings and detailed metric history. */
export function DesktopCacheGlanceView({
  cue,
  onInspect,
}: {
  cue: CacheGlanceCue;
  onInspect: () => void;
}): React.JSX.Element {
  const tokens = useUiTokens();
  const hollow = cue.status === "Cold" || cue.status === "Unknown";
  const palette = tokens.tones[cue.tone];
  const dotColor = cue.tone === "neutral" ? tokens.text.muted : palette.solid;
  return (
    <HintTooltip widget={<CacheGlanceTooltip cue={cue} />} tooltipGroup="toolbar" placement="top">
      <ButtonBase
        data-composer-action="cache-glance"
        data-cache-glance-status={cue.status}
        aria-label={`Prompt cache: ${cue.status}${cue.shortLabel !== cue.status ? ` · ${cue.shortLabel}` : ""} · Inspect strategy and metrics`}
        aria-haspopup="dialog"
        onPointerDown={(event): void => {
          if (event.button === 0) event.preventDefault();
        }}
        onClick={onInspect}
        sx={{
          display: "inline-flex",
          alignItems: "center",
          gap: uiSize(4),
          height: uiSize(24),
          px: uiSize(6),
          flexShrink: 0,
          boxSizing: "border-box",
          whiteSpace: "nowrap",
          borderRadius: `${UI_RADIUS.control}px`,
          border: `1px solid ${tokens.border.subtle}`,
          bgcolor: tokens.surface.panel,
          color:
            cue.tone === "warning"
              ? palette.fg
              : hollow
                ? tokens.text.muted
                : tokens.text.secondary,
          ...UI_CHIP_LABEL,
          fontFamily: UI_FONT_FAMILY.mono,
          fontVariantNumeric: "tabular-nums",
          ...uiHitSlop(24),
          "&:hover": { bgcolor: tokens.surface.hover },
          ...uiFocusControlChromeSx(false, tokens.surface.panel),
        }}
      >
        <Box
          component="span"
          aria-hidden
          sx={{
            width: uiSize(6),
            height: uiSize(6),
            boxSizing: "border-box",
            borderRadius: "50%",
            border: `1px solid ${dotColor}`,
            bgcolor: hollow ? "transparent" : dotColor,
            flexShrink: 0,
          }}
        />
        {cue.shortLabel}
        {cue.cachedShare && (
          <Box
            component="span"
            sx={{
              display: "none",
              "@container prompt-format (min-width: 48rem)": { display: "inline" },
              color: tokens.text.muted,
            }}
          >
            · {cue.cachedShare}
          </Box>
        )}
      </ButtonBase>
    </HintTooltip>
  );
}

export function DesktopCacheGlanceButton({
  sessionId,
}: {
  sessionId: string;
}): React.JSX.Element | null {
  const [loaded, setLoaded] = useState<{
    data: SessionCacheMetricsResponse;
    at: number;
    turn: object;
  } | null>(null);
  const [refreshTick, setRefreshTick] = useState(0);
  const [clockMs, setClockMs] = useState(() => Date.now());
  const liveWatermark = useLatestTurnEndSeq(sessionId);
  const { catalog } = useProviderCatalog();
  const sessionMeta = useSessionById(sessionId);
  const active = sessionMeta?.status === "busy" || sessionMeta?.status === "starting";
  // Keep the first confirmed observation across transcript trimming and
  // follow-up user messages. A new turn must never reuse an older reading.
  const turn = useMemo(
    () => ({ sessionId, liveWatermark, active }),
    [sessionId, liveWatermark, active],
  );
  const confirmed = loaded?.turn === turn && loaded.data.modelActivityInTurn === true;
  const observed = useTurnModelActivity(sessionId, liveWatermark, active && !confirmed);
  const modelActivityInTurn = confirmed || observed;
  const supportsKeepalive = useMemo(() => {
    if (!sessionMeta || !catalog) return false;
    const entry = currentProviderEntry(
      sessionMeta.provider,
      sessionMeta.provider_version,
      sessionMeta.provider_generation_digest,
    );
    return entry?.manifest.host.features.includes("cache_protection_v1") === true;
  }, [catalog, sessionMeta]);
  const { cacheProtection, cacheProtectionUnavailable } = useCacheProtectionStatus(
    supportsKeepalive,
    sessionId,
  );

  useEffect(() => {
    const onPrefs = (event: Event): void => {
      const scopes = (event as CustomEvent<Record<string, number> | undefined>).detail;
      if (scopes && !scopes.context_rollover) return;
      setRefreshTick((t) => t + 1);
    };
    const onVisible = (): void => {
      if (document.visibilityState === "visible") {
        setClockMs(Date.now());
        setRefreshTick((t) => t + 1);
      }
    };
    window.addEventListener(PREFERENCES_CHANGED, onPrefs);
    document.addEventListener("visibilitychange", onVisible);
    const interval = globalThis.setInterval(onVisible, 60_000);
    return (): void => {
      window.removeEventListener(PREFERENCES_CHANGED, onPrefs);
      document.removeEventListener("visibilitychange", onVisible);
      globalThis.clearInterval(interval);
    };
  }, []);

  useEffect(() => {
    const controller = new AbortController();
    const timer = setTimeout(() => {
      void fetchSessionCacheMetrics(sessionId, 5, controller.signal)
        .then((data) => {
          if (!controller.signal.aborted)
            setLoaded({ data: { ...data, modelActivityInTurn }, turn, at: Date.now() });
        })
        .catch(() => {
          if (!controller.signal.aborted) setLoaded(null);
        });
    }, 250);
    return (): void => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [
    sessionId,
    turn,
    refreshTick,
    modelActivityInTurn,
    sessionMeta?.provider,
    sessionMeta?.provider_version,
    sessionMeta?.provider_generation_digest,
  ]);

  const livePendingWork = useSessionPendingWork(sessionId);
  const cue =
    loaded?.data.session_id === sessionId &&
    (!sessionMeta || loaded.data.provider === sessionMeta.provider)
      ? deriveCacheGlanceCue(
          {
            ...loaded.data,
            active_turn: active || loaded.data.active_turn === true,
            modelActivityInTurn: confirmed && loaded.data.active_turn === true,
            pending_work: loaded.data.pending_work === true || livePendingWork,
          },
          supportsKeepalive ? cacheProtection : null,
          Math.max(clockMs, loaded.at),
          supportsKeepalive && cacheProtectionUnavailable,
          Math.max(0, clockMs - loaded.at),
        )
      : null;
  return cue ? (
    <DesktopCacheGlanceView cue={cue} onInspect={() => openSessionSettings("cache", sessionId)} />
  ) : null;
}
