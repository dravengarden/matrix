import { Fragment } from "react";
import { Divider, Stack } from "@mui/material";
import { sessionAccountIdentity } from "./accountIdentity";
import { InfoRow } from "./components/InfoRow";
import type { SessionMeta } from "./protocol";
import {
  mergeSessionOverview,
  type SessionInfoPayload,
  sessionOverviewSections,
} from "./sessionOverview";
import { useSessionById } from "./useSessionMetaStore";
import { useSubscriptionAccounts } from "./subscriptionAccounts";
import { SessionCacheMetricsSection } from "./SessionCacheMetricsSection";

export { InfoRow } from "./components/InfoRow";

export function SessionOverviewRows({
  info,
  live,
}: {
  info: SessionInfoPayload;
  live?: SessionMeta | null;
}): React.JSX.Element {
  const { data: accounts } = useSubscriptionAccounts();
  // Look up the live store entry by ID so counters-only updates omitted by the
  // session-list chrome comparator never overwrite fresh HTTP info counts.
  const liveSession = useSessionById(info.id);
  const merged = mergeSessionOverview(info, liveSession ?? live);
  const sections = sessionOverviewSections(merged);
  const account = sessionAccountIdentity(accounts, merged);
  sections[0]?.rows.splice(3, 0, { label: "Account", value: merged.next_info?.account ?? account.label });
  return (
    <Stack spacing={1.15} sx={{ mt: 1 }}>
      {sections.map((section, index) => (
        <Fragment key={section.key}>
          {index > 0 && <Divider />}
          {section.rows.map((row) => (
            <InfoRow key={row.label} k={row.label} v={row.value} />
          ))}
        </Fragment>
      ))}
      <Divider />
      <SessionCacheMetricsSection sessionId={info.id} compact />
    </Stack>
  );
}
