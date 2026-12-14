import { usageFreshness } from "../usageFreshness";
import { VendorBadge } from "../IdentityCards";
import { visibleIdentities } from "./identityWindows";
import { uiSize, UI_TYPE, UI_WEIGHT } from "../ui/tokens/designTokens";
import { Refresh } from "@mui/icons-material";
import { Box, ButtonBase, CircularProgress, Divider, Stack, Typography } from "@mui/material";
import type { RefObject } from "react";
import { Kbd } from "../Kbd";
import { AccountBrowserEntry } from "../machineBrowser/AccountBrowserEntry";
import { NetworkButton } from "../NetworkActionFeedback";
import type { useSubscriptionAccounts } from "../subscriptionAccounts";
import { UsageLogs } from "../UsageLogs";
import { type UsageAccountCard, usageCardBrowserManageLink } from "../usageAccounts";
import { usageWidgetBalanceLabel } from "../usageHostMap";
import { shortResetTime } from "../usageLimits";
import {
  formatCompactCurrency,
  type UsageBalanceWidget,
  type UsageWidgetProvider,
  type UsageWidgetWindow,
  usageWidgetHasBalance,
} from "../usageWidget";
import { LeaderKeycap } from "./commands/DesktopKeycap";
import { DesktopModal } from "./DesktopModal";
import { DesktopProviderUsage } from "./DesktopProviderUsage";
import {
  type TopBarDensity,
  USAGE_BALANCE_SEGMENT_WIDTH_PX,
  usageCountdown,
  usageGroupSegmentWidth,
  usagePercentSegmentWidth,
  usageRemainingTone,
} from "./topBarDensity";
import { USAGE_TONE_COLOR, UsageGroupedSegment } from "./UsageGroupedSegment";

export function SessionActionLabel({
  label,
  keyLabel,
  accent,
  available,
  density,
}: {
  label: string;
  keyLabel: string;
  accent: boolean;
  available: boolean;
  density: TopBarDensity;
}): React.JSX.Element {
  return (
    <Stack
      direction="row"
      alignItems="center"
      // A gap, not spacing: the keycap's auto margin replaced spacing's
      // margin, so a hugging button set the word flush against its keycap.
      sx={{ gap: "0.375rem", ...(density === "full" && { width: "100%" }) }}
    >
      {density === "full" && (
        <Typography variant="caption" fontWeight={UI_WEIGHT.strong}>
          {label}
        </Typography>
      )}
      <Box
        component="span"
        sx={{
          display: "inline-flex",
          flexShrink: 0,
          ...(density === "full" && { ml: "auto" }),
        }}
      >
        <LeaderKeycap
          leaderKey={`T${keyLabel}`}
          scopeAvailable={available}
          {...(accent ? { availability: "active" as const } : {})}
        />
      </Box>
    </Stack>
  );
}

// Only facts that need attention earn space: partial pricing and blocking
// errors appear when they exist, never as "100% priced" or "0 blocked". An
// account that reports only its balance names the figure instead.
function balanceUsageSummary(provider: UsageBalanceWidget, usageProvider: string): string {
  const activity = provider.activity;
  if (!activity) return usageWidgetBalanceLabel(usageProvider);
  const fullyPriced =
    activity.spend24hPriceCoverage !== undefined && activity.spend24hPriceCoverage >= 99.999;
  return [
    `24h ${fullyPriced ? "" : "≥"}${formatCompactCurrency(activity.spend24h, provider.currency)}`,
    fullyPriced ? undefined : `${activity.spend24hPriceCoverage?.toFixed(0) ?? "0"}% priced`,
    `Miss ${activity.cacheMissRate.toFixed(1)}%`,
    activity.blockingErrors > 0 ? `${activity.blockingErrors.toLocaleString()} blocked` : undefined,
  ]
    .filter((part) => part !== undefined)
    .join(" · ");
}

/** Segment budget for one account, in 100%-scale px. */
export function usageSegmentWidth(provider: UsageWidgetProvider): number {
  if (usageWidgetHasBalance(provider)) return USAGE_BALANCE_SEGMENT_WIDTH_PX;
  if (provider.groups) {
    return usageGroupSegmentWidth(
      Math.max(0, ...provider.groups.map((group) => group.windows.length)),
    );
  }
  return usagePercentSegmentWidth(provider.windows?.length ?? 1);
}

/** One account window as a column: the remaining share over its period and
 *  countdown. The countdown, not the stamp: "resets Sep 20 02:00 PM" was the
 *  widest thing in the strip and still made you do the subtraction; the U
 *  panel keeps the absolute form (it prints both). Falls back to the stamp
 *  when an account reports a reset this client cannot place on a clock. */
function usageWindowColumn(window: UsageWidgetWindow, now: number): UsageColumn {
  if (window.resetsAt !== undefined && window.resetsAt * 1000 <= now)
    return { primary: "—", secondary: window.periodLabel + " · stale" };
  return {
    primary: `${String(window.remaining)}%`,
    secondary: `${window.periodLabel} · ${
      usageCountdown(window.resetsAt, now) ?? `resets ${shortResetTime(window.resetsAt)}`
    }`,
    remaining: window.remaining,
  };
}

type UsageColumn = {
  primary: string;
  secondary: string;
  remaining?: number;
};

/** The strip's segments: the Usage order without hidden accounts, and each
 *  account without its hidden quota groups (Antigravity `Gemini 4 Argon`).
 *  An account with every group hidden leaves the strip. */
export const topBarWidgetProviders = visibleIdentities;

export function usageColumns(
  provider: UsageWidgetProvider,
  usageProvider: string,
  now: number,
): UsageColumn[] {
  if (usageWidgetHasBalance(provider)) {
    return [
      {
        primary: formatCompactCurrency(provider.balance, provider.currency),
        secondary: balanceUsageSummary(provider, usageProvider),
      },
    ];
  }
  return (provider.windows ?? [provider]).map((window) => usageWindowColumn(window, now));
}

export function UsageProviderSummary({
  provider,
  first,
  now,
  account,
  refreshing,
}: {
  provider: UsageWidgetProvider;
  account: UsageAccountCard;
  refreshing: boolean;
  first: boolean;
  /** The strip's 30s tick, passed in rather than read from the clock at
   *  render: a countdown that silently depends on when React happened to
   *  re-render is a countdown that goes stale without anyone noticing. */
  now: number;
}): React.JSX.Element {
  const stale =
    account.identity &&
    (account.usage.refresh?.stale || usageFreshness(account.usage, now, false)?.tone !== "normal");
  const name = account.title.split(" · ").at(-1);
  const nameText = (
    <Typography variant="caption" color="text.secondary" fontWeight={UI_WEIGHT.strong} noWrap>
      {account.identity && <VendorBadge vendor={account.identity.vendor} />}{" "}
      {account.identity?.name ?? name}
      {stale ? " · stale" : ""}
    </Typography>
  );
  // The column rows stretch their items, so a bare 10px spinner would ride
  // at the top of the caption line; center it on the text instead.
  const spinner = refreshing ? (
    <CircularProgress
      size={uiSize(10)}
      aria-label="Refreshing usage"
      sx={{ alignSelf: "center", flexShrink: 0 }}
    />
  ) : null;
  const segmentSx = {
    // Every segment hugs its own text. The density decision still reserves
    // each kind's budget, so a segment may use less but never more; past
    // it the text truncates rather than pushing the toolbar.
    maxWidth: usageSegmentWidth(provider),
    px: 0.75,
    py: 0.25,
    textAlign: "left",
    display: "grid",
    // One segmented control, not three floating chips: the group paints the
    // surface and 1px rules separate the accounts, which reads calmer and
    // returns the per-card gutters to the toolbar.
    ...(first ? {} : { borderLeft: 1, borderColor: "divider" }),
  } as const;
  const label = `${account.title}${refreshing ? " · Refreshing" : ""}`;

  if (!usageWidgetHasBalance(provider) && provider.groups !== undefined) {
    return (
      <UsageGroupedSegment
        groups={provider.groups}
        kind={provider.kind}
        account={account}
        refreshing={refreshing}
        now={now}
        nameCell={
          <>
            {nameText}
            {spinner}
          </>
        }
        label={label}
        sx={segmentSx}
      />
    );
  }

  // An account with several windows (Anthropic 5h + Weekly) keeps ONE
  // segment: the provider name heads the first column only and column
  // alignment, not a divider, ties each number to its window. Each column
  // reads like a single-window segment, so the eye learns one pattern.
  const columns = usageColumns(provider, account.usage.provider, now);
  const lowest = Math.min(...columns.map((c) => c.remaining ?? Infinity));
  return (
    <Box
      data-usage-provider={provider.kind}
      data-usage-account={account.id}
      title={`${account.title}${refreshing ? " · Refreshing…" : ""}`}
      aria-label={label}
      sx={{
        ...segmentSx,
        // Row-major: every primary, then every secondary, so each window's
        // percentage sits directly over its own `5h · 30m`. That alignment is
        // the grouping; a rule between windows would split one account into
        // what reads as two segments. Rules mean "next account" only.
        gridTemplateColumns: `repeat(${String(columns.length)}, auto)`,
        columnGap: 1.25,
      }}
    >
      {columns.map((column, index) => (
        <Stack key={`primary-${String(index)}`} direction="row" spacing={0.55} sx={{ minWidth: 0 }}>
          {index === 0 && nameText}
          {index === 0 && spinner}
          <Typography
            variant="caption"
            fontWeight={UI_WEIGHT.heading}
            noWrap
            sx={{
              flexShrink: 0,
              textDecoration: !stale && column.remaining === lowest ? "underline" : "none",
              fontVariantNumeric: "tabular-nums",
              // A bare number is not scannable: 0% and 95% render identically
              // until one of them is red.
              color:
                column.remaining === undefined
                  ? "text.primary"
                  : USAGE_TONE_COLOR[usageRemainingTone(column.remaining)],
            }}
          >
            {column.primary}
          </Typography>
        </Stack>
      ))}
      {columns.map((column, index) => (
        <Typography
          key={`secondary-${String(index)}`}
          variant="caption"
          color="text.secondary"
          noWrap
          sx={{
            display: "block",
            minWidth: 0,
            fontSize: UI_TYPE.xs,
            fontVariantNumeric: "tabular-nums",
          }}
        >
          {column.secondary}
        </Typography>
      ))}
    </Box>
  );
}

export function DesktopUsageModal({
  updatedAgo,
  usagePanelRef,
  usagePanel,
  setUsagePanel,
  refreshing,
  loadUsage,
  usageAccounts,
  hasSnapshot,
  accountsData,
  onRefreshNative,
  onClose,
}: {
  updatedAgo: string;
  usagePanelRef: RefObject<HTMLDivElement | null>;
  usagePanel: "usage" | "logs";
  setUsagePanel: (panel: "usage" | "logs") => void;
  refreshing: boolean;
  loadUsage: (force: boolean) => Promise<void>;
  usageAccounts: readonly UsageAccountCard[];
  hasSnapshot: boolean;
  accountsData: ReturnType<typeof useSubscriptionAccounts>["data"];
  onRefreshNative: (accountId: string) => Promise<void>;
  onClose: () => void;
}): React.JSX.Element {
  return (
    <DesktopModal
      open
      onClose={onClose}
      title="Usage and activity"
      description={`Supported account providers · Updated ${updatedAgo}`}
      width={760}
      shortcutGroups={[
        {
          label: "Navigate",
          slots: [
            { shortcut: "J/K", label: "Move" },
            { shortcut: "H/L", label: "Tab" },
          ],
        },
        { slots: [{ shortcut: "Esc", label: "Close" }] },
      ]}
    >
      <Stack
        ref={usagePanelRef}
        data-desktop-shortcut-scope="exclusive"
        spacing={1.25}
        sx={{ px: 2.25, py: 1.75 }}
      >
        <Stack direction="row" alignItems="center" justifyContent="space-between">
          <Box>
            <Stack direction="row" spacing={1.5}>
              <ButtonBase
                onClick={() => setUsagePanel("usage")}
                sx={{
                  borderBottom: 2,
                  borderColor: usagePanel === "usage" ? "primary.main" : "transparent",
                }}
              >
                <Typography variant="subtitle2" fontWeight={UI_WEIGHT.strong}>
                  Usage
                </Typography>
                <Kbd keys="U" />
              </ButtonBase>
              <ButtonBase
                onClick={() => setUsagePanel("logs")}
                sx={{
                  borderBottom: 2,
                  borderColor: usagePanel === "logs" ? "primary.main" : "transparent",
                }}
              >
                <Typography variant="subtitle2" fontWeight={UI_WEIGHT.strong}>
                  Logs
                </Typography>
                <Kbd keys="L" />
              </ButtonBase>
            </Stack>
          </Box>
          {usagePanel === "usage" && (
            <NetworkButton
              size="small"
              startIcon={<Refresh fontSize="small" />}
              disabled={refreshing}
              networkAction={() => loadUsage(true)}
              sx={{ textTransform: "none" }}
            >
              Refresh
              <Kbd keys="R" availability={refreshing ? "inactive" : "available"} />
            </NetworkButton>
          )}
        </Stack>
        <Divider />
        {usagePanel === "logs" ? (
          <UsageLogs dense />
        ) : (
          <>
            {usageAccounts.map((account, index) => (
              <Stack key={account.id} spacing={1.25}>
                {index > 0 && <Divider />}
                <DesktopProviderUsage
                  account={account}
                  refreshing={account.native?.refreshing ?? false}
                  onRefresh={
                    account.native?.available ? () => onRefreshNative(account.id) : undefined
                  }
                  onUsageChanged={() => loadUsage(false)}
                  action={
                    <AccountBrowserEntry
                      snapshot={accountsData}
                      account={account.id}
                      label={account.title}
                      pageLink={usageCardBrowserManageLink(account)}
                    />
                  }
                />
              </Stack>
            ))}
            {!hasSnapshot && (
              <Typography variant="body2" color="text.secondary">
                Loading usage…
              </Typography>
            )}
            {hasSnapshot && usageAccounts.length === 0 && (
              <Typography variant="body2" color="text.secondary">
                No account providers have exposed usage yet.
              </Typography>
            )}
          </>
        )}
      </Stack>
    </DesktopModal>
  );
}
