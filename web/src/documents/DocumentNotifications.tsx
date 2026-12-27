import { serviceMark } from "../service/serviceFunctions";
import { Close, History, Undo } from "@mui/icons-material";
import { Alert, Button, IconButton, Snackbar, Tooltip } from "@mui/material";
import { useRef, useState, useSyncExternalStore } from "react";
import { UNDO_NOTICE_MS } from "../undoHistory";
import { MOBILE_NOTICE_BOTTOM } from "../floatingComposerGeometry";
import { undoEntry } from "../undoActions";
import { openUndoHistory } from "../UndoHistorySheet";
import { registerNotificationSink } from "../services/context";
import { UI_RADIUS, UI_TYPE, UI_WEIGHT, uiSize, useUiTokens } from "../ui";
import { ToastStack, ToastSurface, type ToastVariant } from "../ui/toast";
import { desktopShortcutCaps } from "../desktop/commands/DesktopKeycap";
import {
  desktopLeaderLabel,
  DESKTOP_SHORTCUTS,
  DESKTOP_WORKSPACE_KEYS,
} from "../desktop/commands/workspaceShortcuts";

interface Notice {
  id: number;
  message: string;
  variant: ToastVariant;
  /** Undo history entry this notice offers. */
  undoId?: string;
}
let notice: Notice | null = null;
let sequence = 0;
const listeners = new Set<() => void>();
function emit(): void {
  for (const listener of listeners) listener();
}
/** A transient message. Undoable changes use recordUndo (undoActions.ts),
 *  which keeps them in Undo history after this notice disappears. */
export function documentNotice(message: string, variant: ToastVariant = "info"): void {
  showNotice(message, undefined, variant);
}
registerNotificationSink(documentNotice);
export function showNotice(
  message: string,
  undoId?: string,
  variant: ToastVariant = undoId ? "success" : "info",
): void {
  notice = { id: ++sequence, message, variant, ...(undoId ? { undoId } : {}) };
  emit();
}
const subscribe = (listener: () => void): (() => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};
const read = (): Notice | null => notice;

/** Undo belongs to the actual editor, including Vim Normal's command sink
 * and native field cursor mode. Do not use the workspace's (possibly stale)
 * focused pane or mode to decide ownership. */
export function undoNoticeYieldsToFocus(target: EventTarget | null | undefined): boolean {
  return (
    typeof Element !== "undefined" &&
    target instanceof Element &&
    target.closest(
      "input:not([type='button'], [type='checkbox'], [type='color'], [type='file'], [type='hidden'], [type='image'], [type='radio'], [type='range'], [type='reset'], [type='submit']), textarea, select, [contenteditable]:not([contenteditable='false' i]), [role='textbox'], [role='searchbox'], .cm-editor, .cm-content, [data-vim-command-sink]",
    ) !== null
  );
}

function subscribeUndoFocus(listener: () => void): () => void {
  const onBlur = () => queueMicrotask(listener);
  document.addEventListener("focusin", listener, true);
  document.addEventListener("focusout", onBlur, true);
  return () => {
    document.removeEventListener("focusin", listener, true);
    document.removeEventListener("focusout", onBlur, true);
  };
}

const readUndoFocus = () => undoNoticeYieldsToFocus(globalThis.document?.activeElement);
const readServerUndoFocus = () => false;

export function DocumentNotifications({
  mobile = false,
}: {
  mobile?: boolean;
} = {}): React.JSX.Element | null {
  const current = useSyncExternalStore(subscribe, read, read);
  const [busy, setBusy] = useState(false);
  const undoInFlight = useRef(false);
  if (current === null) return null;
  const close = (): void => {
    if (notice?.id === current.id) {
      notice = null;
      emit();
    }
  };
  const undoId = current.undoId;
  const undo = undoId
    ? () => {
        // The central command clicks the same action as a pointer. Fence
        // duplicate or stale clicks even before React paints Pending.
        if (undoInFlight.current || notice?.id !== current.id) return;
        undoInFlight.current = true;
        setBusy(true);
        void undoEntry(undoId)
          .then(close)
          .catch((e: unknown) =>
            documentNotice(e instanceof Error ? e.message : "Could not undo", "error"),
          )
          .finally(() => {
            undoInFlight.current = false;
            setBusy(false);
          });
      }
    : undefined;
  const history = () => {
    close();
    openUndoHistory();
  };
  if (!mobile) {
    return (
      <DesktopDocumentNotice
        current={current}
        busy={busy}
        undo={undo}
        history={history}
        close={close}
      />
    );
  }
  return (
    <MobileDocumentNotice
      current={current}
      busy={busy}
      undo={undo}
      history={history}
      close={close}
    />
  );
}

function DesktopDocumentNotice({
  current,
  busy,
  undo,
  history,
  close,
}: {
  current: Notice;
  busy: boolean;
  undo: (() => void) | undefined;
  history: () => void;
  close: () => void;
}): React.JSX.Element {
  // This notice is mounted beside, not inside, the Desktop command provider.
  // The provider owns dispatch through undo.notice; project the native focus
  // claim here so both sides agree without a second keydown listener.
  const editorOwnsUndo = useSyncExternalStore(
    subscribeUndoFocus,
    readUndoFocus,
    readServerUndoFocus,
  );
  return (
    <ToastStack>
      <ToastSurface
        key={current.id}
        variant={current.variant}
        title={current.message}
        role="alert"
        durationMs={UNDO_NOTICE_MS}
        persistent={busy}
        onDismiss={busy ? undefined : close}
        actions={
          undo
            ? [
                {
                  id: "undo",
                  label: busy ? "Undoing…" : "Undo",
                  kind: "primary",
                  icon: <Undo />,
                  shortcut: desktopShortcutCaps(DESKTOP_SHORTCUTS.undoNotice)[0],
                  shortcutScope: "global",
                  shortcutState: editorOwnsUndo ? "inactive" : "available",
                  pending: busy,
                  onClick: undo,
                  attributes: { "data-desktop-undo-notice": true },
                },
                {
                  label: "Undo history",
                  icon: <History />,
                  shortcut: desktopLeaderLabel(DESKTOP_WORKSPACE_KEYS.undoHistory),
                  disabled: busy,
                  onClick: history,
                  attributes: { ...serviceMark("page.undo") },
                },
              ]
            : undefined
        }
      />
    </ToastStack>
  );
}

function MobileDocumentNotice({
  current,
  busy,
  undo,
  history,
  close,
}: {
  current: Notice;
  busy: boolean;
  undo: (() => void) | undefined;
  history: () => void;
  close: () => void;
}): React.JSX.Element {
  const tokens = useUiTokens();
  const undoId = current.undoId;
  return (
    <Snackbar
      key={current.id}
      open
      // One duration for every notice; hovering pauses it, and an Undo in
      // flight holds it until the outcome is known.
      autoHideDuration={busy ? null : UNDO_NOTICE_MS}
      onClose={(_, reason) => {
        if (reason !== "clickaway" && !busy) close();
      }}
      anchorOrigin={{
        vertical: "bottom",
        horizontal: "center",
      }}
      // Mobile lifts above the measured Composer and floating thumb chrome.
      sx={{ bottom: MOBILE_NOTICE_BOTTOM }}
    >
      <Alert
        severity="info"
        sx={{
          width: "100%",
          alignItems: "center",
          bgcolor: tokens.surface.elevated,
          color: tokens.text.primary,
          border: `1px solid ${tokens.border.strong}`,
          borderRadius: `${String(UI_RADIUS.panel)}px`,
          boxShadow: tokens.shadow.overlay,
          py: uiSize(4),
          px: uiSize(10),
          fontSize: UI_TYPE.sm,
          "& .MuiAlert-icon": {
            color: tokens.tones.info.fg,
            py: 0,
            mr: uiSize(8),
            alignItems: "center",
          },
          "& .MuiAlert-message": { py: uiSize(2), lineHeight: 1.35 },
          "& .MuiAlert-action": {
            alignItems: "center",
            alignSelf: "center",
            pt: 0,
            pl: uiSize(8),
            mr: uiSize(-2),
            gap: uiSize(2),
          },
        }}
        onClose={busy ? undefined : close}
        action={
          undoId ? (
            <>
              <Button
                disabled={busy}
                size="small"
                sx={{
                  minWidth: 0,
                  px: uiSize(8),
                  py: uiSize(2),
                  fontSize: UI_TYPE.sm,
                  fontWeight: UI_WEIGHT.strong,
                  textTransform: "none",
                  color: tokens.accent.main,
                  borderRadius: `${String(UI_RADIUS.control)}px`,
                  "&:hover": { bgcolor: tokens.accent.softBg },
                }}
                onClick={undo}
              >
                {busy ? "Undoing…" : "Undo"}
              </Button>
              <Tooltip title="Undo history">
                <IconButton
                  aria-label="Undo history"
                  size="small"
                  disabled={busy}
                  sx={{ color: tokens.text.secondary, "&:hover": { color: tokens.text.primary } }}
                  {...serviceMark("page.undo")}
              onClick={history}
                >
                  <History fontSize="small" />
                </IconButton>
              </Tooltip>
              {/* An Alert with an action drops its own close button; keep a
                  visible way to dismiss the notice before it times out. */}
              <Tooltip title="Dismiss">
                <IconButton
                  aria-label="Dismiss"
                  size="small"
                  disabled={busy}
                  sx={{ color: tokens.text.secondary, "&:hover": { color: tokens.text.primary } }}
                  onClick={close}
                >
                  <Close fontSize="small" />
                </IconButton>
              </Tooltip>
            </>
          ) : undefined
        }
      >
        {current?.message}
      </Alert>
    </Snackbar>
  );
}
