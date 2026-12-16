import { AgentChangeNotice } from "../agents/AgentsNavigation";
import { MobileDocRefHost } from "../pinnedDocs/MobileDocRefHost";
import { Box, Stack, type Theme } from "@mui/material";
import type React from "react";
import { lazy, Suspense } from "react";
import { flushSync } from "react-dom";
import type { SettingsProductFocus } from "../appSettings";
import type { DraftFlush } from "../documents/DraftEditor";
import { WorkspaceDraftPane, type WorkspaceDraftAction } from "../documents/WorkspaceDraft";
import { MobilePageDock } from "../explore/ExploreSurface";
import { queueExploreFollowUp, type useExploreSessionState } from "../explore/exploreStore";
import { frostedChrome, frostedStatusChrome } from "../frostedGlass";
import { isImeKeyEvent } from "../imeKey";
import { claimKeyboard } from "../keyboardClaim";
import { MobileComposer } from "../mobile/MobileComposer";
import type { SessionMeta } from "../protocol";
import { LoadingState } from "../SessionList";
import { SessionRailStatus } from "../SessionRowTitle";
import type { ProviderSettingsTarget, SettingsTab } from "../SettingsShell";
import { desktopSize } from "../surface/desktopSize";
import type { useBackdropDismiss } from "../useBackdropDismiss";
import {
  DesktopComposer,
  DesktopStatusLine,
  DesktopWorkspace,
  EmptyWorkspaceState,
  StoreTranscript,
} from "./AppWorkspacePrimitives";
import type { ExploreComposeIntent } from "./useAppWorkspaceState";

export interface AppMobileChromeBackdropProps {
  mobile: boolean;
  splitActive: boolean;
  navbarAtBottom: boolean;
  draftRouteId: string | null;
  drawerOpen: boolean;
  floatingPanelHeight: string;
  transcriptScrollable: boolean;
  theme: Theme;
  mobileDrawerDimRef: React.RefObject<HTMLDivElement | null>;
  mobileFrostFollowRef: React.RefObject<HTMLDivElement | null>;
  mobileStatusChromeFollowRef: React.RefObject<HTMLDivElement | null>;
  closeSessionsPeek: ReturnType<typeof useBackdropDismiss<HTMLDivElement>>;
  settleMobileDrawerRef: React.MutableRefObject<
    ((open: boolean, initialVelocityPxPerMs?: number) => void) | null
  >;
}

function AppMobileGlassSlabs(props: AppMobileChromeBackdropProps): React.JSX.Element {
  const {
    mobile,
    splitActive,
    navbarAtBottom,
    floatingPanelHeight,
    transcriptScrollable,
    mobileStatusChromeFollowRef,
  } = props;
  return (
    <>
      {/* Mobile Transcript owns its paint-only safe-area gradient;
                    keep this follower unpainted there to avoid doubling the veil.
                    Top mode (desktop): a solid, full navbar-height
                    slab behind the transparent top AppBar, so Desktop keeps its
                    dense, stable chrome. Height tracks the measured
                    --navbar-h. pointer-events:none so taps reach the (lifted) navbar.
                    DROPPED in split mode: nothing scrolls under the AppBar (the transcript
                    is an in-flow column below it), so the bar just sits on the app surface. */}
      {!splitActive && (
        <Box
          ref={mobile && navbarAtBottom ? mobileStatusChromeFollowRef : undefined}
          aria-hidden
          data-detent-sheet-chrome="true"
          data-mobile-backdrop-chrome={mobile && navbarAtBottom ? "true" : undefined}
          data-mobile-drawer-follow={mobile && navbarAtBottom ? "true" : undefined}
          data-mobile-status-strip-material={mobile && navbarAtBottom ? "true" : undefined}
          sx={(t) => ({
            position: "absolute",
            top: 0,
            left: 0,
            right: 0,
            height: navbarAtBottom
              ? "var(--matrix-mobile-status-material-height, var(--cowboy-mobile-status-material-height))"
              : "var(--navbar-h, 0px)",
            // Behind the AppBar content (zIndex 2) but above the transcript (0).
            // Bottom mode's strip sits alone at the top, so keep it high.
            zIndex: navbarAtBottom ? (t) => t.zIndex.appBar : 1,
            pointerEvents: "none",
            // Hide under an open cover sheet — else this frosted strip
            // bleeds through as a bright band under the status bar.
            transition: "opacity 200ms ease",
            ...(navbarAtBottom
              ? mobile
                ? {}
                : frostedStatusChrome(t)
              : { backgroundColor: t.palette.background.default }),
            // Desktop: a hairline delineates the navbar. In LIGHT mode the
            // old `0 1px 24px` down-shadow smeared a gray cloud across the
            // lavender (a black shadow on a light tint always reads gray) —
            // dropped it; the hairline + the frosted blur are enough. Dark
            // mode keeps a soft shadow (it reads as depth there, not gray).
            ...(!navbarAtBottom && {
              borderBottom: 1,
              borderColor: "divider",
              boxShadow: t.palette.mode === "dark" ? "0 1px 24px color-mix(in oklch, var(--cb-surface-canvas) 50%, transparent)" : "none",
            }),
          })}
        />
      )}
      {/* ONE frosted-glass slab behind BOTH the composer and the navbar,
                    so they read as a single piece of glass — not two stacked panes
                    with a seam. Its height is exactly the measured floating stack,
                    pinned to the bottom (above the keyboard inset). The composer +
                    navbar above it are made transparent (no own backdrop-filter), so
                    there's ONE blur context and no dividing line. zIndex 1 sits it
                    over the absolute transcript (0) and under the panel content (2);
                    pointer-events:none so taps fall through to that content. */}
      {/* BOTTOM frosted glass. Bottom mode: covers composer + navbar (one
                    continuous slab — they share the bottom edge). Top mode (desktop):
                    covers the composer only (the navbar is its own slab at the top), so
                    the composer/action bar floats as frosted glass with the transcript
                    diffusing under it. Height tracks the measured vars per mode.
                    DROPPED in split mode: the composer is a real left column, not a float,
                    so there's no glass to lay behind it. */}
      {!splitActive && !mobile && (
        <Box
          aria-hidden
          data-mobile-composer-shell-material="true"
          data-detent-sheet-chrome="true"
          sx={{
            position: "absolute",
            left: 0,
            right: 0,
            bottom: "var(--kb-inset, 0px)",
            height: floatingPanelHeight,
            zIndex: 1,
            pointerEvents: "none",
            transition: "opacity 200ms ease",
            bgcolor: "transparent",
            backdropFilter: "blur(40px) saturate(180%) brightness(1.06)",
            WebkitBackdropFilter: "blur(40px) saturate(180%) brightness(1.06)",
          }}
        />
      )}
      {!splitActive && !mobile && (
        <Box
          aria-hidden
          data-mobile-composer-shell-material="true"
          data-detent-sheet-chrome="true"
          sx={{
            position: "absolute",
            left: 0,
            right: 0,
            bottom: `calc(var(--kb-inset, 0px) + ${floatingPanelHeight})`,
            height: "1px",
            zIndex: 1,
            pointerEvents: "none",
            transition: "opacity 200ms ease",
            bgcolor: "divider",
            boxShadow: transcriptScrollable
              ? (t) =>
                  `0 -1px 24px ${t.palette.mode === "dark" ? "color-mix(in oklch, var(--cb-surface-canvas) 50%, transparent)" : "color-mix(in oklch, var(--cb-text-primary) 7%, transparent)"}`
              : "none",
          }}
        />
      )}
    </>
  );
}

export function AppMobileChromeBackdrop(props: AppMobileChromeBackdropProps): React.JSX.Element {
  const {
    mobile,
    splitActive,
    draftRouteId,
    drawerOpen,
    floatingPanelHeight,
    mobileDrawerDimRef,
    mobileFrostFollowRef,
    closeSessionsPeek,
    settleMobileDrawerRef,
  } = props;
  return (
    <>
      {mobile && (
        <Box
          ref={mobileDrawerDimRef}
          data-mobile-drawer-dim="left"
          aria-hidden
          sx={{
            position: "absolute",
            inset: 0,
            zIndex: (t) => t.zIndex.modal - 1,
            // Paint only. A post-settle left/transform rewrite
            // restretches the gradient and makes the veil jump.
            bgcolor: "transparent",
            backgroundImage: (t) =>
              t.palette.mode === "dark"
                ? "linear-gradient(to right, color-mix(in oklch, var(--cb-surface-canvas) 46%, transparent), color-mix(in oklch, var(--cb-surface-canvas) 20%, transparent) 42%, color-mix(in oklch, var(--cb-surface-canvas) 5%, transparent))"
                : "linear-gradient(to right, color-mix(in oklch, var(--cb-text-primary) 24%, transparent), color-mix(in oklch, var(--cb-text-primary) 10%, transparent) 46%, color-mix(in oklch, var(--cb-text-primary) 3%, transparent))",
            opacity: 0,
            pointerEvents: "none",
          }}
        />
      )}
      {/* A mobile Draft is a focus-on-writing page (Obsidian): its
                    own floating top controls replace the bottom nav and the
                    glass slab behind it. */}
      {mobile && !splitActive && !draftRouteId && (
        <Box
          ref={mobileFrostFollowRef}
          aria-hidden
          data-mobile-composer-shell-material="true"
          data-mobile-backdrop-chrome="true"
          data-mobile-drawer-follow="true"
          sx={(t) => ({
            position: "absolute",
            left: 0,
            right: 0,
            bottom: 0,
            height: floatingPanelHeight,
            zIndex: 1,
            pointerEvents: "none",
            // Resting glass. This follower already has its
            // own translate3d; keep the filter during the
            // swipe so prepare does not rebuild the layer.
            ...frostedChrome(t),
          })}
        />
      )}
      {mobile && (
        <Box
          data-mobile-drawer-close="left"
          role="button"
          tabIndex={drawerOpen ? 0 : -1}
          aria-label="Close sessions"
          aria-hidden={!drawerOpen}
          onPointerDown={closeSessionsPeek.onPointerDown}
          onPointerMove={closeSessionsPeek.onPointerMove}
          onPointerUp={closeSessionsPeek.onPointerUp}
          onPointerCancel={closeSessionsPeek.onPointerCancel}
          onClick={closeSessionsPeek.onClick}
          onKeyDown={(event): void => {
            if (!isImeKeyEvent(event.nativeEvent) && (event.key === "Enter" || event.key === " ")) {
              event.preventDefault();
              settleMobileDrawerRef.current?.(false);
            }
          }}
          sx={{
            position: "absolute",
            top: 0,
            right: 0,
            bottom: 0,
            left: 0,
            zIndex: (t) => t.zIndex.modal - 1,
            pointerEvents: drawerOpen ? "auto" : "none",
            cursor: drawerOpen ? "pointer" : "default",
          }}
        />
      )}
      <AppMobileGlassSlabs {...props} />
    </>
  );
}

export interface AppMainPaneBodyProps {
  mobile: boolean;
  splitActive: boolean;
  navbarAtBottom: boolean;
  sessionsLoaded: boolean;
  sessionsCollapsed: boolean;
  active: SessionMeta | null;
  draftRouteId: string | null;
  draftBeforeLeave: React.MutableRefObject<DraftFlush>;
  setDraftAction: React.Dispatch<React.SetStateAction<WorkspaceDraftAction | null>>;
  settleMobileDrawerRef: React.MutableRefObject<
    ((open: boolean, initialVelocityPxPerMs?: number) => void) | null
  >;
  mobilePageRef: React.RefObject<HTMLDivElement | null>;
  attachComposer: (element: HTMLDivElement | null) => void;
  transcriptScrollable: boolean;
  setTranscriptScrollable: React.Dispatch<React.SetStateAction<boolean>>;
  exploreState: ReturnType<typeof useExploreSessionState>;
  changeTranscriptProjection: (sessionId: string, projection: "history" | "explore") => void;
  exploreComposeIntent: ExploreComposeIntent | null;
  setExploreComposeIntent: React.Dispatch<React.SetStateAction<ExploreComposeIntent | null>>;
  colWidth: number;
  colResizing: boolean;
  startColResize: (e: React.PointerEvent<HTMLDivElement>) => void;
  workCollapseIntent: "prompt" | "conversation" | null;
  promptRatio: number;
  openNewSession: () => void;
  openSettings: (
    tab: SettingsTab,
    section?: SettingsProductFocus,
    providerTarget?: ProviderSettingsTarget,
  ) => void;
}

function AppSplitDesktopWorkspace(
  props: AppMainPaneBodyProps & { active: SessionMeta },
): React.JSX.Element {
  const {
    active,
    colWidth,
    colResizing,
    startColResize,
    exploreState,
    changeTranscriptProjection,
    workCollapseIntent,
    sessionsCollapsed,
    promptRatio,
  } = props;
  return (
    <>
      <Suspense fallback={null}>
        <DesktopWorkspace
          promptWidth={colWidth}
          resizing={colResizing}
          onResizeStart={startColResize}
          sessionId={active.id}
          projection={exploreState.projection}
          onProjectionChange={(projection: "history" | "explore"): void =>
            changeTranscriptProjection(active.id, projection)
          }
          collapseIntent={workCollapseIntent}
          promptRatio={sessionsCollapsed ? promptRatio : null}
          conversationActivity={<SessionRailStatus session={active} />}
          prompt={
            active.system ? (
              <Box sx={{ p: 1.5, textAlign: "center", fontSize: desktopSize(13), opacity: 0.6 }}>
                View-only system session — managed by cowboy
              </Box>
            ) : (
              <Suspense fallback={null}>
                <DesktopComposer
                  key={active.id}
                  sessionId={active.id}
                  status={active.status}
                  variant="column"
                />
              </Suspense>
            )
          }
          conversation={
            <StoreTranscript
              desktopNavigation
              sessionId={active.id}
              status={active.status}
              provider={active.provider}
              cwd={active.cwd}
              topInset="0px"
              bottomInset="0px"
            />
          }
        />
      </Suspense>
      <Suspense fallback={null}>
        <AgentChangeNotice key={active.id} session={active} />
        <DesktopStatusLine sessionId={active.id} status={active.status} />
      </Suspense>
    </>
  );
}

function AppMobileSessionFooter(
  props: AppMainPaneBodyProps & { active: SessionMeta },
): React.JSX.Element {
  const {
    mobile,
    splitActive,
    navbarAtBottom,
    active,
    attachComposer,
    transcriptScrollable,
    exploreState,
    exploreComposeIntent,
    setExploreComposeIntent,
  } = props;
  return (
    <>
      {/* Composer order: mobile = 1 (above the bottom navbar); desktop =
                            2 (the very bottom, after the spacer). position:relative + zIndex
                            lifts the frosted composer above the absolute transcript layer. */}
      <Box
        ref={attachComposer}
        data-mobile-session-footer={mobile ? "true" : undefined}
        data-mobile-drawer-follow={mobile ? "true" : undefined}
        sx={{
          order: navbarAtBottom ? 1 : 2,
          minWidth: 0,
          width: "100%",
          alignSelf: "stretch",
          ...(mobile && {
            // The keyboard-resized column is the hard
            // height boundary. Let an overlong Composer
            // shrink inside it so the editor, rather than
            // the formatting/delivery rows, owns overflow.
            minHeight: 0,
            maxHeight: "100%",
            display: "flex",
            flexDirection: "column",
            bgcolor: "transparent",
            pointerEvents: "auto",
            // Explore's Page Dock is an editor launcher and
            // navigation aid, not part of the writing
            // surface. Remove it from the floating stack
            // while the primary editor owns the keyboard;
            // it returns after blur so the close-editor
            // action remains available.
            "&:has([data-mobile-primary-composer='true'][data-mobile-keyboard-open='true'] [data-mobile-editor-area]:focus-within) > [data-mobile-page-dock='true']":
              {
                display: "none",
              },
          }),
          // Lift the composer content above the frosted slab behind
          // it (zIndex 1) in BOTH modes — the composer is transparent,
          // the slab is the glass, the transcript scrolls under both.
          position: "relative",
          zIndex: 2,
        }}
      >
        {mobile && !splitActive && (
          <Box
            aria-hidden
            data-mobile-composer-shell-material="true"
            sx={{
              position: "absolute",
              left: 0,
              right: 0,
              top: 0,
              height: "1px",
              zIndex: 0,
              pointerEvents: "none",
              bgcolor: "divider",
              boxShadow: transcriptScrollable
                ? (t) =>
                    `0 -1px 24px ${
                      t.palette.mode === "dark" ? "color-mix(in oklch, var(--cb-surface-canvas) 50%, transparent)" : "color-mix(in oklch, var(--cb-text-primary) 7%, transparent)"
                    }`
                : "none",
            }}
          />
        )}
        <AgentChangeNotice key={active.id} session={active} />
        {active.system ? (
          <Box sx={{ p: 1.5, textAlign: "center", fontSize: desktopSize(13), opacity: 0.6 }}>
            View-only system session — managed by cowboy
          </Box>
        ) : exploreState.projection === "explore" ? (
          <>
            {exploreComposeIntent !== null && (
              <>
                <MobileComposer
                  key={active.id}
                  sessionId={active.id}
                  status={active.status}
                  autoFocus
                  onSubmitted={(): void => {
                    if (
                      exploreComposeIntent?.kind === "follow_up" &&
                      exploreComposeIntent.targetPageId
                    ) {
                      queueExploreFollowUp(
                        active.id,
                        exploreComposeIntent.targetPageId,
                        exploreComposeIntent.knownPageIds,
                      );
                    }
                    setExploreComposeIntent(null);
                  }}
                />
              </>
            )}
            <MobilePageDock
              sessionId={active.id}
              composeOpen={exploreComposeIntent !== null}
              onComposeToggle={(knownPageIds): void => {
                if (exploreComposeIntent !== null) {
                  setExploreComposeIntent(null);
                  return;
                }
                // Claim the iOS keyboard before mounting
                // the conditional composer, then let its
                // autoFocus transfer focus to CM6.
                claimKeyboard();
                setExploreComposeIntent({
                  kind: "new_page",
                  targetPageId: null,
                  knownPageIds,
                });
              }}
            />
          </>
        ) : (
          <MobileComposer key={active.id} sessionId={active.id} status={active.status} />
        )}
      </Box>
    </>
  );
}

function AppMobileSessionBody(
  props: AppMainPaneBodyProps & { active: SessionMeta },
): React.JSX.Element {
  const { mobile, navbarAtBottom, active, mobilePageRef, setTranscriptScrollable } = props;
  return (
    <>
      {/* Desktop: transcript is the full-height background
                            (absolute) and the navbar + composer float over it.
                            Mobile: the same column is in-flow so the footer
                            translates with the page instead of pinning. */}
      <Box
        ref={mobile ? mobilePageRef : undefined}
        data-mobile-drawer-surface={mobile ? "true" : undefined}
        sx={
          mobile
            ? {
                // Transcript-only sliding page. Composer and
                // navbar are siblings with their own
                // translate3d; iOS pins them if they live
                // inside this transformed box. Isolation +
                // overflow keep the peek one compositor
                // layer at rest, matching the Review page.
                flex: 1,
                minHeight: 0,
                minWidth: 0,
                display: "flex",
                flexDirection: "column",
                position: "relative",
                zIndex: 0,
                isolation: "isolate",
                overflow: "hidden",
                backfaceVisibility: "hidden",
                transformOrigin: "left center",
                bgcolor: "background.default",
                pointerEvents: "auto",
              }
            : {
                position: "absolute",
                inset: 0,
                zIndex: 0,
                display: "flex",
                flexDirection: "column",
              }
        }
      >
        <MobileDocRefHost sessionId={active.id}>
        <StoreTranscript
          desktopNavigation={false}
          sessionId={active.id}
          status={active.status}
          provider={active.provider}
          cwd={active.cwd}
          // Gate the composer slab's up-shadow on real
          // scroll-overflow (content under the glass).
          onScrollableChange={setTranscriptScrollable}
          // The iPad PWA shelf: content rests below the frost
          // and may pass beneath it after scrolling. The iPad
          // floor lives in the CSS variable, not a second
          // Transcript pad; an iPhone PWA has no strip at all.
          topInset={
            navbarAtBottom ? "var(--matrix-mobile-status-material-height, var(--cowboy-mobile-status-material-height))" : "var(--navbar-h, 0px)"
          }
          // Mobile footer is in-flow, so the transcript
          // already ends above it. Desktop still floats.
          bottomInset={mobile ? "0px" : "var(--transcript-bottom-inset, 0px)"}
        />
        </MobileDocRefHost>
      </Box>
      {/* Desktop still floats the composer over an absolute
                            transcript, so a flex spacer keeps the bars at the
                            column edges. Mobile owns a real in-flow column. */}
      {!mobile && <Box aria-hidden sx={{ order: navbarAtBottom ? 0 : 1, flex: 1 }} />}
      <AppMobileSessionFooter {...props} />
    </>
  );
}

export function AppMainPaneBody(props: AppMainPaneBodyProps): React.JSX.Element {
  const {
    mobile,
    splitActive,
    navbarAtBottom,
    sessionsLoaded,
    active,
    draftRouteId,
    draftBeforeLeave,
    setDraftAction,
    settleMobileDrawerRef,
    mobilePageRef,
    openNewSession,
  } = props;
  if (draftRouteId) {
    return (
      <Box
        ref={mobile ? mobilePageRef : undefined}
        data-mobile-drawer-surface={mobile ? "true" : undefined}
        sx={{
          flex: 1,
          minHeight: 0,
          minWidth: 0,
          position: "relative",
          pointerEvents: "auto",
          pt: mobile && navbarAtBottom ? "var(--matrix-system-top-clearance, var(--cowboy-system-top-clearance))" : 0,
        }}
      >
        <WorkspaceDraftPane
          id={draftRouteId}
          beforeLeave={draftBeforeLeave}
          onAction={(action) => flushSync(() => setDraftAction(action))}
          mobileNavigation={
            mobile
              ? {
                  onOpenSessions: () => settleMobileDrawerRef.current?.(true),
                }
              : undefined
          }
        />
      </Box>
    );
  }
  if (active) {
    return splitActive ? (
      <AppSplitDesktopWorkspace {...props} active={active} />
    ) : (
      <AppMobileSessionBody {...props} active={active} />
    );
  }
  return (
    <Box
      ref={mobile ? mobilePageRef : undefined}
      data-mobile-drawer-surface={mobile ? "true" : undefined}
      sx={{
        flex: 1,
        position: "relative",
        pointerEvents: mobile ? "auto" : undefined,
      }}
    >
      <Stack
        spacing={2}
        alignItems="center"
        sx={{
          position: "absolute",
          top: "50%",
          left: "50%",
          transform: "translate(-50%, -50%)",
          p: 3,
          width: "max-content",
          maxWidth: "calc(100% - 48px)",
        }}
      >
        {sessionsLoaded ? <EmptyWorkspaceState onNewSession={openNewSession} /> : <LoadingState />}
      </Stack>
    </Box>
  );
}

// Desktop-only lazy seam; the Mobile reader and Composer above are unchanged.
export const AppCockpitMainPaneBody = lazy(async () => {
  const module = await import("../desktop/tiling/CockpitMainPane");
  return { default: module.AppCockpitMainPaneBody };
});
