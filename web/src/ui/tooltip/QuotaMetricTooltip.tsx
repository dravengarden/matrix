import { Box } from "@mui/material";
import { tokenVar } from "../themes/variables";
import type { QuotaAccountReading, QuotaTooltipSlotProps } from "../workbench/QuotaStrip";
import { LayerTTooltip } from "./LayerTTooltip";
import { MetricTooltipWidget } from "./TooltipWidgets";
import { TooltipCard, TooltipFooter, type TooltipMeterProps } from "./TooltipPrimitives";

function accountMeters(
  account: QuotaAccountReading,
): (TooltipMeterProps & { expired?: boolean })[] {
  const groups =
    account.groups ?? (account.summary ? [{ label: "", windows: [account.summary] }] : []);
  return groups.flatMap(({ label: group, windows }) =>
    windows.map(({ windowLabel, remaining, resetIn, resetAt, expired }) => {
      const window = /^(w|weekly)$/i.test(windowLabel) ? "Weekly" : windowLabel;
      return {
        label: [group, window].filter(Boolean).join(" · "),
        value: remaining,
        expired: !!expired,
        valueLabel: `${remaining}% left${expired ? " · stale" : ""}`,
        detail: resetAt ? `Resets ${resetAt}` : resetIn ? `Resets in ${resetIn}` : undefined,
        tone: remaining <= 10 ? "error" : remaining <= 30 ? "warning" : "success",
      };
    }),
  );
}

/** Includes every reported window and account, even those shed by the
 * responsive fit or folded behind +N in the Status Bar. */
export function QuotaMetricContent({
  accounts,
  shortcut,
}: Pick<QuotaTooltipSlotProps, "accounts" | "shortcut">) {
  return (
    <TooltipCard>
      {accounts.map((account) => {
        const meters = accountMeters(account);
        const tightest = meters
          .filter((m) => !m.expired)
          .reduce<TooltipMeterProps | undefined>(
            (best, meter) => (!best || meter.value < best.value ? meter : best),
            undefined,
          );
        return (
          <Box
            key={account.id}
            sx={{
              "&:not(:first-of-type)": { borderTop: `1px solid ${tokenVar("border.subtle")}` },
            }}
          >
            <MetricTooltipWidget
              title={account.tooltipName ?? account.accountName}
              primary={account.balance ?? tightest?.valueLabel ?? "Not reported"}
              primaryLabel={account.balance ? "Balance" : tightest?.label}
              primaryTone={account.balance ? undefined : tightest?.tone}
              meters={meters}
            />
          </Box>
        );
      })}
      <TooltipFooter shortcut={shortcut || undefined}>Inspect account quotas</TooltipFooter>
    </TooltipCard>
  );
}

/** The Desktop product theme injects this slot; QuotaStrip stays a pure
 * Workbench view with no dependency on the higher tooltip composition layer. */
export function QuotaMetricTooltip({ accounts, shortcut, children }: QuotaTooltipSlotProps) {
  return (
    <LayerTTooltip
      title={<QuotaMetricContent accounts={accounts} shortcut={shortcut} />}
      density="card"
      interactive
      placement="top-end"
    >
      {children}
    </LayerTTooltip>
  );
}
