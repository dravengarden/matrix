import { uiSize } from "../ui/tokens/designTokens";
import { tokenVar } from "../ui/themes/variables";
import { MoreVert, Schedule } from "@mui/icons-material";
import {
  Box,
  Button,
  Chip,
  DialogContentText,
  IconButton,
  ListItemIcon,
  ListItemText,
  Menu,
  MenuItem,
  Paper,
  Stack,
  Tooltip,
} from "@mui/material";
import { Suspense } from "react";
import { type Attachment, stripImageTokens } from "../attachments";
import { CallNoticeLine, type pendingCallNotice } from "../CallNoticeLine";
import { HintTooltip } from "../HintTooltip";
import { Kbd } from "../Kbd";
import { MessagePreview } from "../MessagePreview";
import {
  mobileComposerIdleEditorMinHeight,
  mobilePendingRowMinHeight,
} from "../mobileComposerPrimitives";
import { ENTER_LABEL, MOD_LABEL } from "../platform";
import { QueuedAttachmentChips } from "../QueuedAttachmentChips";
import { fireLabel } from "../scheduleTime";
import { ConfirmSheet } from "../Sheet";
import type { QueuedMessage } from "../store/types";
import { desktopSize, glyphSize } from "../surface/desktopSize";
import type { useReliableTouchTap } from "../useReliableTouchTap";
import { isRecoveryDraftId, recoveryDraftLabel } from "../wrapUpDelivery";
import { DesktopContextShortcut } from "./PendingComposeBar";
import { ROW_ACTIONS_INLINE } from "./pendingRowHelpers";

// Secondary actions
export interface PendingRowSecondaryAction {
  key: string;
  label: string;
  icon: React.JSX.Element;
  onClick: () => void;
}

const SECONDARY_SHORTCUT: Record<string, { badge: string }> = {
  edit: { badge: "L" },
  return: { badge: "R" },
  remove: { badge: "X" },
};

function PendingRowActionControls({
  desktop,
  kind,
  primary,
  secondary,
  menuPos,
  setMenuPos,
  suppressPendingEditTap,
}: {
  desktop: boolean;
  kind: "queued" | "draft";
  primary: React.JSX.Element | null;
  secondary: readonly PendingRowSecondaryAction[];
  menuPos: { top: number; left: number } | null;
  setMenuPos: (pos: { top: number; left: number } | null) => void;
  suppressPendingEditTap: () => void;
}): React.JSX.Element {
  return (
    <Stack
      direction="row"
      alignItems="center"
      data-pending-content-action="row-actions"
      sx={{
        flexShrink: 0,
        // Desktop: the row's actions follow the global font size. The
        // shared IconButton floor (32px) held them still below ~73% (the
        // default is 65%), so only the glyph shrank inside a fixed box. A
        // 24px floor is the pointer-target minimum (WCAG 2.2 AA).
        ...(desktop && {
          "& .MuiIconButton-root": {
            width: `max(24px, ${desktopSize(36)})`,
            height: `max(24px, ${desktopSize(36)})`,
          },
        }),
      }}
    >
      {primary}
      {/* Secondary actions — inline on a roomy (iPad/desktop) panel … */}
      <Stack
        direction="row"
        alignItems="center"
        sx={{ display: "none", [ROW_ACTIONS_INLINE]: { display: "flex" } }}
      >
        {secondary.map((a) => (
          <HintTooltip key={a.key} title={a.label}>
            <Box component="span" sx={{ display: "inline-flex" }}>
              {desktop && SECONDARY_SHORTCUT[a.key] ? (
                <Suspense
                  fallback={
                    <IconButton
                      size="small"
                      aria-label={a.label}
                      data-desktop-item-action={a.key}
                      onClick={a.onClick}
                    >
                      {a.icon}
                    </IconButton>
                  }
                >
                  <DesktopContextShortcut
                    badge={SECONDARY_SHORTCUT[a.key]?.badge ?? ""}
                    itemScoped
                    placement="corner"
                  >
                    <IconButton
                      size="small"
                      aria-label={a.label}
                      data-desktop-item-action={a.key}
                      onClick={a.onClick}
                    >
                      {a.icon}
                    </IconButton>
                  </DesktopContextShortcut>
                </Suspense>
              ) : (
                <IconButton
                  size="small"
                  aria-label={a.label}
                  data-desktop-item-action={a.key}
                  onClick={a.onClick}
                >
                  {a.icon}
                </IconButton>
              )}
            </Box>
          </HintTooltip>
        ))}
      </Stack>
      {/* … and collapsed into a kebab on a narrow (phone) panel. */}
      <Box sx={{ [ROW_ACTIONS_INLINE]: { display: "none" } }}>
        <Tooltip title="More">
          <IconButton
            size="small"
            aria-label={kind === "draft" ? "draft actions" : "message actions"}
            onClick={(e): void => {
              const rect = e.currentTarget.getBoundingClientRect();
              suppressPendingEditTap();
              setMenuPos({
                top: rect.height > 0 ? rect.bottom : e.clientY,
                left: rect.width > 0 ? rect.right : e.clientX,
              });
            }}
          >
            <MoreVert fontSize="small" />
          </IconButton>
        </Tooltip>
      </Box>
      <Menu
        open={menuPos !== null}
        onClose={(): void => {
          suppressPendingEditTap();
          setMenuPos(null);
        }}
        anchorReference="anchorPosition"
        anchorPosition={menuPos ?? { top: 0, left: 0 }}
        transformOrigin={{ vertical: "top", horizontal: "right" }}
        disableScrollLock
      >
        {secondary.map((a) => (
          <MenuItem
            key={a.key}
            onClick={(): void => {
              suppressPendingEditTap();
              setMenuPos(null);
              a.onClick();
            }}
          >
            <ListItemIcon>{a.icon}</ListItemIcon>
            <ListItemText>{a.label}</ListItemText>
          </MenuItem>
        ))}
      </Menu>
    </Stack>
  );
}

function PendingRowRemoveSheet({
  open,
  kind,
  messageText,
  onClose,
  onRemove,
}: {
  open: boolean;
  kind: "queued" | "draft";
  messageText: string;
  onClose: () => void;
  onRemove: () => void;
}): React.JSX.Element {
  return (
    <ConfirmSheet
      open={open}
      onClose={onClose}
      title={kind === "draft" ? "Move this draft to Trash?" : "Delete this queued message?"}
      actions={
        <>
          <Button color="inherit" onClick={onClose} sx={{ textTransform: "none" }}>
            Cancel
            <Kbd keys="Esc" />
          </Button>
          <Button
            color="error"
            variant="contained"
            onClick={onRemove}
            sx={{ textTransform: "none" }}
          >
            {kind === "draft" ? "Move to Trash" : "Delete"}
            <Kbd keys={`${MOD_LABEL}${ENTER_LABEL}`} />
          </Button>
        </>
      }
    >
      {messageText ? (
        <DialogContentText
          sx={{
            display: "-webkit-box",
            WebkitLineClamp: 3,
            WebkitBoxOrient: "vertical",
            overflow: "hidden",
            whiteSpace: "pre-wrap",
            wordBreak: "break-word",
          }}
        >
          {stripImageTokens(messageText)}
        </DialogContentText>
      ) : null}
    </ConfirmSheet>
  );
}

export function PendingRowReadView({
  desktop,
  touchInput,
  kind,
  sessionId,
  message,
  seedText,
  seedAttachments,
  seedTray,
  callNotice,
  desktopEditing,
  pendingEditTap,
  primary,
  secondary,
  menuPos,
  setMenuPos,
  suppressPendingEditTap,
  confirmRemove,
  setConfirmRemove,
  doRemove,
}: {
  desktop: boolean;
  touchInput: boolean;
  kind: "queued" | "draft";
  sessionId: string;
  message: QueuedMessage;
  seedText: string;
  seedAttachments: Attachment[];
  seedTray: Attachment[];
  callNotice: ReturnType<typeof pendingCallNotice>;
  desktopEditing?: boolean | undefined;
  pendingEditTap: ReturnType<typeof useReliableTouchTap<HTMLDivElement>>;
  primary: React.JSX.Element | null;
  secondary: readonly PendingRowSecondaryAction[];
  menuPos: { top: number; left: number } | null;
  setMenuPos: (pos: { top: number; left: number } | null) => void;
  suppressPendingEditTap: () => void;
  confirmRemove: boolean;
  setConfirmRemove: (open: boolean) => void;
  doRemove: () => void;
}): React.JSX.Element {
  return (
    <Paper
      variant="outlined"
      sx={{
        p: 0.75,
        border: 0,
        borderRadius: 0,
        bgcolor: "transparent",
        display: "flex",
        alignItems: callNotice ? "center" : "flex-start",
        minHeight: callNotice ? 0 : mobilePendingRowMinHeight,
        gap: 0.5,
        userSelect: "none",
        WebkitUserSelect: "none",
        caretColor: "transparent",
      }}
    >
      <Box
        data-pending-edit-target
        {...(!message.schedule && pendingEditTap)}
        onClick={(event): void => {
          const target = event.target instanceof Element ? event.target : null;
          if (
            message.schedule || target?.closest(
              "button, a, input, select, textarea, [role='button'], [data-pending-content-action]",
            )
          ) {
            return;
          }
          pendingEditTap.onClick(event);
        }}
        sx={{
          flex: 1,
          alignSelf: callNotice ? "center" : "stretch",
          minWidth: 0,
          minHeight: callNotice ? 0 : mobileComposerIdleEditorMinHeight,
          cursor: message.schedule ? "default" : touchInput ? "pointer" : "text",
        }}
      >
        {callNotice ? (
          <CallNoticeLine notice={callNotice} sessionId={sessionId} embedded />
        ) : (
          seedText.trim() !== "" && <MessagePreview text={seedText} attachments={seedAttachments} />
        )}
        {seedTray.length > 0 && <QueuedAttachmentChips attachments={seedTray} />}
        {desktop && desktopEditing && (
          <Chip
            size="small"
            color="primary"
            variant="outlined"
            label="Editing in canvas"
            sx={{
              mt: 0.5,
              mr: 0.5,
              height: uiSize(20),
              fontSize: glyphSize(11),
              fontWeight: 600,
            }}
          />
        )}
        {kind === "draft" && isRecoveryDraftId(message.id) && (
          <Box sx={{ mt: 0.5, fontSize: glyphSize(12), color: tokenVar("status.warning.fg") }}>
            {recoveryDraftLabel(message)}
          </Box>
        )}
        {/* Scheduled-draft badge: read-only legacy send time. */}
        {message.schedule && (
          <Chip
            data-pending-content-action="schedule"
            size="small"
            icon={<Schedule sx={{ fontSize: glyphSize(15) }} />}
            label={`Scheduled · ${fireLabel(message.schedule.fire_at_ms)} · ${
              message.schedule.delivery === "front" ? "Front" : "Back"
            }`}
            sx={{
              mt: 0.75,
              height: uiSize(24),
              borderRadius: 999,
              fontSize: glyphSize(12),
              fontWeight: 600,
              color: tokenVar("text.secondary"),
              bgcolor: tokenVar("element.hover"),
              "& .MuiChip-label": { px: 0.875 },
              "& .MuiChip-icon": { ml: 0.75, mr: -0.25, color: tokenVar("text.secondary") },
            }}
          />
        )}
      </Box>
      <PendingRowActionControls
        desktop={desktop}
        kind={kind}
        primary={primary}
        secondary={secondary}
        menuPos={menuPos}
        setMenuPos={setMenuPos}
        suppressPendingEditTap={suppressPendingEditTap}
      />
      <PendingRowRemoveSheet
        open={confirmRemove}
        kind={kind}
        messageText={message.text}
        onClose={(): void => setConfirmRemove(false)}
        onRemove={doRemove}
      />
    </Paper>
  );
}
