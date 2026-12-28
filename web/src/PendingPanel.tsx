import { JoinedDrafts } from "./JoinedDrafts";
import { JoinedQueue } from "./JoinedQueue";
import { joinedSession } from "./joinedSession";
import { Box } from "@mui/material";
import { mobileComposerPanelFrameSx } from "./mobileComposerPrimitives";
import { PendingPanelDialogs, PendingPanelHeader } from "./pending/PendingPanelHeader";
import { PendingPanelListContent } from "./pending/PendingPanelListContent";
import {
  type PendingPanelProps,
  usePendingPanelController,
} from "./pending/usePendingPanelController";

export { AttachmentPreviews } from "./pending/AttachmentPreviews";
export { OptimisticDraftRow, uploadPulse } from "./pending/OptimisticDraftRow";
export {
  ComposeBar,
  DesktopContextShortcut,
  DesktopListJumpKeycap,
  DesktopRegionShortcut,
  TOOLBAR_ICON_BTN,
} from "./pending/PendingComposeBar";
export { PendingPanelRow, PendingRow, type PendingRowProps } from "./pending/PendingRow";
export {
  desktopPendingRowSx,
  type PendingEditController,
  pendingContentCleared,
  ROW_ACTIONS_INLINE,
} from "./pending/pendingRowHelpers";

// Collapsible header for queued messages and recovered drafts.
// Clear/Trash all live in the header kebab so the collapsed bar stays one line.
// Drafts sit BELOW the queue and above the composer (see the Composer render).
export function PendingPanel(props: PendingPanelProps): React.JSX.Element | null {
  if (joinedSession(props.sessionId)) {
    return props.kind === "queued"
      ? <JoinedQueue session={props.sessionId} items={props.items} />
      : <JoinedDrafts session={props.sessionId} items={props.items} />;
  }
  return <EditablePendingPanel {...props} />;
}

function EditablePendingPanel(props: PendingPanelProps): React.JSX.Element {
  const { desktop, kind, sessionId, items } = props;
  const c = usePendingPanelController(props);
  const { mobileFloatingEdit } = c;

  return (
    <Box
      data-mobile-pending-panel={!desktop ? kind : undefined}
      data-mobile-floating-edit={mobileFloatingEdit ? "true" : undefined}
      {...(desktop
        ? {
            "data-desktop-region": `prompt.${kind}`,
            "data-desktop-reorderable": "true",
            "data-desktop-focus-default": true,
            tabIndex: -1,
          }
        : {})}
      sx={{
        mb: 0,
        ...(desktop
          ? {
              border: 0,
              borderBottom: 1,
              borderColor: "divider",
              borderRadius: 0,
              overflow: "hidden",
              bgcolor: "transparent",
            }
          : {
              ...mobileComposerPanelFrameSx,
              bgcolor: kind === "draft" ? "action.selected" : "action.hover",
            }),
        ...(mobileFloatingEdit && {
          border: 0,
          bgcolor: "transparent",
          boxShadow: "none",
          "& [data-mobile-pending-row]:not([data-mobile-pending-row-editing='true'])": {
            display: "none",
          },
        }),
        ...(desktop && { flexShrink: 0 }),
        containerType: "inline-size",
        containerName: "pendingPanel",
      }}
    >
      <PendingPanelHeader
        desktop={desktop}
        kind={kind}
        noun={c.noun}
        count={c.count}
        items={items}
        nativeItemCount={c.nativeItems.length}
        mobileFloatingEdit={mobileFloatingEdit}
        visuallyCollapsed={c.visuallyCollapsed}
        editingId={c.editingId}
        reordering={c.reordering}
        queueHeld={c.queueHeld}
        desktopActiveEditId={props.desktopActiveEditId}
        desktopEditingHeld={props.desktopEditingHeld}
        toggleTap={c.toggleTap}
        panelMenuEl={c.panelMenuEl}
        setPanelMenuEl={c.setPanelMenuEl}
        onToggleReordering={c.toggleReordering}
        onOpenQueueSettings={(): void => c.setQueueSettingsOpen(true)}
        bulkConfirm={c.bulkConfirm}
        setBulkConfirm={c.setBulkConfirm}
        onRunBulkConfirm={c.runBulkConfirm}
      />
      <PendingPanelListContent
        desktop={desktop}
        keyboardOpen={props.keyboardOpen}
        kind={kind}
        sessionId={sessionId}
        status={props.status}
        nextAgentContext={props.nextAgentContext}
        count={c.count}
        nativeItems={c.nativeItems}
        byId={c.byId}
        sortable={c.sortable}
        scrollRef={c.scrollRef}
        visuallyCollapsed={c.visuallyCollapsed}
        mobileFloatingEdit={mobileFloatingEdit}
        editingId={c.editingId}
        reordering={c.reordering}
        arrivalFlash={c.arrivalFlash}
        desktopActiveEditId={props.desktopActiveEditId}
        desktopPreferredFocusId={props.desktopPreferredFocusId}
        onRevealArrivalRow={c.revealArrivalRow}
        rowCommands={c.rowCommands}
        hasResumeKeyboardSurface={Boolean(props.onResumeKeyboardSurface)}
        resumeRowKeyboardSurface={c.resumeRowKeyboardSurface}
        editRow={c.editRow}
        finishRowEdit={c.finishRowEdit}
        registerEditController={c.registerEditController}
      />
      <PendingPanelDialogs
        sessionId={sessionId}
        kind={kind}
        queueSettingsOpen={c.queueSettingsOpen}
        onCloseQueueSettings={(): void => c.setQueueSettingsOpen(false)}
        confirmCollapseEdit={c.confirmCollapseEdit}
        onCloseConfirmCollapseEdit={(): void => c.setConfirmCollapseEdit(false)}
        onSettleEditAndCollapse={c.settleEditAndCollapse}
      />
    </Box>
  );
}
