// Matrix compact modal — a flush bottom sheet, cowboy-tinted.
//
// Shared DetentSheet stays the cover/workbench surface (Settings, New Session).
// Compact decisions and inspectors (Confirm, Symbols, Info, Move draft) use
// this card: full-bleed left/right, docked to the bottom, safe-area padded
// INSIDE so the home indicator sits in the card instead of floating it.
// Content-hugging. Drag is 1:1; release is the iOS cubic.

import { cssTint, tokenVar, shadeVar } from "./ui/themes/variables";
import { compositeColor } from "./ui/themes/color";
import {
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";
import { Box, IconButton, Paper, Typography, useTheme } from "@mui/material";
import { CloseRounded } from "@mui/icons-material";

import { decisionShelfSurface } from "./decisionShelf";
import { ScrollEdges, markDetentSheetOpen } from "@cowboy/app-shell";
import { FLOATING_CONTROLS_BOTTOM, haptic as fireHaptic, MobileSheetDismiss, readerBottomEdge } from "@cowboy/app-shell";
import {
  OBSIDIAN_SHEET_INSET_PX,
  OBSIDIAN_SHEET_MAX_FRACTION,
  OBSIDIAN_SHEET_RADIUS_PX,
  OBSIDIAN_SHEET_SCRIM_MAX,
  OBSIDIAN_SHEET_SETTLE_EASING,
  obsidianSheetScale,
  obsidianSheetScrimOpacity,
  obsidianSheetScrimPointerEvents,
  obsidianSheetSettleMs,
  obsidianSheetTransform,
} from "./obsidianSheetMotion";
import { useBackdropDismiss } from "./useBackdropDismiss";
import { isImeKeyEvent } from "./imeKey";
import { SheetActionKeyboardScope, SheetKeyboardDismiss } from "./SheetKeyboardDismiss";
import { beginDecisionPress } from "./decisionPress";
import { isTopmostDialog } from "./desktop/commands/modalGuard";

const Z = 1250;
const PROJECTION_MS = 110;
const FLICK_DISMISS = 0.55;
const HANDLE_HEIGHT = 18;
const SAFE_INSIDE =
  "max(8px, calc(env(safe-area-inset-bottom, 0px) - var(--kb-inset, 0px)))";
// A native shell shrinks the page for the keyboard, so a share of the height
// that is left can still reach the status bar.
const BELOW_SAFE_TOP =
  "calc(100dvh - var(--kb-inset, 0px) - env(safe-area-inset-top, 0px) - 8px)";

function setStatusBarColor(color: string): void {
  const { head } = globalThis.document;
  if (!head) return;
  for (const meta of head.querySelectorAll('meta[name="theme-color"]')) {
    meta.remove();
  }
  const meta = globalThis.document.createElement("meta");
  meta.setAttribute("name", "theme-color");
  meta.setAttribute("content", color);
  head.append(meta);
}

// Reference-count open ObsidianSheets so closed instances never clobber an
// active sheet's dimmed status bar and stacked sheets restore only when the
// last one closes.
let openStatusBarSheets = 0;

function acquireDimmedStatusBar(surfaceColor: string, shadeColor: string): () => void {
  openStatusBarSheets += 1;
  // Match the actual painted sheet shade in the native status bar.
  setStatusBarColor(compositeColor(shadeColor, surfaceColor, OBSIDIAN_SHEET_SCRIM_MAX));
  let released = false;
  return () => {
    if (released) return;
    released = true;
    openStatusBarSheets = Math.max(0, openStatusBarSheets - 1);
    if (openStatusBarSheets === 0) setStatusBarColor(surfaceColor);
  };
}

function useSheetStatusBar(open: boolean, surfaceColor: string, shadeColor: string): void {
  useEffect(() => (open ? acquireDimmedStatusBar(surfaceColor, shadeColor) : undefined), [open, surfaceColor, shadeColor]);
}

function clearTimer(
  ref: { current: ReturnType<typeof globalThis.setTimeout> | null },
): void {
  if (ref.current !== null) {
    globalThis.clearTimeout(ref.current);
    ref.current = null;
  }
}

function prefersReducedMotion(): boolean {
  return globalThis.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches ===
    true;
}

/** A pending command must not animate away before its cancellation is
 *  admitted. Blocking dismissal also blocks the actual drag, not just close. */
export type SheetDismissal = "animated" | "immediate" | "blocked";

export interface ObsidianSheetProps {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly title?: ReactNode | undefined;
  readonly children: ReactNode;
  readonly actions?: ReactNode | undefined;
  readonly ariaLabel?: string | undefined;
  readonly floatingDismiss?: boolean | undefined;
  /** Pickers keep a stable canvas while filtering their results. */
  readonly fill?: boolean | undefined;
  readonly dismissal?: SheetDismissal | undefined;
  /** A close button at the end of the title row, for a sheet whose footer is
   *  its own input rather than a decision. */
  readonly headerDismiss?: boolean | undefined;
  /** Icon buttons before that close button. */
  readonly headerActions?: ReactNode | undefined;
  /** A stable height for a sheet whose content grows while it is open. The
   *  sheet's own maximum still applies. */
  readonly height?: string | undefined;
}

function ObsidianGrabberPill({ hasTitle }: { readonly hasTitle: boolean }): ReactNode {
  return <Box sx={{ pt: 1, pb: hasTitle ? 0.25 : 0.75, display: "flex", justifyContent: "center" }}><Box aria-hidden data-sheet-grabber-pill="true" sx={(t) => ({ width: 36, height: 4, borderRadius: 999, bgcolor: cssTint(tokenVar("text.primary"), t.palette.mode === "dark" ? 0.24 : 0.18) })} /></Box>;
}

/** Title row under the grabber. Its buttons keep their pointer, so a tap on
 *  one never starts the header's drag. */
function ObsidianTitleRow({ title, actions, onDismiss }: {
  readonly title: ReactNode;
  readonly actions?: ReactNode;
  readonly onDismiss?: (() => void) | undefined;
}): ReactNode {
  const heading = (
    <Typography
      variant="subtitle1"
      sx={{ fontWeight: 700, px: 2.25, pb: 0.5, pt: 0.125, ...(onDismiss && { flex: 1, minWidth: 0 }) }}
    >
      {title}
    </Typography>
  );
  if (!onDismiss) return heading;
  return (
    <Box data-sheet-title-row sx={{ display: "flex", alignItems: "center" }}>
      {heading}
      <Box
        onPointerDown={(event) => event.stopPropagation()}
        sx={{
          display: "flex",
          flexShrink: 0,
          pr: 1,
          cursor: "default",
          "& > .MuiIconButton-root": { width: 44, height: 44, color: "text.secondary" },
        }}
      >
        {actions}
        <IconButton aria-label="Close" onClick={onDismiss}>
          <CloseRounded />
        </IconButton>
      </Box>
    </Box>
  );
}

export function ObsidianSheet({
  open,
  onClose,
  title,
  children,
  actions,
  ariaLabel,
  floatingDismiss = false,
  fill = false,
  dismissal = "animated",
  headerDismiss = false,
  headerActions,
  height,
}: ObsidianSheetProps): ReactNode {
  const theme = useTheme();
  const sheetRef = useRef<HTMLDivElement | null>(null);
  const scrimRef = useRef<HTMLDivElement | null>(null);
  const yRef = useRef(0);
  const closedPxRef = useRef(0);
  const animatedRef = useRef(false);
  const dragRef = useRef<
    { startPointerY: number; startY: number; samples: { t: number; y: number }[] } | null
  >(null);
  const rafRef = useRef(0);
  const pendingYRef = useRef<number | null>(null);
  const movingTimerRef = useRef<ReturnType<typeof globalThis.setTimeout> | null>(null);
  const dismissTimerRef = useRef<ReturnType<typeof globalThis.setTimeout> | null>(null);
  const onCloseRef = useRef(onClose);
  const dismissingRef = useRef(false);
  onCloseRef.current = onClose;
  const dismissalRef = useRef(dismissal);
  dismissalRef.current = dismissal;

  useSheetStatusBar(open, theme.palette.background.default, theme.palette.common.black);

  const paint = useCallback((y: number, animate: boolean): void => {
    yRef.current = y;
    const closedPx = closedPxRef.current;
    const sheet = sheetRef.current;
    const scrim = scrimRef.current;
    const settle = obsidianSheetSettleMs(prefersReducedMotion());
    const scale = prefersReducedMotion() ? 1 : obsidianSheetScale(y, closedPx);
    if (sheet) {
      sheet.dataset["detentMoving"] = "";
      if (movingTimerRef.current !== null) {
        globalThis.clearTimeout(movingTimerRef.current);
        movingTimerRef.current = null;
      }
      const transition = animate
        ? `transform ${String(settle)}ms ${OBSIDIAN_SHEET_SETTLE_EASING}`
        : "none";
      sheet.style.transition = transition;
      sheet.style.transform = obsidianSheetTransform(y, scale);
      if (animate) {
        movingTimerRef.current = globalThis.setTimeout(() => {
          delete sheet.dataset["detentMoving"];
          movingTimerRef.current = null;
        }, settle + 34);
      }
    }
    if (scrim) {
      const opacity = obsidianSheetScrimOpacity(y, closedPx);
      scrim.style.transition = animate
        ? `opacity ${String(settle)}ms ${OBSIDIAN_SHEET_SETTLE_EASING}`
        : "none";
      scrim.style.opacity = String(opacity);
      // A closing scrim must keep owning the pointer stream until unmount.
      // Otherwise iOS WebKit's delayed synthetic click can hit the code below
      // and open another inspector while this sheet is disappearing.
      scrim.style.pointerEvents = obsidianSheetScrimPointerEvents(
        opacity,
        dismissingRef.current,
      );
    }
  }, []);

  useEffect(() => () => {
    clearTimer(movingTimerRef);
    clearTimer(dismissTimerRef);
  }, []);

  useEffect(() => {
    clearTimer(dismissTimerRef);
    if (!open) {
      animatedRef.current = false;
      dismissingRef.current = false;
      return;
    }
    const measure = (): number =>
      sheetRef.current?.offsetHeight ??
        OBSIDIAN_SHEET_MAX_FRACTION * globalThis.innerHeight;
    closedPxRef.current = measure();
    if (animatedRef.current) {
      paint(0, true);
      return;
    }
    fireHaptic("medium");
    paint(closedPxRef.current, false);
    const id = globalThis.requestAnimationFrame(() => {
      animatedRef.current = true;
      paint(0, true);
    });
    const sheet = sheetRef.current;
    const ro = typeof ResizeObserver === "undefined" || sheet === null
      ? null
      : new ResizeObserver(() => {
        closedPxRef.current = measure();
      });
    if (ro !== null && sheet !== null) {
      ro.observe(sheet);
    }
    return () => {
      globalThis.cancelAnimationFrame(id);
      ro?.disconnect();
    };
  }, [open, paint]);

  useEffect(() => {
    if (dismissal !== "blocked" || dragRef.current === null) return;
    dragRef.current = null;
    if (rafRef.current !== 0) globalThis.cancelAnimationFrame(rafRef.current);
    rafRef.current = 0;
    pendingYRef.current = null;
    paint(0, true);
  }, [dismissal, paint]);

  const dismiss = useCallback((): void => {
    if (dismissingRef.current) return;
    if (dismissalRef.current !== "animated") {
      // If the request became non-cancellable during a drag, settle back.
      // If it is still unsent, cancel before a reconnect can dispatch it.
      if (yRef.current !== 0) paint(0, true);
      if (dismissalRef.current === "immediate") onCloseRef.current();
      return;
    }
    dismissingRef.current = true;
    fireHaptic("light");
    paint(closedPxRef.current, true);
    clearTimer(dismissTimerRef);
    dismissTimerRef.current = globalThis.setTimeout(() => {
      dismissTimerRef.current = null;
      onCloseRef.current();
    }, obsidianSheetSettleMs(prefersReducedMotion()));
  }, [paint]);
  const dismissBackdrop = useBackdropDismiss<HTMLDivElement>(dismiss);

  const onPointerDown = useCallback((e: ReactPointerEvent<HTMLDivElement>): void => {
    if (dismissalRef.current === "blocked") return;
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    dragRef.current = {
      startPointerY: e.clientY,
      startY: yRef.current,
      samples: [{ t: e.timeStamp, y: e.clientY }],
    };
  }, []);

  const onPointerMove = useCallback((e: ReactPointerEvent<HTMLDivElement>): void => {
    const d = dragRef.current;
    if (!d || dismissalRef.current === "blocked") return;
    let y = d.startY + (e.clientY - d.startPointerY);
    if (y < 0) y *= 0.12;
    y = Math.min(y, closedPxRef.current);
    d.samples.push({ t: e.timeStamp, y: e.clientY });
    if (d.samples.length > 5) d.samples.shift();
    pendingYRef.current = y;
    if (rafRef.current === 0) {
      rafRef.current = globalThis.requestAnimationFrame(() => {
        rafRef.current = 0;
        const pendingY = pendingYRef.current;
        pendingYRef.current = null;
        if (pendingY !== null) paint(pendingY, false);
      });
    }
  }, [paint]);

  const finishDrag = useCallback((projectVelocity: boolean): void => {
    const d = dragRef.current;
    dragRef.current = null;
    if (rafRef.current !== 0) {
      globalThis.cancelAnimationFrame(rafRef.current);
      rafRef.current = 0;
    }
    const pendingY = pendingYRef.current;
    pendingYRef.current = null;
    if (pendingY !== null) paint(pendingY, false);
    if (!d) return;
    const last = d.samples.at(-1);
    const prev = d.samples.at(-2) ?? last;
    if (!last || !prev) return;
    const dt = last.t - prev.t;
    const vy = dt > 0 ? (last.y - prev.y) / dt : 0;
    const projected = yRef.current + (projectVelocity ? vy * PROJECTION_MS : 0);
    if (
      projectVelocity &&
      (vy > FLICK_DISMISS || projected > closedPxRef.current * 0.5)
    ) {
      dismiss();
      return;
    }
    paint(0, true);
  }, [dismiss, paint]);

  const [level, setLevel] = useState(0);
  // Does the body actually continue under the action bar? The riser gradient is
  // a SIGNAL ("there is more above"), so a short confirm card — title, one
  // paragraph, done — must not paint it: over finished text it is just a
  // smudge, which is exactly how the Clear card read.
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const [bodyScrolls, setBodyScrolls] = useState(false);
  useEffect(() => {
    const body = bodyRef.current;
    if (!body || typeof ResizeObserver !== "function") return undefined;
    const measure = (): void =>
      setBodyScrolls(body.scrollHeight > body.clientHeight + 1);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(body);
    for (const child of body.children) observer.observe(child);
    return (): void => observer.disconnect();
  }, [children]);
  useEffect(() => {
    if (!open) return;
    const { level: nextLevel, close } = markDetentSheetOpen();
    // Depth is only knowable after the imperative register.
    // eslint-disable-next-line react-hooks/set-state-in-effect
    setLevel(nextLevel);
    return close;
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent): void => {
      // Escape inside an IME transaction cancels the marked text, not the sheet.
      if (e.key !== "Escape" || isImeKeyEvent(e) || !isTopmostDialog(sheetRef.current)) return;
      // Owned decision sheets consume Escape before a covered workbench's
      // legacy bubble listener can close it, even when this wait is blocked.
      if (dismissalRef.current !== "animated") {
        e.preventDefault();
        e.stopImmediatePropagation();
        if (e.repeat || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
      }
      dismiss();
    };
    const capture = dismissal !== "animated";
    globalThis.addEventListener("keydown", onKey, capture);
    return () => globalThis.removeEventListener("keydown", onKey, capture);
  }, [open, dismiss, dismissal]);

  if (!open) return null;

  const z = Z + Math.min(level, 24) * 2;
  const inset = `${String(OBSIDIAN_SHEET_INSET_PX)}px`;
  // Dock to the bottom. Keyboard lift sits outside the card; the home
  // indicator is padded inside. No side gap: a hairline inset around a
  // tall picker reads as an uneven frame.
  const bottom = `calc(${inset} + var(--kb-inset, 0px))`;
  const maxHeight = `min(calc(${String(OBSIDIAN_SHEET_MAX_FRACTION * 100)}dvh - ${inset} - var(--kb-inset, 0px)), ${BELOW_SAFE_TOP})`;

  return (
    <>
      <Box
        ref={scrimRef}
        aria-hidden
        data-obsidian-sheet-scrim="true"
        onPointerDown={dismissBackdrop.onPointerDown}
        onPointerMove={dismissBackdrop.onPointerMove}
        onPointerUp={dismissBackdrop.onPointerUp}
        onPointerCancel={dismissBackdrop.onPointerCancel}
        onClick={dismissBackdrop.onClick}
        sx={{
          position: "fixed",
          inset: 0,
          bgcolor: "common.black",
          zIndex: z,
          opacity: 0,
          touchAction: "none",
        }}
      />
      <Paper
        ref={sheetRef}
        role="dialog"
        aria-modal="true"
        aria-label={ariaLabel ?? (typeof title === "string" ? title : undefined)}
        data-detent-sheet="true"
        data-obsidian-sheet="true"
        elevation={0}
        onPointerDown={(event) => event.stopPropagation()}
        onClick={(event) => event.stopPropagation()}
        onTransitionEnd={(event) => {
          if (
            event.target === event.currentTarget &&
            event.propertyName === "transform"
          ) {
            delete event.currentTarget.dataset["detentMoving"];
            if (movingTimerRef.current !== null) {
              globalThis.clearTimeout(movingTimerRef.current);
              movingTimerRef.current = null;
            }
          }
        }}
        sx={{
          position: "fixed",
          left: inset,
          right: inset,
          bottom,
          maxHeight,
          height: height ?? (fill ? maxHeight : undefined),
          zIndex: z + 1,
          willChange: "transform",
          contain: "layout paint",
          display: "flex",
          flexDirection: "column",
          overflow: "hidden",
          borderRadius: `${String(OBSIDIAN_SHEET_RADIUS_PX)}px ${String(OBSIDIAN_SHEET_RADIUS_PX)}px 0 0`,
          border: "none",
          bgcolor: "background.paper",
          backgroundImage: "none",
          boxShadow: (t) =>
            `0 8px 28px ${
              cssTint(shadeVar(t.palette.mode), t.palette.mode === "dark" ? 0.38 : 0.12)
            }`,
          outline: "none",
          transformOrigin: "center bottom",
          transform: "translate3d(0, 100dvh, 0) scale(0.96)",
        }}
      >
        <Box
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={() => finishDrag(true)}
          onPointerCancel={() => finishDrag(false)}
          onLostPointerCapture={() => finishDrag(false)}
          sx={{
            flexShrink: 0,
            touchAction: "none",
            cursor: dismissal === "blocked" ? "default" : "grab",
            userSelect: "none",
            minHeight: title == null ? HANDLE_HEIGHT : undefined,
          }}
        >
          <ObsidianGrabberPill hasTitle={title != null} />
          {title != null && <ObsidianTitleRow title={title} actions={headerActions} onDismiss={headerDismiss ? dismiss : undefined} />}
        </Box>
        <Box
          ref={bodyRef}
          sx={{
            flex: fill ? "1 1 auto" : "0 1 auto",
            minHeight: 0,
            overflowY: "auto",
            WebkitOverflowScrolling: "touch",
            overscrollBehavior: "contain",
            px: 2.25,
            pb: actions == null
              ? floatingDismiss
                ? `calc(76px + ${SAFE_INSIDE})`
                : SAFE_INSIDE
              : 0.75,
            "[data-detent-moving] &": { transform: "none" },
          }}
        >
          {children}
        <ScrollEdges /></Box>
        <ObsidianSheetFooter
          actions={actions}
          floatingDismiss={floatingDismiss}
          bodyScrolls={bodyScrolls}
          sheetRef={sheetRef}
          dismiss={dismiss}
        />
      </Paper>
    </>
  );
}

/** The existing mobile decision shelf and floating reader dismissal. */
function ObsidianSheetFooter({
  actions,
  floatingDismiss,
  bodyScrolls,
  sheetRef,
  dismiss,
}: {
  actions: ReactNode;
  floatingDismiss: boolean;
  bodyScrolls: boolean;
  sheetRef: React.RefObject<HTMLDivElement | null>;
  dismiss: () => void;
}): ReactNode {
  return (
    <>
      {actions == null && floatingDismiss
        ? (
          <Box
            data-obsidian-sheet-footer="overlay"
            sx={(t) => ({
              ...readerBottomEdge(t, t.palette.background.paper),
              position: "absolute",
              left: 0,
              right: 0,
              bottom: 0,
              zIndex: 2,
              px: 2,
              pt: 0.5,
              pb: FLOATING_CONTROLS_BOTTOM,
              pointerEvents: "none",
            })}
          >
            <MobileSheetDismiss onClose={dismiss} />
          </Box>
        )
        : null}
      {actions == null ? <SheetKeyboardDismiss standalone /> : (
        <Box
          data-mobile-decision-footer-shelf
          onPointerDownCapture={beginDecisionPress}
          onPointerDown={(event) => {
            // Keep the keyboard and its action targets stationary until the
            // selected click runs. Dismiss keyboard owns the explicit blur.
            if (event.target instanceof Element && event.target.closest("button") && sheetRef.current?.contains(document.activeElement)) event.preventDefault();
          }}
          sx={(theme) => ({
            flexShrink: 0,
            display: "flex",
            justifyContent: "space-between",
            alignItems: "stretch",
            flexWrap: "nowrap",
            gap: 1,
            px: 2.25,
            pt: 1,
            pb: SAFE_INSIDE,
            // The SAME plate every other Cancel/confirm bar uses — a confirm
            // card and a sheet footer are one decision surface with two
            // hosts, so they must not drift apart (decisionShelf.ts).
            ...decisionShelfSurface(theme, { riser: bodyScrolls }),
          })}
        >
          <SheetActionKeyboardScope>{actions}</SheetActionKeyboardScope>
        </Box>
      )}
    </>
  );
}
