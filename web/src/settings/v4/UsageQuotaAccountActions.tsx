import {
  GroupsRounded,
  InsightsOutlined,
  OpenInBrowserRounded,
  OpenInNew,
  RefreshRounded,
  RestartAltOutlined,
} from "@mui/icons-material";
import { MachineBrowserSheet } from "../../machineBrowser/MachineBrowserSheet";
import { sharedCardLabel } from "../../machineBrowser/shareRules";
import { PluginSlot } from "../../pluginHost";
import { ProviderCacheMetricsSection } from "../../ProviderCacheMetricsSection";
import { ConfirmSheet } from "../../Sheet";
import type { UsageAccountCard } from "../../usageAccounts";
import {
  fullDateTime,
  providerUsageSlotContext,
  scheduledResetCountdown,
  usagePluginId,
} from "../../usageLimits";
import { UsageResetActions, UsageResetFields } from "../../UsageResetFlow";
import { Action, Notice, Stack, Text } from "../../ui/primitives";
import {
  useUsageQuotaAccountActions,
  type UsageQuotaAccountActionProps,
  type UsageQuotaAccountControls,
} from "./useUsageQuotaAccountActions";

/** Same account/browser admission and fenced vendor-page launch as the
 * shared account entry, presented as workbench-size actions. */
function BrowserActions({
  controls,
  title,
}: {
  controls: UsageQuotaAccountControls;
  title: string;
}) {
  const { browser, shared, page } = controls;
  if (browser.kind === "none") return null;
  return (
    <>
      <Action
        variant="subtle"
        icon={shared ? <GroupsRounded /> : <OpenInBrowserRounded />}
        ariaLabel={shared ? `Shared browser: ${shared.label}` : `Open browser for ${title}`}
        disabled={browser.kind !== "ready"}
        onClick={controls.openBrowser}
      >
        {shared ? "Shared browser" : "Open browser"}
      </Action>
      {browser.kind === "ready" && page && (
        <Action variant="subtle" icon={<OpenInBrowserRounded />} onClick={controls.openPage}>
          {page.label}
        </Action>
      )}
      {browser.kind === "disabled" && browser.manage && (
        <Action variant="ghost" onClick={controls.manageAccounts}>
          Manage accounts
        </Action>
      )}
    </>
  );
}

function ResetActions({ controls }: { controls: UsageQuotaAccountControls }) {
  const { schedule, canReset, reset, cancellation, manageUrl } = controls;
  return (
    <>
      {schedule ? (
        <Action
          variant="subtle"
          pending={cancellation.busy}
          onClick={() => void cancellation.cancelSchedule()}
        >
          Cancel scheduled reset
        </Action>
      ) : canReset ? (
        <Action
          variant="subtle"
          icon={<RestartAltOutlined />}
          disabled={reset.busy}
          onClick={reset.openDialog}
        >
          {reset.scheduling ? "Reset / schedule" : "Use reset"}
        </Action>
      ) : null}
      {manageUrl && (
        <Action variant="ghost" icon={<OpenInNew />} onClick={controls.openManagePage}>
          Plan &amp; limit resets
        </Action>
      )}
    </>
  );
}

function AccountTelemetry({ account }: { account: UsageAccountCard }) {
  return (
    <>
      <ProviderCacheMetricsSection accountId={account.id} active dense />
      {/* Preserve the signed Provider's optional activity renderer without
          reintroducing its generic quota bars or duplicate credit fields. */}
      <PluginSlot
        pluginId={usagePluginId(account.usage.provider)}
        slot="provider.usage"
        context={{
          ...providerUsageSlotContext(account.usage, {
            showTitle: false,
            showDetails: true,
            limits: [],
            resetsLabel: () => undefined,
            emptyMessage: "",
          }),
          creditDetails: [],
        }}
      />
    </>
  );
}

function ActionNotices({ controls, now }: { controls: UsageQuotaAccountControls; now: number }) {
  const { shared, browser, schedule, reset, cancellation, resetUnavailable, resetNotice, error } = controls;
  return (
    <>
      {shared && (
        <Text role="micro" tone="secondary">
          {sharedCardLabel(shared)}
        </Text>
      )}
      {browser.kind === "disabled" && (
        <Text role="micro" tone="muted">
          {browser.reason}
        </Text>
      )}
      {resetUnavailable && (
        <Text role="caption" tone="muted">
          {resetUnavailable}
        </Text>
      )}
      {schedule && (
        <Text role="caption" tone="secondary">
          Reset scheduled · {scheduledResetCountdown(schedule.fire_at_ms, now)} ·{" "}
          {fullDateTime(schedule.fire_at_ms / 1000)}
        </Text>
      )}
      {resetNotice && (
        <Notice tone="warning" compact>
          {resetNotice.message}
        </Notice>
      )}
      {error && (
        <Notice tone="warning" compact>
          {error}
        </Notice>
      )}
      {reset.error && !reset.open && (
        <Notice tone="warning" compact>
          {reset.error}
        </Notice>
      )}
      {cancellation.error && (
        <Notice tone="warning" compact>
          {cancellation.error}
        </Notice>
      )}
    </>
  );
}

function ActionDialogs({
  controls,
  snapshot,
}: {
  controls: UsageQuotaAccountControls;
  snapshot: UsageQuotaAccountActionProps["snapshot"];
}) {
  const { browser, browserTarget, reset } = controls;
  return (
    <>
      {snapshot && browser.kind !== "none" && browserTarget && (
        <MachineBrowserSheet
          key={`${browser.account.id}:${browserTarget.url ?? ""}`}
          open
          onClose={controls.closeBrowser}
          owner={snapshot.dataset.user_id}
          dataset={snapshot.dataset.dataset_id}
          account={{
            id: browser.account.id,
            label: browser.account.label,
            browserEnabled: browser.account.browser_enabled,
          }}
          link={
            browserTarget.url
              ? { url: browserTarget.url, expectedBrowser: browserTarget.expectedBrowser }
              : undefined
          }
        />
      )}
      {reset.open && (
        <ConfirmSheet
          open
          onClose={reset.close}
          title={reset.mode === "schedule" ? "Schedule nearest reset" : "Use nearest reset now?"}
          actions={<UsageResetActions flow={reset} />}
        >
          <UsageResetFields flow={reset} notice={controls.resetNotice} />
        </ConfirmSheet>
      )}
    </>
  );
}

export function UsageQuotaAccountActions(props: UsageQuotaAccountActionProps) {
  const controls = useUsageQuotaAccountActions(props);
  const { account, now, snapshot } = props;
  return (
    <Stack gap="xs">
      <Stack direction="row" align="center" wrap gap="sm">
        {controls.refresh && (
          <Action
            variant="subtle"
            icon={<RefreshRounded />}
            ariaLabel={`Refresh ${account.title}`}
            pending={controls.refreshBusy}
            onClick={() => void controls.refresh?.()}
          >
            Refresh account
          </Action>
        )}
        <BrowserActions controls={controls} title={account.title} />
        <ResetActions controls={controls} />
        <Action
          variant="subtle"
          icon={<InsightsOutlined />}
          active={controls.telemetryOpen}
          onClick={controls.toggleTelemetry}
        >
          {controls.telemetryOpen ? "Hide cache & activity" : "Prompt cache & activity"}
        </Action>
      </Stack>
      <ActionNotices controls={controls} now={now} />
      {controls.telemetryOpen && <AccountTelemetry account={account} />}
      <ActionDialogs controls={controls} snapshot={snapshot} />
    </Stack>
  );
}
