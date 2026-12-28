import { useSessionMeta } from "../../service/sessionOffers";
import { reviewsAvailable, ReviewCalls } from "../../service/ReviewCalls";
import { heldReason } from "../../service/serviceFunctions";
import { useSessionMeta } from "../../service/sessionOffers";
import { presentUiResponse } from "@cowboy/app-shell";
import { noteStallInteraction } from "../../stallContext";
import { useDraftRoute } from "../../documents/navigation";
import { useReviewOpenRequest } from "../../useReviewOpenRequest";
import { openMobileProduct } from "../appPagerMotion";
import { Box, Button } from "@mui/material";
import { useCallback, useEffect, useRef, useState } from "react";
import { navigationHaptic, prepareNavigationHaptic } from "../../haptic";
import {
  controlPlaneConnection,
  useActiveSessionId,
  useActiveWorkspaceBinding,
} from "../../controlPlane";
import { NativeReleaseUpdatePrompt } from "@cowboy/app-shell";
import { isAnyDetentSheetOpen } from "@cowboy/app-shell";
import { MobileConnectionBanner } from "../MobileConnectionBanner";
import { MobileSyncPill } from "../MobileSyncPill";
import { setSessionsDrawerOpen } from "../sessionsDrawerPresence";
import {
  isInteractiveTapTarget,
  OBSIDIAN_DRAWER_FLICK_PX_PER_MS,
  obsidianDrawerAbandonsToScroll,
  obsidianDrawerClaimsSwipe,
  obsidianDrawerDominance,
  obsidianDrawerLockPx,
} from "../../obsidianDrawerGesture";
import {
  bindTouchHoldSafetyGuards,
  expandedSelection,
  followDetachedTouchStream,
  hasHorizontalScroller,
  hasVerticalScroller,
  swipeCommits,
} from "../../touchGestures";
import type { Mode as ThemeMode } from "../../theme";
import {
  bindMobileSheetPresentationHold,
  mobilePeekRestLayerSx,
  mobilePresentationMovingRootSx,
  mobileSheetPresentationSx,
} from "../../mobilePresentationMotion";
import { holdStorePresentation } from "./mobileShellStore";
import { AgentApp } from "../agent/AgentApp";
import {
  drawerProgressOwnsPagerGesture,
  translatedSurfaceOwnsPagerGesture,
} from "../../mobileDrawerDepth";
import {
  MOBILE_DRAWER_SETTLE_EASING,
  mobileDrawerSettleDurationMs,
} from "../../mobileDrawerMotion";
import {
  MOBILE_OPEN_PRODUCT_EVENT,
  mobileProductFromEvent,
  nextMobileProduct,
  pagerDirectionAllowed,
  type PagerGesture,
  pagerIgnoresAdditionalTouch,
  pagerOffset,
  pagerOffsetIsWedged,
  pagerTargetOffset,
  shouldReservePagerStart,
  type MobileProduct,
} from "../appPagerMotion";
import { readDualStorage, writeDualStorage } from "../../storageCompat";
import { MobileReviewPage } from "../review/MobileReviewPage";
import { dismissMobileSoftwareKeyboardForSwipe } from "../../composer/mobileComposerFocus";

const PRODUCT_STORAGE_KEY = "matrix:mobile-product";
const LEGACY_PRODUCT_STORAGE_KEY = "cowboy:mobile-product";
const VELOCITY_COMMIT_PX_PER_MS = OBSIDIAN_DRAWER_FLICK_PX_PER_MS;
const MODAL_OVERLAY_SELECTOR = [
  ".MuiModal-root",
  ".MuiPopover-root",
  ".MuiDialog-root",
  ".MuiDrawer-root",
  "[role='dialog'][aria-modal='true']",
  "[data-mobile-pager-modal='true']",
].join(",");

function setPagerTransition(agentPage: HTMLElement, reviewPage: HTMLElement, transition: string): void {
  agentPage.style.transition = transition;
  reviewPage.style.transition = transition;
}

function restoredProduct(): MobileProduct {
  return readDualStorage(PRODUCT_STORAGE_KEY, LEGACY_PRODUCT_STORAGE_KEY) === "review"
    ? "review"
    : "agent";
}

function ignoredGestureTarget(
  target: EventTarget | null,
  boundary: HTMLElement,
): boolean {
  const element = target instanceof HTMLElement ? target : null;
  const focusedComposer = element?.closest(
    "[data-mobile-focus-composer='true']",
  );
  // Once any editor inside a Composer owns focus, its complete visible card is
  // one writing surface. In particular, the generous blank canvas around a
  // short message must not become a left/right product-navigation handle.
  const focusedComposerOwnsGesture =
    focusedComposer?.matches(":focus-within") === true;
  const explicitlyAllowsPager =
    element?.closest("[data-mobile-pager-allow]") != null;
  return (
    expandedSelection(globalThis.getSelection?.() ?? null) ||
    (!explicitlyAllowsPager &&
      (focusedComposerOwnsGesture ||
        element?.closest(
            "input, textarea, [contenteditable='true'], [data-mobile-pager-ignore]",
          ) != null ||
        hasHorizontalScroller(target, boundary)))
  );
}

function modalOwnsGesture(): boolean {
  return isAnyDetentSheetOpen() ||
    globalThis.document?.querySelector(MODAL_OVERLAY_SELECTOR) != null;
}

function spatialDrawerOwnsGesture(shell: HTMLElement): boolean {
  if (
    shell.querySelector(
      "[data-mobile-drawer-presented='true'], " +
        "[data-mobile-drawer-open='true'], [data-mobile-drawer-moving='true']",
    ) != null
  ) {
    return true;
  }
  const progressed = shell.querySelector("[data-mobile-drawer-progress]");
  if (
    progressed instanceof HTMLElement &&
    drawerProgressOwnsPagerGesture(progressed.getAttribute("data-mobile-drawer-progress"))
  ) {
    return true;
  }
  const surfaces = shell.querySelectorAll("[data-mobile-drawer-surface='true']");
  for (const surface of surfaces) {
    if (
      surface instanceof HTMLElement &&
      translatedSurfaceOwnsPagerGesture(surface.style.transform)
    ) {
      return true;
    }
  }
  return false;
}

type MobileProductShellProps = {
  themeMode: ThemeMode;
  onSetThemeMode: (mode: ThemeMode) => void;
  renderAgentPage?: (onDrawerOpenChange: (open: boolean) => void) => React.ReactNode;
  renderReviewPage?: (active: boolean, onDrawerOpenChange: (open: boolean) => void) => React.ReactNode;
};

export function MobileProductShell(
  { themeMode, onSetThemeMode, renderAgentPage, renderReviewPage }: MobileProductShellProps,
): React.JSX.Element {
  const draft = useDraftRoute();
  const [product, setProduct] = useState<MobileProduct>(() => draft.active ? "agent" : restoredProduct());
  const productRef = useRef(product);
  const agentDrawerOpenRef = useRef(false);
  const reviewDrawerOpenRef = useRef(false);
  const shellRef = useRef<HTMLDivElement>(null);
  const railRef = useRef<HTMLDivElement>(null);
  const agentPageRef = useRef<HTMLDivElement>(null);
  const reviewPageRef = useRef<HTMLDivElement>(null);
  const workspace = useActiveWorkspaceBinding();
  const { selected, joined, reviews, workTabs, reviewing, setShowReview } = useReviewPages();
  const agentOnly = draft.active || joined;
  useReviewOpenRequest(joined ? undefined : workspace?.sessionId, () => openMobileProduct("review"));
  const draftActiveRef = useRef(agentOnly);
  draftActiveRef.current = agentOnly;
  useEffect(() => { if (agentOnly) openMobileProduct("agent"); }, [agentOnly]);
  const onAgentDrawerOpenChange = useCallback((open: boolean): void => {
    agentDrawerOpenRef.current = open;
    setSessionsDrawerOpen(open);
  }, []);
  const onReviewDrawerOpenChange = useCallback((open: boolean): void => {
    reviewDrawerOpenRef.current = open;
  }, []);

  useEffect(() => {
    const shell = shellRef.current;
    const rail = railRef.current;
    const agentPage = agentPageRef.current;
    const reviewPage = reviewPageRef.current;
    if (!shell || !rail || !agentPage || !reviewPage) return undefined;

    let gesture: PagerGesture | null = null;
    let settleTimer = 0;
    let bookkeepingFrame = 0;
    let releaseFrame = 0;
    let releaseIdle: number | undefined;
    let releasePresentation: (() => void) | undefined;
    let directManipulationActive = false;
    let presentationWidth = shell.clientWidth;
    let currentOffset = pagerTargetOffset(productRef.current, presentationWidth);
    let stopFollowingDetachedStream: () => void = () => undefined;

    const render = (offset: number, width: number): void => {
      currentOffset = offset;
      agentPage.style.transform = `translate3d(${String(offset)}px, 0, 0)`;
      reviewPage.style.transform =
        `translate3d(${String(width + offset)}px, 0, 0)`;
    };
    const armPagerPresentation = (): void => {
      if (directManipulationActive) return;
      releasePresentation ??= holdStorePresentation();
      agentPage.style.willChange = "transform";
      reviewPage.style.willChange = "transform";
    };
    const disarmPagerPresentation = (): void => {
      if (directManipulationActive) return;
      agentPage.style.removeProperty("will-change");
      reviewPage.style.removeProperty("will-change");
      releasePresentation?.();
      releasePresentation = undefined;
    };
    const beginDirectManipulation = (): void => {
      if (directManipulationActive) return;
      if (releaseFrame !== 0) globalThis.cancelAnimationFrame(releaseFrame);
      if (releaseIdle !== undefined) {
        if (typeof globalThis.cancelIdleCallback === "function") {
          globalThis.cancelIdleCallback(releaseIdle);
        } else {
          globalThis.clearTimeout(releaseIdle);
        }
        releaseIdle = undefined;
      }
      armPagerPresentation();
      directManipulationActive = true;
      shell.setAttribute("data-mobile-product-moving", "true");
      globalThis.dispatchEvent(
        new CustomEvent("cowboy:transcript-direct-manipulation-start"),
      );
    };
    const releaseDirectManipulation = (): void => {
      const finish = (): void => {
        releaseIdle = undefined;
        directManipulationActive = false;
        shell.removeAttribute("data-mobile-product-moving");
        releasePresentation?.();
        releasePresentation = undefined;
        globalThis.dispatchEvent(
          new CustomEvent("cowboy:transcript-direct-manipulation-end"),
        );
      };
      releaseFrame = globalThis.requestAnimationFrame(() => {
        releaseFrame = 0;
        if (typeof globalThis.requestIdleCallback === "function") {
          releaseIdle = globalThis.requestIdleCallback(finish, { timeout: 180 });
        } else {
          releaseIdle = globalThis.setTimeout(finish, 32);
        }
      });
    };
    const settle = (
      next: MobileProduct,
      releaseVelocity = 0,
      cachedWidth?: number,
    ): void => {
      globalThis.clearTimeout(settleTimer);
      if (bookkeepingFrame !== 0) { globalThis.cancelAnimationFrame(bookkeepingFrame); bookkeepingFrame = 0; }
      const releaseOffset = currentOffset;
      // Complete geometry reads before transition/style writes.
      const width = cachedWidth ?? shell.clientWidth;
      presentationWidth = width;
      const targetOffset = pagerTargetOffset(next, width);
      const remaining = Math.min(1, Math.abs(targetOffset - releaseOffset) / width);
      const duration = mobileDrawerSettleDurationMs(remaining, releaseVelocity);
      const transition = `transform ${String(duration)}ms ${MOBILE_DRAWER_SETTLE_EASING}`;
      if (targetOffset !== releaseOffset) shell.setAttribute("data-mobile-product-settling", "true");
      setPagerTransition(agentPage, reviewPage, transition);
      render(targetOffset, width);
      const changed = next !== productRef.current;
      if (changed) presentUiResponse("view");
      productRef.current = next;
      settleTimer = globalThis.setTimeout(() => {
        agentPage.style.removeProperty("transition");
        reviewPage.style.removeProperty("transition");
        shell.removeAttribute("data-mobile-product-settling");
        setProduct(next);
        if (directManipulationActive) releaseDirectManipulation();
        else disarmPagerPresentation();
      }, duration + 20);
      writeDualStorage(PRODUCT_STORAGE_KEY, next);
      if (next === "review") dismissMobileSoftwareKeyboardForSwipe();
      if (changed) navigationHaptic();
    };
    // A pager offset that is neither Agent nor Review, with no gesture in
    // flight, is a wedge: a claimed swipe lost its stream before touchend, so
    // nothing ever settled it. The tracking transform is inline, so no later
    // render reconciles it either — land the current page on the next touch.
    // During a settle `currentOffset` already equals the new page's rest
    // offset, so an in-flight transition is not mistaken for a wedge.
    const restoreWedgedPage = (): void => {
      if (gesture) return;
      // Cached geometry: every tap reaches this shell listener, and a fresh
      // clientWidth read there would force layout on the touch path.
      const width = presentationWidth > 1 ? presentationWidth : shell.clientWidth;
      if (!pagerOffsetIsWedged(currentOffset, productRef.current, width)) return;
      settle(productRef.current, 0, width);
    };
    const onTouchStart = (event: TouchEvent): void => {
      if (draftActiveRef.current) { disarmPagerPresentation(); return; }
      if (pagerIgnoresAdditionalTouch(gesture?.locked === true, event.touches.length)) return;
      stopFollowingDetachedStream();
      if (gesture?.locked === true) {
        const orphan = gesture;
        gesture = null;
        settle(orphan.product, 0, orphan.width);
      } else if (gesture !== null) {
        gesture = null;
        disarmPagerPresentation();
      }
      restoreWedgedPage();
      const touch = event.touches[0];
      if (!touch) { disarmPagerPresentation(); return; }
      const ignored = ignoredGestureTarget(event.target, shell);
      const overlayOwnsGesture =
        modalOwnsGesture() ||
        spatialDrawerOwnsGesture(shell) ||
        (productRef.current === "agent" && agentDrawerOpenRef.current) ||
        (productRef.current === "review" && reviewDrawerOpenRef.current);
      if (!shouldReservePagerStart(ignored, overlayOwnsGesture)) {
        gesture = null;
        disarmPagerPresentation();
        return;
      }
      const now = performance.now();
      const width = shell.clientWidth;
      const scrollable = hasVerticalScroller(event.target, shell);
      presentationWidth = width;
      gesture = {
        product: productRef.current,
        width,
        startX: touch.clientX,
        startY: touch.clientY,
        lastX: touch.clientX,
        lastAt: now,
        velocity: 0,
        locked: false,
        // Interactive buttons keep a tap-sized slop so a 2px thumb tremor
        // cannot claim a horizontal pager swipe and swallow the tap. Real
        // vertical scrollers keep full scroll slop.
        lockPx: obsidianDrawerLockPx(
          isInteractiveTapTarget(event.target),
          scrollable,
        ),
        dominance: obsidianDrawerDominance(scrollable),
      };
      // Capture on the shell cannot see a stream whose start node a page
      // render detached; follow it there so a claimed pager still settles.
      stopFollowingDetachedStream = followDetachedTouchStream(event.target, {
        move: onTouchMove,
        end: onTouchEnd,
        cancel: onTouchCancel,
      });
      prepareNavigationHaptic();
      // Promote both pages before the 2 px claim so the first translate
      // only writes transform. Overflow flatten waits for rAF bookkeeping.
      armPagerPresentation();
    };
    const onTouchMove = (event: TouchEvent): void => {
      const touch = event.touches[0];
      if (!gesture || !touch) return;
      if (expandedSelection(globalThis.getSelection?.() ?? null)) {
        // An iOS long-press selection takes the stream. The finger-down store
        // hold must not outlive it, or the workspace stops presenting updates
        // for as long as the selection stays visible.
        if (gesture.locked) settle(gesture.product, 0, gesture.width);
        else disarmPagerPresentation();
        gesture = null;
        return;
      }
      // Overlay ownership is decided on touchstart. Querying the sheet/drawer
      // tree on every vertical sample keeps Agent/Code scrolling on the main
      // thread. Recheck only after this pager already owns the gesture.
      if (
        gesture.locked &&
        (modalOwnsGesture() ||
          spatialDrawerOwnsGesture(shell) ||
          (productRef.current === "agent" && agentDrawerOpenRef.current) ||
          (productRef.current === "review" && reviewDrawerOpenRef.current))
      ) {
        settle(gesture.product, 0, gesture.width);
        gesture = null;
        return;
      }
      const deltaX = touch.clientX - gesture.startX;
      const deltaY = touch.clientY - gesture.startY;
      if (!gesture.locked && obsidianDrawerAbandonsToScroll(deltaX, deltaY)) {
        disarmPagerPresentation();
        gesture = null;
        // The spatial drawer is a descendant and has its own non-passive
        // horizontal recognizer. Keep this stream's native vertical scroll
        // default, but do not let the drawer reinterpret a diagonal sample as
        // a horizontal swipe and call preventDefault().
        event.stopPropagation();
        return;
      }
      const swipe = gesture.locked
        ? {
          direction: deltaX < 0 ? "left" as const : "right" as const,
          distance: Math.abs(deltaX),
        }
        : obsidianDrawerClaimsSwipe(
          deltaX,
          deltaY,
          gesture.lockPx,
          gesture.dominance,
        );
      if (!swipe || !pagerDirectionAllowed(gesture.product, deltaX)) return;
      const claimed = !gesture.locked;
      if (!gesture.locked) {
        gesture.locked = true;
        setPagerTransition(agentPage, reviewPage, "none");
      }
      event.preventDefault();
      event.stopPropagation();
      const now = performance.now();
      const elapsed = Math.max(1, now - gesture.lastAt);
      const velocity = (touch.clientX - gesture.lastX) / elapsed;
      gesture.velocity = gesture.velocity * 0.65 + velocity * 0.35;
      gesture.lastX = touch.clientX;
      gesture.lastAt = now;
      render(
        pagerOffset(gesture.product, deltaX, gesture.width),
        gesture.width,
      );
      noteStallInteraction("swipe");
      // The keyboard is a viewport overlay. Dismiss it on the Agent → Code
      // claim, after the first tracking transform, so Code is not covered
      // for the rest of the swipe.
      if (claimed && gesture.product === "agent") {
        dismissMobileSoftwareKeyboardForSwipe();
      }
      if (bookkeepingFrame === 0 && !directManipulationActive) {
        bookkeepingFrame = globalThis.requestAnimationFrame(() => {
          bookkeepingFrame = 0;
          beginDirectManipulation();
        });
      }
    };
    const onTouchEnd = (): void => {
      stopFollowingDetachedStream();
      if (!gesture) { disarmPagerPresentation(); return; }
      if (!gesture.locked) {
        gesture = null;
        disarmPagerPresentation();
        return;
      }
      const distance = Math.abs(gesture.lastX - gesture.startX);
      const velocityCommits = gesture.product === "agent"
        ? gesture.velocity <= -VELOCITY_COMMIT_PX_PER_MS
        : gesture.velocity >= VELOCITY_COMMIT_PX_PER_MS;
      const next = velocityCommits || swipeCommits(distance, gesture.width)
        ? nextMobileProduct(gesture.product)
        : gesture.product;
      const velocity = gesture.velocity;
      const width = gesture.width;
      gesture = null;
      settle(next, velocity, width);
    };
    const onTouchCancel = (): void => {
      stopFollowingDetachedStream();
      const locked = gesture?.locked === true;
      const current = gesture?.product ?? productRef.current;
      const width = gesture?.width;
      gesture = null;
      if (!locked) {
        disarmPagerPresentation();
        return;
      }
      settle(current, 0, width);
    };
    const onResize = (): void => {
      const width = shell.clientWidth;
      presentationWidth = width;
      render(pagerTargetOffset(productRef.current, width), width);
    };

    const onOpenProduct = (event: Event): void => {
      const next = mobileProductFromEvent(event);
      if (next === null || next === productRef.current || (draftActiveRef.current && next !== "agent")) return;
      settle(next);
    };

    render(currentOffset, presentationWidth);
    globalThis.addEventListener(MOBILE_OPEN_PRODUCT_EVENT, onOpenProduct);
    shell.addEventListener("touchstart", onTouchStart, {
      capture: true,
      passive: true,
    });
    shell.addEventListener("touchmove", onTouchMove, {
      capture: true,
      passive: false,
    });
    shell.addEventListener("touchend", onTouchEnd, {
      capture: true,
      passive: true,
    });
    shell.addEventListener("touchcancel", onTouchCancel, {
      capture: true,
      passive: true,
    });
    globalThis.addEventListener("resize", onResize);
    const releaseHoldGuards = bindTouchHoldSafetyGuards(shell, {
      onUnclaimedEnd: () => { if (gesture?.locked === true) return; stopFollowingDetachedStream(); gesture = null; disarmPagerPresentation(); },
      onInterrupt: () => { if (gesture) onTouchCancel(); else { restoreWedgedPage(); disarmPagerPresentation(); } },
    });
    const releaseSheetHold = bindMobileSheetPresentationHold(shell);
    return () => {
      releaseHoldGuards();
      releaseSheetHold();
      stopFollowingDetachedStream();
      globalThis.removeEventListener(MOBILE_OPEN_PRODUCT_EVENT, onOpenProduct);
      shell.removeEventListener("touchstart", onTouchStart, true);
      shell.removeEventListener("touchmove", onTouchMove, true);
      shell.removeEventListener("touchend", onTouchEnd, true);
      shell.removeEventListener("touchcancel", onTouchCancel, true);
      globalThis.removeEventListener("resize", onResize);
      globalThis.clearTimeout(settleTimer);
      shell.removeAttribute("data-mobile-product-settling");
      if (bookkeepingFrame !== 0) globalThis.cancelAnimationFrame(bookkeepingFrame);
      if (releaseFrame !== 0) globalThis.cancelAnimationFrame(releaseFrame);
      if (releaseIdle !== undefined) {
        if (typeof globalThis.cancelIdleCallback === "function") {
          globalThis.cancelIdleCallback(releaseIdle);
        } else {
          globalThis.clearTimeout(releaseIdle);
        }
      }
      releasePresentation?.();
      shell.removeAttribute("data-mobile-product-moving");
      if (directManipulationActive) {
        globalThis.dispatchEvent(
          new CustomEvent("cowboy:transcript-direct-manipulation-end"),
        );
      }
    };
  }, []);

  return (
    <Box
      ref={shellRef}
      data-mobile-product={product}
      sx={{
        width: "100%",
        height: "100%",
        overflow: "hidden",
        position: "relative",
        bgcolor: "background.default",
        ...mobilePeekRestLayerSx,
        ...mobilePresentationMovingRootSx("data-mobile-product-moving"),
        ...mobileSheetPresentationSx,
        // New Session is a cover: its DetentSheet body is the only visible
        // vertical scroll owner. iOS keeps every background momentum scroller
        // as an independent compositor tile, and their native indicators can
        // paint through the otherwise opaque cover. Hide those scrollers while
        // the cover is settled; it stays tied to the sheet's actual DOM
        // lifetime (not the open registry). Never change their overflow here:
        // WebKit can keep a scroller non-scrollable after overflow returns to
        // auto, until some later layout rebuilds its scrolling node, so the
        // session a new session lands on would not scroll.
        "&:has([data-detent-sheet='true'][aria-label='Create']:not([data-detent-moving])) [data-mobile-overflow-layer='true']": {
          visibility: "hidden",
        },
        "&:has([data-detent-sheet='true'][aria-label='Create']:not([data-detent-moving])) [data-detent-sheet='true'], &:has([data-detent-sheet='true'][aria-label='Create']:not([data-detent-moving])) [data-detent-sheet='true'] [data-mobile-overflow-layer='true']": {
          visibility: "visible",
        },
      }}
    >
      <MobileConnectionBanner store={controlPlaneConnection} />
      <MobileSyncPill />
      <NativeReleaseUpdatePrompt
        appId="xyz.stormbird.matrix"
        manifestUrl="/native-release.json"
      />
      <Box
        ref={railRef}
        data-workspace-session={workspace?.sessionId}
        data-workspace-cwd={workspace?.cwd}
        sx={{
          width: "100%",
          height: "100%",
          position: "relative",
          backfaceVisibility: "hidden",
        }}
      >
        <Box
          ref={agentPageRef}
          aria-hidden={product !== "agent"}
          inert={product !== "agent"}
          sx={{
            position: "absolute",
            inset: 0,
            width: "100%",
            height: "100%",
            minWidth: 0,
            overflow: "hidden",
            // An opaque backing store is load-bearing. Without it iOS
            // promotes rounded transcript cards into sibling compositor
            // tiles, so a mid-pager swipe paints Agent chrome on top of
            // Review instead of clipping one paper page.
            bgcolor: "background.default",
            backfaceVisibility: "hidden",
            WebkitBackfaceVisibility: "hidden",
            contain: "layout paint style",
            isolation: "isolate",
            transform: product === "agent"
              ? "translate3d(0, 0, 0)"
              : "translate3d(-100%, 0, 0)",
          }}
        >
          {renderAgentPage ? renderAgentPage(onAgentDrawerOpenChange) : (
            <AgentApp themeMode={themeMode} onSetThemeMode={onSetThemeMode} onDrawerOpenChange={onAgentDrawerOpenChange} />
          )}
        </Box>
        <Box
          ref={reviewPageRef}
          aria-hidden={product !== "review"}
          inert={product !== "review"}
          sx={{
            position: "absolute",
            inset: 0,
            width: "100%",
            height: "100%",
            minWidth: 0,
            overflow: "hidden",
            bgcolor: "background.default",
            backfaceVisibility: "hidden",
            WebkitBackfaceVisibility: "hidden",
            ...(reviews && { display: "flex", flexDirection: "column" }),
            // Paint containment folds CodeMirror into this page tile and
            // re-rasters it on every pager frame. Keep layout isolation only.
            contain: "layout style",
            isolation: "isolate",
            transform: product === "review"
              ? "translate3d(0, 0, 0)"
              : "translate3d(100%, 0, 0)",
          }}
        >
          {reviews && <ReviewNavigation workTabs={workTabs} reviewing={reviewing} select={setShowReview} />}
          {reviewing && selected ? <ReviewCalls key={selected} session={selected} /> : joined ? null : renderReviewPage ? renderReviewPage(product === "review", onReviewDrawerOpenChange) : (
            <MobileReviewPage active={product === "review"} onDrawerOpenChange={onReviewDrawerOpenChange} />
          )}
        </Box>
      </Box>
    </Box>
  );
}

function useReviewPages() {
  const selected = useActiveSessionId();
  const reviews = reviewsAvailable(selected);
  const workTabs = !heldReason("session.workTabs", selected, useSessionMeta(selected));
  const joined = !reviews && !workTabs;
  const [showReview, setShowReview] = useState(false);
  const reviewing = reviews && (!workTabs || showReview);
  return { selected, joined, reviews, workTabs, reviewing, setShowReview };
}

function ReviewNavigation({ workTabs, reviewing, select }: {
  workTabs: boolean;
  reviewing: boolean;
  select: (show: boolean) => void;
}) {
  return (
    <Box sx={{ display: "flex", gap: 1, pt: "env(safe-area-inset-top)" }}>
      <Button onClick={() => openMobileProduct("agent")}>Back to conversation</Button>
      {workTabs && <>
        <Button aria-pressed={!reviewing} onClick={() => select(false)}>Code</Button>
        <Button aria-pressed={reviewing} onClick={() => select(true)}>Review</Button>
      </>}
    </Box>
  );
}
