import { Box } from "@mui/material";
import { type AccountIdentity, accountProblem } from "../accountIdentity";
import { contextModel } from "../modelUsage";
import type { SessionMeta } from "../protocol";
import { providerName } from "../providerPresentation";
import { sessionExecution, sessionMachinePresentation } from "../sessionExecution";
import { sessionDisplayDirectory, sessionListProjectLabel } from "../sessionProject";
import { STARTUP_FAILURE_LABEL, statusLabel } from "../SessionStatusDot";
import { EntityTooltipWidget, type TooltipKvRow, type UiTone } from "../ui";
import type { MicroBadgeSpec } from "../ui/primitives/MicroBadge";
import { tokenVar } from "../ui/themes/variables";
import type { SubscriptionSnapshot } from "../subscriptionAccounts";
import { SidebarPeek } from "./SidebarPeekHost";
import { useSessionEffortOption, useSessionModelOption } from "../useSessionMetaStore";
import {
  DesktopRowProviderIcon,
  SidebarActionsSuppressed,
} from "./DesktopSidebarRowChrome";
import { useContext } from "react";
import { desktopSessionFacts } from "./DesktopSessionRowFacts";
import { useDesktopSessionRowFacts } from "./useDesktopSessionRowFacts";
import type { SessionChildSummary } from "./SessionListChildRows";
import { SidebarPeekPath } from "./SidebarPeekPath";

function statusTone(session: SessionMeta, attention: string | null | undefined): UiTone {
  if (session.startup_failed) return "neutral";
  if (attention || session.status === "interrupted") return "warning";
  if (session.status === "busy" || session.status === "starting") return "accent";
  if (session.status === "running") return "success";
  if (session.status === "crashed") return "error";
  return "neutral";
}

export interface SidebarSessionPeekCardProps {
  session: SessionMeta;
  account: AccountIdentity;
  model?: string | undefined;
  effort?: string | undefined;
  attention?: string | null | undefined;
  badges?: readonly MicroBadgeSpec[] | undefined;
  childSummary?: SessionChildSummary | undefined;
  copyPaths?: boolean | undefined;
}

function pathRow(label: string, value: string, copy: boolean): TooltipKvRow {
  return { label, value: <SidebarPeekPath label={label} value={value} copy={copy} />, mono: true };
}

function countPart(count: number, singular: string, plural = `${singular}s`): string | undefined {
  return count > 0 ? `${count} ${count === 1 ? singular : plural}` : undefined;
}

function linkedSummary(summary: SessionChildSummary): React.ReactNode {
  const parts = [
    `${summary.tasks + summary.forks} linked`,
    summary.active > 0 ? `${summary.active} running` : undefined,
    countPart(summary.tasks, "worker"),
    countPart(summary.forks, "fork"),
  ].filter(Boolean);
  return (
    <>
      {parts.join(" · ")}
      {summary.attention > 0 && (
        <Box
          component="span"
          data-sidebar-linked-attention
          sx={{ color: tokenVar("status.warning.fg") }}
        >
          {" · "}
          {summary.attention} {summary.attention === 1 ? "needs" : "need"} attention
        </Box>
      )}
    </>
  );
}

/** The session-specific information zone. Preserve exact model, route,
 * source/worktree paths and account binding, without echoing the status
 * heading or distributing the related-session counts over five rows. */
export function sidebarSessionPeekRows({
  session,
  account,
  model,
  effort,
  attention,
  badges,
  childSummary,
  copyPaths = false,
}: SidebarSessionPeekCardProps): TooltipKvRow[] {
  const provider = providerName(
    session.provider,
    session.provider_version,
    session.provider_generation_digest,
  );
  const machine = sessionMachinePresentation(session);
  const workspace = sessionDisplayDirectory(session);
  const execution = sessionExecution(session);
  const rows: TooltipKvRow[] = [
    { label: "Project", value: sessionListProjectLabel(session) },
    {
      label: "Account",
      value: `${provider} · ${account.named ? account.short : account.label}`,
      tone: accountProblem(account) ? "warning" : undefined,
    },
  ];
  if (accountProblem(account)) {
    rows.push({ label: "Account binding", value: account.description, tone: "warning" });
    if (account.id) rows.push({ label: "Account ID", value: account.id, mono: true });
  }
  rows.push({
    label: "Run",
    value: [model?.trim() || contextModel(session) || "Model not reported", effort, machine.label]
      .filter(Boolean)
      .join(" · "),
    tone: machine.unavailable ? "warning" : undefined,
  });
  if (workspace) rows.push(pathRow("Workspace", workspace, copyPaths));
  if ((execution.state === "local" || execution.state === "ready") && execution.cwd !== workspace)
    rows.push(pathRow("Execution directory", execution.cwd, copyPaths));
  if (machine.unavailable)
    rows.push({ label: "Environment", value: "Unavailable", tone: "warning" });
  for (const badge of badges ?? []) {
    if (badge.id === "account" || (badge.id === "attention" && attention)) continue;
    rows.push({
      label: "Fact",
      value: [
        badge.label,
        badge.count != null && !badge.label.includes(String(badge.count)) ? badge.count : null,
        badge.hint,
      ]
        .filter(Boolean)
        .join(" · "),
      tone: badge.tone,
    });
  }
  if (childSummary && childSummary.tasks + childSummary.forks > 0)
    rows.push({ label: "Links", value: linkedSummary(childSummary) });
  return rows;
}

export function SidebarSessionPeekCard(props: SidebarSessionPeekCardProps) {
  const { session, attention } = props;
  const status = session.startup_failed ? STARTUP_FAILURE_LABEL : statusLabel(session.status);
  return (
    <EntityTooltipWidget
      title={session.title}
      tone={statusTone(session, attention)}
      leading={<DesktopRowProviderIcon session={session} />}
      subtitle={attention ? `${status} · ${attention}` : status}
      rows={sidebarSessionPeekRows(props)}
    />
  );
}

/** Only the visible rich card subscribes to its Provider's effort option.
 * Normal cursor navigation does not mount this component or hydrate anything. */
export function DesktopSessionPeekCard(props: SidebarSessionPeekCardProps) {
  const effort = useSessionEffortOption(props.session.id);
  return <SidebarSessionPeekCard {...props} effort={effort} />;
}

function ChildPeekCard({
  session,
  active,
  accounts,
  handedOff,
}: {
  session: SessionMeta;
  active: boolean;
  accounts: SubscriptionSnapshot | undefined;
  handedOff: boolean;
}) {
  const facts = useDesktopSessionRowFacts({ session, active, accounts, foldedChildren: undefined });
  const model = useSessionModelOption(session.id);
  return (
    <DesktopSessionPeekCard
      session={session}
      account={facts.account}
      model={model}
      attention={facts.attention}
      badges={desktopSessionFacts(session, facts, handedOff)}
      copyPaths
    />
  );
}

/** Attached children retain their stable Detach/More controls. Give their
 * own information zone the same Peek key without duplicating those actions. */
export function DesktopChildPeekDock(props: Parameters<typeof ChildPeekCard>[0]) {
  const suppressed = useContext(SidebarActionsSuppressed);
  return (
    <SidebarPeek
      label={`${props.session.title} details`}
      current={props.active}
      enabled={!suppressed}
      actions={[]}
      details={() => <ChildPeekCard {...props} />}
    />
  );
}
