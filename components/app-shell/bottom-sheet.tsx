// BottomSheet — the unified modal-sheet primitive.
//
// One affordance, two surfaces by viewport:
//   • mobile (< sm): the shared DetentSheet — a momentum two-detent sheet that
//     slides up from the bottom (drag the bar to expand, flick down to dismiss).
//   • desktop (≥ sm): a centered MUI Dialog — a sheet + drag handle read wrong
//     on a wide, pointer-driven screen.
//
// The mobile feel lives entirely in DetentSheet (dep-free, non-Modal so it never
// perturbs a hosted iframe). BottomSheet just maps its title/children/actions
// onto DetentSheet's header/body/footer, so every app's modal sheet shares the
// exact same behaviour. Every app's modal sheet should use THIS, not a bespoke
// Drawer.

import CloseIcon from "@mui/icons-material/Close";
import { MobileSheetContextDock, type SheetDockContext } from "./sheet-context-dock";
import ArrowBackIosNewRounded from "@mui/icons-material/ArrowBackIosNewRounded";
import {
  alpha,
  Box,
  ButtonBase,
  Dialog,
  DialogContent,
  DialogTitle,
  IconButton,
  Typography,
  useMediaQuery,
  useTheme,
} from "@mui/material";
import {
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
} from "react";

import { DetentSheet } from "./detent-sheet.tsx";
import { floatingIslandSurfaceSx } from "./reader-bottom-edge.ts";
import { ScrollEdges } from "./scroll-edges.tsx";

const DISMISS_TAP_MOVE_SLOP_PX = 10;
const DISMISS_TAP_MAX_MS = 800;
const RETARGETED_CLICK_GUARD_MS = 500;
const MOBILE_SHEET_DISMISS_BUTTON_PX = 46;
// FloatingActionIsland contributes 4px inline padding and a 1px border on
// each side. Keep the shell large enough that its centred button never spills
// into the clipped rim.
const MOBILE_SHEET_DISMISS_ISLAND_PX = MOBILE_SHEET_DISMISS_BUTTON_PX + 2 * (4 + 1);

/**
 * After a touch dismiss unmounts the sheet, Mobile Safari can still deliver
 * the compatibility click to whatever now occupies that point — sheet body
 * underneath an overlay footer, or the page behind the sheet. Swallow those
 * leftover mouse/click events at the document for one Safari click window.
 */
function swallowRetargetedClicks(ms = RETARGETED_CLICK_GUARD_MS): void {
  const until = performance.now() + ms;
  const swallow = (event: Event): void => {
    if (performance.now() > until) {
      remove();
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    event.stopImmediatePropagation();
  };
  const remove = (): void => {
    document.removeEventListener("click", swallow, true);
    document.removeEventListener("mouseup", swallow, true);
  };
  document.addEventListener("click", swallow, true);
  document.addEventListener("mouseup", swallow, true);
  globalThis.setTimeout(remove, ms);
}

/**
 * Commit a stationary touch on pointerup. Prevent the touch pointer sequence's
 * compatibility click before closing: this button unmounts synchronously, so
 * Mobile Safari can otherwise retarget the delayed click to newly revealed
 * content underneath the sheet. Mouse and keyboard activation continue to use
 * the native click path.
 */
function useReliableDismissTap(onClose: () => void): {
  onPointerDown: (event: ReactPointerEvent<HTMLButtonElement>) => void;
  onPointerMove: (event: ReactPointerEvent<HTMLButtonElement>) => void;
  onPointerUp: (event: ReactPointerEvent<HTMLButtonElement>) => void;
  onPointerCancel: (event: ReactPointerEvent<HTMLButtonElement>) => void;
  onClick: (event: ReactMouseEvent<HTMLButtonElement>) => void;
} {
  const startRef = useRef<{ pointerId: number; x: number; y: number; at: number } | null>(null);
  const suppressClickRef = useRef(false);
  const clearTimerRef = useRef<ReturnType<typeof globalThis.setTimeout> | null>(null);

  const clearSuppressionLater = useCallback((): void => {
    if (clearTimerRef.current !== null) {
      globalThis.clearTimeout(clearTimerRef.current);
    }
    clearTimerRef.current = globalThis.setTimeout(() => {
      suppressClickRef.current = false;
      clearTimerRef.current = null;
    }, 700);
  }, []);

  useEffect(() => (): void => {
    if (clearTimerRef.current !== null) {
      globalThis.clearTimeout(clearTimerRef.current);
    }
  }, []);

  const onPointerDown = useCallback((event: ReactPointerEvent<HTMLButtonElement>): void => {
    event.stopPropagation();
    suppressClickRef.current = false;
    if (event.pointerType !== "touch" || !event.isPrimary) {
      startRef.current = null;
      return;
    }
    // Cancelling the primary touch pointer sequence prevents WebKit from
    // synthesizing a later mouse/click sequence after this button unmounts.
    event.preventDefault();
    startRef.current = {
      pointerId: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      at: event.timeStamp,
    };
  }, []);

  const onPointerMove = useCallback((event: ReactPointerEvent<HTMLButtonElement>): void => {
    event.stopPropagation();
    const start = startRef.current;
    if (!start || start.pointerId !== event.pointerId) {
      return;
    }
    event.preventDefault();
    if (
      Math.abs(event.clientX - start.x) > DISMISS_TAP_MOVE_SLOP_PX ||
      Math.abs(event.clientY - start.y) > DISMISS_TAP_MOVE_SLOP_PX
    ) {
      startRef.current = null;
    }
  }, []);

  const onPointerUp = useCallback((event: ReactPointerEvent<HTMLButtonElement>): void => {
    event.stopPropagation();
    const start = startRef.current;
    startRef.current = null;
    if (
      !start ||
      start.pointerId !== event.pointerId ||
      event.timeStamp - start.at > DISMISS_TAP_MAX_MS
    ) {
      return;
    }
    event.preventDefault();
    suppressClickRef.current = true;
    clearSuppressionLater();
    swallowRetargetedClicks();
    onClose();
  }, [clearSuppressionLater, onClose]);

  const onPointerCancel = useCallback((event: ReactPointerEvent<HTMLButtonElement>): void => {
    event.stopPropagation();
    startRef.current = null;
  }, []);

  const onClick = useCallback((event: ReactMouseEvent<HTMLButtonElement>): void => {
    event.stopPropagation();
    if (suppressClickRef.current) {
      suppressClickRef.current = false;
      event.preventDefault();
      return;
    }
    onClose();
  }, [onClose]);

  return { onPointerDown, onPointerMove, onPointerUp, onPointerCancel, onClick };
}

export interface BottomSheetProps {
  readonly islandContext?: SheetDockContext | undefined;
  readonly hideMobileTitle?: boolean;
  readonly readerTopBleed?: boolean;
  readonly open: boolean;
  readonly onClose: () => void;
  /** Heading shown at the top of the sheet/dialog. */
  readonly title?: ReactNode;
  /** Body content (scrolls when it overflows the sheet). */
  readonly children: ReactNode;
  /** Optional action row pinned to the bottom (e.g. Save / Cancel). */
  readonly actions?: ReactNode;
  /**
   * Desktop/tablet dialog width. Default is a compact ~444px dialog (right for
   * a handful of rows). Pass `wide` for content-rich surfaces (a palette grid +
   * font list + reading controls) so the dialog scales with the viewport
   * instead of staying cramped: ~560px on tablets, ~720px on wide desktops,
   * still shrinking to fit a narrow tablet. No effect on the mobile sheet.
   */
  readonly wide?: boolean;
  /**
   * Force the bottom-sheet surface regardless of viewport width. Default is
   * width-driven (sheet `< sm`, centered dialog otherwise). Set this when the
   * host puts its chrome at the bottom on a wider tier too (e.g. a mobile-
   * browser-style bottom navbar on a tablet), so its modals keep rising from
   * the bottom instead of switching to a centered dialog.
   */
  readonly forceSheet?: boolean;
  /** Frosted-glass surface on the mobile sheet — forwarded to DetentSheet's
   *  `frosted` variant (translucent 磨砂玻璃 material + lighter scrim). No effect on
   *  the desktop dialog. Default false = solid. */
  readonly frosted?: boolean;
  /** Near-full-screen cover on the mobile sheet — forwarded to DetentSheet's
   *  `cover` variant (微信读书 / iOS pageSheet feel, frosted). No effect on the
   *  desktop dialog. Default false. */
  readonly cover?: boolean;
  /**
   * Mobile dismiss placement. The shared liquid-glass footer island is the
   * default; `header` is an explicit conventional close button, while `none`
   * lets a confirmation or custom action footer own dismissal. Desktop dialogs
   * are intentionally unchanged.
   */
  readonly mobileDismiss?: "header" | "footer" | "none";
  /** Render the mobile footer as a detached glass overlay over the scroll body.
   *  The body still reserves scroll clearance behind it. */
  readonly floatingActions?: boolean;
  /** Skip the entrance slide for a lightweight nested picker. Default true. */
  readonly animateOnOpen?: boolean;
  /** A nested level of a multi-level sheet: the mobile footer island shows
   *  Back beside Close. Desktop dialogs are unchanged. */
  readonly onBack?: (() => void) | undefined;
  /** Icon actions between Back and Close in that island (a nested level's
   * own controls, such as Details or jumping to the start or end). */
  readonly islandActions?: readonly IslandAction[] | undefined;
  /** Mobile cover: a header node replacing the grab handle and title, for a
   * level that names itself in one dense, draggable row. */
  readonly denseHeader?: ReactNode;
  /** Mobile cover body that does not scroll: the content fills it edge to edge
   *  and owns its scroller (an embedded transcript). */
  readonly fill?: boolean;
  /** Optional non-cover maxHeight override (e.g. half-screen triage peek). */
  readonly maxHeight?: string | undefined;
  /** Disable DetentSheet's mid-peek stop for short triage sheets. */
  readonly peekDetent?: boolean | undefined;
  /** Custom mobile footer dock (replaces the default dismiss island). */
  readonly footerDock?: ReactNode | undefined;
}

export function FloatingActionIsland(
  {
    children,
    columns = "1fr",
    maxWidth,
    minHeight = MOBILE_SHEET_DISMISS_ISLAND_PX,
    rim = "defined",
    compact = false,
  }: {
    readonly children: ReactNode;
    readonly columns?: string;
    readonly maxWidth?: number | string;
    readonly minHeight?: number | string;
    readonly rim?: "defined" | "soft";
    readonly compact?: boolean;
  },
): ReactNode {
  const softRim = rim === "soft";
  return (
    <Box
      data-floating-action-island
      sx={(t) => ({
        position: "relative",
        pointerEvents: "auto",
        isolation: "isolate",
        overflow: "hidden",
        width: "100%",
        maxWidth,
        minHeight,
        px: 0.5,
        py: compact ? 0.125 : 0.375,
        display: "grid",
        gridTemplateColumns: columns,
        alignItems: "center",
        gap: compact ? 0 : 0.5,
        "& .MuiSvgIcon-root": { fontSize: "1.5rem", width: "1.5rem", height: "1.5rem" },
        borderRadius: compact ? "1.25rem" : 999,
        ...floatingIslandSurfaceSx(t, { softRim, compact }),
        userSelect: "none",
        WebkitUserSelect: "none",
        "& > *": { position: "relative", zIndex: 1 },
      })}
    >
      {children}
    </Box>
  );
}

export interface MobileSheetAction {
  readonly key: string;
  readonly label: string;
  readonly icon: ReactNode;
  readonly onPress: () => void;
  readonly visible?: boolean;
  readonly disabled?: boolean;
  /** Why the action is held in its place: shown and reachable, never run. */
  readonly held?: string | undefined;
}

/**
 * A compact liquid-glass action island whose material continuously grows from
 * one circular action into a multi-action capsule. Slots stay mounted while
 * hidden so both the shell and its contents can animate back to one action
 * without a second glass layer flashing in or out.
 */
export function MobileSheetActionGroup(
  { actions }: { readonly actions: readonly MobileSheetAction[] },
): ReactNode {
  const visibleCount = Math.max(
    1,
    actions.reduce((count, action) => count + (action.visible === false ? 0 : 1), 0),
  );
  const width = MOBILE_SHEET_DISMISS_ISLAND_PX + (visibleCount - 1) * 50;
  return (
    <Box
      data-mobile-sheet-footer-shield
      onPointerDown={(event) => event.stopPropagation()}
      onClick={(event) => event.stopPropagation()}
      sx={{
        width: "100%",
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        // Only the glass island owns hits; the full-width alignment row must
        // leave the underlying scroll body reachable beside it.
        pointerEvents: "none",
      }}
    >
      <Box
        sx={{
          width,
          maxWidth: "100%",
          transition: "width 420ms cubic-bezier(0.22, 1, 0.36, 1)",
          willChange: "width",
        }}
      >
        <FloatingActionIsland maxWidth="100%">
          <Box
            sx={{
              minWidth: 0,
              height: 46,
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            {actions.map((action, index) => {
              const visible = action.visible !== false;
              const handlePress = action.onPress;
              return (
                <Box
                  key={action.key}
                  aria-hidden={!visible}
                  sx={{
                    position: "relative",
                    flex: "0 0 auto",
                    width: visible ? 46 : 0,
                    ml: visible && index > 0 ? 0.5 : 0,
                    opacity: visible ? 1 : 0,
                    transform: visible ? "scale(1)" : "scale(0.72)",
                    overflow: "hidden",
                    pointerEvents: visible ? "auto" : "none",
                    transition: [
                      "width 420ms cubic-bezier(0.22, 1, 0.36, 1)",
                      "margin-left 420ms cubic-bezier(0.22, 1, 0.36, 1)",
                      "opacity 180ms ease",
                      "transform 360ms cubic-bezier(0.22, 1, 0.36, 1)",
                    ].join(", "),
                  }}
                >
                  <ButtonBase
                    aria-label={action.label}
                    disabled={action.disabled}
                    data-service-later={action.held}
                    aria-disabled={action.held ? true : undefined}
                    aria-description={action.held}
                    tabIndex={visible ? 0 : -1}
                    onClick={(event) => {
                      // MobileSheetActionGroup is used as an inline overlay
                      // footer. Do not let an action also activate the page
                      // component that owns the sheet.
                      event.stopPropagation();
                      handlePress();
                    }}
                    onPointerDown={(event) => event.stopPropagation()}
                    sx={{
                      color: "text.primary",
                      width: 46,
                      height: 46,
                      borderRadius: 999,
                      display: "inline-flex",
                      alignItems: "center",
                      justifyContent: "center",
                      fontWeight: 650,
                      // Match IconButton glyphs at every reading scale. Inline
                      // em sizes otherwise inherit the smaller native button
                      // font. Explicit SVG geometry also avoids minimum-font
                      // clamping on mobile browsers.
                      "& .MuiSvgIcon-root": {
                        fontSize: "1.5rem",
                        width: "1.5rem",
                        height: "1.5rem",
                      },
                      transition: [
                        "transform 160ms cubic-bezier(0.22, 1, 0.36, 1)",
                        "background-color 160ms ease",
                      ].join(", "),
                      "&:active": {
                        transform: "scale(0.94)",
                        bgcolor: (t) => alpha(t.palette.primary.main, t.palette.mode === "dark" ? 0.14 : 0.09),
                      },
                      "&:focus-visible": {
                        outline: "2px solid",
                        outlineColor: "primary.main",
                        outlineOffset: -2,
                      },
                      "&.Mui-disabled": { color: "text.disabled" },
                    }}
                  >
                    {action.icon}
                  </ButtonBase>
                </Box>
              );
            })}
          </Box>
        </FloatingActionIsland>
      </Box>
    </Box>
  );
}

export function IslandGlyphButton(
  { onActivate, label, children }: {
    readonly onActivate: () => void;
    readonly label: string;
    readonly children: ReactNode;
  },
): ReactNode {
  const tap = useReliableDismissTap(onActivate);
  return (
    <ButtonBase
      aria-label={label}
      {...tap}
      sx={{
        color: "text.primary",
        height: MOBILE_SHEET_DISMISS_BUTTON_PX,
        borderRadius: 999,
        display: "grid",
        placeItems: "center",
        touchAction: "manipulation",
        transition: "transform 160ms cubic-bezier(0.22, 1, 0.36, 1)",
        "&:active": { transform: "scale(0.94)" },
        "&:focus-visible": { outline: "2px solid", outlineColor: "primary.main", outlineOffset: 2 },
      }}
    >
      {children}
    </ButtonBase>
  );
}

export interface IslandAction {
  /** Its accessible name; the island shows only the icon. */
  readonly label: string;
  readonly icon: ReactNode;
  readonly onActivate: () => void;
}

/** Back and Close in one glass island, for a nested level of a sheet, with
 * optional icon actions between them. */
export function MobileSheetBackDismiss(
  { onBack, onClose, actions }: {
    readonly onBack: () => void;
    readonly onClose: () => void;
    readonly actions?: readonly IslandAction[] | undefined;
  },
): ReactNode {
  const extra = actions ?? [];
  const cells = extra.length + 2;
  return (
    <Box
      data-mobile-sheet-footer-shield
      onPointerDown={(event) => event.stopPropagation()}
      onClick={(event) => event.stopPropagation()}
      sx={{
        width: "100%",
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        pointerEvents: "none",
      }}
    >
      <FloatingActionIsland
        columns={`repeat(${cells}, ${MOBILE_SHEET_DISMISS_BUTTON_PX}px)`}
        // Glyph cells, their gaps and the island's own padding and rim.
        maxWidth={cells * MOBILE_SHEET_DISMISS_BUTTON_PX + (cells - 1) * 4 +
          2 * (4 + 1)}
        minHeight={MOBILE_SHEET_DISMISS_ISLAND_PX}
      >
        <IslandGlyphButton onActivate={onBack} label="Back">
          <ArrowBackIosNewRounded fontSize="small" sx={{ transform: "translateX(-1px)" }} />
        </IslandGlyphButton>
        {extra.map((action) => (
          <IslandGlyphButton key={action.label} onActivate={action.onActivate} label={action.label}>
            {action.icon}
          </IslandGlyphButton>
        ))}
        <IslandGlyphButton onActivate={onClose} label="Close">
          <CloseIcon fontSize="small" sx={{ transform: "translate(-0.75px, -0.5px)" }} />
        </IslandGlyphButton>
      </FloatingActionIsland>
    </Box>
  );
}

export function MobileSheetDismiss(
  { onClose, label = "Close" }: { readonly onClose: () => void; readonly label?: string },
): ReactNode {
  const {
    onPointerDown: handlePointerDown,
    onPointerMove: handlePointerMove,
    onPointerUp: handlePointerUp,
    onPointerCancel: handlePointerCancel,
    onClick: handleClick,
  } = useReliableDismissTap(onClose);
  return (
    <Box
      data-mobile-sheet-footer-shield
      onPointerDown={(event) => event.stopPropagation()}
      onClick={(event) => event.stopPropagation()}
      sx={{
        width: "100%",
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        pointerEvents: "none",
      }}
    >
      <ButtonBase
        aria-label={label}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onPointerCancel={handlePointerCancel}
        onClick={handleClick}
        sx={{
          color: "text.primary",
          width: MOBILE_SHEET_DISMISS_ISLAND_PX,
          maxWidth: "100%",
          borderRadius: 999,
          display: "block",
          pointerEvents: "auto",
          touchAction: "manipulation",
          transition: "transform 160ms cubic-bezier(0.22, 1, 0.36, 1)",
          "&:active": { transform: "scale(0.94)" },
          "&:focus-visible": { outline: "2px solid", outlineColor: "primary.main", outlineOffset: 2 },
        }}
      >
        <FloatingActionIsland maxWidth="100%" minHeight={MOBILE_SHEET_DISMISS_ISLAND_PX}>
          <Box
            aria-hidden
            sx={{
              height: MOBILE_SHEET_DISMISS_BUTTON_PX,
              display: "grid",
              placeItems: "center",
            }}
          >
            <CloseIcon
              fontSize="small"
              // The crossed diagonals are mathematically centred but read a touch
              // low/right inside a luminous circle. Keep the island on the exact
              // layout centre and correct only the glyph's optical centre.
              sx={{ transform: "translate(-0.75px, -0.5px)" }}
            />
          </Box>
        </FloatingActionIsland>
      </ButtonBase>
    </Box>
  );
}

function resolveBottomSheetFooter(
  props: Pick<BottomSheetProps, "footerDock" | "actions" | "islandContext" | "onBack" | "onClose" | "islandActions"> & { mobileDismiss: "header" | "footer" | "none" },
): ReactNode {
  if (props.footerDock != null) return props.footerDock;
  if (props.actions == null && props.mobileDismiss !== "footer") return undefined;
  return (
    <Box sx={{ width: "100%", display: "flex", flexDirection: "column", alignItems: "center", gap: 1 }}>
      {props.actions != null && <Box sx={{ width: "100%", display: "flex", justifyContent: "flex-end", gap: 1 }}>{props.actions}</Box>}
      {props.mobileDismiss === "footer" && (props.islandContext
        ? <MobileSheetContextDock context={props.islandContext} onBack={props.onBack} onClose={props.onClose} actions={props.islandActions} />
        : props.onBack
        ? <MobileSheetBackDismiss onBack={props.onBack} onClose={props.onClose} actions={props.islandActions} />
        : <MobileSheetDismiss onClose={props.onClose} />)}
    </Box>
  );
}

export function BottomSheet(
  {
    open,
    onClose,
    title,
    children,
    actions,
    wide = false,
    forceSheet = false,
    frosted = false,
    cover = false,
    mobileDismiss = "footer",
    floatingActions = true,
    animateOnOpen = true,
    onBack,
    islandActions,
    islandContext,
    hideMobileTitle = false,
    readerTopBleed = hideMobileTitle,
    denseHeader,
    fill = false,
    maxHeight,
    peekDetent = true,
    footerDock,
  }: BottomSheetProps,
): ReactNode {
  const theme = useTheme();
  // useMediaQuery must run unconditionally (rules of hooks); OR with forceSheet
  // after.
  const widthIsMobile = useMediaQuery(theme.breakpoints.down("sm"));
  const isMobile = forceSheet || widthIsMobile;

  // Desktop: a centered dialog. A bottom sheet (and its drag handle) only makes
  // sense on a touch/phone viewport. `fullWidth` + a Paper maxWidth cap lets the
  // dialog fill the viewport up to the cap, so narrow tablets shrink it while
  // wide screens get the full width — `wide` raises the cap per breakpoint.
  if (!isMobile) {
    return (
      <Dialog
        open={open}
        onClose={onClose}
        maxWidth={false}
        fullWidth
        PaperProps={{ sx: { maxWidth: wide ? { sm: 560, lg: 720 } : 444 } }}
      >
        {title == null ? null : <DialogTitle sx={{ fontWeight: 700 }}>{title}</DialogTitle>}
        <DialogContent>{children}<ScrollEdges /></DialogContent>
        {actions == null
          ? null
          : <Box sx={{ display: "flex", justifyContent: "flex-end", gap: 1, px: 3, pb: 2 }}>{actions}</Box>}
      </Dialog>
    );
  }

  // Mobile: the shared momentum sheet. The title row rides the drag bar; its
  // close button stops pointerdown so a tap closes instead of starting a drag.
  return (
    <DetentSheet
      open={open}
      onClose={onClose}
      frosted={frosted}
      cover={cover}
      maxHeight={maxHeight}
      peekDetent={peekDetent}
      animateOnOpen={animateOnOpen}
      footerOverlay={floatingActions}
      fillBody={fill && cover}
      readerTopBleed={readerTopBleed}
      grabber={denseHeader == null && !readerTopBleed}
      ariaLabel={islandContext?.title ?? (typeof title === "string" ? title : undefined)}
      // Dim the standalone status bar in lockstep with the scrim, and — since
      // surfaceColor is also what DetentSheet RESTORES the bar to on close —
      // make that resting colour the page's, not the sheet's. The status-bar
      // strip sits in the scrim gap ABOVE the sheet, over the dimmed page
      // (`background.default`, the app's body + AppBar surface), not over the
      // sheet's `paper`. Using `default` both dims the strip against the right
      // base AND leaves the bar matching the navbar after close — paper left it
      // a shade off the navbar every time the theme changed (theme is only
      // switchable from inside a sheet). Reactive, so a theme switch while the
      // sheet is open restores the new theme's colour. Inert when hosted.
      surfaceColor={theme.palette.background.default}
      header={islandContext || hideMobileTitle ? undefined : denseHeader != null ? denseHeader : title == null ? <Box sx={{ pb: 0.5 }} /> : (
        <Box
          sx={{
            display: "flex",
            alignItems: "center",
            gap: 1,
            pl: 2,
            // The close button is the sheet's primary dismiss; on a phone it sits
            // at the right edge. Drop edge="end" (its negative margin pinned the
            // small glyph to the iOS rounded corner / back-swipe edge) and floor a
            // right inset instead.
            pr: "max(env(safe-area-inset-right), 16px)",
            pb: 1,
          }}
        >
          <Typography variant="subtitle1" sx={{ fontWeight: 700, flexGrow: 1 }}>
            {title}
          </Typography>
          {mobileDismiss === "header" && (
            <IconButton
              aria-label="close"
              size="small"
              onClick={(event) => {
                event.stopPropagation();
                onClose();
              }}
              onPointerDown={(e) => e.stopPropagation()}
              // ≥40px target on touch (the close affordance every sheet shares);
              // compact on desktop.
              sx={{ width: { xs: 40, lg: 34 }, height: { xs: 40, lg: 34 } }}
            >
              <CloseIcon fontSize="small" />
            </IconButton>
          )}
        </Box>
      )}
      footer={resolveBottomSheetFooter({ footerDock, actions, mobileDismiss, islandContext, onBack, onClose, islandActions })}
    >
      {
        /* The sheet body is edge-to-edge; a modal sheet's text/controls want a
          side gutter, so add it here (every BottomSheet consumer inherits it). */
      }
      {fill && cover
        ? (
          <Box sx={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }}>
            {children}
          </Box>
        )
        : <Box sx={{ px: 2 }}>{children}</Box>}
    </DetentSheet>
  );
}
