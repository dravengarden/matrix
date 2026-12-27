import { unavailableLabel } from "./joinedSession";
import { heldMark, heldReason } from "./service/serviceFunctions";
import { RenameLabel, renameSlot, renameSlotSx, sidebarRenameSlot } from "./rename/renameSlots";
import { createContext, type ReactNode, useContext } from "react";
import {
  CloudOffOutlined,
  DragIndicator,
  FolderOpenOutlined,
  FolderOutlined,
  FolderSpecialOutlined,
  LabelOutlined,
  PendingActionsOutlined,
} from "@mui/icons-material";
import { Box, Chip, IconButton, Stack, Typography } from "@mui/material";
import { HintTooltip } from "./HintTooltip";
import { EntityTooltipWidget, type TooltipKvRow } from "./ui/tooltip";
import { contextModel } from "./modelUsage";
import { sessionMachinePresentation } from "./sessionExecution";
import { sessionFolderLocation } from "./sessionFolders";
import { resolveFolderDefaults } from "./folderDefaults";
import { SessionAttentionMenu } from "./SessionAttention";
import type { SessionFoldersValue } from "./sessionFolders";
import type { FolderRow } from "./sessionTree";
import { sessionDisplayDirectory, sessionListProjectLabel } from "./sessionProject";
import { desktopSize } from "./surface/desktopSize";
import { UI_FONT_FAMILY, UI_ICON, UI_TYPE, UI_WEIGHT, uiSize } from "./ui/tokens/designTokens";
import { tokenVar } from "./ui/themes/variables";
import {
  DesktopRowLeading,
  DesktopRowProviderIcon,
  DesktopSidebarRowText,
  DesktopSessionRowActions,
} from "./sessions/DesktopSidebarRowChrome";
import { compactDesktopSessionMeta } from "./sessions/desktopSessionMeta";
import { DesktopSessionPeekCard } from "./sessions/SidebarSessionPeekCard";
import { SidebarPeekPath } from "./sessions/SidebarPeekPath";
import {
  desktopSessionFacts,
  desktopSessionMetadataRows,
  DesktopSessionFactLine,
  type MetadataTooltipProps,
} from "./sessions/DesktopSessionRowFacts";
import type { SessionChildSummary } from "./sessions/SessionListChildRows";
import type { SessionRowCommand } from "./sessions/useSessionListCommands";
import type { MicroBadgeSpec } from "./ui/primitives/MicroBadge";
import {
  type DesktopSessionRowFacts,
  useDesktopSessionRowFacts,
} from "./sessions/useDesktopSessionRowFacts";
import type { SubscriptionSnapshot } from "./subscriptionAccounts";
import { readLiveSessionById, useSessionModelOption, useSessionStatus } from "./useSessionMetaStore";
import type { useSortable } from "./useSortable";
import { useLiveAwaiting } from "./usePeerWatches";
import type { ProviderUpdate, SessionAwaiting, SessionMeta } from "./protocol";
import type { ResourceWaitAction, ResourceWaitKind } from "./resourceWait";
import { STARTUP_FAILURE_LABEL, StatusDot, statusLabel } from "./SessionStatusDot";
import { ProviderIcon } from "./ProviderIcon";
import { SessionCallsBadge, SessionCallsBadgeView } from "./SessionCallsBadge";
import { SessionCacheGlyph, SessionCacheGlyphView } from "./SessionOfflineBadges";

function DelegatedCount({
  awaiting,
}: {
  awaiting?: SessionAwaiting | undefined;
}): React.JSX.Element | null {
  if (!awaiting?.delegations) return null;
  return (
    <Typography
      variant="caption"
      color={awaiting.needs_owner ? "warning.main" : "text.secondary"}
      noWrap
      sx={{ flexShrink: 0 }}
    >
      {awaiting.delegations} delegated
    </Typography>
  );
}

export function SessionRowTitleView({
  session: s,
  providerIcon,
  runningCalls = 0,
  uncached = false,
}: {
  session: SessionMeta;
  providerIcon?: ReactNode;
  runningCalls?: number;
  uncached?: boolean;
}): React.JSX.Element {
  return (
    <Stack direction="row" spacing={0.75} alignItems="center" sx={{ minWidth: 0 }}>
      <StatusDot
        status={s.status}
        startupFailed={s.startup_failed}
        awaiting={s.awaiting}
        backgroundTasks={s.background_tasks}
        passiveBackgroundTasks={s.passive_background_tasks}
        providerUpdate={s.provider_update}
        resourceWait={s.resource_wait}
        resourceWaitKind={s.resource_wait_kind}
        resourceWaitAction={s.resource_wait_action}
      />
      {providerIcon ?? (
        <ProviderIcon
          provider={s.provider}
          providerVersion={s.provider_version}
          providerDigest={s.provider_generation_digest}
          sx={{ fontSize: "1.125rem", flexShrink: 0 }}
        />
      )}
      <Typography variant="body2" noWrap sx={{ minWidth: 0 }}>
        {s.title}
      </Typography>
      <DelegatedCount awaiting={s.awaiting} />
      <SessionCallsBadgeView running={runningCalls} />
      <SessionCacheGlyphView visible={uncached} />
    </Stack>
  );
}

export function SessionRowTitle({
  session: s,
  active,
}: {
  session: SessionMeta;
  active: boolean;
}): React.JSX.Element {
  const awaiting = useLiveAwaiting(s.awaiting);
  return (
    <Stack direction="row" spacing={0.75} alignItems="center" sx={{ minWidth: 0 }}>
      <StatusDot
        status={s.status}
        startupFailed={s.startup_failed}
        awaiting={awaiting}
        backgroundTasks={s.background_tasks}
        passiveBackgroundTasks={s.passive_background_tasks}
        providerUpdate={s.provider_update}
        resourceWait={s.resource_wait}
        resourceWaitKind={s.resource_wait_kind}
        resourceWaitAction={s.resource_wait_action}
      />
      <ProviderIcon
        provider={s.provider}
        providerVersion={s.provider_version}
        providerDigest={s.provider_generation_digest}
        sx={{ fontSize: "1.125rem", flexShrink: 0 }}
      />
      <Typography variant="body2" noWrap {...renameSlot(s.id, "sidebar")} sx={{ ...renameSlotSx, minWidth: 0 }}>
        <RenameLabel>{s.title}</RenameLabel>
      </Typography>
      <DelegatedCount awaiting={awaiting} />
      <SessionCallsBadge sessionId={s.id} />
      <SessionCacheGlyph sessionId={s.id} active={active} />
    </Stack>
  );
}

export function SessionRailStatus({ session }: { session: SessionMeta }): React.JSX.Element {
  const awaiting = useLiveAwaiting(session.awaiting);
  return (
    <StatusDot
      status={session.status}
      startupFailed={session.startup_failed}
      awaiting={awaiting}
      backgroundTasks={session.background_tasks}
      passiveBackgroundTasks={session.passive_background_tasks}
      providerUpdate={session.provider_update}
      resourceWait={session.resource_wait}
      resourceWaitKind={session.resource_wait_kind}
      resourceWaitAction={session.resource_wait_action}
    />
  );
}

/** Full identity for Desktop session titles and tab hints. Use the already
 * selected model/metadata, never hydrate a transcript or infer a model ID. */
export function SessionIdentityTooltip({
  session,
  model,
  account,
  attention,
  childCount,
  shortcut,
  footer,
  metadata,
  badges,
  childSummary,
}: {
  session: SessionMeta;
  model?: string | undefined;
  account?: string | undefined;
  attention?: string | null | undefined;
  childCount?: number | undefined;
  shortcut?: string | undefined;
  footer?: ReactNode;
  metadata?: MetadataTooltipProps | undefined;
  badges?: readonly MicroBadgeSpec[] | undefined;
  childSummary?: SessionChildSummary | undefined;
}) {
  const machine = sessionMachinePresentation(session);
  const status = session.startup_failed
    ? STARTUP_FAILURE_LABEL
    : (session.history_unavailable ?? statusLabel(session.status));
  const tone = session.startup_failed
    ? "neutral"
    : session.history_unavailable
    ? "error"
    : attention
    ? "warning"
    : session.status === "busy"
      ? "accent"
      : session.status === "running"
        ? "success"
        : session.status === "interrupted"
          ? "warning"
          : session.status === "crashed"
            ? "error"
            : session.status === "starting"
              ? "accent"
              : "neutral";
  return (
    <EntityTooltipWidget
      title={session.title}
      tone={tone}
      leading={<DesktopRowProviderIcon session={session} />}
      subtitle={attention ?? status}
      rows={[
        { label: "Status", value: status, tone },
        { label: "Project", value: sessionListProjectLabel(session) },
        ...(metadata
          ? desktopSessionMetadataRows(metadata)
          : ([
              { label: "Workspace", value: sessionDisplayDirectory(session), mono: true },
              {
                label: "Machine route",
                value: machine.label,
                tone: machine.unavailable ? "warning" : undefined,
              },
              ...(machine.unavailable
                ? [{ label: "Environment", value: "Unavailable", tone: "warning" as const }]
                : []),
              {
                label: "Model",
                value: model?.trim() || contextModel(session) || "Not reported",
                mono: true,
              },
              ...(account == null ? [] : [{ label: "Account", value: account }]),
            ] satisfies TooltipKvRow[])),
        ...(badges ?? [])
          .filter((badge) => badge.id !== "account")
          .map((badge) => ({
            label: "Fact",
            value: [
              badge.label,
              badge.count != null && !badge.label.includes(String(badge.count))
                ? String(badge.count)
                : null,
              badge.hint,
            ]
              .filter(Boolean)
              .join(" · "),
            tone: badge.tone,
          })),
        ...(childCount == null
          ? []
          : [{ label: "Linked sessions", value: childCount, mono: true }]),
        ...(childSummary
          ? [
              { label: "Linked workers", value: childSummary.tasks, mono: true },
              { label: "Linked forks", value: childSummary.forks, mono: true },
              {
                label: "Linked running",
                value: childSummary.active,
                tone: "accent" as const,
                mono: true,
              },
              {
                label: "Linked attention",
                value: childSummary.attention,
                tone: "warning" as const,
                mono: true,
              },
            ]
          : []),
      ]}
      shortcut={shortcut}
      footer={footer}
    />
  );
}

function DesktopRowStatusGlyph({
  sessionId,
  fallbackStatus,
  startupFailed,
  awaiting,
  backgroundTasks,
  passiveBackgroundTasks,
  providerUpdate,
  resourceWait,
  resourceWaitKind,
  resourceWaitAction,
}: {
  sessionId: string;
  fallbackStatus: SessionMeta["status"];
  startupFailed?: boolean | undefined;
  awaiting?: SessionAwaiting | undefined;
  backgroundTasks?: number | undefined;
  passiveBackgroundTasks?: number | undefined;
  providerUpdate?: ProviderUpdate | undefined;
  resourceWait?: string | undefined;
  resourceWaitKind?: ResourceWaitKind | undefined;
  resourceWaitAction?: ResourceWaitAction | undefined;
}): React.JSX.Element {
  const status = useSessionStatus(sessionId, fallbackStatus);
  return (
    <StatusDot
      desktop
      status={status}
      startupFailed={startupFailed}
      awaiting={awaiting}
      backgroundTasks={backgroundTasks}
      passiveBackgroundTasks={passiveBackgroundTasks}
      providerUpdate={providerUpdate}
      resourceWait={resourceWait}
      resourceWaitKind={resourceWaitKind}
      resourceWaitAction={resourceWaitAction}
    />
  );
}

/** A Session's one state glyph in Desktop lists: not cached, needs the user,
 * or its live status. The sidebar and the switcher draw the same one. */
export function DesktopSessionStateGlyph({
  session: s,
  facts,
}: {
  session: SessionMeta;
  facts: DesktopSessionRowFacts;
}): React.JSX.Element {
  return facts.uncached ? (
    <CloudOffOutlined
      aria-label="Not cached on this device"
      sx={{
        fontSize: UI_ICON.sm,
        width: UI_ICON.sm,
        height: UI_ICON.sm,
        color: tokenVar("status.error.fg"),
      }}
    />
  ) : facts.attention ? (
    <PendingActionsOutlined
      aria-label={facts.attention}
      sx={{
        fontSize: UI_ICON.sm,
        width: UI_ICON.sm,
        height: UI_ICON.sm,
        color: tokenVar("status.warning.fg"),
      }}
    />
  ) : (
    <DesktopRowStatusGlyph
      sessionId={s.id}
      fallbackStatus={s.status}
      startupFailed={s.startup_failed}
      awaiting={facts.awaiting}
      backgroundTasks={s.background_tasks}
      passiveBackgroundTasks={s.passive_background_tasks}
      providerUpdate={s.provider_update}
      resourceWait={s.resource_wait}
      resourceWaitKind={s.resource_wait_kind}
      resourceWaitAction={s.resource_wait_action}
    />
  );
}

/** Desktop consumes the row's already-known model option, not a per-row
 * network request. Line 1 stays dedicated to the session title + hover
 * identity; actions never consume title space. Compact metadata and the
 * reserved gh slot sit on Line 2, with full details/actions in joined Peek. */
export function DesktopSessionRowTitle({
  session: s,
  active,
  grip,
  accounts,
  handedOff,
  foldedChildren,
  childSummary,
  foldControl,
  actions,
  runCommand,
}: {
  session: SessionMeta;
  active: boolean;
  grip: ReactNode;
  accounts: SubscriptionSnapshot | undefined;
  handedOff: boolean;
  foldedChildren: readonly SessionMeta[] | undefined;
  childSummary?: SessionChildSummary | undefined;
  foldControl: ReactNode;
  actions?: ReactNode;
  runCommand?: ((command: SessionRowCommand, el: HTMLElement) => void) | undefined;
}): React.JSX.Element {
  const facts = useDesktopSessionRowFacts({ session: s, active, accounts, foldedChildren });
  const configuredModel = useSessionModelOption(s.id);
  const away = unavailableLabel(s.history_unavailable);
  const meta = compactDesktopSessionMeta(s, configuredModel);
  const title = s.title.startsWith(`${s.provider} · `)
    ? s.title.slice(s.provider.length + 3)
    : s.title;
  const glyph = <DesktopSessionStateGlyph session={s} facts={facts} />;
  const badges = desktopSessionFacts(s, facts, handedOff);
  const identity = { session: s, model: configuredModel, account: facts.account };
  const info = (copyPaths = false) => {
    const live = readLiveSessionById(s.id) ?? s;
    return (
      <DesktopSessionPeekCard
        session={live}
        model={configuredModel}
        account={facts.account}
        badges={badges}
        attention={facts.attention}
        childSummary={childSummary}
        copyPaths={copyPaths}
      />
    );
  };
  return (
    <Stack sx={{ flex: 1, minWidth: 0, justifyContent: "center", gap: uiSize(2) }}>
      <Box
        data-desktop-row-line="title"
        sx={{ display: "flex", alignItems: "center", minWidth: 0, gap: uiSize(4) }}
      >
        <DesktopRowLeading glyph={glyph} grip={grip} />
        <DesktopRowProviderIcon session={s} />
        <DesktopSidebarRowText
          title={title}
          renameKey={s.id}
          titleHint={s.title}
          titleDetail={sessionListProjectLabel(s)}
          titleWidget={() => info()}
          active={active}
          actions={actions}
        />
      </Box>
      {away ? <Typography variant="caption">{away}</Typography> : <DesktopSessionFactLine
        badges={badges}
        fold={foldControl}
        meta={meta}
        identity={identity}
        peek={runCommand && (
          <DesktopSessionRowActions
            session={s}
            current={active}
            handedOff={handedOff}
            runCommand={runCommand}
            tooltipContent={() => info(true)}
          />
        )}
      />}
    </Stack>
  );
}

export function FolderIdentityTooltip({
  row,
  folders,
  copyPaths = false,
}: {
  row: FolderRow;
  folders?: SessionFoldersValue | undefined;
  copyPaths?: boolean;
}) {
  const f = row.folder;
  const defaults = folders ? resolveFolderDefaults(folders, f.id).values : f.defaults;
  const project = f.project ?? defaults?.project;
  const rows: TooltipKvRow[] = [
    { label: "Project", value: project || "Unbound" },
    ...(folders ? [{ label: "Location", value: sessionFolderLocation(folders, f.id) }] : []),
    ...(defaults?.review_directory
      ? [{
          label: "Review directory",
          value: <SidebarPeekPath label="Review directory" value={defaults.review_directory} copy={copyPaths} />,
          mono: true,
        }]
      : []),
    ...(defaults?.machine ? [{ label: "Machine", value: defaults.machine }] : []),
    { label: "Sessions", value: row.sessionCount, mono: true },
    { label: "Active", value: row.activity.working, mono: true, tone: "accent" },
    { label: "Attention", value: row.activity.attention, mono: true, tone: "warning" },
    { label: "Ready", value: row.activity.live, mono: true, tone: "success" },
  ];
  return (
    <EntityTooltipWidget
      title={f.name}
      leading={
        project || defaults?.review_directory ? <FolderSpecialOutlined /> : <FolderOutlined />
      }
      subtitle="Folder"
      rows={rows}
    />
  );
}

/** A visible title/count alone is not information gain. Resolve defaults
 * only on inspection; measure truncation on hover, not during row layout. */
export function folderIdentityHasInformation(
  row: FolderRow,
  folders?: SessionFoldersValue,
): boolean {
  const f = row.folder;
  const defaults = folders ? resolveFolderDefaults(folders, f.id).values : f.defaults;
  return Boolean(
    f.project ||
      defaults?.project ||
      defaults?.review_directory ||
      defaults?.machine ||
      (folders && f.parent) ||
      row.activity.working ||
      row.activity.attention ||
      row.activity.live,
  );
}

/** The count is part of the folder identity, not a right-aligned badge. */
export function DesktopFolderIdentity({
  row,
  folders,
  getFolders,
}: {
  row: FolderRow;
  folders?: SessionFoldersValue | undefined;
  getFolders?: (() => SessionFoldersValue) | undefined;
}): React.JSX.Element {
  const f = row.folder;
  const bound = f.project || f.defaults?.project || f.defaults?.review_directory;
  const Icon = bound ? FolderSpecialOutlined : FolderOutlined;
  return (
    <Box
      data-rename-lane=""
      sx={{
        display: "flex",
        alignItems: "center",
        minWidth: 0,
        gap: uiSize(4),
        overflow: "hidden",
      }}
    >
      <Icon
        data-desktop-folder-icon={bound ? "bound" : "folder"}
        sx={{
          flexShrink: 0,
          fontSize: UI_ICON.sm,
          width: UI_ICON.sm,
          height: UI_ICON.sm,
          color: tokenVar("accent.solid"),
        }}
      />
      <HintTooltip
        title={f.name}
        density="card"
        tooltipGroup="list"
        hasInformationGain={(anchor) =>
          folderIdentityHasInformation(row, getFolders?.() ?? folders) ||
          anchor.scrollWidth > anchor.clientWidth
        }
        widget={() => <FolderIdentityTooltip row={row} folders={getFolders?.() ?? folders} />}
      >
        <Typography
          data-desktop-folder-title=""
          {...sidebarRenameSlot(`folder:${f.id}`)}
          noWrap
          sx={{
            ...renameSlotSx,
            flex: "0 1 auto",
            minWidth: 0,
            fontSize: UI_TYPE.sm,
            fontWeight: UI_WEIGHT.heading,
            color: tokenVar("text.primary"),
          }}
        >
          <RenameLabel>{f.name}</RenameLabel>
        </Typography>
      </HintTooltip>
      <Typography
        data-desktop-folder-count
        data-rename-yield=""
        sx={{
          flexShrink: 0,
          fontFamily: UI_FONT_FAMILY.mono,
          fontSize: UI_TYPE.xs,
          color: tokenVar("text.muted"),
        }}
      >
        {row.sessionCount}
      </Typography>
    </Box>
  );
}

/** Keep the attention inbox live independently of the memoized folder chrome. */
export const FolderAttentionContext = createContext<{
  sessions: readonly SessionMeta[];
  folders: SessionFoldersValue;
  onPick: (id: string) => void;
} | null>(null);

function FolderAttentionMenu(props: React.ComponentProps<typeof SessionAttentionMenu>) {
  const live = useContext(FolderAttentionContext);
  return <SessionAttentionMenu {...props} {...live} />;
}

/** Folder identity shares the desktop row's compact visual vocabulary, but
 * the touch drawer retains the project chip and original spacing. */
export function SessionFolderTitle({
  row,
  desktop,
  movePicking = false,
  sessions,
  folders,
  onPick,
  getFolders,
}: {
  row: FolderRow;
  desktop: boolean;
  movePicking?: boolean;
  sessions: readonly SessionMeta[];
  folders: SessionFoldersValue;
  onPick: (id: string) => void;
  getFolders?: (() => SessionFoldersValue) | undefined;
}) {
  const f = row.folder;
  if (desktop)
    return (
      <Box sx={{ display: "flex", flex: 1, minWidth: 0, alignItems: "center", gap: uiSize(4) }}>
        <DesktopFolderIdentity row={row} folders={folders} getFolders={getFolders} />
        {/* At large text scales the global inbox remains reachable; keep
            the folder identity and actions from colliding in a narrow pane. */}
        <Box
          data-rename-yield=""
          inert={movePicking || undefined}
          sx={{
            display: "flex",
            flexShrink: 0,
            "&:empty": { display: "none" },
            "@container sidebar-folder (max-width: calc(10em + 6px))": { display: "none" },
          }}
        >
          <FolderAttentionMenu
            sessions={sessions}
            folder={f.id}
            folders={folders}
            onPick={onPick}
            compact
          />
        </Box>
      </Box>
    );
  const Icon = row.expanded ? FolderOpenOutlined : FolderOutlined;
  const name = (
    <Typography
      variant="body2"
      noWrap
      {...renameSlot(`folder:${f.id}`, "sidebar")}
      sx={{
        ...renameSlotSx,
        minWidth: 0,
        fontWeight: 600,
      }}
    >
      <RenameLabel>{f.name}</RenameLabel>
    </Typography>
  );
  return (
    <Stack direction="row" spacing={0.75} alignItems="center" sx={{ minWidth: 0 }}>
      <Icon
        fontSize="medium"
        sx={{
          flexShrink: 0,
          color: "text.secondary",
        }}
      />
      {name}
      {f.project && (
        <Chip
          size="small"
          icon={<LabelOutlined sx={{ fontSize: `${uiSize(12.5)} !important` }} />}
          label={f.project}
          variant="outlined"
          sx={{
            height: uiSize(19),
            maxWidth: "8rem",
            fontSize: UI_TYPE.xs,
            "& .MuiChip-label": {
              px: uiSize(6),
              overflow: "hidden",
              textOverflow: "ellipsis",
            },
          }}
        />
      )}
      <Typography
        variant="caption"
        color="text.secondary"
        sx={{
          flexShrink: 0,
          fontVariantNumeric: "tabular-nums",
        }}
      >
        {row.sessionCount}
      </Typography>
      <FolderAttentionMenu sessions={sessions} folder={f.id} folders={folders} onPick={onPick} />
    </Stack>
  );
}

export function SessionRowGrip({
  desktop,
  deleting,
  sessionId,
  sortable,
}: {
  desktop: boolean;
  deleting: boolean;
  sessionId: string;
  sortable: ReturnType<typeof useSortable>;
}): React.JSX.Element {
  const held = heldReason("session.move", sessionId);
  const button = (
    <IconButton
      disableRipple={desktop}
      className="matrix-session-grip"
      {...heldMark(held)}
      {...(deleting || held ? {} : sortable.handleProps(sessionId))}
      disabled={deleting}
      aria-label="Drag to reorder"
      sx={{
        width: desktop ? uiSize(20) : desktopSize(44),
        height: desktop ? uiSize(24) : desktopSize(44),
        color: "text.disabled",
      }}
    >
      <DragIndicator sx={{ fontSize: desktop ? UI_ICON.sm : "1.25rem" }} />
    </IconButton>
  );
  if (desktop)
    return (
      <HintTooltip
        title="Drag to reorder"
        suppressed={Boolean(held)}
        shortcut="O"
        detail="Order mode · J/K move · Esc done"
        placement="right"
        tooltipGroup="list"
      >
        {button}
      </HintTooltip>
    );
  return (
    <Box
      className="matrix-session-grip-slot"
      sx={{
        position: "relative",
        width: desktopSize(44),
        height: desktopSize(44),
        flexShrink: 0,
        display: "grid",
        placeItems: "center",
      }}
    >
      {button}
    </Box>
  );
}
