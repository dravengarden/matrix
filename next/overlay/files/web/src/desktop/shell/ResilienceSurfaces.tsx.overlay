import { useResilienceModalKeys } from "./useResilienceModalKeys";
import { Box, Stack } from "@mui/material";
import { Refresh, LockOutlined, TerminalOutlined, Update, ErrorOutline } from "@mui/icons-material";
import { Action, Notice } from "../../ui/primitives";
import { uiSize, UI_RADIUS, UI_TYPE, UI_WEIGHT } from "../../ui/tokens/designTokens";
import { ModalLayer, Overlay } from "../../ui/workbench";
import { ToastSurface, type ToastAction } from "../../ui/toast";
import { desktopShortcutCaps } from "../commands/DesktopKeycap";
import { useUiTokens } from "../../ui/primitives/useUiTokens";
import { canCheckDelivery, nativeDeliveryReason, priorSendPreservation } from "../../nativeDeliveryState";
import {
  type ShellUpdate,
  type UncertainEffect,
  type HeldMessage,
  sameEffect,
  updatePresentation,
} from "./resilienceModel";

export function DesktopUpdateBanner({ update }: { update: ShellUpdate }) {
  const { title, detail, action, danger } = updatePresentation(update);
  const actions: ToastAction[] = [
    {
      id: "update-action",
      label: action,
      kind: "primary",
      icon: <Refresh />,
      shortcut: desktopShortcutCaps("Mod+R")[0],
      onClick: update.reload,
      attributes: { "data-update-action": action },
    },
  ];
  if (update.phase === "countdown" && update.pause) {
    actions.push({
      id: "toggle-countdown",
      label: update.paused ? "Resume" : "Pause",
      icon: <Update />,
      shortcut: "Esc",
      onClick: update.pause,
    });
  }
  return (
    <ToastSurface
      variant={update.phase === "rejected" ? "error" : danger ? "warning" : "info"}
      title={title}
      detail={detail}
      icon={<Update />}
      metadata={update.version}
      attributes={{ "data-desktop-update-phase": update.phase }}
      persistent
      actions={actions}
      progress={update.phase === "downloading" ? update.progress : undefined}
    />
  );
}

export interface AccountRecovery {
  kind: "exhausted" | "parked" | "uncertain";
  account: string;
  detail: string;
  mark?: React.ReactNode;
  /** Absent where the account cannot help. */
  manage?: () => void;
  refresh?: () => void;
  acknowledge?: () => void;
}
export function DesktopAccountRecoveryStrip({ recovery }: { recovery: AccountRecovery }) {
  const uncertain = recovery.kind === "uncertain";
  const exhausted = recovery.kind === "exhausted";
  const actions: ToastAction[] = [];
  if (uncertain && recovery.acknowledge) {
    actions.push({
      label: "Acknowledge",
      kind: "primary",
      icon: <ErrorOutline />,
      shortcut: "␣A",
      onClick: recovery.acknowledge,
    });
  }
  if (recovery.manage) actions.push({
    label: exhausted ? "Switch account" : "Manage",
    kind: uncertain ? "secondary" : "primary",
    icon: <LockOutlined />,
    shortcut: exhausted ? "␣TR" : "␣,",
    onClick: recovery.manage,
  });
  if (exhausted && recovery.refresh) {
    actions.push({
      label: "Refresh",
      icon: <Refresh />,
      shortcut: "␣TU",
      onClick: recovery.refresh,
    });
  }
  return (
    <ToastSurface
      variant={uncertain ? "error" : "warning"}
      title={recovery.account}
      detail={recovery.detail}
      body={recovery.mark}
      persistent
      actions={actions}
    />
  );
}
function MessageCard({ message }: { message: HeldMessage }) {
  const tokens = useUiTokens();
  return (
    <Box
      sx={{
        bgcolor: tokens.surface.subtle,
        border: `1px solid ${tokens.border.subtle}`,
        borderRadius: `${UI_RADIUS.control}px`,
        px: uiSize(10),
        py: uiSize(8),
      }}
    >
      <Box
        sx={{
          display: "-webkit-box",
          WebkitLineClamp: 2,
          WebkitBoxOrient: "vertical",
          overflow: "hidden",
          overflowWrap: "anywhere",
        }}
      >
        {message.text}
      </Box>
      {!!message.attachments && (
        <Box sx={{ fontSize: UI_TYPE.sm, color: tokens.text.secondary }}>
          {message.attachments} attachment(s)
        </Box>
      )}
    </Box>
  );
}
export function DesktopHoldUnconfirmedNotice({
  message,
  reason,
  retry,
  draft,
  discard,
}: {
  message: HeldMessage;
  reason: "timeout" | "refused" | "stalled";
  retry: () => void;
  draft: () => void;
  discard: () => void;
}) {
  const advice = nativeDeliveryReason(message);
  const checkable = canCheckDelivery(message);
  return (
    <Notice tone={reason === "timeout" ? "warning" : "error"}
      title={message.nativeReceipt === "not_delivered" ? "NOT DELIVERED" : "HOLD UNCONFIRMED"}>
      <Stack gap={uiSize(6)}>
        <MessageCard message={message} />
        {advice && <Box sx={{ fontSize: UI_TYPE.sm }}>{advice}</Box>}
        <Stack direction="row" flexWrap="wrap" gap={uiSize(4)}>
          {checkable && (
            <Action variant="primary" shortcut="␣." dataAttributes={{ "data-held-retry": "true" }} onClick={retry}>
              {message.currentTurn ? "Check receipt" : "Retry send"}
            </Action>
          )}
          {!message.nativeConsumeSource && <Action variant={checkable ? "secondary" : "primary"} onClick={draft}>Return to drafts</Action>}
          <Action variant="danger" onClick={discard}>
            Discard ›
          </Action>
        </Stack>
      </Stack>
    </Notice>
  );
}
export interface PriorSendProps {
  rows: readonly HeldMessage[];
  saving: boolean;
  error?: string;
  dismiss: () => void;
  retry: () => void;
  ignore: () => void;
}
export function DesktopPriorSendModal({
  rows,
  saving,
  error,
  dismiss,
  retry,
  ignore,
}: PriorSendProps) {
  const checkable = rows.filter(canCheckDelivery);
  const hasNative = rows.some((row) => row.currentTurn);
  const keys = useResilienceModalKeys(ignore, () => { if (checkable.length) retry(); }, !saving);
  return (
    <ModalLayer onDismiss={saving ? () => {} : dismiss} closeOnEscape={!saving}>
      <Overlay
        intent="confirm"
        size="compact"
        title={rows.length === 1 ? "Previous message unconfirmed" : "Previous messages unconfirmed"}
        subtitle={priorSendPreservation(rows)}
        onClose={saving ? undefined : dismiss}
        footer={
          <>
            {checkable.length > 0 && (
              <Action variant="secondary" shortcut="R" disabled={saving} onClick={retry}>
                {hasNative ? (checkable.every((row) => row.currentTurn) ? "Check receipt" : "Retry / check") : "Retry old"}
              </Action>
            )}
            <Action
              variant="primary"
              shortcut="⌘↵"
              pending={saving}
              disabled={saving}
              onClick={ignore}
            >
              Ignore &amp; send
            </Action>
          </>
        }
      >
        <Stack ref={keys} gap={uiSize(8)}>
          {rows.slice(0, 2).map((row) => (
            <MessageCard key={row.id} message={row} />
          ))}
          {rows.length > 2 && <span>And {rows.length - 2} more unconfirmed</span>}
          {error && (
            <Notice tone="error" compact>
              {error}
            </Notice>
          )}
        </Stack>
      </Overlay>
    </ModalLayer>
  );
}
export function DesktopUncertainEffectModal({
  captured,
  current,
  saving = false,
  error,
  dismiss,
  confirm,
}: {
  captured: UncertainEffect;
  current: UncertainEffect | null;
  saving?: boolean;
  error?: string;
  dismiss: () => void;
  confirm: (effect: UncertainEffect) => void;
}) {
  const valid = sameEffect(captured, current);
  const keys = useResilienceModalKeys(() => confirm(captured), undefined, valid && !saving);
  return (
    <ModalLayer onDismiss={saving ? () => {} : dismiss} closeOnEscape={!saving}>
      <Overlay
        intent="confirm"
        size="compact"
        title="Uncertain target effect"
        onClose={saving ? undefined : dismiss}
        footer={
          <Action
            variant="primary"
            shortcut="⌘↵"
            disabled={!valid || saving}
            pending={saving}
            onClick={() => {
              if (valid && !saving) confirm(captured);
            }}
          >
            I checked the target
          </Action>
        }
      >
        <Stack ref={keys} gap={uiSize(8)}>
          <Notice tone="neutral">
            Check the target before acknowledging. Acknowledging releases this session's queue;
            Matrix never resends the request.
          </Notice>
          <Box
            component="dl"
            sx={{
              display: "grid",
              gridTemplateColumns: "auto 1fr",
              gap: uiSize(6),
              overflowWrap: "anywhere",
            }}
          >
            {Object.entries(captured).map(([key, value]) => (
              <Box key={key} sx={{ display: "contents" }}>
                <dt>{key}</dt>
                <dd>{value}</dd>
              </Box>
            ))}
          </Box>
          {error && <Notice tone="error">{error}</Notice>}
          {!valid && (
            <Notice tone="warning">
              The uncertain effect changed. Close this and review it again.
            </Notice>
          )}
        </Stack>
      </Overlay>
    </ModalLayer>
  );
}
export interface EmptyWorkspaceProps {
  newSession: () => void;
  commands: () => void;
  settings: () => void;
  readiness?: string;
}
export function DesktopEmptyWorkspaceStage({
  newSession,
  commands,
  settings,
  readiness,
}: EmptyWorkspaceProps) {
  return (
    <Stack
      alignItems="center"
      justifyContent="center"
      sx={{ flex: 1, minHeight: 0, textAlign: "center" }}
    >
      <Stack alignItems="center" gap={uiSize(12)} sx={{ maxWidth: uiSize(420) }}>
        <TerminalOutlined sx={{ fontSize: uiSize(40) }} />
        <Box sx={{ fontSize: UI_TYPE.lg, fontWeight: UI_WEIGHT.heading }}>
          Start your first session
        </Box>
        <span>Choose a workspace and start working with an agent.</span>
        <Action variant="primary" density="comfortable" shortcut="␣NS" onClick={newSession}>
          New session
        </Action>
        <Action shortcut="␣K" onClick={commands}>
          Command palette
        </Action>
        <Action variant="subtle" shortcut="␣," onClick={settings}>
          Settings ›
        </Action>
        {readiness && <span>{readiness}</span>}
      </Stack>
    </Stack>
  );
}
export function DesktopReadOnlySystemSession() {
  return (
    <Notice
      tone="neutral"
      compact
      icon={<LockOutlined />}
      title="View-only system session — managed by Matrix"
    >
      Prompts are disabled for controller-managed maintenance and automation transcripts.
    </Notice>
  );
}
