import {
  ArticleOutlined,
  CallSplitOutlined,
  CloudOffOutlined,
  CloudUploadOutlined,
  ErrorOutline,
  HistoryOutlined,
  HourglassTopOutlined,
  LanguageOutlined,
  LinkOutlined,
  PauseCircleOutlineOutlined,
  PauseOutlined,
  PendingActionsOutlined,
  ScheduleOutlined,
  SettingsOutlined,
  SubdirectoryArrowRightOutlined,
  UpgradeOutlined,
} from "@mui/icons-material";
import { Box, type TooltipProps } from "@mui/material";
import type { ReactNode } from "react";
import { HintTooltip } from "../HintTooltip";
import { LayerTTooltip } from "../ui/tooltip/LayerTTooltip";
import { type AccountIdentity, accountProblem } from "../accountIdentity";
import { contextModel } from "../modelUsage";
import { providerName } from "../providerPresentation";
import { sessionExecution, sessionMachinePresentation } from "../sessionExecution";
import { sessionDisplayDirectory } from "../sessionProject";
import type { SessionMeta } from "../protocol";
import { STARTUP_FAILURE_LABEL } from "../SessionStatusDot";
import { ProviderIcon } from "../ProviderIcon";
import { sessionProviderUpdate } from "../providerUpdateOffer";
import { resourceWaitLabel } from "../resourceWait";
import {
  EntityTooltipWidget,
  LoadingMark,
  MicroBadgeLine,
  type MicroBadgeSpec,
  type TooltipKvRow,
  uiHoverBadge,
  useUiTokens,
} from "../ui";
import { UI_FONT_FAMILY, UI_RADIUS, UI_TYPE, UI_WEIGHT, uiSize } from "../ui/tokens/designTokens";
import { tokenVar } from "../ui/themes/variables";
import type { DesktopSessionMetaPresentation } from "./desktopSessionMeta";
import type { DesktopSessionRowFacts } from "./useDesktopSessionRowFacts";

type DesktopFactBadge = MicroBadgeSpec & { accountId?: string | undefined };

function updateFact(session: SessionMeta): MicroBadgeSpec | undefined {
  const offer = sessionProviderUpdate(session);
  const waiting = resourceWaitLabel(session);
  if (!offer && !waiting) return undefined;
  const queued = Boolean(waiting) || offer?.when_idle === true;
  return {
    id: "update",
    label: waiting
      ? waiting
      : queued
        ? `Updates to ${offer?.version ?? ""} after the current turn`
        : `Provider update available: ${session.provider_version ?? ""} → ${offer?.version ?? ""}`,
    tone: "accent",
    icon: queued ? (
      <ScheduleOutlined data-session-update-badge data-session-update-queued="true" />
    ) : (
      <UpgradeOutlined data-session-update-badge />
    ),
  };
}

function attentionFact(facts: DesktopSessionRowFacts): MicroBadgeSpec | undefined {
  if (!facts.attention) return undefined;
  return {
    id: "attention",
    label: facts.attention,
    hint: "Open this session to respond",
    tone: "warning",
    count: facts.attentionCount || undefined,
    icon: (
      <Box
        component="span"
        data-session-action-needed
        sx={{ display: "inline-flex", alignItems: "center" }}
      >
        <PendingActionsOutlined />
        <Box
          component="span"
          sx={{
            position: "absolute",
            width: "1px",
            height: "1px",
            p: 0,
            overflow: "hidden",
            clipPath: "inset(50%)",
            whiteSpace: "nowrap",
          }}
        >
          {facts.attention}
        </Box>
      </Box>
    ),
  };
}

/** Preserve every row fact's meaning in the tooltip/accessibility label;
 * only actual data (counts, not status words) is printed on the micro badge. */
export function desktopSessionFacts(
  session: SessionMeta,
  facts: DesktopSessionRowFacts,
  handedOff: boolean,
): DesktopFactBadge[] {
  const badges: DesktopFactBadge[] = [];
  const attention = attentionFact(facts);
  if (attention) badges.push(attention);
  if (session.paused)
    badges.push({ id: "paused", label: "Queue paused", tone: "warning", icon: <PauseOutlined /> });
  if (session.status === "interrupted")
    badges.push({
      id: "interrupted",
      label: "Interrupted turn",
      tone: "warning",
      icon: <PauseCircleOutlineOutlined />,
    });
  if (session.status === "crashed")
    badges.push({
      id: "crashed",
      label: session.startup_failed ? STARTUP_FAILURE_LABEL : "Crashed",
      tone: session.startup_failed ? "neutral" : "error",
      icon: <ErrorOutline />,
    });
  if (facts.uncached)
    badges.push({
      id: "offline",
      label: "Not cached on this device",
      tone: "error",
      icon: <CloudOffOutlined />,
    });
  if (facts.pending)
    badges.push({
      id: "pending",
      label: `${facts.pending} ${facts.pending === 1 ? "message waits" : "messages wait"} to send`,
      count: facts.pending,
      tone: "accent",
      icon: <CloudUploadOutlined />,
    });
  const update = updateFact(session);
  if (update) badges.push(update);
  if (facts.awaiting?.delegations)
    badges.push({
      id: "delegations",
      label: `${facts.awaiting.delegations} delegated`,
      count: facts.awaiting.delegations,
      tone: facts.awaiting.needs_owner ? "warning" : "accent",
      icon: <SubdirectoryArrowRightOutlined />,
    });
  if (facts.runningCalls)
    badges.push({
      id: "calls",
      label: `${facts.runningCalls} managed call${facts.runningCalls === 1 ? "" : "s"} running`,
      count: facts.runningCalls,
      tone: "accent",
      hint: "Open the session and press ␣G to watch",
      icon: (
        <Box
          component="span"
          data-session-calls={facts.runningCalls}
          sx={{ display: "inline-flex" }}
        >
          <LoadingMark size={10.5} decorative />
        </Box>
      ),
    });
  const total = session.background_tasks ?? 0;
  if (total > 0) {
    const passive = Math.min(total, session.passive_background_tasks ?? 0);
    const waiting = total - passive;
    const label = passive > 0 && waiting === 0
      ? passive === 1 ? "1 background daemon" : `${passive} background daemons`
      : passive > 0
        ? `${total} background tasks (${passive} ${passive === 1 ? "daemon" : "daemons"})`
        : "Background tasks";
    badges.push({
      id: "background",
      label,
      count: total,
      tone: "neutral",
      icon: <HourglassTopOutlined />,
    });
  }
  const cue = facts.cue;
  if (cue?.kind === "pending_agent")
    badges.push({
      id: "next",
      label: `Your next message starts a new agent · ${cue.label}`,
      tone: "accent",
      icon: <ProviderIcon provider={cue.provider} data-session-next-message={cue.kind} />,
    });
  else if (cue?.kind === "pending_links")
    badges.push({
      id: "next",
      label: `Your next message links ${cue.count} session${cue.count === 1 ? "" : "s"} as context`,
      tone: "accent",
      count: cue.count,
      icon: <LinkOutlined data-session-next-message={cue.kind} />,
    });
  if (handedOff)
    badges.push({
      id: "history",
      label: "Continued in a new agent; this session is read-only",
      icon: <HistoryOutlined data-session-history />,
    });
  if (session.forked_from)
    badges.push({
      id: "fork",
      label: "Forks an earlier session's conversation with the same agent",
      tone: "warning",
      icon: <CallSplitOutlined data-session-forked />,
    });

  if (facts.account.named || !facts.account.available)
    badges.push({
      id: "account",
      label: facts.account.description,
      tone: accountProblem(facts.account) ? "warning" : "neutral",
      accountId: facts.account.id ?? "unknown",
      count: facts.account.short,
    });
  if (facts.projection === "explore")
    badges.push({ id: "page", label: "Page view", tone: "accent", icon: <ArticleOutlined /> });
  if (session.system)
    badges.push({ id: "system", label: "System session", icon: <SettingsOutlined /> });
  else if ((session.origin ?? "api") !== "web")
    badges.push({ id: "external", label: "External session", icon: <LanguageOutlined /> });
  return badges;
}

export interface MetadataTooltipProps {
  session: SessionMeta;
  account: AccountIdentity;
  model?: string | undefined;
}

/** The compact metadata is deliberately lossy. Inspect the actual immutable
 * account binding, route, workspace and raw model ID together. */
export function desktopSessionMetadataRows({
  session,
  account,
  model,
}: MetadataTooltipProps): TooltipKvRow[] {
  const machine = sessionMachinePresentation(session);
  const workspace = sessionDisplayDirectory(session);
  const execution = sessionExecution(session);
  return [
    { label: "Account", value: account.label, tone: accountProblem(account) ? "warning" : undefined },
    ...(accountProblem(account)
      ? [
          { label: "Account binding", value: account.description, tone: "warning" as const },
          ...(account.id ? [{ label: "Account ID", value: account.id, mono: true }] : []),
        ]
      : []),
    {
      label: "Provider",
      value: providerName(
        session.provider,
        session.provider_version,
        session.provider_generation_digest,
      ),
    },
    {
      label: "Machine route",
      value: machine.label,
      tone: machine.unavailable ? "warning" : undefined,
    },
    { label: "Workspace", value: workspace, mono: true },
    ...(machine.remote && execution.state === "ready" && execution.cwd !== workspace
      ? [{ label: "Execution directory", value: execution.cwd, mono: true }]
      : []),
    {
      label: "Model",
      value: model?.trim() || contextModel(session) || "Not reported",
      mono: true,
    },
    ...(machine.unavailable
      ? [{ label: "Environment", value: "Unavailable", tone: "warning" as const }]
      : []),
  ];
}

export function DesktopSessionMetadataTooltip(props: MetadataTooltipProps) {
  return <EntityTooltipWidget title="Session metadata" rows={desktopSessionMetadataRows(props)} />;
}

function SessionMetadataCluster({
  accountBadge,
  meta,
  identity,
}: {
  accountBadge?: DesktopFactBadge | undefined;
  meta?: DesktopSessionMetaPresentation | null | undefined;
  identity: MetadataTooltipProps;
}) {
  const tokens = useUiTokens();
  const hasWarning = accountBadge?.tone === "warning" || meta?.unavailable === true;
  const parts: {
    key: string;
    node: ReactNode;
  }[] = [];
  if (meta?.modelLabel) {
    parts.push({
      key: "model",
      node: (
        <Box component="span" data-desktop-model-badge>
          {meta.modelLabel}
        </Box>
      ),
    });
  }
  if (meta?.machineLabel) {
    parts.push({
      key: "machine",
      node: (
        <Box
          component="span"
          data-desktop-machine-badge
          sx={meta.unavailable ? { color: tokenVar("status.warning.fg") } : undefined}
        >
          {meta.machineLabel}
        </Box>
      ),
    });
  }
  if (accountBadge) {
    parts.push({
      key: "account",
      node: (
        <Box
          component="span"
          role="note"
          aria-label={accountBadge.label}
          data-account-badge={accountBadge.accountId}
          sx={
            accountBadge.tone === "warning" ? { color: tokenVar("status.warning.fg") } : undefined
          }
        >
          {accountBadge.count}
        </Box>
      ),
    });
  }
  if (parts.length === 0) return null;
  return (
    <HintTooltip
      density="card"
      tooltipGroup="list"
      widget={() => <DesktopSessionMetadataTooltip {...identity} />}
    >
      <Box
        data-desktop-session-metadata
        data-desktop-session-subtitle={meta ? "" : undefined}
        sx={{
          ...textBadgeSx(hasWarning),
          ...uiHoverBadge(tokens, { clickable: false }),
        }}
      >
        {parts.map((part, index) => (
          <Box component="span" key={part.key}>
            {index > 0 && (
              <Box component="span" aria-hidden sx={{ opacity: 0.45, mx: "3px" }}>
                ·
              </Box>
            )}
            {part.node}
          </Box>
        ))}
      </Box>
    </HintTooltip>
  );
}

function ListFactTooltip(props: TooltipProps) {
  return <LayerTTooltip {...props} tooltipGroup="list" />;
}

/** The optional facts line is independent of the title and places badges,
 * child-fold controls, and compact machine+model metadata in one dense row.
 * Overflow stays inside the badge lane and never widens the Sessions list. */
export function DesktopSessionFactLine({
  badges,
  fold,
  meta,
  identity,
  peek,
}: {
  badges: readonly DesktopFactBadge[];
  identity: MetadataTooltipProps;
  fold?: ReactNode;
  meta?: DesktopSessionMetaPresentation | null | undefined;
  peek?: ReactNode;
}) {
  if (badges.length === 0 && !fold && !meta && !peek) return null;
  const account = badges.find((badge) => badge.id === "account");
  const activity = badges.filter((badge) => badge.id !== "account");
  return (
    <Box
      data-desktop-row-facts
      sx={{
        minWidth: 0,
        height: uiSize(18),
        minHeight: uiSize(18),
        display: "flex",
        alignItems: "center",
        gap: uiSize(3),
        pl: 0,
        "& [role='note']": {
          fontFamily: UI_FONT_FAMILY.mono,
          "& > span:last-child": {
            maxWidth: uiSize(72),
            overflow: "hidden",
            textOverflow: "ellipsis",
          },
        },
      }}
    >
      {fold}
      {(account || meta) && (
        <SessionMetadataCluster accountBadge={account} meta={meta} identity={identity} />
      )}
      {/* Badges come and go on their own; after the lasting facts they move nothing. */}
      {activity.length > 0 && (
        <Box
          sx={{
            display: "flex",
            minWidth: 0,
            flex: "0 1 auto",
            "& > span": {
              overflowX: "auto",
              overflowY: "hidden",
              scrollbarWidth: "none",
              "&::-webkit-scrollbar": { display: "none" },
            },
          }}
        >
          <MicroBadgeLine badges={activity} max={fold ? 2 : 4} tooltipSlot={ListFactTooltip} />
        </Box>
      )}
      {peek}
    </Box>
  );
}

function textBadgeSx(warning: boolean) {
  return {
    display: "block",
    flex: "0 1 auto",
    height: uiSize(16),
    px: uiSize(4),
    borderRadius: `${UI_RADIUS.tail}px`,
    bgcolor: tokenVar(warning ? "status.warning.bg" : "status.neutral.bg"),
    color: tokenVar(warning ? "status.warning.fg" : "text.secondary"),
    fontFamily: UI_FONT_FAMILY.mono,
    fontSize: UI_TYPE.xs,
    fontWeight: UI_WEIGHT.strong,
    lineHeight: uiSize(16),
    whiteSpace: "nowrap",
    minWidth: 0,
    overflow: "hidden",
    textOverflow: "ellipsis",
  } as const;
}
