import { heldMark, heldReason } from "./service/serviceFunctions";
import { cssTint, tokenVar, shadeVar, rimVar } from "./ui/themes/variables";
import {
  type PointerEvent as ReactPointerEvent,
  createContext,
  useContext,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { createPortal } from "react-dom";
import { floatingIslandSurfaceSx } from "@cowboy/app-shell";
import { Box, Button } from "@mui/material";
import { type Theme } from "@mui/material/styles";
import Check from "@mui/icons-material/Check";
import Code from "@mui/icons-material/Code";
import CallSplitOutlined from "@mui/icons-material/CallSplitOutlined";
import ContentCopy from "@mui/icons-material/ContentCopy";
import PushPinOutlined from "@mui/icons-material/PushPinOutlined";
import { usePinnedDocHost } from "./pinnedDocs/hostContext";
import { TranscriptReviewChips } from "./pinnedDocs/TranscriptReviewChips";
import { usePinMessageAction } from "./pinnedDocs/usePinMessageAction";
import DescriptionOutlined from "@mui/icons-material/DescriptionOutlined";
import { OPEN_MESSAGE_DOCUMENT } from "./desktop/reader/messageDocumentAction";
import TextFields from "@mui/icons-material/TextFields";
import {
  claimClipboardEpoch,
  copyRichTextDetailed,
  copyText,
  isCurrentClipboardEpoch,
} from "./clipboard";
import { writeVimRegister } from "./desktop/vim/vimRegister";
import type { RenderItem } from "./derive";
import { magneticHaptic } from "./haptic";
import { messageBubbleBorderRadius } from "./messageBubble";
import { extractCopyableMessage, formatMessageForCopy } from "./messageCopyFormat";
import {
  closeMobileMessageActions,
  getMobileMessageActions,
  hasActiveTextSelection,
  type MessageCopyMode,
  openMobileMessageActions,
  registerMessageCopyHandler,
  subscribeMobileMessageActions,
} from "./messageCopyRegistry";
import { messageForkDockAction } from "./MessageForkAction";
import { ContextDock, type ContextDockAction } from "./ui/primitives/ContextDock";
import { notifyMessageCopyIssue, useMessageForkEligible } from "./useMessageActionsController";
import { glyphSize } from "./surface/desktopSize";
import { UI_ICON, UI_TYPE, uiSize } from "./ui/tokens/designTokens";
import { RELIABLE_TOUCH_TAP_MOVE_SLOP_PX } from "./touchGestures";
import type { TurnForkPoint } from "./turnForkPoints";
import { useReliableTouchTap } from "./useReliableTouchTap";

const MOBILE_TAP_MAX_MS = 450;
const COPIED_FEEDBACK_MS = 1500;
const MOBILE_DISMISS_AFTER_COPY_MS = 650;

const INTERACTIVE_PROSE_SELECTOR = [
  "a",
  "button",
  "input",
  "select",
  "textarea",
  "summary",
  "details",
  "img",
  "[role='button']",
  "[data-message-action-bar]",
  ".matrix-copy-btn",
].join(", ");

export function isInteractiveMessageTarget(
  target: EventTarget | null,
  wrapper: HTMLElement,
): boolean {
  if (!(target instanceof Element)) return false;
  const hit = target.closest(INTERACTIVE_PROSE_SELECTOR);
  return hit !== null && hit !== wrapper;
}

export function clampMobilePillPosition(
  tapX: number,
  tapY: number,
  viewportWidth: number,
  viewportHeight: number,
  pillWidth = 228,
  pillHeight = 44,
  offsetLeft = 0,
  offsetTop = 0,
): { left: number; top: number } {
  const hMargin = Math.min(12, Math.max(4, Math.floor((viewportWidth - pillWidth) / 2)));
  const clampedWidth = Math.min(pillWidth, Math.max(0, viewportWidth - hMargin * 2));
  const minLeft = offsetLeft + hMargin;
  const maxLeft = Math.max(minLeft, offsetLeft + viewportWidth - clampedWidth - hMargin);
  const left = Math.min(Math.max(minLeft, Math.round(tapX - clampedWidth / 2)), maxLeft);

  const slackY = Math.max(0, viewportHeight - pillHeight);
  const topClear = slackY >= 152 ? 56 : Math.min(56, Math.floor(slackY * 0.35));
  const bottomClear = slackY >= 152 ? 76 : Math.min(76, Math.floor(slackY * 0.45));
  const minTop = offsetTop + topClear;
  const maxTop = Math.max(minTop, offsetTop + viewportHeight - pillHeight - bottomClear);
  const preferAbove = tapY - pillHeight - 14;
  const topCandidate = preferAbove >= minTop ? preferAbove : tapY + 16;
  const top = Math.min(Math.max(minTop, Math.round(topCandidate)), maxTop);
  return { left, top };
}

function pillButtonSx(
  activeSuccess: boolean,
  mobile: boolean,
): (theme: Theme) => Record<string, unknown> {
  return (theme) => {
    const dark = theme.palette.mode === "dark";
    const accent = activeSuccess ? tokenVar("status.success.solid") : tokenVar("accent.solid");
    return {
      position: "relative",
      minWidth: 0,
      minHeight: mobile ? 40 : uiSize(14.3),
      px: mobile ? 1.5 : 0.75,
      py: 0,
      borderRadius: "999px",
      fontSize: mobile ? glyphSize(13) : UI_TYPE.xs,
      fontWeight: mobile ? 500 : 450,
      letterSpacing: mobile ? "-0.01em" : undefined,
      lineHeight: 1.2,
      color: activeSuccess ? "success.main" : mobile ? "text.primary" : "text.secondary",
      bgcolor: "transparent",
      textTransform: "none",
      whiteSpace: "nowrap",
      transition: "background-color 90ms ease, color 90ms ease, transform 90ms ease",
      "& .MuiButton-startIcon.MuiButton-icon > :nth-of-type(1)": {
        fontSize: mobile ? glyphSize(18) : UI_ICON.xs,
      },
      "& .MuiButton-startIcon": {
        mr: mobile ? 0.65 : 0.4,
        ml: 0,
        color: activeSuccess
          ? "success.main"
          : mobile
            ? cssTint(tokenVar("text.primary"), dark ? 0.72 : 0.66)
            : "inherit",
      },
      ...(mobile
        ? {
            "&::before": {
              content: '""',
              position: "absolute",
              inset: "3px",
              borderRadius: "999px",
              bgcolor: "transparent",
              transition: "background-color 90ms ease",
              pointerEvents: "none",
            },
            "&:hover": {
              color: activeSuccess ? "success.main" : "primary.main",
              bgcolor: "transparent",
              "&::before": { bgcolor: cssTint(accent, dark ? 0.14 : 0.08) },
              "& .MuiButton-startIcon": {
                color: activeSuccess ? "success.main" : "primary.main",
              },
            },
            "&:active": {
              bgcolor: "transparent",
              transform: "scale(0.97)",
              "&::before": { bgcolor: cssTint(accent, dark ? 0.2 : 0.11) },
            },
          }
        : {
            "&:hover": {
              color: activeSuccess ? "success.main" : "primary.main",
              bgcolor: cssTint(accent, dark ? 0.14 : 0.08),
              "& .MuiButton-startIcon": {
                color: activeSuccess ? "success.main" : "primary.main",
              },
            },
          }),
    };
  };
}

function HairlineDivider({ mobile = false }: { mobile?: boolean }): React.JSX.Element {
  return (
    <Box
      aria-hidden
      data-message-action-divider=""
      sx={(theme) => ({
        width: "1px",
        height: mobile ? 16 : 12,
        alignSelf: "center",
        borderRadius: "1px",
        bgcolor:
          theme.palette.mode === "dark"
            ? cssTint(rimVar(theme.palette.mode), 0.14)
            : cssTint(shadeVar(theme.palette.mode), 0.11),
        flexShrink: 0,
      })}
    />
  );
}

/** The owning Desktop reader supplies the same message document action used by its
 * L command; standalone/read-only transcript copies do not invent one. */
export const DesktopMessageDocumentContext = createContext<((id: string, key: string) => void) | null>(null);
/** Only Desktop's owning reader can enter the read-only text mode. */
export const DesktopMessageSelectContext = createContext<((row: HTMLElement) => void) | null>(null);

function DesktopMessageDock({
  item,
  copyable,
  copiedKind,
  onCopy,
  originSessionId,
  forkPoint,
  forkEligible: suppliedForkEligible,
  readOnly,
  pin,
  heldPin,
  heldFork,
  heldDocument,
}: {
  item: Extract<RenderItem, { kind: "message" }>;
  copyable: boolean;
  copiedKind: MessageCopyMode | null;
  onCopy: (mode: MessageCopyMode) => void;
  originSessionId: string;
  forkPoint?: TurnForkPoint | undefined;
  forkEligible?: boolean | undefined;
  readOnly: boolean;
  pin?: (() => void) | undefined;
  heldPin: string | undefined;
  heldFork: string | undefined;
  heldDocument: string | undefined;
}) {
  const forkEligible = useMessageForkEligible(originSessionId, forkPoint, suppliedForkEligible);
  const openDocument = useContext(DesktopMessageDocumentContext);
  const selectText = useContext(DesktopMessageSelectContext);
  const hasText = item.chunks.some((chunk) => chunk.type === "text" && chunk.text.trim());
  const canOpenDocument = !readOnly && hasText;
  const key = item.key;
  const actions = useMemo(() => {
    const actions: ContextDockAction[] = [];
    if (copyable) {
      actions.push(
        { key: "y", label: copiedKind === "rich" ? "Copied" : "Copy message",
          icon: copiedKind === "rich" ? <Check /> : <ContentCopy />,
          onInvoke: () => onCopy("rich") },
        { key: "Y", label: copiedKind === "markdown" ? "Copied as Markdown" : "Copy as Markdown",
          icon: copiedKind === "markdown" ? <Check /> : <Code />,
          onInvoke: () => onCopy("markdown") },
      );
    }
    if (hasText && selectText) {
      actions.push({
        key: "v",
        label: "Select text",
        icon: <TextFields />,
        onInvoke: selectText,
      });
    }
    if (heldFork)
      actions.push({ key: "B", label: "Fork from this message", icon: <CallSplitOutlined />, held: heldFork, onInvoke: () => {} });
    else if (forkEligible && forkPoint) actions.push(messageForkDockAction(originSessionId, forkPoint));
    if (canOpenDocument && openDocument) {
      actions.push({
        key: "L",
        label: OPEN_MESSAGE_DOCUMENT.label,
        caption: OPEN_MESSAGE_DOCUMENT.caption,
        icon: <DescriptionOutlined />,
        held: heldDocument,
        onInvoke: () => openDocument(`${originSessionId}:${key}`, key),
      });
    }
    if (pin || heldPin)
      actions.push({ key: "P", label: "Pin to Review Tab", icon: <PushPinOutlined />, held: heldPin, onInvoke: pin ?? (() => {}) });
    return actions;
  }, [
    copyable, copiedKind, onCopy, forkEligible, forkPoint, originSessionId,
    canOpenDocument, openDocument, key, hasText, selectText, pin, heldPin, heldFork, heldDocument,
  ]);
  return (
    <ContextDock
      label="Message actions"
      anchorSelector="[data-key][data-desktop-item]"
      boundarySelector="[data-ui-context-dock-boundary], [data-desktop-transcript-scroller]"
      bottomObstacleSelector="[data-ui-pane-control-dock-main]"
      placement="top-end"
      actions={actions}
    />
  );
}

function MobileFloatingCopyPill({
  x,
  y,
  copiedKind,
  onCopy,
  onPin,
  heldPin,
}: {
  x: number;
  y: number;
  copiedKind: MessageCopyMode | null;
  onCopy: (mode: MessageCopyMode) => void;
  onPin?: () => void;
  heldPin: string | undefined;
}): React.JSX.Element | null {
  const pillRef = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState<{ w: number; h: number }>({ w: 204, h: 40 });

  useLayoutEffect(() => {
    const el = pillRef.current;
    if (!el) return;
    // Measure untransformed layout box so entrance scaling never shrinks clamping.
    const w = Math.ceil(el.offsetWidth);
    const h = Math.ceil(el.offsetHeight);
    if (w > 0 && h > 0 && (w !== size.w || h !== size.h)) {
      setSize({ w, h });
    }
  }, [copiedKind, size.h, size.w, onPin]);

  const copyTap = useReliableTouchTap<HTMLButtonElement>(() => onCopy("rich"));
  const mdTap = useReliableTouchTap<HTMLButtonElement>(() => onCopy("markdown"));
  const pinTap = useReliableTouchTap<HTMLButtonElement>(() => onPin?.());

  if (typeof document === "undefined") return null;
  const vv = globalThis.visualViewport;
  const vw = vv?.width || globalThis.innerWidth || 390;
  const vh = vv?.height || globalThis.innerHeight || 844;
  const offsetLeft = vv?.offsetLeft ?? 0;
  const offsetTop = vv?.offsetTop ?? 0;
  const pos = clampMobilePillPosition(x, y, vw, vh, size.w, size.h, offsetLeft, offsetTop);
  const copyDone = copiedKind === "rich";
  const mdDone = copiedKind === "markdown";

  return createPortal(
    <Box
      ref={pillRef}
      role="toolbar"
      aria-label="Message copy actions"
      data-message-action-bar="mobile"
      sx={(theme) => {
        const dark = theme.palette.mode === "dark";
        return {
          position: "fixed",
          left: pos.left,
          top: pos.top,
          zIndex: 1400,
          display: "inline-flex",
          flexWrap: "wrap",
          justifyContent: "center",
          alignItems: "center",
          gap: 0,
          p: 0,
          maxWidth: `${Math.max(88, Math.floor(vw - 8))}px`,
          borderRadius: size.h > 52 ? "14px" : "999px",
          overflow: "hidden",
          ...floatingIslandSurfaceSx(theme, { compact: true }),
          bgcolor: cssTint(tokenVar("surface.panel"), dark ? 0.92 : 0.94),
          borderColor: dark
            ? cssTint(rimVar(theme.palette.mode), 0.13)
            : cssTint(shadeVar(theme.palette.mode), 0.09),
          boxShadow: dark
            ? [
                `0 4px 12px ${cssTint(shadeVar(theme.palette.mode), 0.36)}`,
                `0 12px 28px ${cssTint(shadeVar(theme.palette.mode), 0.44)}`,
                `inset 0 0.5px 0 ${cssTint(rimVar(theme.palette.mode), 0.1)}`,
              ].join(", ")
            : [
                `0 2px 6px ${cssTint(shadeVar(theme.palette.mode), 0.06)}`,
                `0 10px 26px ${cssTint(shadeVar(theme.palette.mode), 0.12)}`,
                `inset 0 0.5px 0 ${cssTint(rimVar(theme.palette.mode), 0.95)}`,
              ].join(", "),
          backdropFilter: "blur(16px) saturate(160%)",
          WebkitBackdropFilter: "blur(16px) saturate(160%)",
          "@keyframes matrixCopyPillIn": {
            from: { opacity: 0, transform: "scale(0.96) translateY(3px)" },
            to: { opacity: 1, transform: "scale(1) translateY(0)" },
          },
          animation: "matrixCopyPillIn 120ms cubic-bezier(0.2, 0.9, 0.3, 1)",
          "@media (prefers-reduced-motion: reduce)": {
            animation: "none",
          },
        };
      }}
    >
      <Button
        size="small"
        variant="text"
        color="inherit"
        data-message-copy="rich"
        aria-label={copyDone ? "Copied" : "Copy message"}
        startIcon={copyDone ? <Check /> : <ContentCopy />}
        {...copyTap}
        sx={pillButtonSx(copyDone, true)}
      >
        {copyDone ? "Copied" : "Copy"}
      </Button>
      <HairlineDivider mobile />
      <Button
        size="small"
        variant="text"
        color="inherit"
        data-message-copy="markdown"
        aria-label={mdDone ? "Copied as Markdown" : "Copy message as Markdown"}
        startIcon={mdDone ? <Check /> : <Code />}
        {...mdTap}
        sx={pillButtonSx(mdDone, true)}
      >
        {mdDone ? "Copied MD" : "Markdown"}
      </Button>
      {(onPin || heldPin) && <><HairlineDivider mobile /><Button size="small" {...heldMark(heldPin)} color="inherit" aria-label="Pin to Review Tab" startIcon={<PushPinOutlined />} {...pinTap} sx={pillButtonSx(false, true)}>Pin</Button></>}
    </Box>,
    document.body,
  );
}

function useMobileMessageTap(
  copyId: string,
  enabled: boolean,
): {
  onPointerDown?: (event: ReactPointerEvent<HTMLDivElement>) => void;
  onPointerMove?: (event: ReactPointerEvent<HTMLDivElement>) => void;
  onPointerUp?: (event: ReactPointerEvent<HTMLDivElement>) => void;
  onPointerCancel?: (event: ReactPointerEvent<HTMLDivElement>) => void;
  onContextMenu?: () => void;
} {
  const tapRef = useRef<{ pointerId: number; x: number; y: number; at: number } | null>(null);
  const onPointerDown = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>): void => {
      if (
        !enabled ||
        !event.isPrimary ||
        (event.pointerType !== "touch" && event.button !== 0) ||
        isInteractiveMessageTarget(event.target, event.currentTarget)
      ) {
        tapRef.current = null;
        return;
      }
      if (hasActiveTextSelection()) {
        tapRef.current = null;
        return;
      }
      tapRef.current = {
        pointerId: event.pointerId,
        x: event.clientX,
        y: event.clientY,
        at: Date.now(),
      };
    },
    [enabled],
  );

  const onPointerMove = useCallback((event: ReactPointerEvent<HTMLDivElement>): void => {
    const start = tapRef.current;
    if (!start || start.pointerId !== event.pointerId) return;
    if (
      Math.hypot(event.clientX - start.x, event.clientY - start.y) > RELIABLE_TOUCH_TAP_MOVE_SLOP_PX
    ) {
      tapRef.current = null;
      closeMobileMessageActions();
    }
  }, []);

  const onPointerUp = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>): void => {
      const start = tapRef.current;
      tapRef.current = null;
      if (!start || start.pointerId !== event.pointerId) return;
      if (Date.now() - start.at > MOBILE_TAP_MAX_MS) return;
      if (
        Math.hypot(event.clientX - start.x, event.clientY - start.y) >
        RELIABLE_TOUCH_TAP_MOVE_SLOP_PX
      )
        return;
      if (hasActiveTextSelection()) return;
      if (getMobileMessageActions()?.copyId === copyId) {
        closeMobileMessageActions(copyId);
      } else {
        openMobileMessageActions(copyId, event.clientX, event.clientY);
      }
    },
    [copyId],
  );

  const clearTap = useCallback((): void => {
    tapRef.current = null;
  }, []);

  return enabled
    ? {
        onPointerDown,
        onPointerMove,
        onPointerUp,
        onPointerCancel: clearTap,
        onContextMenu: clearTap,
      }
    : {};
}

function useMessageCopyRunner(
  copyId: string,
  desktop: boolean,
  markdown: string,
  enabled: boolean,
): { copiedKind: MessageCopyMode | null; runCopy: (mode: MessageCopyMode) => Promise<boolean> } {
  const [copiedKind, setCopiedKind] = useState<MessageCopyMode | null>(null);
  const copiedTimerRef = useRef<ReturnType<typeof globalThis.setTimeout> | undefined>(undefined);
  const mobileDismissTimerRef = useRef<ReturnType<typeof globalThis.setTimeout> | undefined>(
    undefined,
  );
  const preferPlainRetryRef = useRef(false);

  useEffect(() => {
    preferPlainRetryRef.current = false;
  }, [markdown]);

  const runCopy = useCallback(
    async (mode: MessageCopyMode): Promise<boolean> => {
      if (!markdown.trim()) return false;
      const epoch = claimClipboardEpoch();
      let ok = false;
      if (mode === "markdown") {
        if (desktop) writeVimRegister(markdown, false);
        ok = await copyText(markdown, epoch);
      } else {
        const { html, plain } = formatMessageForCopy(markdown);
        const plainText = plain.trim() ? plain : markdown;
        if (desktop) writeVimRegister(plainText, false);
        if (preferPlainRetryRef.current) {
          ok = await copyText(plainText, epoch);
          if (ok && isCurrentClipboardEpoch(epoch)) preferPlainRetryRef.current = false;
        } else {
          const res = await copyRichTextDetailed(plainText, html, epoch);
          if (res.superseded || !isCurrentClipboardEpoch(epoch)) return false;
          ok = res.ok;
          if (!ok && res.retryPlainText) {
            preferPlainRetryRef.current = true;
            notifyMessageCopyIssue(
              "Could not copy formatted text — tap Copy again for plain text",
              "info",
            );
            return false;
          }
        }
      }
      if (!isCurrentClipboardEpoch(epoch)) return false;
      if (!ok) {
        notifyMessageCopyIssue("Could not copy to clipboard", "error");
        return false;
      }
      if (!desktop) magneticHaptic();
      setCopiedKind(mode);
      if (copiedTimerRef.current !== undefined) globalThis.clearTimeout(copiedTimerRef.current);
      copiedTimerRef.current = globalThis.setTimeout(() => {
        setCopiedKind(null);
        copiedTimerRef.current = undefined;
      }, COPIED_FEEDBACK_MS);
      if (!desktop) {
        if (mobileDismissTimerRef.current !== undefined)
          globalThis.clearTimeout(mobileDismissTimerRef.current);
        mobileDismissTimerRef.current = globalThis.setTimeout(() => {
          closeMobileMessageActions(copyId);
          mobileDismissTimerRef.current = undefined;
        }, MOBILE_DISMISS_AFTER_COPY_MS);
      }
      return true;
    },
    [copyId, desktop, markdown],
  );

  useEffect(() => {
    if (!enabled) return undefined;
    return registerMessageCopyHandler(copyId, runCopy);
  }, [copyId, enabled, runCopy]);

  useEffect(
    () => () => {
      if (copiedTimerRef.current !== undefined) globalThis.clearTimeout(copiedTimerRef.current);
      if (mobileDismissTimerRef.current !== undefined)
        globalThis.clearTimeout(mobileDismissTimerRef.current);
      closeMobileMessageActions(copyId);
    },
    [copyId],
  );

  return { copiedKind, runCopy };
}

/** Unified hidden Copy / Copy as Markdown (and Desktop turn Fork) affordance
 *  for completed transcript messages across Desktop and Mobile. */
const subscribeNoop = () => () => {};
export function MessageWithActions({
  item,
  sessionId,
  streaming,
  desktop,
  readOnly = false,
  forkPoint,
  forkEligible: suppliedForkEligible,
  children,
}: {
  item: Extract<RenderItem, { kind: "message" }>;
  sessionId: string;
  streaming: boolean;
  desktop: boolean;
  readOnly?: boolean | undefined;
  forkPoint?: TurnForkPoint | undefined;
  forkEligible?: boolean | undefined;
  children: React.JSX.Element;
}): React.JSX.Element {
  const copyable = streaming ? null : extractCopyableMessage(item);
  const copyId = `${sessionId}:${readOnly ? "anc:" : ""}${item.key}`;
  const host = usePinnedDocHost();
  const reply = !readOnly && !streaming && item.role === "assistant" && copyable !== null;
  const heldPin = reply ? heldReason("message.pin", sessionId) : undefined;
  const heldFork = reply && desktop ? heldReason("message.fork", sessionId) : undefined;
  const heldDocument = desktop && !readOnly ? heldReason("message.document", sessionId) : undefined;
  const pin = usePinMessageAction(host, item, streaming || readOnly || heldPin !== undefined, sessionId);

  const mobileActive = useSyncExternalStore(
    desktop ? subscribeNoop : subscribeMobileMessageActions,
    getMobileMessageActions,
    () => null,
  );
  const mobileOpen = !desktop && copyable !== null && mobileActive?.copyId === copyId;
  const { copiedKind, runCopy } = useMessageCopyRunner(
    copyId,
    desktop,
    copyable?.markdown ?? "",
    copyable !== null,
  );

  const mobileTap = useMobileMessageTap(copyId, !desktop && copyable !== null);
  const allowFork =
    desktop && !readOnly && item.role === "assistant" && !streaming && Boolean(forkPoint) && !heldFork;

  if (!copyable && !allowFork) return children;

  const role = copyable?.role ?? item.role;
  const isUser = role === "user";

  return (
    <Box
      className="matrix-msg-wrap"
      data-message-copy-id={copyable ? copyId : undefined}
      data-message-copy-role={copyable?.role}
      {...mobileTap}
      sx={(theme) => ({
        position: "relative",
        alignSelf: isUser ? "flex-end" : "stretch",
        width: isUser ? "fit-content" : "100%",
        maxWidth: "100%",
        minWidth: 0,
        borderRadius: messageBubbleBorderRadius(role),
        transition: "background-color 140ms ease, box-shadow 140ms ease",
        ...(mobileOpen &&
          (isUser
            ? { boxShadow: `0 0 0 1px ${cssTint(tokenVar("accent.solid"), 0.28)}` }
            : {
                bgcolor: cssTint(
                  tokenVar("accent.solid"),
                  theme.palette.mode === "dark" ? 0.06 : 0.035,
                ),
              })),
      })}
    >
      {children}
      {desktop && !isUser && copyable && (
        <TranscriptReviewChips host={host} sessionId={sessionId} text={copyable.markdown} />
      )}
      {desktop && (
        <DesktopMessageDock
          item={item}
          readOnly={readOnly}
          copyable={copyable !== null}
          copiedKind={copiedKind}
          onCopy={runCopy}
          originSessionId={sessionId}
          forkPoint={allowFork ? forkPoint : undefined}
          forkEligible={suppliedForkEligible}
          pin={pin}
          heldPin={heldPin}
          heldFork={heldFork}
          heldDocument={heldDocument}
        />
      )}
      {mobileOpen && mobileActive && (
        <MobileFloatingCopyPill
          x={mobileActive.x}
          y={mobileActive.y}
          copiedKind={copiedKind}
          heldPin={heldPin}
          {...(pin ? { onPin: () => { closeMobileMessageActions(copyId); pin(); } } : {})}
          onCopy={(mode): void => {
            void runCopy(mode);
          }}
        />
      )}
    </Box>
  );
}
