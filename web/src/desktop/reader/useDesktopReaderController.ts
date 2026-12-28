import { heldReason } from "../../service/serviceFunctions";
import {
  type RefObject,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { derive, type RenderItem } from "../../derive";
import { subscribeConversationClear } from "../../conversationClearance";
import {
  captureTranscriptViewportAnchor,
  followExploreTail,
  resolveProjectionAnchor,
  useExploreAtTail,
  setTranscriptProjection,
  useExploreSessionState,
  type TranscriptProjection,
} from "../../explore/exploreStore";
import { requestStickToBottom, setSticky, useSticky } from "../../stickyStore";
import type { TranscriptProps } from "../../Transcript";
import type { DesktopMessageJumpRequest } from "../../transcript/transcriptScrollListeners";
import { DesktopCommandContext } from "../commands/commandRegistryStore";
import { useOptionalDesktopWorkspace } from "../DesktopWorkspaceController";
import { useOptionalStage } from "../tiling/stageContext";
import { useOptionalAgentsGroup } from "../tiling/agentsContext";
import type { PaneSlotId } from "../stage/tilingStore";
import type { DesktopCommand } from "../commands/desktopCommandHelpers";
import {
  inOwnKeysRegion,
  isEditableTarget,
  isKeyOwnedElsewhere,
} from "../commands/desktopKeyOwnership";
import { DesktopExclusiveLayerContext } from "../commands/desktopLayerState";
import { useTranscriptVimSelect } from "./useTranscriptVimSelect";
import { useDesktopLeaderOptional } from "../commands/leaderContext";
import { shortcutKey } from "../commands/imeShortcut";
import { isInteractiveControl } from "../commands/modalGuard";
import { invokeRegisteredMessageCopy } from "../../messageCopyRegistry";
import { invokeContextDockAction } from "../../ui/primitives/layerT/contextDockHosts";
import { useSettledState } from "../../settledState";
import { notify } from "../../store";
import type { TranscriptMessage } from "./MessageJumpPopover";
import { OPEN_MESSAGE_DOCUMENT } from "./messageDocumentAction";
import {
  ROW,
  READER_ROWS,
  isReaderRow,
  compactContextPercent,
  itemCapabilities,
  messageRow,
  nearestVisibleMessage,
  openResource,
  transcriptScroller,
  type ReaderItemCapabilities,
  type ReaderMessageAction,
  type ReaderMessageCursor,
} from "./readerDomHelpers";

export { compactContextPercent, type ReaderMessageAction, type ReaderMessageCursor };

/** There is no implicit viewport cursor. Only a deliberate selection key
 * may project the row's real, currently available actions into the dock. */
export function readerCursorForKey(
  sessionId: string,
  items: readonly RenderItem[],
  messages: readonly TranscriptMessage[],
  key: string | null,
  capabilities: ReaderItemCapabilities,
  hasMessageAction: boolean,
): ReaderMessageCursor | null {
  const item = key === null ? undefined : items.find((candidate) => candidate.key === key);
  if (!item) return null;
  const actions: ReaderMessageAction[] = [];
  if (capabilities.copy) actions.push("y", "Y");
  if (capabilities.fork) actions.push("B");
  if (capabilities.pin) actions.push("P");
  if (
    item.kind === "message" &&
    (hasMessageAction || item.chunks.some((chunk) => chunk.type === "text" && chunk.text.trim()))
  )
    actions.push("L");
  if (capabilities.resource) actions.push("o");
  const ordinal = messages.findIndex((message) => message.key === item.key);
  return {
    id: `${sessionId}:${item.key}`,
    key: item.key,
    index: ordinal < 0 ? undefined : ordinal + 1,
    total: messages.length,
    actions,
  };
}

type FocusDelta = -1 | 0 | 1;
type ReaderFocusKeyAction =
  | { kind: "focus"; delta: FocusDelta; messagesOnly: boolean }
  | { kind: "prefix" | "agent"; delta: -1 | 1 }
  | { kind: "copy"; action: "y" | "Y" }
  | { kind: "clear" };

export function readerFocusKeyAction(
  event: KeyboardEvent,
  focused: boolean,
  prefix: -1 | 1 | null,
): ReaderFocusKeyAction | null {
  const key = shortcutKey(event);
  if (key === null || event.ctrlKey || event.metaKey || event.altKey) return null;
  if (prefix !== null && key.toLowerCase() === "m")
    return { kind: "focus", delta: prefix, messagesOnly: true };
  if (prefix !== null && key.toLowerCase() === "g") return { kind: "agent", delta: prefix };
  if (!event.shiftKey && (key === "[" || key === "]"))
    return { kind: "prefix", delta: key === "[" ? -1 : 1 };
  if (key === "J" || key === "K")
    return { kind: "focus", delta: key === "J" ? 1 : -1, messagesOnly: true };
  if (focused && (key === "j" || key === "k"))
    return { kind: "focus", delta: key === "j" ? 1 : -1, messagesOnly: false };
  if (!focused && key === "Enter" && !event.shiftKey)
    return { kind: "focus", delta: 0, messagesOnly: true };
  if (focused && key === "Escape" && !event.shiftKey) return { kind: "clear" };
  if (key === "y" || key === "Y") return { kind: "copy", action: key };
  return null;
}

/** All motion uses canonical chronology, not the column-reverse DOM order.
 * In reading state, the first explicit motion acquires the visible message. */
export function readerFocusTarget(
  items: readonly RenderItem[],
  currentKey: string | null,
  nearestKey: string | null,
  delta: FocusDelta,
  messagesOnly: boolean,
): string | null {
  if (currentKey === null || delta === 0) return nearestKey;
  const current = items.findIndex((item) => item.key === currentKey);
  if (current < 0) return nearestKey;
  for (let index = current + delta; index >= 0 && index < items.length; index += delta) {
    const item = items[index]!;
    if (!messagesOnly || item.kind === "message") return item.key;
  }
  return currentKey;
}

function readerStepTarget(
  root: HTMLElement | null,
  items: readonly RenderItem[],
  key: string | null,
  delta: FocusDelta,
  messagesOnly: boolean,
) {
  // Non-message cards can be selected and stepped when actually rendered;
  // skip structural, hidden or not-yet-rendered rows in the canonical log.
  const mounted = messagesOnly
    ? null
    : new Set(
        [...(transcriptScroller(root)?.querySelectorAll<HTMLElement>(READER_ROWS) ?? [])]
          .filter((row) => row.childElementCount > 0)
          .map((row) => row.dataset.key),
      );
  const navigable = mounted
    ? items.filter((item) => item.kind === "message" || mounted.has(item.key))
    : items;
  return readerFocusTarget(
    navigable,
    key,
    key === null ? nearestVisibleMessage(root, delta) : null,
    delta,
    messagesOnly,
  );
}

function sameCursor(left: ReaderMessageCursor | null, right: ReaderMessageCursor | null): boolean {
  return (
    left?.id === right?.id &&
    left?.index === right?.index &&
    left?.total === right?.total &&
    left?.actions.join(",") === right?.actions.join(",")
  );
}

interface MessageCursorOptions {
  root: RefObject<HTMLDivElement | null>;
  sessionId: string;
  items: readonly RenderItem[];
  messages: readonly TranscriptMessage[];
  projection: TranscriptProjection;
  followTailRequested: boolean;
  inScope: boolean;
  hasMessageAction: boolean;
}

function cursorForRow(options: MessageCursorOptions, key: string | null, row: HTMLElement | null) {
  return readerCursorForKey(
    options.sessionId,
    options.items,
    options.messages,
    key,
    itemCapabilities(row),
    options.hasMessageAction,
  );
}

export function focusPointerRow(row: HTMLElement, preserveControlFocus = false): void {
  if (!preserveControlFocus) row.focus({ preventScroll: true });
}

function revealFocusedRow(row: HTMLElement, preserveControlFocus = false) {
  focusPointerRow(row, preserveControlFocus);
  row.scrollIntoView({ block: "nearest", inline: "nearest", behavior: "auto" });
}

function useMessageCursor(options: MessageCursorOptions) {
  const { root, sessionId, items, inScope, hasMessageAction } = options;
  const [cursor, setCursor] = useState<ReaderMessageCursor | null>(null);
  const [messageJump, setMessageJump] = useState<DesktopMessageJumpRequest>();
  const cursorRef = useRef<ReaderMessageCursor | null>(null);
  const pending = useRef<DesktopMessageJumpRequest | undefined>(undefined);
  const marked = useRef<HTMLElement | null>(null);
  const live = useRef(options);
  live.current = options;
  const publish = useCallback((next: ReaderMessageCursor | null, row: HTMLElement | null) => {
    if (marked.current !== row) {
      marked.current?.removeAttribute("data-reader-focused-message");
      row?.setAttribute("data-reader-focused-message", "true");
      marked.current = row;
    }
    cursorRef.current = next;
    setCursor((previous) => (sameCursor(previous, next) ? previous : next));
  }, []);
  const cancelJump = useCallback(() => {
    if (pending.current)
      transcriptScroller(root.current)?.dispatchEvent(
        new CustomEvent("cowboy:desktop-transcript-nav", {
          detail: { action: "cancel-message-jump", request: pending.current },
        }),
      );
    pending.current = undefined;
    setMessageJump(undefined);
  }, [root]);
  const clearCursor = useCallback(
    (restoreFocus = true) => {
      cancelJump();
      publish(null, null);
      if (restoreFocus) root.current?.focus({ preventScroll: true });
    },
    [cancelJump, publish, root],
  );
  const refresh = useCallback(() => {
    if (!cursorRef.current) return;
    const { key, id } = cursorRef.current;
    const row = messageRow(root.current, key);
    const next = cursorForRow(live.current, key, row);
    if (!next || next.id !== id || (!row && pending.current?.key !== key)) {
      clearCursor(false);
      return;
    }
    publish(next, row);
  }, [root, clearCursor, publish]);
  const focusItem = useCallback(
    (key: string, pointer?: { preserveControlFocus: boolean }) => {
      const options = live.current;
      const row = messageRow(root.current, key);
      const next = cursorForRow(options, key, row);
      if (!next) return;
      cancelJump();
      setSticky(options.sessionId, false);
      publish(next, row);
      if (options.projection === "explore" && (!row || options.followTailRequested)) {
        // Selecting an item also supersedes an unresolved follow-tail
        // request; a late page-index response cannot whisk it away.
        setTranscriptProjection(options.sessionId, "explore", key);
      }
      if (row && pointer) {
        // Pointer clicks target text or controls already under the cursor.
        // Never scroll the viewport or dispatch a message jump here: for rows
        // taller than the viewport or partially clipped at an edge,
        // scrollIntoView jumps the page away from the cursor and breaks
        // double/triple-click selection.
        focusPointerRow(row, pointer.preserveControlFocus);
        return;
      }
      // The native loaded-history jump owns the detached scroll anchor as well
      // as recycled rows/Explore page changes. Even a mounted keyboard target
      // needs that handoff: otherwise the next streamed token could restore
      // the previous reading anchor and move the focused row off screen.
      const request: DesktopMessageJumpRequest = {
        key,
        onSettled: () => {
          if (pending.current !== request) return;
          cancelJump();
          const mounted = messageRow(root.current, key);
          if (mounted) {
            revealFocusedRow(mounted);
            refresh();
          } else clearCursor();
        },
      };
      pending.current = request;
      setMessageJump(request);
    },
    [root, cancelJump, publish, refresh, clearCursor],
  );

  useLayoutEffect(() => {
    if (!inScope && cursorRef.current) clearCursor(false);
    else refresh();
  }, [inScope, sessionId, items, hasMessageAction, cursor?.key, clearCursor, refresh]);
  useEffect(
    () =>
      subscribeConversationClear((id) => {
        if (id === sessionId && cursorRef.current) clearCursor(false);
      }),
    [sessionId, clearCursor],
  );
  useLayoutEffect(() => {
    const el = root.current;
    if (!cursor || !el) return;
    let frame = 0;
    const observer = new MutationObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(refresh);
    });
    observer.observe(el, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ["data-message-copy-id", "data-ui-context-dock-keys", "disabled", "aria-disabled", "hidden", "href"],
    });
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
    };
    // Only an explicit cursor needs DOM reconciliation. Streaming and
    // reading without one do not scan or observe the message rows.
  }, [root, cursor?.id, refresh]);
  useLayoutEffect(
    () => () => {
      marked.current?.removeAttribute("data-reader-focused-message");
      pending.current = undefined;
    },
    [],
  );

  const step = (delta: FocusDelta, messagesOnly: boolean) => {
    const next = readerStepTarget(
      root.current,
      items,
      cursorRef.current?.key ?? null,
      delta,
      messagesOnly,
    );
    if (next !== null && next !== cursorRef.current?.key) focusItem(next);
  };
  return { cursor, cursorRef, clearCursor, focusItem, step, messageJump, pending, cancelJump };
}

type MessageFocus = ReturnType<typeof useMessageCursor>;

/** Desktop's central reader router already dispatches these motions to the
 * local scroller. Reinterpret line keys only with explicit item focus; page
 * motions still belong to the native transcript viewport. */
function useReaderNavigation(
  root: RefObject<HTMLDivElement | null>,
  focus: MessageFocus,
  sessionId: string,
  projection: TranscriptProjection,
  following: boolean,
  handleVimNavigation: (action: string | undefined) => boolean,
) {
  const live = useRef({ focus, sessionId, projection, following, handleVimNavigation });
  live.current = { focus, sessionId, projection, following, handleVimNavigation };
  useLayoutEffect(() => {
    const el = root.current;
    if (!el) return;
    const onNavigate = (event: Event) => {
      const scroller = transcriptScroller(root.current);
      if (!scroller || event.target !== scroller) return;
      const action = (event as CustomEvent<{ action: string }>).detail?.action;
      const { focus, sessionId, projection, following, handleVimNavigation } = live.current;
      if (handleVimNavigation(action)) {
        event.stopImmediatePropagation();
        return;
      }
      if (focus.cursorRef.current && (action === "line-down" || action === "line-up")) {
        event.stopImmediatePropagation();
        focus.step(action === "line-down" ? 1 : -1, false);
        return;
      }
      const latest = action === "latest" || (action === "toggle-following" && !following);
      if (focus.cursorRef.current && (latest || action === "oldest")) focus.clearCursor();
      if (latest && projection === "explore") {
        event.stopImmediatePropagation();
        followExploreTail(sessionId);
        requestStickToBottom(sessionId);
        return;
      }
      if (action?.startsWith("line-") || action?.includes("page-")) {
        // Explicit viewport motion supersedes an unsettled jump, not an
        // already-mounted item cursor.
        if (focus.pending.current) {
          if (messageRow(root.current, focus.pending.current.key)) focus.cancelJump();
          else focus.clearCursor(false);
        }
        // The scroll engine owns distance, stick/detach and telemetry. Make
        // just this user-requested motion smooth, not its streaming/anchor
        // corrections (which deliberately use behavior: auto).
        const previous = scroller.style.scrollBehavior;
        if (
          previous !== "smooth" &&
          !globalThis.matchMedia("(prefers-reduced-motion: reduce)").matches
        ) {
          scroller.style.scrollBehavior = "smooth";
          queueMicrotask(() => {
            scroller.style.scrollBehavior = previous;
          });
        }
      }
    };
    el.addEventListener("cowboy:desktop-transcript-nav", onNavigate, true);
    return () => el.removeEventListener("cowboy:desktop-transcript-nav", onNavigate, true);
  }, [root]);
}

/** The bracket chord and the two focus states belong to this reader, not
 * to the nearby editor, another split pane, or an exclusive picker. */
function useReaderFocusKeys(
  root: RefObject<HTMLDivElement | null>,
  focus: MessageFocus,
  inScope: boolean,
  act: (action: ReaderMessageAction) => void,
) {
  const agents = useOptionalAgentsGroup();
  const leader = useDesktopLeaderOptional();
  const [prefix, setPrefix] = useState<-1 | 1 | null>(null);
  useEffect(() => {
    if (!inScope || leader?.armed) setPrefix(null);
  }, [inScope, leader?.armed]);
  useEffect(() => {
    if (prefix === null) return;
    const timer = setTimeout(() => setPrefix(null), 900);
    return () => clearTimeout(timer);
  }, [prefix]);
  const keyClaims = ["v Enter [ ] J K y Y", focus.cursor && "Esc", prefix !== null && "m M g G"]
    .filter(Boolean)
    .join(" ");
  const onKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    const native = event.nativeEvent;
    const key = shortcutKey(native);
    const action = readerFocusKeyAction(native, focus.cursorRef.current !== null, prefix);
    if (
      !inScope ||
      leader?.armed ||
      (event.defaultPrevented && key !== "Escape") ||
      !action ||
      key === null ||
      inOwnKeysRegion(native.target, root.current) ||
      isKeyOwnedElsewhere(native, {
        owner: root.current,
        appLevelKey: key,
        yieldChordsInText: true,
      }) ||
      (key === "Enter" && isInteractiveControl(native.target))
    ) {
      if (prefix !== null) setPrefix(null);
      return;
    }
    if (prefix !== null && action.kind !== "prefix") setPrefix(null);
    event.preventDefault();
    event.stopPropagation();
    if (event.repeat && (action.kind !== "focus" || action.delta === 0)) return;
    if (action.kind === "prefix") setPrefix(action.delta);
    else if (action.kind === "agent") agents?.step(action.delta);
    else if (action.kind === "clear") focus.clearCursor();
    else if (action.kind === "copy") act(action.action);
    else if (action.kind === "focus") focus.step(action.delta, action.messagesOnly);
  };
  return {
    keyClaims,
    onKeyDown,
    resetPrefix: () => setPrefix(null),
  };
}

function heldMessageAction(action: ReaderMessageAction, sessionId: string): boolean {
  const fn = action === "B" ? "message.fork" : action === "P" ? "message.pin" : action === "L" ? "message.document" : null;
  return fn !== null && heldReason(fn, sessionId) !== undefined;
}

function useReaderMessageActions(
  sessionId: string,
  focus: MessageFocus,
  root: RefObject<HTMLDivElement | null>,
  messages: readonly TranscriptMessage[],
  onMessageAction: ((id: string, action: "L" | "o") => void) | undefined,
  onOpenMessageDocument: ((id: string) => void) | undefined,
) {
  const [documentText, setDocumentText] = useState<string | null>(null);
  const documentInputs = useRef({ messages, onMessageAction, onOpenMessageDocument });
  documentInputs.current = { messages, onMessageAction, onOpenMessageDocument };
  // Stable across streaming/cursor changes: row context never invalidates
  // every memoized message just because its sibling became focused.
  const openMessageAsDocument = useCallback((id: string, key: string) => {
    const { messages, onMessageAction, onOpenMessageDocument } = documentInputs.current;
    if (onOpenMessageDocument) onOpenMessageDocument(id);
    else if (onMessageAction) onMessageAction(id, "L");
    else {
      const message = messages.find((item) => item.key === key);
      if (message)
        setDocumentText(message.chunks.flatMap((chunk) => (chunk.type === "text" ? [chunk.text] : [])).join(""));
    }
  }, []);
  const act = (action: ReaderMessageAction) => {
    const cursor = focus.cursorRef.current;
    if (!cursor?.actions.includes(action) || heldMessageAction(action, sessionId)) return;
    const row = messageRow(root.current, cursor.key);
    if (action === "y" || action === "Y") {
      const mode = action === "y" ? "rich" : "markdown";
      void invokeRegisteredMessageCopy(cursor.id, mode).then((ok) => {
        if (ok)
          notify(mode === "markdown" ? "Copied message as Markdown" : "Copied message", "info");
      });
    } else if (action === "B" || action === "P") {
      if (row) invokeContextDockAction(row, action);
    } else if (action === "o") {
      const resource = openResource(row);
      if (resource) {
        if (onMessageAction && cursor.index !== undefined) onMessageAction(cursor.id, action);
        else resource.click();
      }
    } else openMessageAsDocument(cursor.id, cursor.key);
  };
  return { act, openMessageAsDocument, documentText, closeMessageDocument: () => setDocumentText(null) };
}

export function shouldFocusReaderItemOnClick(
  event: Pick<
    React.MouseEvent,
    | "defaultPrevented"
    | "button"
    | "detail"
    | "metaKey"
    | "ctrlKey"
    | "altKey"
    | "shiftKey"
    | "clientX"
    | "clientY"
    | "target"
  >,
  origin: { x: number; y: number } | null,
  selectedText: string,
): boolean {
  return !(
    event.defaultPrevented ||
    event.button !== 0 ||
    event.detail > 1 ||
    event.metaKey ||
    event.ctrlKey ||
    event.altKey ||
    event.shiftKey ||
    (event.detail > 0 &&
      origin &&
      Math.hypot(event.clientX - origin.x, event.clientY - origin.y) > 5) ||
    selectedText.length > 0 ||
    isEditableTarget(event.target)
  );
}

function useReaderPointerFocus(
  root: RefObject<HTMLDivElement | null>,
  focusItem: MessageFocus["focusItem"],
  resetPrefix: () => void,
) {
  const start = useRef<{ x: number; y: number } | null>(null);
  const onPointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    resetPrefix();
    start.current = event.button === 0 ? { x: event.clientX, y: event.clientY } : null;
  };
  const onItemClick = (event: React.MouseEvent<HTMLDivElement>) => {
    const origin = start.current;
    start.current = null;
    if (!shouldFocusReaderItemOnClick(event, origin, window.getSelection()?.toString() ?? ""))
      return;
    if (!(event.target instanceof Element)) return;
    const row = event.target.closest<HTMLElement>(ROW);
    if (!isReaderRow(row, transcriptScroller(root.current))) return;
    if (row?.dataset.key)
      focusItem(row.dataset.key, { preserveControlFocus: isInteractiveControl(event.target) });
  };
  return { onPointerDown, onItemClick };
}

export function useDesktopReaderController(
  props: TranscriptProps,
  onMessageAction?: (id: string, action: "L" | "o") => void,
  paneId?: PaneSlotId,
  onOpenMessageDocument?: (id: string) => void,
) {
  const root = useRef<HTMLDivElement>(null);
  const stage = useOptionalStage();
  const focused = !stage || stage.state.focusedPaneId === paneId;
  const workspace = useOptionalDesktopWorkspace();
  const inScope = focused && (!workspace || workspace.focusedRegion === "conversation.transcript");
  const sticky = useSticky(props.sessionId);
  const exploreAtTail = useExploreAtTail(props.sessionId);
  const { projection, transitionAnchorKey, followTailRequested } = useExploreSessionState(
    props.sessionId,
  );
  const items = useMemo(() => derive(props.timeline), [props.timeline]);
  const messages = useMemo(() => items.filter((item) => item.kind === "message"), [items]);
  const focus = useMessageCursor({
    root,
    sessionId: props.sessionId,
    items,
    messages,
    projection,
    followTailRequested,
    inScope,
    hasMessageAction: onMessageAction !== undefined,
  });
  const following = focus.cursor === null && sticky && (projection === "history" || exploreAtTail);
  const heldAt = useRef(new Set(messages.map((item) => item.key)));
  const [newCount, setNewCount] = useSettledState(0);
  useEffect(() => {
    if (following) heldAt.current = new Set(messages.map((item) => item.key));
    setNewCount(following ? 0 : messages.filter((item) => !heldAt.current.has(item.key)).length);
  }, [following, messages]);
  useLayoutEffect(() => {
    // Page motion or magnetic settle at the live edge must not implicitly
    // resume streaming while the reader is still focused on an item.
    if (focus.cursorRef.current && sticky) setSticky(props.sessionId, false);
  }, [focus.cursor?.id, focus.cursorRef, sticky, props.sessionId]);
  useLayoutEffect(() => {
    if (projection !== "explore" || !exploreAtTail || !followTailRequested) return;
    // An Explore tail jump can replace the scroller. Re-enable following on
    // the newly committed local tail as well, even while its index is loading.
    const frame = requestAnimationFrame(() => {
      if (!focus.cursorRef.current && transcriptScroller(root.current))
        requestStickToBottom(props.sessionId);
    });
    return () => cancelAnimationFrame(frame);
  }, [projection, exploreAtTail, followTailRequested, focus.cursorRef, props.sessionId]);
  const layer = useContext(DesktopExclusiveLayerContext);
  const leader = useDesktopLeaderOptional();
  const vim = useTranscriptVimSelect({
    root,
    sessionId: props.sessionId,
    projection,
    inScope:
      inScope && (!workspace || (workspace.mode === "normal" && workspace.selectedSplitter === null)),
    layerLive: layer === null,
    leaderArmed: leader?.armed ?? false,
    cursorKey: () => focus.cursorRef.current?.key ?? null,
    acquire: (key) => focus.focusItem(key, { preserveControlFocus: true }),
  });
  useReaderNavigation(root, focus, props.sessionId, projection, following, vim.handleNavigation);
  const { act, openMessageAsDocument, documentText, closeMessageDocument } = useReaderMessageActions(
    props.sessionId,
    focus,
    root,
    messages,
    onMessageAction,
    onOpenMessageDocument,
  );
  const keys = useReaderFocusKeys(root, focus, inScope, act);
  const pointer = useReaderPointerFocus(root, focus.focusItem, keys.resetPrefix);
  const navigate = (action: string) => {
    const scroller = transcriptScroller(root.current);
    if (scroller)
      scroller.dispatchEvent(
        new CustomEvent("cowboy:desktop-transcript-nav", { detail: { action } }),
      );
    else if (action === "latest" || (action === "toggle-following" && !following)) {
      focus.clearCursor();
      if (projection === "explore") followExploreTail(props.sessionId);
      requestStickToBottom(props.sessionId);
    } else if (action === "toggle-following") setSticky(props.sessionId, false);
  };
  const changeProjection = (next: "history" | "explore") => {
    if (heldReason("conversation.pages", props.sessionId)) return;
    vim.exit();
    focus.clearCursor();
    setTranscriptProjection(
      props.sessionId,
      next,
      captureTranscriptViewportAnchor(props.sessionId),
    );
  };
  useReaderCommands(
    focused && !vim.active,
    focus.cursor,
    act,
    vim.enter,
    inScope && messages.length > 0,
  );
  return {
    root,
    following,
    newCount,
    cursor: focus.cursor,
    clearCursor: focus.clearCursor,
    messages,
    messageJump: focus.messageJump,
    jumpToMessage: focus.focusItem,
    projection,
    transitionAnchorKey,
    anchorRestored: () => resolveProjectionAnchor(props.sessionId),
    focused,
    inScope,
    changeProjection,
    navigate,
    act,
    openMessageAsDocument,
    documentText,
    closeMessageDocument,
    ...pointer,
    ...keys,
    vim,
    keyClaims: vim.active ? "Space Esc" : keys.keyClaims,
    onKeyDown: (event: React.KeyboardEvent<HTMLDivElement>) => {
      if (vim.onKeyDown(event)) keys.resetPrefix();
      else keys.onKeyDown(event);
    },
  };
}

// The registry enforces one owner for each binding. Only the selected stage
// slot registers reader verbs, and the callbacks read that reader's cursor.
function useReaderCommands(
  focused: boolean,
  cursor: ReaderMessageCursor | null,
  act: (action: ReaderMessageAction) => void,
  selectText: () => boolean,
  canSelect: boolean,
) {
  const register = useContext(DesktopCommandContext)?.register;
  const live = useRef({ cursor, act, selectText, canSelect });
  live.current = { cursor, act, selectText, canSelect };
  useEffect(() => {
    if (!focused || !register) return;
    const verbs: readonly [ReaderMessageAction, string, string][] = [
      ["B", "Shift+B", "Fork message"],
      ["L", "Shift+L", OPEN_MESSAGE_DOCUMENT.title],
      ["P", "Shift+P", "Pin to Review Tab"],
      ["o", "o", "Open resource"],
    ];
    const releases = verbs.map(([action, shortcut, title]) =>
      register({
        id: `conversation.reader.${action}`,
        title,
        shortcut,
        group: "Conversation",
        contexts: ["conversation"],
        regions: ["conversation.transcript"],
        when: () => live.current.cursor?.actions.includes(action) ?? false,
        run: () => live.current.act(action),
      } satisfies DesktopCommand),
    );
    // The command is palette-accessible; its physical lower-case v is a
    // reader claim, not the case-folding product shortcut matcher (V).
    releases.push(register({
      id: "conversation.reader.selectText",
      title: "Select transcript text",
      description: "Enter read-only Vim Caret mode (v)",
      group: "Conversation",
      contexts: ["conversation"],
      regions: ["conversation.transcript"],
      when: () => live.current.canSelect,
      // The palette is still the exclusive layer during execute(). It
      // closes synchronously after the command, then the reader can own v.
      run: () => {
        requestAnimationFrame(() => {
          if (live.current.canSelect) live.current.selectText();
        });
      },
    }));
    return () => releases.forEach((release) => release());
  }, [focused, register]);
}
