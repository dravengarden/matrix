import { ServiceGate, useSessionMeta } from "../../service/ServiceGate";
import { heldReason, type ServiceFunction } from "../../service/serviceFunctions";
import { DesktopBtwButton, DesktopBtwPanel } from "../../btw/DesktopBtwPanel";
import {
  ArrowDownwardOutlined,
  AutoStoriesOutlined,
  CallSplitOutlined,
  CleaningServicesOutlined,
  Compress,
  CloseRounded,
  CodeOutlined,
  ContentCopyOutlined,
  DescriptionOutlined,
  HistoryOutlined,
  OpenInNewOutlined,
  PushPinOutlined,
  Refresh,
  ScheduleOutlined,
  Stop,
  UpgradeOutlined,
} from "@mui/icons-material";
import { Box, Stack } from "@mui/material";
import {
  type ComponentProps,
  createContext,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { DesktopModal, DesktopModalBody } from "../DesktopModal";
import { GitForkIcon } from "../../GitForkIcon";
import { HintTooltip } from "../../HintTooltip";
import { Markdown } from "../../Markdown";
import { DesktopAsleepIndicator } from "../../SessionStatusBarView";
import { Transcript, type TranscriptProps } from "../../Transcript";
import { DesktopMessageDocumentContext, DesktopMessageSelectContext } from "../../MessageActions";
import { OPEN_MESSAGE_DOCUMENT } from "./messageDocumentAction";
import { ExploreTranscript } from "../../explore/ExploreSurface";
import type { TranscriptProjection } from "../../explore/exploreStore";
import { APPROVAL_BOTTOM, APPROVAL_HOST_ATTRIBUTE } from "./ApprovalOverReader";
import { APPROVAL_COVER, STATUS_COVER } from "./useReaderCover";
import { ReaderViewport } from "../../ui/workbench/ReaderViewport";
import {
  ChromeAction,
  KeyClaim,
  KeyLayerGate,
  KeyScope,
  PaneControlDock,
  PaneControlDockDivider,
  Progress,
  UI_TYPE,
  uiSize,
} from "../../ui";
import { transcriptReaderCursorSx } from "../desktopFocusPrimitives";
import { DesktopCommandContext } from "../commands/commandRegistryStore";
import { desktopShortcutCaps } from "../commands/DesktopKeycap";
import { DesktopExclusiveLayerContext } from "../commands/desktopLayerState";
import { DESKTOP_SHORTCUTS } from "../commands/workspaceShortcuts";
import { guardToolbarClick } from "../prompt/PromptChip";
import type { DesktopSessionActions } from "../useDesktopSessionActions";
import type { PaneSlotId } from "../stage/tilingStore";
import {
  MessageJumpPopover,
  MessageJumpTrigger,
  type TranscriptMessage,
} from "./MessageJumpPopover";
import { TranscriptVimCaretOverlay } from "./TranscriptVimCaretOverlay";
import { type DockDensity, useDockDensity } from "./DockOverflowPopover";
import {
  useDesktopReaderController,
  compactContextPercent,
  type ReaderMessageAction,
  type ReaderMessageCursor,
} from "./useDesktopReaderController";

export interface ConversationLifecycle {
  stop: { busy: boolean; open: () => void; inScope?: boolean };
  clear?: { open: () => void; inScope?: boolean };
  compact?: NonNullable<DesktopSessionActions["compact"]> & { inScope?: boolean };
  reload?: { open: () => void; inScope?: boolean };
  providerUpdate?: {
    version: string;
    scheduled: boolean;
    open: () => void;
    inScope?: boolean;
  };
}

export interface DesktopConversationReaderProps extends TranscriptProps {
  paneId?: PaneSlotId | undefined;
  lifecycle?: ConversationLifecycle | undefined;
  onMessageAction?: (id: string, action: "L" | "o") => void;
  onOpenMessageDocument?: (id: string) => void;
  onOpenBranches?: (() => void) | undefined;
}

// A single constant clearance for the floating row, independent of whether
// a message is focused or the reader is following the live edge.
const DOCK_CLEARANCE = uiSize(48);

function outsideBtw<E extends React.SyntheticEvent>(handle: (event: E) => void) {
  return (event: E) => {
    if (event.target instanceof Element && event.target.closest("[data-btw-panel]")) return;
    handle(event);
  };
}

export function DesktopConversationReader({
  onMessageAction,
  onOpenMessageDocument,
  onOpenBranches,
  paneId,
  lifecycle,
  ...props
}: DesktopConversationReaderProps) {
  const reader = useDesktopReaderController(props, onMessageAction, paneId, onOpenMessageDocument);
  const layerLive = useContext(DesktopExclusiveLayerContext) === null;
  const ownsEscape = reader.cursor !== null && reader.inScope && layerLive;
  const clearance =
    `calc(var(--matrix-dock-clearance, ${DOCK_CLEARANCE}) + var(${APPROVAL_COVER}, 0px) + var(${STATUS_COVER}, 0px))`;
  const bottomInset = props.bottomInset ? `max(${props.bottomInset}, ${clearance})` : clearance;
  const viewportOverlay = (
    <>
      {props.status === "exited" && <DesktopAsleepIndicator />}
      <FollowBar
        sessionId={props.sessionId}
        following={reader.following}
        paneId={paneId}
        newCount={reader.newCount}
        inScope={reader.inScope && !reader.vim.active}
        paneFocused={reader.focused && !reader.vim.active}
        cursor={reader.cursor}
        messages={reader.messages}
        onMessageAction={reader.act}
        onClearCursor={reader.clearCursor}
        onJump={reader.jumpToMessage}
        projection={reader.projection}
        onToggleProjection={() =>
          reader.changeProjection(reader.projection === "history" ? "explore" : "history")
        }
        onOpenBranches={onOpenBranches}
        lifecycle={lifecycle}
        onClick={() => reader.navigate(reader.following ? "toggle-following" : "latest")}
      />
    </>
  );
  return (
    <KeyScope focused={reader.inScope && !reader.vim.active}>
      <KeyClaim keys={["Esc"]} active={ownsEscape}>
        <ReaderViewport
          sx={{
            "& > :first-child": {
              p: 0,
              minWidth: 0,
              overflow: "hidden",
              "& > div:not([data-btw-panel])": { display: "flex", maxWidth: "none", minHeight: 0 },
            },
          }}
        >
          <Box
            ref={reader.root}
            data-desktop-region="conversation.transcript"
            data-desktop-navigation="scroll"
            data-desktop-focus-default
            data-ui-conversation-reader
            data-reader-follow-held-off={reader.cursor ? "true" : undefined}
            data-desktop-claims={reader.inScope ? reader.keyClaims : undefined}
            data-desktop-keys={reader.vim.active ? "own" : undefined}
            data-transcript-vim-active={reader.vim.active ? "" : undefined}
            tabIndex={-1}
            // The hub yields these explicit focus keys after dispatching an
            // armed leader. Inner editors and exclusive popovers still win.
            onKeyDownCapture={outsideBtw(reader.onKeyDown)}
            onClickCapture={outsideBtw(reader.onItemClick)}
            onPointerDownCapture={outsideBtw(reader.onPointerDown)}
            onCompositionStart={reader.resetPrefix}
            sx={{
              position: "relative",
              contain: "layout style",
              display: "flex",
              flex: 1,
              minHeight: 0,
              minWidth: 0,
              fontSize: UI_TYPE.lg,
              lineHeight: 1.6,
              ...transcriptReaderCursorSx(reader.inScope && layerLive),
            }}
          >
            <DesktopModal open={reader.documentText !== null} onClose={reader.closeMessageDocument} title="Message">
              <DesktopModalBody>
                <Markdown text={reader.documentText ?? ""} />
              </DesktopModalBody>
            </DesktopModal>
            <DesktopMessageDocumentContext.Provider value={reader.openMessageAsDocument}>
              <DesktopMessageSelectContext.Provider value={reader.vim.enter}>
                {reader.projection === "explore" ? (
                  <ExploreTranscript
                    {...props}
                    bottomInset={bottomInset}
                    desktop
                    viewportOverlay={viewportOverlay}
                    desktopMessageJump={reader.messageJump}
                  />
                ) : (
                  <Transcript
                    {...props}
                    bottomInset={bottomInset}
                    desktopNavigation
                    restoreAnchorKey={reader.transitionAnchorKey}
                    onAnchorRestored={reader.anchorRestored}
                    viewportOverlay={viewportOverlay}
                    desktopMessageJump={reader.messageJump}
                  />
                )}
              </DesktopMessageSelectContext.Provider>
            </DesktopMessageDocumentContext.Provider>
            <DesktopBtwPanel key={props.sessionId} id={props.sessionId} />
            {reader.vim.active && <TranscriptVimCaretOverlay source={reader.vim.active} />}
          </Box>
        </ReaderViewport>
      </KeyClaim>
    </KeyScope>
  );
}

const CURSOR_ACTIONS = [
  { key: "y", label: "Copy message", icon: <ContentCopyOutlined /> },
  { key: "Y", label: "Copy as Markdown", icon: <CodeOutlined /> },
  { key: "B", label: "Fork from this message", icon: <CallSplitOutlined /> },
  { key: "L", label: OPEN_MESSAGE_DOCUMENT.label, icon: <DescriptionOutlined /> },
  { key: "P", label: "Pin to Review Tab", icon: <PushPinOutlined /> },
  { key: "o", label: "Open resource in this message", icon: <OpenInNewOutlined /> },
] as const;

const MESSAGE_FUNCTIONS: Partial<Record<ReaderMessageAction, ServiceFunction>> = {
  B: "message.fork", L: "message.document", P: "message.pin",
};

/** A real disabled button keeps both the slot and its inactive keycap.
 * The wrapper makes rich hover hints available even on disabled buttons. */
function DockAction(props: Omit<ComponentProps<typeof ChromeAction>, "nativeTitle">) {
  const [hintAnchor, setHintAnchor] = useState<HTMLElement | null>(null);
  return (
    <Box
      component="span"
      onPointerEnter={(event) => setHintAnchor(event.currentTarget)}
      onPointerLeave={() => setHintAnchor(null)}
      onFocus={(event) => setHintAnchor(event.currentTarget)}
      onBlur={() => setHintAnchor(null)}
      sx={{ display: "inline-flex" }}
    >
      <ChromeAction {...props} nativeTitle={false} />
      {/* The fixed slots are always mounted, but a tray of eleven closed
          MUI Poppers is unnecessary work on every reader switch. Mount only
          the out-of-flow hint for a hovered/focused slot, on its real anchor. */}
      {hintAnchor && (
        <HintTooltip
          open
          placement="top"
          title={`${props.label} · ${props.shortcut}`}
          disableHoverListener
          disableFocusListener
          disableTouchListener
          disableInteractive
          slotProps={{ popper: { anchorEl: hintAnchor } }}
          onClose={() => setHintAnchor(null)}
        >
          <span aria-hidden style={{ display: "none" }} />
        </HintTooltip>
      )}
    </Box>
  );
}

function MessageFocusActions({
  sessionId,
  cursor,
  inScope,
  onMessageAction,
  onClearCursor,
}: {
  sessionId: string | undefined;
  cursor: ReaderMessageCursor;
  inScope: boolean;
  onMessageAction: (action: ReaderMessageAction) => void;
  onClearCursor: () => void;
}) {
  return (
    <Stack
      data-reader-cursor-controls=""
      role="group"
      aria-label="Message actions"
      direction="row"
      alignItems="center"
      gap={uiSize(3)}
    >
      {CURSOR_ACTIONS.filter(({ key }) => (key !== "o" && key !== "P") || cursor.actions.includes(key)).map(
        ({ key, label, icon }) => (
          <ServiceGate key={key} fn={MESSAGE_FUNCTIONS[key]} session={sessionId}>
            <DockAction
              label={label}
              icon={icon}
              shortcut={key}
              disabled={!cursor.actions.includes(key)}
              inScope={inScope}
              onClick={() => onMessageAction(key)}
            />
          </ServiceGate>
        ),
      )}
      <DockAction
        icon={<CloseRounded />}
        shortcut="Esc"
        label="Dismiss message actions"
        inScope={inScope}
        onClick={onClearCursor}
      />
    </Stack>
  );
}

// Stage usage readings change independently of transcript content. Only
// the dock listens, keeping the reader and its viewport overlay stable.
export const ReaderLifecycle = createContext<ConversationLifecycle | undefined>(undefined);

function LifecycleControls({
  sessionId,
  lifecycle: supplied,
  inScope,
}: {
  sessionId: string | undefined;
  lifecycle?: ConversationLifecycle | undefined;
  inScope: boolean;
}) {
  const staged = useContext(ReaderLifecycle);
  const lifecycle = supplied ?? staged;
  return (
    <>
      <Box data-dock-action="stop" sx={{ display: "flex" }} onClickCapture={guardToolbarClick}>
        <DockAction
          icon={<Stop />}
          label="Stop current turn"
          shortcut={desktopShortcutCaps(DESKTOP_SHORTCUTS.stop).join(" ")}
          scope="global"
          inScope={lifecycle?.stop.inScope ?? inScope}
          tone={lifecycle?.stop.busy ? "danger" : "neutral"}
          disabled={!lifecycle?.stop.busy}
          onClick={() => lifecycle?.stop.open()}
        />
      </Box>
      <ContextManagementControls sessionId={sessionId} lifecycle={lifecycle} inScope={inScope} />
      {lifecycle?.reload && (
        <ServiceGate fn="session.reload" session={sessionId}>
        <Box data-dock-action="reload" sx={{ display: "flex" }} onClickCapture={guardToolbarClick}>
          <DockAction
            icon={<Refresh />}
            label="Reload session runtime"
            shortcut="␣TL"
            scope="global"
            inScope={lifecycle.reload.inScope ?? inScope}
            onClick={() => lifecycle.reload?.open()}
          />
        </Box>
        </ServiceGate>
      )}
      {lifecycle?.providerUpdate && (
        <ServiceGate fn="session.providerUpdate" session={sessionId}>
        <Box
          data-dock-action="provider-update"
          data-provider-update-scheduled={lifecycle.providerUpdate.scheduled || undefined}
          sx={{ display: "flex" }}
          onClickCapture={guardToolbarClick}
        >
          <DockAction
            icon={lifecycle.providerUpdate.scheduled ? <ScheduleOutlined /> : <UpgradeOutlined />}
            dot="accent"
            text={
              lifecycle.providerUpdate.scheduled ? "Queued" : lifecycle.providerUpdate.version
            }
            label={
              lifecycle.providerUpdate.scheduled
                ? `Provider update to ${lifecycle.providerUpdate.version} scheduled`
                : `Update Provider to ${lifecycle.providerUpdate.version}`
            }
            shortcut="␣TN"
            scope="global"
            inScope={lifecycle.providerUpdate.inScope ?? inScope}
            active={lifecycle.providerUpdate.scheduled}
            onClick={() => lifecycle.providerUpdate?.open()}
          />
        </Box>
        </ServiceGate>
      )}
    </>
  );
}

function ContextManagementControls({
  sessionId,
  lifecycle,
  inScope,
}: {
  sessionId: string | undefined;
  lifecycle?: ConversationLifecycle | undefined;
  inScope: boolean;
}) {
  const compact = lifecycle?.compact;
  const row = useSessionMeta(sessionId);
  const percent = compactContextPercent(compact);
  return (
    <Box
      role="group"
      aria-label="Context management"
      data-dock-context-management
      onClickCapture={guardToolbarClick}
      sx={{
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        gap: uiSize(3),
        flexWrap: "wrap",
        maxWidth: "100%",
      }}
    >
      <ServiceGate fn="session.compact" session={sessionId} offers={row}>
      <Box data-dock-action="compact" sx={{ display: "flex" }}>
        <DockAction
          icon={
            percent === undefined ? (
              <Compress />
            ) : (
              <Progress variant="ring" value={percent} size={14} />
            )
          }
          text={
            <Box
              component="span"
              sx={{
                display: "inline-block",
                minWidth: "4ch",
                textAlign: "right",
                fontVariantNumeric: "tabular-nums",
              }}
            >
              {percent === undefined ? "—" : `${percent}%`}
            </Box>
          }
          label={compact?.title ?? "Compact conversation"}
          shortcut={desktopShortcutCaps(DESKTOP_SHORTCUTS.compact).join(" ")}
          scope="global"
          inScope={compact?.inScope ?? inScope}
          disabled={!compact || compact.running}
          onClick={() => compact?.open()}
        />
      </Box>
      </ServiceGate>
      <ServiceGate fn="session.clear" session={sessionId} offers={row}>
      <Box data-dock-action="clear" sx={{ display: "flex" }}>
        <DockAction
          icon={<CleaningServicesOutlined />}
          label="Clear conversation · start with a fresh context"
          shortcut={desktopShortcutCaps(DESKTOP_SHORTCUTS.clear).join(" ")}
          // The chord belongs to both the reader and its bound Prompt.
          scope="global"
          inScope={lifecycle?.clear?.inScope ?? inScope}
          disabled={!lifecycle?.clear}
          onClick={() => lifecycle?.clear?.open()}
        />
      </Box>
      </ServiceGate>
    </Box>
  );
}

function ViewControls({
  sessionId,
  projection,
  inScope,
  paneFocused,
  onToggleProjection,
  onOpenBranches,
}: {
  sessionId: string | undefined;
  projection: TranscriptProjection;
  inScope: boolean;
  paneFocused: boolean;
  onToggleProjection: () => void;
  onOpenBranches?: (() => void) | undefined;
}) {
  const history = projection === "history";
  return (
    <>
      <ServiceGate fn="conversation.pages" session={sessionId}>
      <Box data-desktop-conversation-projection={projection} sx={{ display: "flex" }}>
        <DockAction
          label={history ? "Switch to Explore view" : "Switch to History view"}
          icon={history ? <AutoStoriesOutlined /> : <HistoryOutlined />}
          shortcut="V"
          active={!history}
          inScope={inScope}
          onClick={onToggleProjection}
        />
      </Box>
      </ServiceGate>
      <ServiceGate fn="conversation.branches" session={sessionId}>
      <Box data-desktop-branch-switcher="" sx={{ display: "flex" }}>
        <DockAction
          label="Branches & lineage"
          icon={<GitForkIcon />}
          shortcut="T"
          inScope={paneFocused}
          disabled={!onOpenBranches}
          onClick={() => onOpenBranches?.()}
        />
      </Box>
      </ServiceGate>
    </>
  );
}

const MAX_UNREAD = "99+";

/** Between the arrow and its key. The slot always has the width of the widest
 * count, so no control in the row moves when a count appears or grows. */
function UnreadCount({ count }: { count: number }) {
  return (
    <Box
      component="span"
      sx={{
        display: "inline-grid",
        justifyItems: "center",
        fontVariantNumeric: "tabular-nums",
        "&::after": { content: `"${MAX_UNREAD}"`, height: 0, visibility: "hidden" },
      }}
    >
      {count > 0 && <span data-reader-new-count="">{count > 99 ? MAX_UNREAD : count}</span>}
    </Box>
  );
}

function FollowControl({
  following,
  newCount,
  paneId,
  inScope,
  onClick,
}: {
  following: boolean;
  newCount: number;
  paneId?: PaneSlotId | undefined;
  inScope: boolean;
  onClick: () => void;
}) {
  const label = following
    ? "Stay here (hold auto-follow)"
    : newCount
      ? `Jump to latest (${newCount} new)`
      : "Jump to latest";
  return (
    <Box
      data-cockpit-follow={paneId}
      data-ui-follow-state={following ? "following" : "held"}
      data-reader-follow-controls=""
      sx={{ display: "flex" }}
    >
      <DockAction
        icon={following ? <PushPinOutlined /> : <ArrowDownwardOutlined />}
        text={<UnreadCount count={following ? 0 : newCount} />}
        label={label}
        shortcut={following ? "F" : "G"}
        inScope={inScope}
        active={!following}
        onClick={onClick}
      />
    </Box>
  );
}

function useDockCommands(
  paneFocused: boolean,
  messages: readonly TranscriptMessage[],
  onOpenBranches: (() => void) | undefined,
  setJumpOpen: (update: (open: boolean) => boolean) => void,
) {
  const register = useContext(DesktopCommandContext)?.register;
  const live = useRef({ messages, onOpenBranches });
  live.current = { messages, onOpenBranches };
  useEffect(() => {
    if (!paneFocused || !register) return;
    const jump = register({
      id: "conversation.reader.jump",
      title: "Jump to message",
      shortcut: "M",
      group: "Conversation",
      contexts: ["conversation"],
      regions: ["conversation.transcript"],
      when: () => live.current.messages.length > 0,
      run: () => setJumpOpen((open) => !open),
    });
    const search = register({
      id: "conversation.reader.search",
      title: "Jump to message (search)",
      shortcut: "/",
      group: "Conversation",
      contexts: ["conversation"],
      regions: ["conversation.transcript"],
      when: () => live.current.messages.length > 0,
      run: () => setJumpOpen((open) => !open),
    });
    const branches = register({
      id: "conversation.reader.branches",
      title: "Branches & lineage",
      shortcut: "T",
      group: "Conversation",
      contexts: ["conversation"],
      regions: ["conversation.transcript"],
      when: () => !!live.current.onOpenBranches,
      run: () => live.current.onOpenBranches?.(),
    });
    return () => {
      jump();
      search();
      branches();
    };
  }, [paneFocused, register, setJumpOpen]);
}

/** Every session switch mounts a new reader and bar. They start at the size the
 * previous bar had: one frame at the constant fallback, until the observer
 * answers, moved the whole transcript down and up again. */
let lastDockClearance: string | null = null;

function useDockClearance(hostRef: React.RefObject<HTMLDivElement | null>) {
  useLayoutEffect(() => {
    const host = hostRef.current;
    const bar = host?.querySelector<HTMLElement>("[data-ui-pane-control-dock-main]");
    const reader = host?.closest<HTMLElement>("[data-ui-conversation-reader]");
    if (!host || !bar || !reader || typeof ResizeObserver !== "function") return;
    let previous = -1;
    let frame = 0;
    let blockSize: number | null = null;
    // Coalesce CSS-variable writes onto the next animation frame so layout
    // feedback on the ancestor reader never triggers a WebKit ResizeObserver loop.
    const apply = () => {
      frame = 0;
      if (blockSize === null) return;
      const height = Math.round(
        blockSize + (Number.parseFloat(getComputedStyle(host).paddingBottom) || 0),
      );
      if (height === previous) return;
      previous = height;
      host.style.setProperty("--matrix-pane-dock-overlay-bottom", `${height + 6}px`);
      lastDockClearance = `${height + 8}px`;
      reader.style.setProperty("--matrix-dock-clearance", lastDockClearance);
      reader
        .closest<HTMLElement>(`[${APPROVAL_HOST_ATTRIBUTE}]`)
        ?.style.setProperty(APPROVAL_BOTTOM, lastDockClearance);
    };
    if (lastDockClearance) {
      reader.style.setProperty("--matrix-dock-clearance", lastDockClearance);
    }
    const observer = new ResizeObserver(([entry]) => {
      if (!entry) return;
      blockSize = entry.borderBoxSize?.[0]?.blockSize ?? entry.contentRect.height;
      if (!frame) frame = requestAnimationFrame(apply);
    });
    observer.observe(bar, { box: "border-box" });
    return () => {
      if (frame) cancelAnimationFrame(frame);
      observer.disconnect();
      reader.style.removeProperty("--matrix-dock-clearance");
    };
  }, [hostRef]);
}

export function FollowBar({
  sessionId,
  following,
  newCount,
  onClick,
  paneId,
  inScope = true,
  paneFocused = inScope,
  cursor,
  messages,
  onMessageAction,
  onClearCursor,
  onJump,
  projection,
  onToggleProjection,
  onOpenBranches,
  lifecycle,
  densityOverride,
}: {
  following: boolean;
  paneId?: PaneSlotId | undefined;
  newCount: number;
  onClick: () => void;
  inScope?: boolean | undefined;
  paneFocused?: boolean | undefined;
  cursor: ReaderMessageCursor | null;
  messages: readonly TranscriptMessage[];
  onMessageAction: (action: ReaderMessageAction) => void;
  onClearCursor: () => void;
  onJump: (key: string) => void;
  projection: TranscriptProjection;
  onToggleProjection: () => void;
  onOpenBranches?: (() => void) | undefined;
  lifecycle?: ConversationLifecycle | undefined;
  sessionId?: string | undefined;
  densityOverride?: DockDensity | undefined;
}) {
  const [jumpOpen, setJumpOpen] = useState(false);
  const topLayer = useContext(DesktopExclusiveLayerContext);
  const hostRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const jumpId = useId();
  const density = useDockDensity(hostRef, densityOverride);
  const wrapped = cursor !== null && density !== "full";
  useDockClearance(hostRef);
  const dismissJump = (restoreFocus: boolean) => {
    setJumpOpen(false);
    if (restoreFocus) triggerRef.current?.focus({ preventScroll: true });
  };
  useDockCommands(paneFocused, messages, heldReason("conversation.branches", sessionId) ? undefined : onOpenBranches, setJumpOpen);
  const actionsRef = useRef({ onClick, onToggleProjection, onOpenBranches, onMessageAction, onClearCursor });
  actionsRef.current = { onClick, onToggleProjection, onOpenBranches, onMessageAction, onClearCursor };
  const hasBranches = Boolean(onOpenBranches);
  const dockLive = !jumpOpen && topLayer === null;
  const totalMessages = messages.length;
  // Streaming chunks update `messages` every 60ms without changing dock state;
  // memoizing the control bar prevents re-rendering 7 DockActions + Keycaps per chunk.
  const dockChildren = useMemo(() => (
    <KeyLayerGate live={dockLive}>
      {sessionId && <DesktopBtwButton id={sessionId} />}
      <MessageJumpTrigger id={jumpId} triggerRef={triggerRef} open={jumpOpen} index={cursor?.index} total={totalMessages} inScope={inScope} onClick={() => setJumpOpen((open) => !open)} />
      <PaneControlDockDivider />
      {cursor && <MessageFocusActions sessionId={sessionId} cursor={cursor} inScope={inScope} onMessageAction={(a) => actionsRef.current.onMessageAction(a)} onClearCursor={() => actionsRef.current.onClearCursor()} />}
      {cursor && !wrapped && <PaneControlDockDivider />}
      <ViewControls sessionId={sessionId} projection={projection} inScope={inScope} paneFocused={paneFocused} onToggleProjection={() => actionsRef.current.onToggleProjection()} onOpenBranches={hasBranches ? () => actionsRef.current.onOpenBranches?.() : undefined} />
      <PaneControlDockDivider />
      <FollowControl following={following} newCount={newCount} paneId={paneId} inScope={inScope} onClick={() => actionsRef.current.onClick()} />
      <LifecycleControls sessionId={sessionId} lifecycle={lifecycle} inScope={inScope} />
    </KeyLayerGate>
  ), [dockLive, sessionId, jumpId, jumpOpen, cursor, totalMessages, inScope, wrapped, projection, paneFocused, hasBranches, following, newCount, paneId, lifecycle]);
  return (
    <Box
      sx={{
        position: "absolute",
        inset: 0,
        pointerEvents: "none",
        "& [data-ui-pane-control-dock-main]": {
          height: "auto",
          overflow: "visible",
          flexWrap: "wrap",
          justifyContent: "center",
        },
        "& [data-reader-cursor-controls]": {
          flexWrap: "wrap",
          justifyContent: "center",
          maxWidth: "100%",
          flexBasis: wrapped ? "100%" : "auto",
          order: wrapped ? 1 : 0,
        },
      }}
    >
      <PaneControlDock
        hostRef={hostRef}
        density={density}
        // The loaded history settles the message counter's width.
        centerKey={`${density}|${cursor ? "cursor" : ""}|${totalMessages > 0 ? "loaded" : ""}`}
        overlay={
          jumpOpen ? (
            <KeyLayerGate live={topLayer === null || topLayer.id === jumpId}>
              <KeyScope focused>
                <MessageJumpPopover
                  id={jumpId}
                  messages={messages}
                  currentKey={cursor?.key}
                  triggerRef={triggerRef}
                  onDismiss={dismissJump}
                  onSelect={(key) => {
                    dismissJump(false);
                    onJump(key);
                  }}
                />
              </KeyScope>
            </KeyLayerGate>
          ) : null
        }
      >
        {dockChildren}
      </PaneControlDock>
    </Box>
  );
}
