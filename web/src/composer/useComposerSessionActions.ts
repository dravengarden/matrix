import type React from "react";
import { useSessionMeta } from "../service/sessionOffers";
import {
  type PointerEvent as ReactPointerEvent,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { resolveSessionAction, type SessionAction } from "../agentCommands";
import { notifyLineageChanged } from "../ancestorHistory";
import type { Attachment } from "../attachments";
import {
  setComposerExpanded,
  setComposerHeight,
  useComposerExpanded,
  useComposerHeight,
} from "../composerExpand";
import { useComposerSurfaces } from "../composerSurfaces";
import { type ComposerSessionSlice, composerServerReading } from "../composerSessionSlice";
import { haptic } from "../haptic";
import type { SessionActionOwner } from "../sessionActionWait";
import type { AvailableCommand, Status } from "../protocol";
import { type QueuedMessage, resetSession, submitPrompt } from "../store";
import { useCompactionContext } from "../useCompactionContext";
import { useVimSetting } from "../vimSetting";
import { attachmentTrayForSurface } from "./attachmentPresentation";
import { shouldExpandInlineComposer } from "./mobileCompactEditorPolicy";
import {
  didMobileSoftwareKeyboardClose,
  dismissMobileSoftwareKeyboard,
  isMobileEditorFocusTransferPending,
  noteMobileKeyboardDismissed,
  releaseMobileComposerFocus,
} from "./mobileComposerFocus";
import type { ComposerEditorHandle } from "./PlatformComposerEditor";

export function useComposerContextActions({
  sessionId,
  status,
  touchInput,
  availableCommands,
  sessionState,
  timelineState,
  surfaces,
  setMobileInputResetBlocked,
  setImgSel,
}: {
  sessionId: string;
  status: Status;
  touchInput: boolean;
  availableCommands: AvailableCommand[];
  sessionState: ComposerSessionSlice;
  timelineState: {
    contextClearedSeq: number;
    completionSeq: number;
  };
  surfaces: ReturnType<typeof useComposerSurfaces>;
  setMobileInputResetBlocked: (blocked: boolean) => void;
  setImgSel: (sel: null) => void;
}) {
  const provider = sessionState.provider;
  const providerVersion = sessionState.providerVersion;
  const providerDigest = sessionState.providerDigest;
  const offered = useSessionMeta(sessionId)?.next_compact;
  const compactAction = useMemo(
    () =>
      resolveSessionAction("compact", provider, availableCommands, providerVersion, providerDigest, offered),
    [provider, providerVersion, providerDigest, availableCommands, offered],
  );
  const clearAction = useMemo(
    () =>
      resolveSessionAction("clear", provider, availableCommands, providerVersion, providerDigest),
    [provider, providerVersion, providerDigest, availableCommands],
  );
  const cmdConfirm = surfaces.modal.kind === "context" ? surfaces.modal.action : null;
  const contextClearedRef = useRef({
    sessionId,
    seq: timelineState.contextClearedSeq,
  });
  useEffect(() => {
    const previous = contextClearedRef.current;
    contextClearedRef.current = {
      sessionId,
      seq: timelineState.contextClearedSeq,
    };
    if (previous.sessionId !== sessionId) {
      setMobileInputResetBlocked(false);
      return;
    }
    if (timelineState.contextClearedSeq <= previous.seq) return;
    if (touchInput) {
      setMobileInputResetBlocked(true);
      dismissMobileSoftwareKeyboard();
      releaseMobileComposerFocus();
    }
  }, [sessionId, timelineState.contextClearedSeq, touchInput]);
  const compactContext = useCompactionContext({
    sessionId,
    status,
    ...composerServerReading(sessionState),
    completionSeq: timelineState.completionSeq,
  });
  function runSessionAction(a: SessionAction, owner?: SessionActionOwner): Promise<void> {
    haptic();
    if (a.kind === "reset") {
      // Clear: a cowboy session reset (fresh agent context), not a prompt.
      return resetSession(sessionId, owner).then(() => {
        notifyLineageChanged(sessionId);
      });
    } else if (a.command !== undefined) {
      // Compact: send the agent's slash-command down the normal prompt path.
      compactContext.beginRefresh();
      return submitPrompt(sessionId, a.command, []).catch((error: unknown) => {
        compactContext.cancelRefresh();
        throw error;
      });
    }
    return Promise.resolve();
  }
  async function confirmSessionAction(owner?: SessionActionOwner): Promise<void> {
    if (cmdConfirm === null) return;
    const action = cmdConfirm;
    // Clear ends the input interaction, but its confirmation stays mounted
    // until this exact request settles. Preserve both focus release passes:
    // WebKit can otherwise resurrect the old responder during modal close.
    if (action.kind !== "reset") surfaces.close("context");
    if (touchInput && action.kind === "reset") {
      setMobileInputResetBlocked(true);
      surfaces.contextReset();
      setImgSel(null);
      dismissMobileSoftwareKeyboard();
      releaseMobileComposerFocus();
      globalThis.requestAnimationFrame(() => releaseMobileComposerFocus());
    }
    try {
      await runSessionAction(action, owner);
    } finally {
      if (action.kind === "reset") {
        surfaces.close("context");
        if (touchInput) globalThis.requestAnimationFrame(() => releaseMobileComposerFocus());
      }
    }
  }

  return {
    provider,
    providerVersion,
    providerDigest,
    compactAction,
    clearAction,
    cmdConfirm,
    compactContext,
    confirmSessionAction,
  };
}

export function useComposerResizeAndMobileLayout({
  desktop,
  touchInput,
  mobileActionsRef,
}: {
  desktop: boolean;
  touchInput: boolean;
  mobileActionsRef: React.RefObject<HTMLDivElement | null>;
}) {
  const [mobileActionEdges, setMobileActionEdges] = useState({
    left: false,
    right: false,
  });
  // Vim defaults on for Desktop — ComposerEditor gates the actual
  // `@replit/codemirror-vim` load on a precise-pointer device, so touch never
  // pays for it. The reactive setting is flipped by the Settings toggle.
  const vim = useVimSetting();
  // Expand toggle (desktop only — gated where rendered). Persisted per device.
  const expanded = useComposerExpanded();
  // That preference can be shared by PWA storage across iPad/Desktop surface
  // classifications. Mobile owns a separate fullscreen sheet, so its ordinary
  // composer must never inherit Desktop's 48vh inline canvas.
  const inlineExpanded = shouldExpandInlineComposer(desktop ? "desktop" : "mobile", expanded);
  const composerHeight = useComposerHeight();
  // Drag-to-resize the editor (desktop), VSCode-terminal style: a top-edge handle
  // grows/shrinks the editor; dragging below RESIZE_MIN auto-collapses to the
  // compact auto-grow editor, dragging back up auto-expands. `editorAreaRef`
  // measures the live editor height to seed the drag from the compact state.
  const editorAreaRef = useRef<HTMLDivElement>(null);
  const RESIZE_MIN = 96;
  const onResizeStart = useCallback(
    (e: ReactPointerEvent): void => {
      if (e.button !== 0) return;
      e.preventDefault();
      const startY = e.clientY;
      const startH = expanded
        ? composerHeight > 0
          ? composerHeight
          : Math.round(globalThis.innerHeight * 0.48)
        : (editorAreaRef.current?.clientHeight ?? RESIZE_MIN);
      const maxH = Math.round(globalThis.innerHeight * 0.82);
      const doc = globalThis.document;
      const move = (ev: PointerEvent): void => {
        const next = startH + (startY - ev.clientY); // drag up → taller
        if (next < RESIZE_MIN) {
          setComposerExpanded(false); // snap to the compact auto-grow editor
        } else {
          setComposerExpanded(true);
          setComposerHeight(Math.min(next, maxH));
        }
      };
      const end = (): void => {
        globalThis.removeEventListener("pointermove", move);
        globalThis.removeEventListener("pointerup", end);
        doc.body.style.cursor = "";
        doc.body.style.userSelect = "";
      };
      globalThis.addEventListener("pointermove", move);
      globalThis.addEventListener("pointerup", end);
      doc.body.style.cursor = "ns-resize";
      doc.body.style.userSelect = "none";
    },
    [expanded, composerHeight],
  );
  // Touch and Desktop share CM6 document semantics. Touch keeps Vim disabled,
  // while preserving inline image tokens across compact/fullscreen handoff.
  useLayoutEffect(() => {
    if (!touchInput) return undefined;
    const track = mobileActionsRef.current;
    if (!track) return undefined;
    const measure = (): void => {
      const maxScroll = Math.max(0, track.scrollWidth - track.clientWidth);
      const next = {
        left: track.scrollLeft > 2,
        right: track.scrollLeft < maxScroll - 2,
      };
      setMobileActionEdges((current) =>
        current.left === next.left && current.right === next.right ? current : next,
      );
    };
    measure();
    track.addEventListener("scroll", measure, { passive: true });
    const resizeObserver = new ResizeObserver(measure);
    resizeObserver.observe(track);
    const mutationObserver = new MutationObserver(measure);
    mutationObserver.observe(track, { childList: true, subtree: true });
    return (): void => {
      track.removeEventListener("scroll", measure);
      resizeObserver.disconnect();
      mutationObserver.disconnect();
    };
  }, [touchInput]);
  return {
    vim,
    expanded,
    inlineExpanded,
    composerHeight,
    editorAreaRef,
    onResizeStart,
    mobileActionEdges,
  };
}

function useMobileKeyboardCloseSettle({
  touchInput,
  keyboardOpen,
  editorRef,
  setMobileKeyboardDismissed,
}: {
  touchInput: boolean;
  keyboardOpen: boolean;
  editorRef: React.RefObject<ComposerEditorHandle | null>;
  setMobileKeyboardDismissed: (dismissed: boolean) => void;
}): void {
  const mobileComposerKeyboardWasOpenRef = useRef(false);
  useLayoutEffect(() => {
    if (!touchInput) {
      mobileComposerKeyboardWasOpenRef.current = false;
      return undefined;
    }
    if (keyboardOpen) {
      const opening = !mobileComposerKeyboardWasOpenRef.current;
      mobileComposerKeyboardWasOpenRef.current = true;
      if (!opening) return undefined;
      const reveal = (): void => {
        if (editorRef.current?.hasFocus()) {
          editorRef.current.revealSelection();
        }
      };
      // Keyboard height, composer max-height, and inline-image layout all
      // settle after the first frame. One rAF under-scrolls the caret behind
      // the keyboard when a tall image is still measuring.
      let laterFrame = 0;
      const frame = globalThis.requestAnimationFrame(() => {
        reveal();
        laterFrame = globalThis.requestAnimationFrame(reveal);
      });
      const timer = globalThis.setTimeout(reveal, 260);
      return (): void => {
        globalThis.cancelAnimationFrame(frame);
        if (laterFrame !== 0) globalThis.cancelAnimationFrame(laterFrame);
        globalThis.clearTimeout(timer);
      };
    }
    if (!didMobileSoftwareKeyboardClose(mobileComposerKeyboardWasOpenRef.current, keyboardOpen))
      return undefined;

    if (isMobileEditorFocusTransferPending()) {
      // Expand → collapse remounts the editor. visualViewport can report
      // closed while the software keyboard is still up; do not treat that
      // flicker as a user dismiss or we latch the compact chrome over it.
      return undefined;
    }

    mobileComposerKeyboardWasOpenRef.current = false;
    // iOS and third-party keyboards can hide without blurring their surviving
    // textarea/contenteditable. Collapse the compact card's keyboard fill and
    // end that stale session at the visualViewport open→closed boundary.
    noteMobileKeyboardDismissed();
    setMobileKeyboardDismissed(true);
    releaseMobileComposerFocus();
    return undefined;
  }, [keyboardOpen, touchInput]);
}

function useLongPressDeliveryControl({
  sendable,
  forceable,
  openDeliveryPicker,
  requestDelivery,
}: {
  sendable: boolean;
  forceable: boolean;
  openDeliveryPicker: () => boolean;
  requestDelivery: (onSucceeded?: () => void) => void;
}) {
  const [holding, setHolding] = useState(false);
  const lpTimer = useRef<number | undefined>(undefined);
  const lpFired = useRef(false);
  const lpStart = useRef<{ x: number; y: number } | null>(null);
  const LP_MS = 450;
  function clearLongPress(): void {
    if (lpTimer.current !== undefined) {
      globalThis.clearTimeout(lpTimer.current);
      lpTimer.current = undefined;
    }
    lpStart.current = null;
    setHolding(false);
  }
  function onForcePointerDown(e: ReactPointerEvent<HTMLButtonElement>): void {
    // Keep the native textarea as iOS's first responder until the tap/hold is
    // resolved. Blurring it here starts keyboard dismissal and can delay or
    // swallow the trailing click after the Composer reflows.
    e.preventDefault();
    if (!sendable) return;
    // Startup has no active turn; its hold falls through to ordinary enqueue.
    if (!forceable) return;
    lpFired.current = false;
    lpStart.current = { x: e.clientX, y: e.clientY };
    setHolding(true);
    lpTimer.current = globalThis.setTimeout(() => {
      lpTimer.current = undefined;
      lpFired.current = true;
      setHolding(false);
      haptic();
      openDeliveryPicker();
    }, LP_MS);
  }
  function onForcePointerMove(e: ReactPointerEvent<HTMLButtonElement>): void {
    const s = lpStart.current;
    // A finger that drifts is a scroll/drag, not a press — cancel the hold.
    if (s !== null && Math.hypot(e.clientX - s.x, e.clientY - s.y) > 10) {
      clearLongPress();
    }
  }
  function onQueueClick(): void {
    // A completed long-press already opened the confirm; swallow the trailing
    // click so it doesn't ALSO queue the message.
    if (lpFired.current) {
      lpFired.current = false;
      return;
    }
    requestDelivery();
  }
  // "Jump to front of queue" (no interrupt): send the composed prompt to the
  // FRONT of the queue so it runs next after the current turn, ahead of the rest
  // of the queue. Only meaningful when there's already a queue to jump ahead of.

  useEffect(
    () => (): void => {
      if (lpTimer.current !== undefined) globalThis.clearTimeout(lpTimer.current);
    },
    [],
  );
  return { holding, clearLongPress, onForcePointerDown, onForcePointerMove, onQueueClick };
}

export function useComposerKeyboardAndDeliveryActions({
  touchInput,
  keyboardOpen,
  sendable,
  forceable,
  text,
  attachments,
  queue,
  editorRef,
  surfaces,
  setMobileKeyboardDismissed,
  openDeliveryPicker,
  requestDelivery,
  dismissAfterMobileDelivery,
  jumpCurrentPromptToFrontTracked,
}: {
  touchInput: boolean;
  keyboardOpen: boolean;
  sendable: boolean;
  forceable: boolean;
  text: string;
  attachments: Attachment[];
  queue: QueuedMessage[];
  editorRef: React.RefObject<ComposerEditorHandle | null>;
  surfaces: ReturnType<typeof useComposerSurfaces>;
  setMobileKeyboardDismissed: (dismissed: boolean) => void;
  openDeliveryPicker: () => boolean;
  requestDelivery: (onSucceeded?: () => void) => void;
  dismissAfterMobileDelivery: () => void;
  jumpCurrentPromptToFrontTracked: (queueLength: number) => Promise<void> | null;
}) {
  // Editing ownership and visual expansion are deliberately separate. Queue or
  // Draft may still own the buffer while WebKit is dismissing (or declined to
  // open) the keyboard; that must not grant a mobile surface fill-height.
  useMobileKeyboardCloseSettle({ touchInput, keyboardOpen, editorRef, setMobileKeyboardDismissed });
  const compactTrayAttachments = attachmentTrayForSurface(attachments, text);
  const fullscreenTrayAttachments = attachmentTrayForSurface(attachments, text);

  // --- Long-press → delivery picker -------------------------------------------
  const { holding, clearLongPress, onForcePointerDown, onForcePointerMove, onQueueClick } =
    useLongPressDeliveryControl({ sendable, forceable, openDeliveryPicker, requestDelivery });
  function jumpToFront(): void {
    const confirmation = jumpCurrentPromptToFrontTracked(queue.length);
    if (confirmation === null) return;
    void confirmation
      .then(() => {
        dismissAfterMobileDelivery();
        surfaces.setFullscreen(false);
      })
      .catch(() => undefined);
  }
  return {
    holding,
    compactTrayAttachments,
    fullscreenTrayAttachments,
    clearLongPress,
    onForcePointerDown,
    onForcePointerMove,
    onQueueClick,
    jumpToFront,
  };
}
