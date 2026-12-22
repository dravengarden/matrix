import { useOptionalDesktopWorkspaceActions } from "./DesktopWorkspaceController";
import type { PendingPermission } from "../derive";
import type { PaneSlotId } from "./stage/tilingStore";
import { useDesktopAttention } from "./attention/attentionContext";
import { DesktopAttentionRequestCard } from "./attention/DesktopAttentionRequestCard";
import type { DesktopAttentionController } from "./attention/useDesktopAttentionController";
import {
  useLegacyApprovalDock,
  useStageApprovalDock,
  useStandalonePermissionDock,
} from "./attention/useDesktopApprovalDockController";

export { DesktopApprovalDockView, type DesktopApprovalDockChoice } from "./DesktopApprovalDockView";

/** Outside the reader's scroll area; ApprovalOverReader places it. With the stage
 * host, the shared projection decides which pane owns a request. The legacy
 * single-session shell remains compatible until T3.1 mounts that host. */
export function DesktopApprovalDock({
  sessionId,
  paneId = null,
}: {
  sessionId: string;
  paneId?: PaneSlotId | null;
}): React.JSX.Element | null {
  const attention = useDesktopAttention();
  return attention ? (
    <StageDock attention={attention} sessionId={sessionId} paneId={paneId} />
  ) : (
    <LegacyDock sessionId={sessionId} />
  );
}

function StageDock({
  attention,
  sessionId,
  paneId,
}: {
  attention: DesktopAttentionController;
  sessionId: string;
  paneId: PaneSlotId | null;
}) {
  const workspace = useOptionalDesktopWorkspaceActions();
  const dock = useStageApprovalDock(attention, sessionId, paneId);
  if (!dock.request) return null;
  return (
    <DesktopAttentionRequestCard
      key={dock.request.key}
      request={dock.request}
      answers={attention.answers}
      waiting={dock.waiting}
      position={dock.position}
      commandsActive={dock.commandsActive}
      onLeave={
        workspace
          ? () => workspace.focusRegion("conversation.transcript", paneId ?? undefined)
          : undefined
      }
    />
  );
}

function LegacyDock({ sessionId }: { sessionId: string }) {
  const workspace = useOptionalDesktopWorkspaceActions();
  const dock = useLegacyApprovalDock(sessionId);
  if (!dock.request) return null;
  return (
    <DesktopAttentionRequestCard
      key={dock.request.key}
      request={dock.request}
      answers={dock.answers}
      waiting={dock.waiting}
      commandsActive
      onLeave={workspace ? () => workspace.focusRegion("conversation.transcript") : undefined}
    />
  );
}

/** Compatibility entry for existing isolated browser fixtures. */
export function DesktopPermissionDock({
  sessionId,
  item,
  waiting,
}: {
  sessionId: string;
  item: PendingPermission;
  waiting: number;
}) {
  const workspace = useOptionalDesktopWorkspaceActions();
  const { request, answers } = useStandalonePermissionDock(sessionId, item);
  return (
    <DesktopAttentionRequestCard
      key={request.key}
      request={request}
      answers={answers}
      waiting={waiting}
      commandsActive
      onLeave={workspace ? () => workspace.focusRegion("conversation.transcript") : undefined}
    />
  );
}
