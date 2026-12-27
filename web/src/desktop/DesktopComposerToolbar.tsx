import { ServiceGate } from "../service/ServiceGate";
import { heldMark, heldReason, type ServiceFunction } from "../service/serviceFunctions";
import { useSessionMeta } from "../service/sessionOffers";
import { JoinedControls } from "../JoinedControls";
import { joinedSession } from "../joinedSession";
import { flushSync } from "react-dom";
import {
  type ReactNode,
  type RefObject,
  useContext,
  useSyncExternalStore,
  useMemo,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { Box, Menu, MenuItem, ListItemIcon, ListItemText } from "@mui/material";
import {
  AlternateEmail,
  AttachFile,
  DeleteOutline,
  SaveOutlined,
  Send,
  Stop,
} from "@mui/icons-material";
import { DesktopPromptDeliveryContext } from "../DeliveryPicker";
import type { ComposerEditorHandle } from "../ComposerEditor";
import type { Status } from "../protocol";
import { COMPOSER_COMMANDS_BY_ID } from "../composerCommands";
import { toggleComposerSourceMode, useComposerSourceMode } from "../composerSourceMode";
import { DesktopCacheGlanceButton } from "../SessionCacheGlanceCue";
import { KeyScope, Keycap, uiSize, useUiTokens } from "../ui";
import { useDesktopWorkspace } from "./DesktopWorkspaceController";
import { DesktopExclusiveLayerContext } from "./commands/desktopLayerState";
import { DESKTOP_SHORTCUTS } from "./commands/workspaceShortcuts";
import { desktopCompositionActive } from "./commands/keyIntent";
import { DesktopEditorFormatRow } from "./DesktopEditorFormatRow";
import type { DesktopSessionActions } from "./useDesktopSessionActions";
import { usePromptSessionActions } from "./prompt/usePromptSessionActions";
import { PromptSessionConfirm } from "./prompt/PromptSessionConfirm";
import type { V4NewPromptCallbacks } from "./prompt/usePromptBufferActions";
import { type ToolbarCommands, usePromptToolbarCommands } from "./prompt/usePromptToolbarCommands";
import { guardToolbarClick, PromptChip } from "./prompt/PromptChip";
import { shortcutKey } from "./commands/imeShortcut";
import { activePaneSurface } from "./stage/tilingStore";
import { useOptionalStage } from "./tiling/stageContext";
import { writableSession } from "./tiling/stageModel";
import type { DesktopStageController } from "./tiling/useDesktopStageController";

export interface DesktopComposerToolbarProps {
  sessionId: string;
  status: Status;
  editorRef: RefObject<ComposerEditorHandle | null>;
  sendButtonRef: RefObject<HTMLButtonElement | null>;
  canInsert: boolean;
  sendable: boolean;
  livePrompt?: V4NewPromptCallbacks | undefined;
  canSave?: boolean;
  canJumpFront: boolean;
  /** Delivery stays available whenever a sendable, non-save buffer is ready. */
  canForce: boolean;
  canCurrentTurn?: boolean;
  onCurrentTurn?: () => void;
  pending: boolean;
  progress: boolean;
  primaryAction?: "submit" | "save";
  sendLabel: "Send" | "Send & switch" | "Queue" | "Send…" | "Enqueue" | "Save" | "Deliver…";
  sendIcon?: ReactNode;
  sendDescription: string;
  unavailableReason: string;
  overlayOpen: boolean;
  deliveryOpen?: boolean;
  onAttach: () => void;
  onSave?: (() => void) | undefined;
  onJumpFront: () => void;
  onForce: () => void;
  onSubmit: () => void;
  onDiscard?: (() => void) | undefined;
}

/** Send/Deliver is always a mode choice; an unavailable scheduled buffer is save-only. */
export function promptSubmitUsesPicker(
  props: Pick<DesktopComposerToolbarProps, "primaryAction">,
): boolean {
  return props.primaryAction !== "save";
}

function primarySubmit(props: ToolbarViewProps): () => void {
  return promptSubmitUsesPicker(props) ? props.onForce : props.onSubmit;
}

export function DesktopComposerToolbar(props: DesktopComposerToolbarProps): React.JSX.Element {
  const { actions, confirmation: state } = usePromptSessionActions(props.sessionId, props.status);
  // The dock owns the live meter. Only an open confirmation uses its
  // readings here, so a context tick need not rebuild the editing controls.
  const confirmation = state.open ? state : null;
  const stop = actions.stop;
  const { sessionId } = props;
  const row = useSessionMeta(sessionId);
  return useMemo(() => (
    <DesktopComposerToolbarView
      {...props}
      session={confirmation
        ? { stop, dialogs: <PromptSessionConfirm key={confirmation.sessionId} data={confirmation} /> }
        : { stop, dialogs: <></> }}
      gate={(fn, control) => (
        <ServiceGate key={fn} fn={fn} session={sessionId} offers={row}>{control}</ServiceGate>
      )}
      heldReference={heldReason("composer.mention", sessionId, row)}
      limited={joinedSession(sessionId)}
      joinedControls={joinedSession(sessionId) && <JoinedControls key={sessionId} id={sessionId} />}
      cacheCue={!heldReason("session.context", sessionId) && <DesktopCacheGlanceButton sessionId={sessionId} />}
    />
  ), [props, stop, confirmation, sessionId, row]);
}

type ControlGate = (fn: ServiceFunction, control: ReactNode) => ReactNode;
const ungated: ControlGate = (_fn, control) => control;

type ToolbarViewProps = Omit<DesktopComposerToolbarProps, "sessionId" | "status"> & {
  session: DesktopSessionActions;
  /** Keeps a control in place and holds what this conversation cannot do. */
  gate?: ControlGate;
  heldReference?: string | undefined;
  /** Its own controls steer; the queue has no first place to jump to. */
  limited?: boolean;
  joinedControls?: ReactNode;
  cacheCue?: ReactNode;
};

/** Cockpit v4 reserves space for the Work Stage in its geometry. Check the
 * actual visible tiles, not the preferred pane widths: Zoom, a Review or
 * document tab, or a pinned target in another tab can hide the bound
 * conversation even though the stage itself is still visible. */
type ConversationDockStage = Pick<DesktopStageController, "root" | "sessions" | "visiblePanes"> & {
  prompt: Pick<DesktopStageController["prompt"], "bound">;
};

export function promptConversationDockVisible(stage: ConversationDockStage | null): boolean {
  if (!stage || stage.root?.system || !stage.prompt.bound) return false;
  const sessionId = stage.prompt.bound.sessionId;
  return (
    writableSession(stage.sessions.get(sessionId)) &&
    stage.visiblePanes.some((pane) => {
      const surface = activePaneSurface(pane);
      return surface?.kind === "session" && surface.sessionId === sessionId;
    })
  );
}

function usePinnedDeliveryEdge() {
  const bar = useRef<HTMLDivElement>(null);
  const start = useRef<HTMLDivElement>(null);
  const end = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const row = bar.current;
    if (!row || !start.current || !end.current) return;
    let width = 0;
    let overflow = 0;
    let frame = 0;
    const measure = () => {
      frame = 0;
      const nextWidth = row.clientWidth;
      if (nextWidth <= 0) return; // the folded Prompt stays mounted
      const nextOverflow = row.scrollWidth - nextWidth;
      if (
        nextOverflow > 0 &&
        (width !== nextWidth || overflow <= 0 || row.scrollLeft >= overflow - 1)
      )
        row.scrollLeft = row.scrollWidth;
      width = nextWidth;
      overflow = nextOverflow;
    };
    const schedule = () => {
      if (!frame) frame = requestAnimationFrame(measure);
    };
    measure();
    const resize = new ResizeObserver(schedule);
    resize.observe(row);
    resize.observe(start.current);
    resize.observe(end.current);
    return () => {
      if (frame) cancelAnimationFrame(frame);
      resize.disconnect();
    };
  }, []);
  return { bar, start, end };
}

const idleSubscribe = () => () => {};

/** The delivery strip has fixed owners; there are no secondary choices to
 * fold into a menu. Only an exceptionally narrow (or font-scaled) pane
 * scrolls the whole strip, starting at the Send edge. Measure the real
 * controls instead of reserving a fixed-width slot for unknown cache data. */
function PromptDeliveryRow({
  props: toolbar,
  editing,
  onSave,
  saveTitle,
  scoped,
  stopInScope,
  dockVisible,
}: {
  props: ToolbarViewProps;
  editing: Pick<ToolbarCommands, "slash" | "reference" | "file" | "format" | "formatMenu">;
  onSave: (() => void) | undefined;
  saveTitle: string;
  scoped: boolean;
  stopInScope: boolean;
  dockVisible: boolean;
}) {
  const live = toolbar.livePrompt;
  const read = () => live?.sendable ?? toolbar.sendable;
  const sendable = useSyncExternalStore(live?.subscribeReadiness ?? idleSubscribe, read, read);
  const props = live ? { ...toolbar, sendable, canSave: !!live.onDeliver && sendable } : toolbar;
  const ready = props.sendable && !props.pending;
  const saveReady = Boolean(onSave && props.canSave && !props.pending);
  const { bar, start, end } = usePinnedDeliveryEdge();
  const opensDelivery = promptSubmitUsesPicker(props);
  const { session } = props;
  usePromptToolbarCommands({
    ready,
    opensDelivery,
    saveReady,
    saveTitle,
    canInsert: props.canInsert,
    canJumpFront: !props.limited && ready && props.canJumpFront,
    canForce: ready && props.primaryAction !== "save",
    canSteer: Boolean(!props.limited && ready && session.stop.busy && props.canCurrentTurn && props.onCurrentTurn),
    submit: primarySubmit(props),
    steer: () => props.onCurrentTurn?.(),
    save: () => onSave?.(),
    hasSave: Boolean(onSave),
    ...editing,
    attach: props.onAttach,
    front: props.onJumpFront,
    delivery: props.onForce,
  });
  return (
    <Box
      data-composer-delivery
      onClickCapture={guardToolbarClick}
      sx={{ px: uiSize(6), py: uiSize(3), minWidth: 0 }}
    >
      <Box
        ref={bar}
        sx={{
          display: "flex",
          alignItems: "center",
          gap: uiSize(3),
          py: uiSize(2),
          minWidth: 0,
          overflowX: "auto",
          overflowY: "hidden",
          scrollbarWidth: "none",
        }}
      >
        <Box
          ref={start}
          sx={{ display: "flex", alignItems: "center", gap: uiSize(3), flexShrink: 0 }}
        >
          {props.joinedControls}
          {(props.gate ?? ungated)("composer.saveDraft", <PromptChip
            spec={{
              id: props.onSave ? "save-edit" : "save-draft",
              label: saveTitle,
              icon: <SaveOutlined />,
              shortcut: DESKTOP_SHORTCUTS.saveDraft,
              disabled: !saveReady,
              onClick: () => onSave?.(),
            }}
            inScope={scoped}
          />)}
          {props.onDiscard && (
            <PromptChip
              spec={{
                id: "buffer-discard",
                label: "Discard unsaved changes",
                icon: <DeleteOutline />,
                shortcut: "ZQ",
                tone: "danger",
                disabled: props.pending,
                onClick: props.onDiscard,
              }}
              data-buffer-action="discard"
              inScope={scoped}
            />
          )}
        </Box>
        <Box
          ref={end}
          sx={{ display: "flex", alignItems: "center", gap: uiSize(3), flexShrink: 0, ml: "auto" }}
        >
          {!dockVisible && (
            <PromptChip
              spec={{
                id: "stop",
                icon: <Stop />,
                label: "Stop current turn",
                shortcut: DESKTOP_SHORTCUTS.stop,
                tone: session.stop.busy ? "error" : "neutral",
                disabled: !session.stop.busy,
                onClick: session.stop.open,
              }}
              inScope={stopInScope}
            />
          )}
          {props.cacheCue}
          <PromptChip
            spec={{
              id: "send",
              tone: "primary",
              label: opensDelivery
                ? `${props.sendDescription} · Choose delivery mode`
                : props.sendDescription,
              icon: props.sendIcon ?? <Send />,
              dropdown: opensDelivery ? (props.deliveryOpen ? "open" : true) : undefined,
              active: props.progress,
              shortcut: "Mod+Enter",
              disabled: !ready,
              onClick: primarySubmit(props),
            }}
            ref={props.sendButtonRef}
            inScope={scoped}
            aria-busy={props.pending || undefined}
          />
        </Box>
      </Box>
    </Box>
  );
}

function FileMenu({
  anchor,
  close,
  reference,
  heldReference,
  attach,
}: {
  anchor: HTMLElement | null;
  close: () => void;
  reference: () => void;
  heldReference?: string | undefined;
  attach: () => void;
}) {
  function choose(action: () => void) {
    if (desktopCompositionActive()) return;
    flushSync(close);
    action();
  }
  return (
    <Menu
      open={anchor !== null}
      anchorEl={anchor}
      onClose={close}
      anchorOrigin={{ vertical: "top", horizontal: "left" }}
      transformOrigin={{ vertical: "bottom", horizontal: "left" }}
      slotProps={{
        list: {
          onClickCapture: guardToolbarClick,
          onKeyDownCapture: (event: React.KeyboardEvent<HTMLElement>) => {
            const key = shortcutKey(event.nativeEvent)?.toLowerCase();
            if (
              event.repeat ||
              event.ctrlKey ||
              event.metaKey ||
              event.altKey ||
              (key !== "r" && key !== "a")
            )
              return;
            event.preventDefault();
            event.stopPropagation();
            if (key === "a") choose(attach);
            else if (!heldReference) choose(reference);
          },
        },
      }}
    >
      <MenuItem {...heldMark(heldReference)} onClick={() => choose(reference)}>
        <ListItemIcon>
          <AlternateEmail />
        </ListItemIcon>
        <ListItemText>Reference workspace file</ListItemText>
        <Keycap keys="R" />
      </MenuItem>
      <MenuItem onClick={() => choose(attach)}>
        <ListItemIcon>
          <AttachFile />
        </ListItemIcon>
        <ListItemText>Attach / upload local file</ListItemText>
        <Keycap keys="A" />
      </MenuItem>
    </Menu>
  );
}

/** Live production editor toolbar, also rendered directly by browser fixtures. */
export function DesktopComposerToolbarView(props: ToolbarViewProps): React.JSX.Element {
  const { session } = props;
  const { onSaveDraft, stagedDraft } = useContext(DesktopPromptDeliveryContext);
  const onSave = props.onSave ?? onSaveDraft;
  const saveTitle = !props.onSave
    ? "Save to Draft"
    : stagedDraft
      ? "Save changes to draft"
      : "Save changes to pending message";
  const workspace = useDesktopWorkspace();
  const dockVisible = promptConversationDockVisible(useOptionalStage());
  const tokens = useUiTokens();
  const sourceMode = useComposerSourceMode();
  const overlayOwnsKeys = useContext(DesktopExclusiveLayerContext) !== null || props.overlayOpen;
  const formatRef = useRef<HTMLButtonElement>(null);
  const toolbarRef = useRef<HTMLDivElement>(null);
  const [formatAnchor, setFormatAnchor] = useState<HTMLElement | null>(null);
  const [fileAnchor, setFileAnchor] = useState<HTMLElement | null>(null);
  const scoped = !overlayOwnsKeys && workspace.focusedRegion === "prompt.composer";
  const canInsert = props.canInsert;
  const openFile = (): void =>
    setFileAnchor(
      toolbarRef.current?.querySelector<HTMLElement>('[data-composer-action="attach"]') ??
        formatRef.current,
    );
  const format = (id: string): void => {
    if (desktopCompositionActive()) return;
    const editor = props.editorRef.current;
    if (editor) COMPOSER_COMMANDS_BY_ID[id]?.run({ editor, attach: props.onAttach });
  };
  const slash = (): void => props.editorRef.current?.insertTrigger("/");
  const reference = (): void => props.editorRef.current?.insertTrigger("@");
  return (
    <KeyScope focused={scoped}>
      <Box
        ref={toolbarRef}
        data-desktop-composer-toolbar
        sx={{
          containerType: "inline-size",
          containerName: "prompt-format",
          borderTop: `1px solid ${tokens.border.subtle}`,
          bgcolor: tokens.surface.subtle,
          minWidth: 0,
          flexShrink: 0,
          "& [data-composer-action-label]": { display: "none" },
        }}
      >
        <DesktopEditorFormatRow
          kind="session"
          ariaLabel="Prompt editing"
          menuId="desktop-composer-formatting"
          canInsert={canInsert}
          canAttach={canInsert}
          sourceMode={sourceMode}
          scoped={scoped}
          sourceScope={scoped}
          prefixAvailable={scoped}
          overlayOwnsKeys={overlayOwnsKeys}
          moreRef={formatRef}
          moreAnchor={formatAnchor}
          onMoreOpen={setFormatAnchor}
          onMoreClose={() => setFormatAnchor(null)}
          onSlash={slash}
          onReference={reference}
          onAttach={props.onAttach}
          onFormat={format}
          onToggleSourceMode={toggleComposerSourceMode}
          gate={props.gate}
        />
        <PromptDeliveryRow
          props={props}
          editing={{
            slash, reference, file: openFile, format,
            formatMenu: () => setFormatAnchor(formatRef.current),
          }}
          onSave={onSave}
          saveTitle={saveTitle}
          scoped={scoped}
          stopInScope={!overlayOwnsKeys}
          dockVisible={dockVisible}
        />
        <FileMenu
          anchor={fileAnchor}
          close={() => setFileAnchor(null)}
          reference={reference}
          heldReference={props.heldReference}
          attach={props.onAttach}
        />
        {session.dialogs}
      </Box>
    </KeyScope>
  );
}
