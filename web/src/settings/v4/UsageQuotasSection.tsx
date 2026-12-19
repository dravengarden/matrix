import { IdentityUsage } from "./IdentityUsage";
import { ChevronRightRounded, RefreshRounded, ReportProblemOutlined } from "@mui/icons-material";
import { Box, ButtonBase } from "@mui/material";
import { useContext, useId, useState, type ReactNode } from "react";
import { isTransientFailure } from "../../networkRecovery";
import { ProviderIcon } from "../../ProviderIcon";
import type { SubscriptionSnapshot } from "../../subscriptionAccounts";
import { displayPlan, registeredUsageAccounts, type UsageAccountCard } from "../../usageAccounts";
import { usageCreditDetails, type UsageCreditRow } from "../../usageCreditDetails";
import {
  fullDateTime,
  num,
  providerUsageErrorMessage,
  record,
  relativeUpdateTime,
  resetCountdown,
  type UsageLimit,
  usageLimits,
  usagePluginId,
} from "../../usageLimits";
import { usageBalanceForAccount } from "../../usageWidget";
import { receivedUsageFreshness } from "../../usage/usageRecovery";
import { useInfoContentController } from "../../usage/useInfoSheetController";
import {
  SettingsRowLabel,
  SettingsSearchScope,
  settingsRowFocusSx,
  useSettingsRowVisible,
} from "../DesktopSettingsPrimitives";
import { Action, Keycap, Notice, Stack, StatusGlyph, Text, useUiTokens } from "../../ui/primitives";
import { UI_ICON, UI_RADIUS, UI_TYPE, UI_WEIGHT, uiSize } from "../../ui/tokens/designTokens";
import {
  passiveReading,
  passiveSpendEntriesFromCards,
  passiveSpendMetaFromSnapshot,
} from "./passiveUsage";
import { useOwnerPassiveSpend } from "./usePassiveSpend";
import { PassiveSpendPanel } from "../../supply/PassiveSpendPanel";
import { UsageQuotaAccountActions } from "./UsageQuotaAccountActions";
import { matchingSettingsRows, usageSettingsAccountRows } from "./settingsSearch";

function quotaTone(remaining: number): "success" | "warning" | "error" {
  return remaining <= 10 ? "error" : remaining <= 30 ? "warning" : "success";
}

function shortWindow(label: string): string {
  const period = label.split(" · ").at(-1) ?? label;
  return period === "Weekly"
    ? "W"
    : period === "Monthly"
      ? "M"
      : period === "Usage limit"
        ? "Limit"
        : period;
}

/** The same small reading in the account row and every disclosed window.
 * Color describes remaining capacity (the inverse of used-percent progress). */
export function UsageMeter({
  limit,
  label = shortWindow(limit.label),
}: {
  limit: UsageLimit;
  label?: string;
}) {
  const tokens = useUiTokens();
  const tone = quotaTone(limit.remaining);
  return (
    <Box
      component="span"
      role="meter"
      aria-label={`${limit.label} remaining`}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={limit.remaining}
      aria-valuetext={`${limit.remaining}% left`}
      title={`${limit.label} · ${limit.remaining}% left`}
      data-usage-meter={tone}
      sx={{
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: uiSize(6),
        minWidth: uiSize(116),
        flexShrink: 0,
      }}
    >
      <Box
        component="span"
        data-usage-meter-track
        sx={{
          width: uiSize(52),
          height: uiSize(4),
          bgcolor: tokens.border.strong,
          borderRadius: `${UI_RADIUS.pill}px`,
          overflow: "hidden",
        }}
      >
        <Box
          component="span"
          sx={{
            display: "block",
            height: "100%",
            width: `${limit.remaining}%`,
            bgcolor: tokens.tones[tone].solid,
          }}
        />
      </Box>
      <Text
        role="mono"
        tabular
        tone={tone === "success" ? "secondary" : tone}
        sx={{ fontSize: UI_TYPE.sm, whiteSpace: "nowrap", textAlign: "right" }}
      >
        {label} {limit.remaining}%
      </Text>
    </Box>
  );
}

export function accountUsageReading(account: UsageAccountCard, now: number, historical = false) {
  const passive = passiveReading(account);
  const limits = passive ? [] : usageLimits(account.usage);
  const tightest = limits.reduce<UsageLimit | undefined>(
    (min, limit) => (!min || limit.remaining < min.remaining ? limit : min),
    undefined,
  );
  const metered = passive ? undefined : usageBalanceForAccount(account.usage);
  const balance =
    metered &&
    new Intl.NumberFormat(undefined, {
      style: "currency",
      currency: metered.currency,
      maximumFractionDigits: Math.abs(metered.balance) < 0.01 ? 3 : undefined,
    }).format(metered.balance);
  const refreshing = !!account.native?.refreshing;
  const freshness = passive
    ? undefined
    : receivedUsageFreshness(account.usage, now, refreshing, historical);
  return { passive, limits, tightest, balance, refreshing, freshness };
}

type AccountReading = ReturnType<typeof accountUsageReading>;

function missingReading(account: UsageAccountCard, reading: AccountReading): string {
  if (reading.passive)
    return [reading.passive.summary, reading.passive.remaining].filter(Boolean).join(" · ");
  if (reading.refreshing) return "Refreshing…";
  const status = account.usage.status !== "available" ? account.statusLabel : undefined;
  return status ? status[0]!.toUpperCase() + status.slice(1).toLowerCase() : "Not reported";
}

function AccountStatus({
  account,
  reading,
}: {
  account: UsageAccountCard;
  reading: AccountReading;
}) {
  const tokens = useUiTokens();
  if (reading.passive) return null;
  if (reading.refreshing)
    return <StatusGlyph status="running" label="Refreshing usage" size={13} />;
  const tightest = reading.tightest;
  const tone = tightest ? quotaTone(tightest.remaining) : undefined;
  if (tone === "error" || tone === "warning" || reading.freshness?.tone === "stale") {
    const label = [
      tightest && tone !== "success"
        ? `${tightest.label} · ${tightest.remaining}% left`
        : undefined,
      reading.freshness?.tone === "stale" ? "Cached usage" : undefined,
    ]
      .filter(Boolean)
      .join(" · ");
    return (
      <Box
        component="span"
        role="img"
        aria-label={label}
        title={label}
        sx={{ display: "inline-flex", flexShrink: 0 }}
      >
        <ReportProblemOutlined
          sx={{
            fontSize: uiSize(13),
            color: tokens.tones[tone === "error" ? "error" : "warning"].fg,
          }}
        />
      </Box>
    );
  }
  return tightest || reading.balance !== undefined ? (
    <StatusGlyph status="done" label={tightest ? "Within limits" : "Balance reported"} size={13} />
  ) : (
    <StatusGlyph status="waiting" label={account.statusLabel ?? "Usage not reported"} size={13} />
  );
}

type AccountRowEntry = ReturnType<typeof usageSettingsAccountRows>[number];

/** A disclosure is one Settings motion stop. Its body is inline, not
 * another Card/Dialog, and its native controls join j/k in DOM order. */
export function UsageAccountRow({
  account,
  reading,
  entry,
  open,
  onToggle,
  children,
}: {
  account: UsageAccountCard;
  reading: AccountReading;
  entry: AccountRowEntry;
  open: boolean;
  onToggle: () => void;
  children?: ReactNode;
}) {
  const tokens = useUiTokens();
  const bodyId = useId();
  return (
    <Box
      component="section"
      data-settings-card={account.title}
      data-usage-account={account.id}
      sx={{ minWidth: 0 }}
    >
      <ButtonBase
        disableRipple
        data-settings-row
        data-settings-card-toggle
        data-settings-shortcut={entry.key}
        aria-label={`${account.title} · ${reading.tightest ? `${reading.tightest.label} ${reading.tightest.remaining}% left` : (reading.balance ?? missingReading(account, reading))}`}
        aria-expanded={open}
        aria-controls={open ? bodyId : undefined}
        onClick={onToggle}
        sx={{
          ...settingsRowFocusSx(tokens),
          width: "100%",
          minHeight: uiSize(36),
          px: uiSize(10),
          py: uiSize(5),
          gap: uiSize(8),
          textAlign: "left",
          justifyContent: "flex-start",
          "&:hover": { bgcolor: tokens.surface.hover },
          "&[data-settings-cursor='true']:hover": { bgcolor: tokens.accent.softBg },
        }}
      >
        <Box
          sx={{ display: "inline-flex", alignItems: "center", width: uiSize(14), flexShrink: 0 }}
        >
          <ProviderIcon
            provider={account.providerId ?? usagePluginId(account.usage.provider)}
            sx={{ fontSize: uiSize(14) }}
          />
        </Box>
        <Text role="body" weight={UI_WEIGHT.medium} truncate sx={{ flex: 1 }}>
          {account.title}
        </Text>
        {reading.passive ? (
          <Stack gap={0} sx={{ maxWidth: "62%", textAlign: "right" }}>
            <Text role="caption" tabular tone={reading.passive.failed ? "warning" : "secondary"}>
              {reading.passive.summary}
            </Text>
            {reading.passive.remaining && (
              <Text role="micro" tone="muted">
                {reading.passive.remaining}
              </Text>
            )}
          </Stack>
        ) : reading.tightest ? (
          <UsageMeter limit={reading.tightest} />
        ) : reading.balance !== undefined ? (
          <Text role="mono" tabular tone="secondary" sx={{ whiteSpace: "nowrap" }}>
            {reading.balance}
          </Text>
        ) : (
          <Text role="micro" tone="muted">
            {missingReading(account, reading)}
          </Text>
        )}
        <AccountStatus account={account} reading={reading} />
        <ChevronRightRounded
          sx={{
            fontSize: UI_ICON.sm,
            flexShrink: 0,
            color: tokens.text.muted,
            transform: open ? "rotate(90deg)" : "none",
          }}
        />
        {entry.shortcut && <Keycap keys={entry.shortcut.toUpperCase()} size="xs" />}
      </ButtonBase>
      {open && (
        <Box
          id={bodyId}
          data-settings-card-body
          sx={{
            ml: uiSize(32),
            mr: uiSize(10),
            px: uiSize(4),
            pt: uiSize(6),
            pb: uiSize(10),
            borderTop: `1px solid ${tokens.border.subtle}`,
            borderBottom: `1px solid ${tokens.border.subtle}`,
          }}
        >
          {children}
        </Box>
      )}
    </Box>
  );
}

function Fact({ label, value }: UsageCreditRow) {
  return (
    <Stack direction="row" align="baseline" justify="space-between" gap="sm">
      <Text role="caption" tone="secondary">
        {label}
      </Text>
      <Text
        role="mono"
        tabular
        sx={{ fontSize: UI_TYPE.sm, textAlign: "right", overflowWrap: "anywhere" }}
      >
        {value}
      </Text>
    </Stack>
  );
}

/** Keep real zero balances and explicit reset availability, not incomplete
 * vendor money scalars masquerading as a balance or spend reading. */
export function accountUsageCreditFacts(
  account: UsageAccountCard,
  balance: string | undefined,
): UsageCreditRow[] {
  const rows = usageCreditDetails(account.usage.rate_limits).filter(
    ({ label, value }) =>
      !value.endsWith("minor units · currency not reported") &&
      !(balance !== undefined && label === "Balance"),
  );
  if (balance !== undefined) rows.unshift({ label: "Balance", value: balance });
  const resets = record(account.usage.rate_limits?.rateLimitResetCredits);
  const available = num(resets?.availableCount);
  if (available !== undefined && available > 0) {
    rows.push({ label: "Extra resets", value: `${available} available` });
  }
  // New collectors describe held/paused grants separately. The older credit
  // projection has individual spendable credits instead; don't lose their
  // titles/expiry, or repeat the same grant when both are reported.
  if (
    (!Array.isArray(resets?.grants) || resets.grants.length === 0) &&
    Array.isArray(resets?.credits)
  ) {
    for (const entry of resets.credits) {
      const credit = record(entry);
      if (credit?.status !== "available" || typeof credit.title !== "string") continue;
      const expires = num(credit.expiresAt);
      rows.push({
        label: credit.title,
        value: expires === undefined ? "Available" : `Expires ${fullDateTime(expires)}`,
      });
    }
  }
  return rows;
}

export function UsageAccountFacts({
  account,
  reading,
  now,
}: {
  account: UsageAccountCard;
  reading: AccountReading;
  now: number;
}) {
  if (reading.passive)
    return (
      <Stack gap="xs">
        {!reading.passive.failed && (
          <Text role="caption" tone="muted">
            {reading.passive.api
              ? "Observed turns · Estimated USD at standard list prices. Actual charges may differ."
              : "Observed subscription turns"}
          </Text>
        )}
        {reading.passive.facts.map((fact, i) => (
          <Fact key={fact.label + i} {...fact} />
        ))}
      </Stack>
    );
  const facts = accountUsageCreditFacts(account, reading.balance);
  const planType = record(account.usage.account?.account)?.planType;
  const plan = typeof planType === "string" ? displayPlan(account.usage, planType) : undefined;
  const lifetime = num(record(account.usage.activity?.summary)?.lifetimeTokens);
  return (
    <Stack gap="xs">
      {reading.limits.map((limit) => (
        <Stack
          key={limit.id}
          direction="row"
          align="center"
          justify="space-between"
          gap="sm"
          sx={{ py: uiSize(3) }}
        >
          <Stack gap={0}>
            <Text role="caption">{limit.label}</Text>
            <Text role="micro" tone="muted">
              {limit.resetsAt === undefined
                ? "Reset not reported"
                : `Resets ${resetCountdown(limit.resetsAt, now)}`}
            </Text>
          </Stack>
          <UsageMeter limit={limit} label="left" />
        </Stack>
      ))}
      {facts.map((fact, i) => (
        <Fact key={`${fact.label}:${i}`} {...fact} />
      ))}
      {plan && <Fact label="Plan" value={plan} />}
      {lifetime !== undefined && lifetime > 0 && (
        <Fact label="Lifetime tokens" value={lifetime.toLocaleString()} />
      )}
      {reading.limits.length === 0 && reading.balance === undefined && facts.length === 0 && (
        <Text role="caption" tone="muted">
          {providerUsageErrorMessage(
            account.usage,
            account.emptyMessage ?? "No quota reported for this account yet.",
          )}
        </Text>
      )}
    </Stack>
  );
}

function UsageAccountDetails({
  account,
  reading,
  snapshot,
  now,
  machine,
  onRefresh,
  onUsageChanged,
}: {
  account: UsageAccountCard;
  reading: AccountReading;
  snapshot: SubscriptionSnapshot | undefined;
  now: number;
  machine: string | undefined;
  onRefresh: (() => Promise<void>) | undefined;
  onUsageChanged: () => Promise<void>;
}) {
  return (
    <Stack gap="sm">
      <UsageAccountFacts account={account} reading={reading} now={now} />
      {reading.freshness && (
        <Text role="micro" tone={reading.freshness.tone === "stale" ? "warning" : "muted"}>
          {reading.freshness.label}
          {reading.freshness.exact ? ` · ${reading.freshness.exact}` : ""}
        </Text>
      )}
      {reading.freshness?.failure && (
        <Notice tone="warning" compact>
          {reading.freshness.failure}
        </Notice>
      )}
      {machine && <Fact label="Usage query Machine" value={machine} />}
      {account.native?.message && account.native.usage && (
        <Text role="caption" tone="warning">
          {account.native.message}
        </Text>
      )}
      <UsageQuotaAccountActions
        account={account}
        snapshot={snapshot}
        now={now}
        refreshing={reading.refreshing}
        onRefresh={onRefresh}
        onUsageChanged={onUsageChanged}
      />
    </Stack>
  );
}

type UsageController = ReturnType<typeof useInfoContentController>["usage"];

function UsageAccount({
  account,
  entry,
  snapshot,
  usage,
}: {
  account: UsageAccountCard;
  entry: AccountRowEntry;
  snapshot: SubscriptionSnapshot | undefined;
  usage: UsageController;
}) {
  const [open, setOpen] = useState(false);
  const reading = accountUsageReading(
    account,
    usage.clock,
    !!usage.native.issue && !!account.native?.usage,
  );
  const machineId = account.native?.machine_id;
  return (
    <UsageAccountRow
      account={account}
      reading={reading}
      entry={entry}
      open={open}
      onToggle={() => setOpen((value) => !value)}
    >
      {snapshot && (
        <IdentityUsage
          key={
            snapshot.dataset.dataset_id +
            ":" +
            snapshot.registry.accounts.map((a) => a.group?.revision).join(",")
          }
          account={account}
          snapshot={snapshot}
          refresh={usage.reportRefresh}
          cards={registeredUsageAccounts(
            usage.snapshot,
            snapshot,
            usage.sessions,
            usage.observedAccounts,
          )}
        />
      )}
      <UsageAccountDetails
        account={account}
        reading={reading}
        snapshot={snapshot}
        now={usage.clock}
        machine={usage.execution?.machines.find((item) => item.id === machineId)?.name ?? machineId}
        onRefresh={account.native?.available ? () => usage.refreshAccount(account.id) : undefined}
        onUsageChanged={() => usage.load(false)}
      />
    </UsageAccountRow>
  );
}

function RefreshUsageRow({ usage }: { usage: UsageController }) {
  const visible = useSettingsRowVisible("r");
  const tokens = useUiTokens();
  if (!visible) return null;
  const observed = usage.observedAccounts.reduce(
    (latest, account) => Math.max(latest, account.usage?.observed_at_ms ?? 0),
    usage.snapshot?.refreshed_at_ms ?? 0,
  );
  const updated = relativeUpdateTime(observed, usage.clock);
  return (
    <ButtonBase
      disableRipple
      data-settings-row
      data-settings-shortcut="r"
      aria-label="Refresh usage"
      disabled={usage.refreshing}
      onClick={() => void usage.load(true)}
      sx={{
        ...settingsRowFocusSx(tokens),
        width: "100%",
        minHeight: uiSize(40),
        px: uiSize(10),
        py: uiSize(6),
        gap: uiSize(8),
        justifyContent: "flex-start",
        "&:hover": { bgcolor: tokens.surface.hover },
      }}
    >
      <SettingsRowLabel
        label="Refresh usage"
        icon={<RefreshRounded />}
        description={`All accounts · ${updated === "Not updated" ? updated : `Updated ${updated.toLowerCase()}`}`}
      />
      <Text role="micro" tone="muted">
        {usage.schedule ?? (usage.refreshing ? "Refreshing…" : "Refresh")}
      </Text>
      <Keycap keys="R" size="xs" state={usage.refreshing ? "inactive" : "available"} />
    </ButtonBase>
  );
}

export function UsageQuotasSection() {
  const { accounts, usage, issues, retryReads } = useInfoContentController();
  const ownerPassive = useOwnerPassiveSpend(usage.snapshot?.refreshed_at_ms);
  const scope = useContext(SettingsSearchScope);
  const registry = accounts.data?.registry.accounts ?? [];
  const visible = new Set(
    matchingSettingsRows(6, scope?.query ?? "", scope?.localOwner, registry, scope?.ready),
  );
  const cards = new Map(
    registeredUsageAccounts(
      usage.snapshot,
      accounts.data,
      usage.sessions,
      usage.observedAccounts,
    ).map((card) => [card.id, card]),
  );
  const tokens = useUiTokens();
  const accountEntries = usageSettingsAccountRows(registry, scope?.ready).filter((entry) =>
    visible.has(entry.key),
  );
  const showRefresh = visible.has("r");
  const showAccountsGroup =
    accountEntries.length > 0 || showRefresh || !accounts.data || cards.size === 0;
  return (
    <Box
      data-desktop-usage-quotas
      sx={{ display: "flex", flexDirection: "column", gap: uiSize(2), minWidth: 0 }}
    >
      {showAccountsGroup && (
        <Box
          sx={{
            display: "flex",
            alignItems: "center",
            gap: uiSize(8),
            px: uiSize(10),
            pt: uiSize(6),
            pb: uiSize(4),
          }}
        >
          <Text role="overline" tone="muted" sx={{ whiteSpace: "nowrap" }}>
            Accounts &amp; Quotas
          </Text>
          <Box sx={{ flex: 1, height: "1px", bgcolor: tokens.border.subtle }} />
        </Box>
      )}
      {issues.map(({ key, failure }) => (
        <Notice
          key={key}
          tone="warning"
          compact
          action={
            <Action variant="subtle" onClick={() => void retryReads()}>
              Retry
            </Action>
          }
        >
          {failure.message}
        </Notice>
      ))}
      {usage.refreshIssue && !isTransientFailure(usage.refreshIssue) && (
        <Notice
          tone="warning"
          compact
          action={
            <Action variant="ghost" onClick={usage.dismissRefreshIssue}>
              Dismiss
            </Action>
          }
        >
          {usage.refreshIssue.message}
          {usage.refreshIssue.kind === "outcome_unknown" &&
            " Check the reported usage before requesting another refresh."}
        </Notice>
      )}
      {usageSettingsAccountRows(registry, scope?.ready)
        .filter((entry) => visible.has(entry.key))
        .map((entry) => {
          const account = cards.get(entry.accountId);
          return (
            account && (
              <UsageAccount
                key={account.id}
                account={account}
                entry={entry}
                snapshot={accounts.data}
                usage={usage}
              />
            )
          );
        })}
      {!accounts.data && !accounts.issue && (
        <Text role="caption" tone="muted" sx={{ px: uiSize(10) }}>
          Loading accounts…
        </Text>
      )}
      {accounts.data && cards.size === 0 && !scope?.query.trim() && (
        <Text role="caption" tone="muted" sx={{ px: uiSize(10) }}>
          No registered accounts.
        </Text>
      )}
      <RefreshUsageRow usage={usage} />
      {(() => {
        const effectiveSnapshot = ownerPassive.passive
          ? { ...(usage.snapshot ?? {}), passive: ownerPassive.passive }
          : usage.snapshot;
        const spendEntries = passiveSpendEntriesFromCards([...cards.values()], effectiveSnapshot);
        const spendMeta = passiveSpendMetaFromSnapshot(effectiveSnapshot);
        return spendEntries.length > 0 ? (
          <Box sx={{ px: uiSize(10), pt: uiSize(8) }}>
            <PassiveSpendPanel
              entries={spendEntries}
              truncated={spendMeta.truncated}
              totalRows={spendMeta.totalRows}
            />
          </Box>
        ) : null;
      })()}
    </Box>
  );
}
