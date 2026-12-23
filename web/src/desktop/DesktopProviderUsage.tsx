import { uiSize, UI_ICON, UI_RADIUS, UI_WEIGHT } from "../ui/tokens/designTokens";
import { cssTint, tokenVar } from "../ui/themes/variables";
import { ArrowForwardRounded, Refresh } from "@mui/icons-material";
import {
  Box,
  Button,
  ButtonBase,
  CircularProgress,
  Collapse,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  Divider,
  LinearProgress,
  Stack,
  Tooltip,
  Typography,
} from "@mui/material";
import { useState } from "react";
import { Kbd } from "../Kbd";
import { NetworkButton } from "../NetworkActionFeedback";
import { PluginSlot } from "../pluginHost";
import { ProviderCacheMetricsSection } from "../ProviderCacheMetricsSection";
import { ProviderUsageCredits } from "../ProviderUsageCredits";
import {
  type UsageAccountCard,
  usageCardManageUrl,
  usageCardResetSchedule,
  usageResetNotice,
  usageResetTarget,
} from "../usageAccounts";
import type { UsageResetTarget } from "../usageApi";
import {
  fullResetTime,
  type JsonRecord,
  nearestAvailableResetCredit,
  num,
  type ProviderUsage,
  providerUsageErrorMessage,
  providerUsageRefreshLabel,
  providerUsageSlotContext,
  record,
  scheduledResetCountdown,
  usageLimits,
  usagePluginId,
} from "../usageLimits";
import {
  PendingResetSchedule,
  ResetNotice,
  ResetUnavailable,
  UsageResetActions,
  UsageResetFields,
  useUsageResetFlow,
} from "../UsageResetFlow";
import { desktopDialogSlotProps, InstantModalTransition, isImeBlockedEscape } from "./DesktopModal";

function textValue(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

function UsageResetCreditTile({
  credit,
  actionable,
  schedule,
  reset,
}: {
  credit: JsonRecord;
  actionable: boolean;
  schedule: { fire_at_ms: number } | undefined;
  reset: ReturnType<typeof useUsageResetFlow>;
}): React.JSX.Element {
  const expiresAt = num(credit.expiresAt);
  const card = (
    <Box
      sx={{
        width: "100%",
        minWidth: 0,
        boxSizing: "border-box",
        display: "grid",
        gridTemplateColumns: actionable ? "minmax(0, 1fr) auto" : "minmax(0, 1fr)",
        alignItems: "center",
        gap: 0.75,
        px: 0.9,
        py: 0.75,
        borderRadius: `${UI_RADIUS.control}px`,
        bgcolor: "action.hover",
        textAlign: "left",
      }}
    >
      <Box sx={{ minWidth: 0 }}>
        <Typography
          variant="caption"
          fontWeight={UI_WEIGHT.strong}
          noWrap
          sx={{ display: "block", minWidth: 0 }}
        >
          {textValue(credit.title) ?? "Rate-limit reset"}
        </Typography>
        <Typography variant="caption" color="text.secondary" noWrap sx={{ display: "block" }}>
          {expiresAt === undefined ? "No expiry reported" : `Expires ${fullResetTime(expiresAt)}`}
        </Typography>
      </Box>
      {actionable && (
        <Stack
          direction="row"
          alignItems="center"
          spacing={0.25}
          sx={{ color: "primary.main", flexShrink: 0 }}
        >
          <Typography variant="caption" fontWeight={UI_WEIGHT.strong}>
            {schedule ? "Scheduled" : reset.scheduling ? "Schedule" : "Use"}
          </Typography>
          {!schedule && <ArrowForwardRounded sx={{ fontSize: UI_ICON.md }} />}
          {!schedule && <Kbd keys="S" />}
        </Stack>
      )}
    </Box>
  );
  if (!actionable || schedule) return card;
  return (
    <Tooltip
      title={
        reset.scheduling
          ? "Schedule or use the nearest-expiring reset"
          : "Use the nearest-expiring reset"
      }
    >
      <ButtonBase
        data-desktop-usage-schedule
        onClick={reset.openDialog}
        aria-label={reset.scheduling ? "Schedule nearest full reset" : "Use nearest full reset"}
        sx={{
          width: "100%",
          display: "block",
          borderRadius: `${UI_RADIUS.control}px`,
          outline: 1,
          outlineColor: cssTint(tokenVar("accent.solid"), 0.24),
          "&:hover": { bgcolor: "action.hover" },
          "&.Mui-focusVisible": { outline: 2, outlineColor: "primary.main" },
        }}
      >
        {card}
      </ButtonBase>
    </Tooltip>
  );
}

function UsageResetCreditsSection({
  credits,
  availableCredits,
  nearestCreditId,
  schedule,
  reset,
}: {
  credits: readonly JsonRecord[];
  availableCredits: number | undefined;
  nearestCreditId: string | undefined;
  schedule: { fire_at_ms: number } | undefined;
  reset: ReturnType<typeof useUsageResetFlow>;
}): React.JSX.Element {
  return (
    <Stack spacing={0.6}>
      <Stack direction="row" alignItems="baseline" justifyContent="space-between">
        <Typography variant="subtitle2" fontWeight={UI_WEIGHT.heading}>
          Usage limit resets
        </Typography>
        <Typography variant="caption" color="text.secondary">
          {availableCredits === undefined ? credits.length : availableCredits} available
        </Typography>
      </Stack>
      <Box
        sx={{
          display: "grid",
          gridTemplateColumns: "repeat(2, minmax(0, 1fr))",
          gap: 0.75,
        }}
      >
        {credits.map((credit, index) => (
          <Box key={textValue(credit.id) ?? index} sx={{ minWidth: 0 }}>
            <UsageResetCreditTile
              credit={credit}
              actionable={textValue(credit.id) === nearestCreditId}
              schedule={schedule}
              reset={reset}
            />
          </Box>
        ))}
      </Box>
      {schedule && (
        <Stack
          direction="row"
          alignItems="center"
          justifyContent="space-between"
          spacing={1}
          sx={{
            px: 1,
            py: 0.75,
            borderRadius: `${UI_RADIUS.control}px`,
            bgcolor: cssTint(tokenVar("accent.solid"), 0.08),
          }}
        >
          <Box>
            <Typography variant="caption" color="primary.main" fontWeight={UI_WEIGHT.heading}>
              {scheduledResetCountdown(schedule.fire_at_ms)}
            </Typography>
            <Typography variant="caption" color="text.secondary" sx={{ display: "block" }}>
              {fullResetTime(schedule.fire_at_ms / 1000)}
            </Typography>
          </Box>
          <NetworkButton size="small" disabled={reset.busy} networkAction={reset.cancelSchedule}>
            Cancel
          </NetworkButton>
        </Stack>
      )}
      {reset.error && !reset.open && (
        <Typography variant="caption" color="error.main">
          {reset.error}
        </Typography>
      )}
    </Stack>
  );
}

function UsageActivityStatsSection({
  contextUsed,
  contextSize,
  lifetimeTokens,
  costAmount,
  currency,
}: {
  contextUsed: number | undefined;
  contextSize: number | undefined;
  lifetimeTokens: number | undefined;
  costAmount: number | undefined;
  currency: string;
}): React.JSX.Element | null {
  if (contextUsed === undefined && lifetimeTokens === undefined && costAmount === undefined) {
    return null;
  }
  return (
    <Stack spacing={0.55}>
      <Divider />
      {contextUsed !== undefined && contextSize !== undefined && (
        <Stack direction="row" justifyContent="space-between" spacing={2}>
          <Typography variant="caption" color="text.secondary">
            Latest context
          </Typography>
          <Typography variant="caption" fontWeight={UI_WEIGHT.strong}>
            {contextUsed.toLocaleString()} / {contextSize.toLocaleString()}
          </Typography>
        </Stack>
      )}
      {lifetimeTokens !== undefined && (
        <Stack direction="row" justifyContent="space-between" spacing={2}>
          <Typography variant="caption" color="text.secondary">
            Lifetime tokens
          </Typography>
          <Typography variant="caption" fontWeight={UI_WEIGHT.strong}>
            {lifetimeTokens.toLocaleString()}
          </Typography>
        </Stack>
      )}
      {costAmount !== undefined && (
        <Stack direction="row" justifyContent="space-between" spacing={2}>
          <Typography variant="caption" color="text.secondary">
            Session cost
          </Typography>
          <Typography variant="caption" fontWeight={UI_WEIGHT.strong}>
            {currency} {String(costAmount)}
          </Typography>
        </Stack>
      )}
    </Stack>
  );
}

export function DesktopUsageExtras({
  usage,
  target,
  schedule,
  notice,
  onUsageChanged,
}: {
  usage: ProviderUsage;
  /** This card's own reset lane, if it owns reset actions. */
  target: UsageResetTarget | undefined;
  schedule: { fire_at_ms: number } | undefined;
  notice?: { paused: boolean; message: string } | undefined;
  onUsageChanged: () => Promise<void>;
}): React.JSX.Element {
  const resetCredits = record(usage.rate_limits?.rateLimitResetCredits);
  const availableCredits = num(resetCredits?.availableCount);
  const credits = Array.isArray(resetCredits?.credits)
    ? resetCredits.credits
        .map(record)
        .filter((credit): credit is JsonRecord => credit !== undefined)
    : [];
  const nearestCreditId = textValue(nearestAvailableResetCredit(usage)?.id);
  const reset = useUsageResetFlow(target, nearestCreditId, onUsageChanged);
  const summary = record(usage.activity?.summary);
  const session = record(usage.activity?.session);
  const cost = record(session?.cost);

  return (
    <>
      {target !== undefined && credits.length > 0 && (
        <UsageResetCreditsSection
          credits={credits}
          availableCredits={availableCredits}
          nearestCreditId={nearestCreditId}
          schedule={schedule}
          reset={reset}
        />
      )}
      <UsageActivityStatsSection
        contextUsed={num(session?.used)}
        contextSize={num(session?.size)}
        lifetimeTokens={num(summary?.lifetimeTokens)}
        costAmount={num(cost?.amount)}
        currency={textValue(cost?.currency) ?? "USD"}
      />
      {reset.open && (
        <Dialog
          open
          onClose={(e, r) => {
            if (!isImeBlockedEscape(e, r)) reset.close();
          }}
          fullWidth
          maxWidth="xs"
          disableScrollLock
          slots={{ transition: InstantModalTransition }}
          slotProps={desktopDialogSlotProps({ onClose: reset.close })}
        >
          <DialogTitle>
            {reset.mode === "schedule" ? "Schedule nearest reset" : "Use nearest reset now?"}
          </DialogTitle>
          <DialogContent>
            <UsageResetFields flow={reset} notice={notice} />
          </DialogContent>
          <DialogActions>
            <UsageResetActions flow={reset} />
          </DialogActions>
        </Dialog>
      )}
    </>
  );
}

function DesktopProviderUsageFallback({
  limits,
  hasResetCredit,
  emptyMessage,
}: {
  limits: ReturnType<typeof usageLimits>;
  hasResetCredit: boolean;
  emptyMessage: string;
}): React.JSX.Element {
  return (
    <>
      {limits.map((limit) => (
        <Stack key={limit.id} spacing={0.5}>
          <Stack direction="row" justifyContent="space-between">
            <Typography variant="body2">{limit.label}</Typography>
            <Typography variant="body2" fontWeight={UI_WEIGHT.heading}>
              {limit.remaining}% remaining
            </Typography>
          </Stack>
          <LinearProgress
            variant="determinate"
            value={limit.remaining}
            sx={{
              height: uiSize(6),
              borderRadius: `${UI_RADIUS.pill}px`,
              "& .MuiLinearProgress-bar": { borderRadius: "inherit" },
            }}
          />
          <Typography variant="caption" color="text.secondary">
            Resets {fullResetTime(limit.resetsAt)}
          </Typography>
        </Stack>
      ))}
      {limits.length === 0 && !hasResetCredit && (
        <Typography variant="body2" color="text.secondary">
          {emptyMessage}
        </Typography>
      )}
    </>
  );
}

export function DesktopProviderUsage({
  account,
  schedule,
  onUsageChanged,
  onRefresh,
  refreshing,
  action,
}: {
  account: UsageAccountCard;
  /** Account-level controls beside the heading (the browser entry). */
  action?: React.ReactNode;
  schedule?: { fire_at_ms: number } | undefined;
  onUsageChanged: () => Promise<void>;
  onRefresh: (() => Promise<void>) | undefined;
  refreshing: boolean;
}): React.JSX.Element {
  const usage = account.usage;
  const resetTarget = usageResetTarget(account);
  const resetSchedule = schedule ?? usageCardResetSchedule(account);
  const creditList = record(usage.rate_limits?.rateLimitResetCredits)?.credits;
  const hasCreditList = Array.isArray(creditList) && creditList.length > 0;
  const resetNotice = usageResetNotice(account);
  const manageUrl = usageCardManageUrl(account);
  const [details, setDetails] = useState(false);
  const limits = usageLimits(usage);
  const hasResetCredit = nearestAvailableResetCredit(usage) !== undefined;
  const refreshLabel = providerUsageRefreshLabel(usage);
  const usageContext = providerUsageSlotContext(usage, {
    showTitle: false,
    limits,
    resetsLabel: (resetsAt) =>
      resetsAt === undefined ? undefined : `Resets ${fullResetTime(resetsAt)}`,
    emptyMessage: providerUsageErrorMessage(
      usage,
      account.emptyMessage ?? "This account has not exposed usage yet.",
    ),
  });
  return (
    <Stack
      spacing={1.25}
      data-usage-provider-section={usage.provider}
      data-usage-account={account.id}
    >
      <Stack direction="row" justifyContent="space-between" alignItems="center">
        <Box>
          <Typography variant="subtitle2" fontWeight={UI_WEIGHT.heading}>
            {account.title}
          </Typography>
          {account.subtitle && (
            <Typography variant="caption" color="text.secondary">
              {account.subtitle}
            </Typography>
          )}
          {action}
        </Box>
        {onRefresh && (
          <NetworkButton
            size="small"
            disabled={refreshing}
            networkAction={onRefresh}
            startIcon={refreshing ? <CircularProgress size={uiSize(14)} /> : <Refresh fontSize="small" />}
          >
            {refreshing ? "Refreshing…" : "Refresh"}
          </NetworkButton>
        )}
      </Stack>
      <PluginSlot
        pluginId={usagePluginId(usage.provider)}
        slot="provider.usage"
        context={usageContext}
      >
        {refreshLabel && (
          <Typography variant="caption" color="warning.main">
            {refreshLabel}
          </Typography>
        )}
        <DesktopProviderUsageFallback
          limits={limits}
          hasResetCredit={hasResetCredit}
          emptyMessage={usageContext.emptyMessage}
        />
      </PluginSlot>
      <ResetUnavailable account={account} />
      <ResetNotice account={account} />
      {account.native && resetSchedule && (resetTarget === undefined || !hasCreditList) && (
        <PendingResetSchedule
          accountId={account.id}
          when={fullResetTime(resetSchedule.fire_at_ms / 1000)}
          onUsageChanged={onUsageChanged}
        />
      )}
      <Button
        size="small"
        aria-expanded={details}
        onClick={() => setDetails((value) => !value)}
        sx={{ alignSelf: "flex-start" }}
      >
        {details ? "Hide details" : "Details"}
      </Button>
      <Collapse in={details}>
        <ProviderUsageCredits rows={usageContext.creditDetails} />
        <ProviderCacheMetricsSection accountId={account.id} active={details} dense />
        {account.native?.message && (
          <Typography variant="caption" color="text.secondary">
            {account.native.message}
          </Typography>
        )}
        {account.native?.machine_id && (
          <Typography variant="caption" color="text.secondary">
            Usage query Machine: {account.native.machine_id}
          </Typography>
        )}
        {manageUrl !== undefined && (
          <Button
            size="small"
            component="a"
            href={manageUrl}
            target="_blank"
            rel="noopener noreferrer"
            sx={{ alignSelf: "flex-start", textTransform: "none" }}
          >
            Plan &amp; limit resets
          </Button>
        )}
        {resetTarget && (
          <DesktopUsageExtras
            usage={usage}
            target={resetTarget}
            schedule={resetSchedule}
            notice={resetNotice}
            onUsageChanged={onUsageChanged}
          />
        )}
      </Collapse>
    </Stack>
  );
}
