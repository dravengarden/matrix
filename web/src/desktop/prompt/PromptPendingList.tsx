import { JoinedDrafts } from "../../JoinedDrafts";
import { JoinedQueue } from "../../JoinedQueue";
import { joinedSession } from "../../joinedSession";
import { Box } from "@mui/material";
import { useRef } from "react";
import {
  ArrowDownward,
  ArrowUpward,
  AttachFileOutlined,
  DeleteOutline,
  EditOutlined,
  Send,
  Undo,
  Replay,
  LockOutlined,
  LockOpenOutlined,
  DragIndicator,
} from "@mui/icons-material";
import type { QueuedMessage } from "../../store/types";
import { canCheckDelivery } from "../../nativeDeliveryState";
import { DeliveryPicker } from "../../DeliveryPicker";
import { stripImageTokens } from "../../attachments";
import { QueuedAttachmentChips } from "../../QueuedAttachmentChips";
import { fireLabel } from "../../scheduleTime";
import { isHeldWidgetDraftId, isOwnerAuthoredRow } from "../../wrapUpDelivery";
import {
  KeyScope,
  Notice,
  StatusGlyph,
  Text,
  UI_RADIUS,
  uiFocusItemSx,
  uiSize,
  useUiTokens,
} from "../../ui";
import { DesktopHoldUnconfirmedNotice } from "../shell/ResilienceSurfaces";
import { firstLinePreview } from "../promptBuffer";
import { desktopShortcutCaps } from "../commands/DesktopKeycap";
import { useDesktopWorkspace } from "../DesktopWorkspaceController";
import { desktopScrollbarSx } from "../desktopScrollbar";
import { PromptConfirmModal } from "./PromptConfirmModal";
import { REPEAT_REMOVE } from "./usePromptConfirmKeys";
import {
  editablePendingRow,
  queueRowBadges,
  reorderedPending,
  type QueueRowBadge,
  type PendingListProps,
  usePendingListController,
} from "./usePendingListController";
import { PromptChip } from "./PromptChip";
import { PendingListHeader, QueueDrainStrip } from "./PromptPendingHeader";

export function compactPendingBody(text: string): string {
  return stripImageTokens(text)
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0)
    .join("\n");
}

const ROW_EXPANDED_SELECTOR =
  '[data-desktop-item]:focus-within &, [data-desktop-item]:hover &, [data-desktop-item][data-desktop-delivering="true"] &';

type Controller = ReturnType<typeof usePendingListController>;
function RowAction({
  id,
  title,
  keys,
  icon,
  onClick,
  disabled = false,
}: {
  id: string;
  title: string;
  keys: string;
  icon: React.ReactNode;
  onClick: (el: HTMLElement) => void;
  disabled?: boolean | undefined;
}) {
  const ref = useRef<HTMLButtonElement>(null);
  return (
    <PromptChip
      ref={ref}
      data-desktop-item-action={id}
      rowAction
      keyLabel={keys}
      spec={{
        id,
        label: title,
        icon,
        tone: id === "default" ? "primary" : "neutral",
        disabled,
        onClick: () => {
          if (ref.current) onClick(ref.current);
        },
      }}
    />
  );
}

function PendingRowActions({
  row,
  props,
  ctrl,
}: {
  row: QueuedMessage;
  props: PendingListProps;
  ctrl: Controller;
}) {
  const queued = props.kind === "queued";
  const editing = row.id === props.activeEditId;
  const editable = editablePendingRow(row);
  const heldElsewhere = ctrl.manual.held === row.id && ctrl.manual.manual.current !== row.id;
  const unavailable = editing || heldElsewhere;
  if (row.currentTurn || row.status !== undefined)
    return (
      <>
        {row.status === "failed" && !row.schedule && canCheckDelivery(row) && (
          <RowAction
            id="retry"
            title={row.currentTurn ? "Check delivery receipt" : "Retry delivery"}
            keys="Y"
            icon={<Replay />}
            onClick={() => ctrl.retry(row)}
          />
        )}
        {row.status === "failed" && !row.nativeConsumeSource && queued && !row.schedule && (
          <RowAction
            id="return"
            title="Return to drafts"
            keys="R"
            icon={<Undo />}
            onClick={() => ctrl.returnToDrafts(row)}
          />
        )}
        <Box sx={{ ml: "auto", display: "inline-flex" }}>
          <RowAction
            id="remove"
            title={row.currentTurn ? "Dismiss local delivery receipt" : "Discard pending message"}
            keys="X"
            icon={<DeleteOutline />}
            disabled={row.status === "committing" || (row.currentTurn && row.status !== "failed")}
            onClick={() => ctrl.remove(row)}
          />
        </Box>
      </>
    );
  return (
    <>
      {editable && (
        <RowAction
          id="edit"
          title="Edit message"
          keys="E"
          icon={<EditOutlined />}
          disabled={heldElsewhere}
          onClick={() => ctrl.edit(row, "normal")}
        />
      )}
      {editable && (
        <RowAction
          id="default"
          title={
            queued && props.nextAgentContext
              ? "Send to new agent"
              : queued
                ? "Steer / Deliver…"
                : "Deliver draft…"
          }
          keys="S"
          icon={<Send />}
          disabled={unavailable}
          onClick={(el) => ctrl.primary(row, el)}
        />
      )}
      {editable && (
        <>
          <RowAction
            id="up"
            title="Move up"
            keys={desktopShortcutCaps("Shift+K").join(" ")}
            icon={<ArrowUpward />}
            disabled={unavailable || !reorderedPending(props.items, row.id, -1)}
            onClick={() => ctrl.move(row, -1)}
          />
          <RowAction
            id="down"
            title="Move down"
            keys={desktopShortcutCaps("Shift+J").join(" ")}
            icon={<ArrowDownward />}
            disabled={unavailable || !reorderedPending(props.items, row.id, 1)}
            onClick={() => ctrl.move(row, 1)}
          />
          {!queued && (
            <RowAction
              id="copy"
              title="Load copy in Composer"
              keys="C"
              icon={<Undo />}
              disabled={unavailable}
              onClick={() => ctrl.loadCopy(row)}
            />
          )}
        </>
      )}
      {queued && !row.schedule ? (
        <>
          <RowAction
            id="hold"
            title={
              ctrl.manual.manual.current === row.id
                ? "Release automatic drain"
                : "Hold automatic drain while reviewing this message"
            }
            keys="B"
            icon={ctrl.manual.manual.current === row.id ? <LockOpenOutlined /> : <LockOutlined />}
            disabled={
              !editable ||
              props.activeEditId !== null ||
              (!!ctrl.manual.held && ctrl.manual.manual.current !== row.id)
            }
            onClick={() => ctrl.manual.toggle(row)}
          />
          <RowAction
            id="return"
            title="Back to Draft"
            keys="D"
            icon={<Undo />}
            disabled={!editable || unavailable}
            onClick={() => ctrl.returnToDrafts(row)}
          />
        </>
      ) : null}
      <Box sx={{ ml: "auto", display: "inline-flex" }}>
        <RowAction
          id="remove"
          title={queued ? "Remove message" : "Move draft to Trash"}
          keys="X"
          icon={<DeleteOutline />}
          disabled={unavailable}
          onClick={() => ctrl.remove(row)}
        />
      </Box>
    </>
  );
}

function PendingBadge({ label, tone }: QueueRowBadge) {
  const tokens = useUiTokens();
  const colors =
    tone === "warning"
      ? tokens.tones.warning
      : tone === "accent"
        ? { bg: tokens.accent.softBg, fg: tokens.accent.fg, border: tokens.accent.softBorder }
        : { bg: tokens.surface.subtle, fg: tokens.text.muted, border: tokens.border.subtle };
  return (
    <Box
      component="span"
      data-queue-badge={label}
      sx={{
        display: "inline-flex",
        alignItems: "center",
        gap: uiSize(4),
        border: `1px solid ${colors.border}`,
        borderRadius: `${UI_RADIUS.inset}px`,
        bgcolor: colors.bg,
        color: colors.fg,
        px: uiSize(4),
        py: uiSize(1),
        fontSize: uiSize(10),
        lineHeight: 1.2,
        whiteSpace: "nowrap",
        flexShrink: 0,
      }}
    >
      {label}
    </Box>
  );
}

function PendingRowExpanded({
  row,
  props,
  ctrl,
}: {
  row: QueuedMessage;
  props: PendingListProps;
  ctrl: Controller;
}) {
  const tokens = useUiTokens();
  return (
    <Box
      sx={{
        display: "none",
        flexDirection: "column",
        gap: uiSize(6),
        [ROW_EXPANDED_SELECTOR]: { display: "flex" },
      }}
    >
      {row.attachments.length > 0 && (
        <QueuedAttachmentChips attachments={row.attachments} compact />
      )}
      <Box
        data-pending-row-footer
        sx={{
          display: "flex",
          alignItems: "center",
          gap: uiSize(4),
          flexWrap: "wrap",
          borderTop: `1px solid ${tokens.border.subtle}`,
          pt: uiSize(6),
        }}
      >
        <PendingRowActions row={row} props={props} ctrl={ctrl} />
      </Box>
    </Box>
  );
}

function PendingRowSummary({
  row,
  bodyText,
  ctrl,
}: {
  row: QueuedMessage;
  bodyText: string;
  ctrl: Controller;
}) {
  const tokens = useUiTokens();
  return (
    <Box
      title={row.text}
      sx={{
        flex: 1,
        minWidth: 0,
        overflow: "hidden",
        cursor: editablePendingRow(row) ? "text" : "default",
      }}
      onDoubleClick={() => ctrl.edit(row, "insert")}
    >
      <Box
        sx={{
          display: "flex",
          alignItems: "center",
          gap: uiSize(6),
          minWidth: 0,
          ...(bodyText ? { [ROW_EXPANDED_SELECTOR]: { display: "none" } } : {}),
        }}
      >
        <Text role="body" as="div" truncate sx={{ flex: 1, minWidth: 0 }}>
          {firstLinePreview(row.text)}
        </Text>
        {row.attachments.length > 0 && (
          <Box
            component="span"
            data-pending-row-attachment-count={row.attachments.length}
            sx={{
              display: "inline-flex",
              alignItems: "center",
              gap: uiSize(2),
              px: uiSize(4),
              py: uiSize(1),
              borderRadius: `${UI_RADIUS.inset}px`,
              bgcolor: tokens.surface.subtle,
              border: `1px solid ${tokens.border.subtle}`,
              color: tokens.text.muted,
              fontSize: uiSize(10),
              lineHeight: 1.2,
              flexShrink: 0,
              [ROW_EXPANDED_SELECTOR]: { display: "none" },
            }}
          >
            <AttachFileOutlined sx={{ fontSize: uiSize(11) }} />
            {row.attachments.length}
          </Box>
        )}
      </Box>
      {bodyText && (
        <Box
          data-pending-row-body
          sx={{
            display: "none",
            [ROW_EXPANDED_SELECTOR]: { display: "block" },
          }}
        >
          <Text
            role="body"
            as="div"
            sx={{
              display: "-webkit-box",
              WebkitBoxOrient: "vertical",
              WebkitLineClamp: 4,
              overflow: "hidden",
              overflowWrap: "anywhere",
              whiteSpace: "pre-wrap",
              minWidth: 0,
            }}
          >
            {bodyText}
          </Text>
        </Box>
      )}
      {row.schedule && (
        <Text role="micro" tone="secondary">
          {fireLabel(row.schedule.fire_at_ms)} ·{" "}
          {row.schedule.delivery === "front" ? "Front" : "Back"}
        </Text>
      )}
    </Box>
  );
}

function PendingRow({
  row,
  props,
  ctrl,
  index,
}: {
  row: QueuedMessage;
  props: PendingListProps;
  ctrl: Controller;
  index?: number;
}) {
  const tokens = useUiTokens();
  const editing = props.activeEditId === row.id;
  const delivering = ctrl.delivery?.row.id === row.id;
  const held = editing || ctrl.manual.held === row.id || ctrl.manual.manual.current === row.id;
  const failed = row.status === "failed";
  const bodyText = compactPendingBody(row.text);
  const status = failed
    ? "failed"
    : row.status === "sending" || row.status === "committing"
      ? "running"
      : held
        ? "interrupted"
        : "waiting";
  return (
    <Box
      data-desktop-item={row.id}
      data-desktop-current={editing ? "true" : undefined}
      data-desktop-delivering={delivering ? "true" : undefined}
      data-desktop-preferred={
        props.kind === "queued" && (props.preferredId ? row.id === props.preferredId : index === 0)
          ? "true"
          : undefined
      }
      ref={row.currentTurn ? undefined : ctrl.sortable.registerItem(row.id)}
      style={ctrl.sortable.itemStyle(row.id)}
      tabIndex={0}
      onClick={(event) => {
        if ((event.target as Element).closest("button, [data-pending-content-action], a")) return;
        event.currentTarget.focus({ preventScroll: true });
      }}
      sx={{
        display: "flex",
        flexDirection: "column",
        gap: uiSize(6),
        px: uiSize(8),
        py: uiSize(6),
        minWidth: 0,
        width: "100%",
        boxSizing: "border-box",
        overflow: "hidden",
        minHeight: uiSize(32),
        borderRadius: `${UI_RADIUS.control}px`,
        ...uiFocusItemSx(true, false),
        bgcolor: editing ? tokens.accent.softBg : tokens.surface.panel,
        border: `1px solid ${tokens.border.subtle}`,
        mb: uiSize(4),
        "&:focus, &:focus-within, &[data-desktop-delivering='true']": {
          bgcolor: editing ? tokens.accent.softBg : tokens.surface.elevated,
          ...uiFocusItemSx(true),
        },
        "&:hover:not(:focus-within):not([data-desktop-delivering='true'])": {
          bgcolor: editing ? tokens.accent.softBg : tokens.surface.elevated,
          borderColor: tokens.border.strong,
        },
      }}
    >
      <Box sx={{ display: "flex", alignItems: "flex-start", minWidth: 0, gap: uiSize(6) }}>
        {ctrl.reordering && editablePendingRow(row) && (
          <Box
            {...ctrl.sortable.handleProps(row.id)}
            sx={{ display: "flex", cursor: "grab", pt: uiSize(2), flexShrink: 0 }}
          >
            <DragIndicator sx={{ fontSize: uiSize(14) }} />
          </Box>
        )}
        <Box sx={{ display: "flex", alignItems: "center", pt: uiSize(3), flexShrink: 0 }}>
          <StatusGlyph
            status={status}
            label={
              row.currentTurn
                ? `Current turn · ${row.status ?? "pending"}`
                : held
                  ? "Automatic drain held"
                  : (row.status ??
                    (row.schedule ? "Scheduled" : props.kind === "queued" ? "Queued" : "Draft"))
            }
          />
        </Box>
        <PendingRowSummary row={row} bodyText={bodyText} ctrl={ctrl} />
      </Box>
      {(props.kind === "queued" || isHeldWidgetDraftId(row.id)) && (
        <Box
          sx={{
            display: "flex",
            alignItems: "center",
            minWidth: 0,
            flexWrap: "wrap",
            gap: uiSize(3),
          }}
        >
          {queueRowBadges(
            row,
            props.kind === "draft" || index === undefined ? undefined : index + (props.queueHeadOffset ?? 0),
            props.kind === "queued" && props.paused,
            held,
          ).map((badge) => (
            <PendingBadge key={badge.label} {...badge} />
          ))}
        </Box>
      )}
      <PendingRowExpanded row={row} props={props} ctrl={ctrl} />
      {held && ctrl.manual.holdStatus === "unconfirmed" && (
        <Notice tone="warning" compact>
          Auto-drain hold unconfirmed. Local edits are kept until the queue reconnects.
        </Notice>
      )}
      {failed && props.kind === "queued" && !row.currentTurn && (
        <DesktopHoldUnconfirmedNotice {...ctrl.holdNotice(row)} />
      )}
      {row.failure && !(props.kind === "queued" && !row.currentTurn) && (
        <Text role="caption" tone="error">
          {row.failure}
        </Text>
      )}
    </Box>
  );
}

function PendingListDialogs({ props, ctrl }: { props: PendingListProps; ctrl: Controller }) {
  const confirmation = ctrl.confirmation;
  const delivery = ctrl.delivery;
  const queued = props.kind === "queued";
  return (
    <>
      {confirmation && (
        <PromptConfirmModal
          title={
            confirmation.row?.currentTurn
              ? "Dismiss local delivery receipt?"
              : queued
                ? "Remove queued message(s)?"
                : "Move draft(s) to Trash?"
          }
          label={confirmation.row?.currentTurn ? "Dismiss" : queued ? "Remove" : "Move to Trash"}
          danger
          repeat={confirmation.row ? REPEAT_REMOVE : undefined}
          summary={
            confirmation.row?.currentTurn
              ? "An unknown delivery may still complete. Dismissing its receipt does not cancel the agent or release its hold."
              : confirmation.row
                ? firstLinePreview(confirmation.row.text)
                : undefined
          }
          keeps={["The running turn and unrelated messages."]}
          lost={["The selected messages will no longer be available in this list."]}
          onConfirm={ctrl.confirm}
          onCancel={ctrl.cancelConfirm}
        />
      )}
      {delivery && (
        <DeliveryPicker
          sessionId={props.sessionId}
          anchor={delivery.anchor}
          align="left"
          busy={props.status === "busy"}
          paused={props.paused}
          queueCount={
            queued
              ? Math.max(
                  0,
                  (props.queueHeadOffset ?? 0) +
                    props.items
                      .filter((row) => !row.currentTurn)
                      .findIndex((row) => row.id === delivery.row.id),
                )
              : (props.queueCount ?? 0)
          }
          queued={queued}
          stagedDraft={!queued}
          desktopLifecycle
          idleReady={ctrl.connected && props.status !== "starting" && props.contextReady}
          editingRowId={ctrl.ownHold?.id ?? null}
          editingToken={ctrl.ownHold?.token ?? null}
          steerReady={props.canSteer}
          wrapUpReady={props.wrapUpAvailable}
          disallowSteer={!props.canSteer}
          ownerAuthored={isOwnerAuthoredRow(delivery.row)}
          contextReady={props.contextReady}
          onClose={ctrl.closeDelivery}
          onNextTurn={() => ctrl.chooseDelivery("back")}
          onQueueFront={() => ctrl.chooseDelivery("front")}
          onSteer={(target, checkpoint) => ctrl.chooseDelivery("steer", target, checkpoint)}
          onWrapUp={(target) => ctrl.chooseDelivery("wrap_up", target)}
          onSendAndPause={() => ctrl.chooseDelivery("pause")}
          onStop={ctrl.stop}
        />
      )}
    </>
  );
}

export function PromptPendingList(props: PendingListProps) {
  if (joinedSession(props.sessionId)) {
    if (props.kind === "draft") return <JoinedDrafts session={props.sessionId} items={props.items} open={props.open} />;
    return props.open ? <JoinedQueue session={props.sessionId} items={props.items} /> : null;
  }
  return <EditablePromptPendingList {...props} />;
}

function EditablePromptPendingList(props: PendingListProps) {
  const ctrl = usePendingListController(props);
  const workspace = useDesktopWorkspace();
  const region = `prompt.${props.kind}`;
  return (
    <Box
      data-desktop-region={region}
      data-desktop-reorderable="true"
      data-desktop-reordering={ctrl.reordering ? "true" : "false"}
      tabIndex={-1}
      hidden={!props.open}
      sx={{
        display: props.open ? "flex" : "none",
        flex: 1,
        flexDirection: "column",
        minHeight: 0,
        overflow: "hidden",
      }}
    >
      <KeyScope focused={workspace.focusedRegion === region && props.open}>
        {props.kind === "queued" && <QueueDrainStrip props={props} ctrl={ctrl} />}
        <Box
          ref={ctrl.listRef}
          data-desktop-pending-list
          data-desktop-aux-list
          sx={{
            overflowX: "hidden",
            overflowY: "auto",
            px: uiSize(6),
            pb: uiSize(4),
            flex: 1,
            minHeight: 0,
            ...desktopScrollbarSx,
          }}
        >
          <PendingListHeader props={props} ctrl={ctrl} />
          {!props.items.length && (
            <Text role="caption" tone="muted">
              {props.kind === "draft"
                ? "No drafts yet · press ⌘S in Composer to save"
                : props.queueHeadOffset
                  ? "No other queued messages. The next prompt is in Conversation."
                  : "Queue is empty."}
            </Text>
          )}
          {props.items
            .filter((row) => row.currentTurn)
            .map((row) => (
              <PendingRow key={row.id} row={row} props={props} ctrl={ctrl} />
            ))}
          {ctrl.sortable.order.map((id, index) => {
            const row = props.items.find((item) => item.id === id);
            return row ? (
              <PendingRow key={id} row={row} props={props} ctrl={ctrl} index={index} />
            ) : null;
          })}
        </Box>
        <PendingListDialogs props={props} ctrl={ctrl} />
      </KeyScope>
    </Box>
  );
}
