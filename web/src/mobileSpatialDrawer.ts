import { presentUiResponse } from "@cowboy/app-shell";
import { noteStallInteraction } from "./stallContext";
import { navigationHaptic, prepareNavigationHaptic } from "./haptic";
import {
  mobileSpatialDrawerShadow,
  shouldKeepDrawerDepth,
} from "./mobileDrawerDepth";
import {
  drawerProgressAttribute,
  MOBILE_DRAWER_SETTLE_EASING,
  mobileDrawerCardVisual,
  mobileDrawerRailOffset,
  mobileDrawerSettleDurationMs,
  mobileSpatialDrawerWidth,
} from "./mobileDrawerMotion";
import {
  type DrawerVelocitySample,
  isInteractiveTapTarget,
  OBSIDIAN_DRAWER_COMMIT_PROGRESS,
  OBSIDIAN_DRAWER_RAIL_SLOP_PX,
  OBSIDIAN_DRAWER_TRACK_PX,
  obsidianDrawerAbandonsToScroll,
  obsidianDrawerClaimsSwipe,
  obsidianDrawerDominance,
  obsidianDrawerLockPx,
  obsidianDrawerRubberOffset,
  obsidianDrawerShouldOpen,
  obsidianDrawerShouldPrepare,
  obsidianDrawerVelocityPxPerMs,
  pushDrawerVelocitySample,
} from "./obsidianDrawerGesture";
import {
  bindTouchHoldSafetyGuards,
  drawerIgnoresTouch,
  expandedSelection,
  followDetachedTouchStream,
  hasHorizontalScroller,
  hasVerticalScroller,
  inputOverlayOwnsDrawerGesture,
} from "./touchGestures";
import { dismissMobileSoftwareKeyboardForSwipe } from "./composer/mobileComposerFocus";

export type MobileSpatialDrawerSide = "left" | "right";
export type MobileSpatialDrawerSettle = (
  open: boolean,
  releaseVelocity?: number,
  onSettled?: () => void,
  cachedWidth?: number,
) => void;

export interface MobileSpatialDrawerBinding {
  settle: MobileSpatialDrawerSettle;
  dispose: () => void;
}

function cancelScheduledIdle(id: number | undefined): void {
  if (id === undefined) return;
  if (typeof globalThis.cancelIdleCallback === "function") {
    globalThis.cancelIdleCallback(id);
  } else {
    globalThis.clearTimeout(id);
  }
}

function drawerTouchThresholds(
  inDrawer: boolean,
  target: Element | null,
  scrollable: boolean,
): { lockPx: number; preparePx: number } {
  const fromControl = isInteractiveTapTarget(target);
  return {
    lockPx: obsidianDrawerLockPx(inDrawer || fromControl, scrollable),
    preparePx: fromControl ? OBSIDIAN_DRAWER_RAIL_SLOP_PX : OBSIDIAN_DRAWER_TRACK_PX,
  };
}

export function bindMobileSpatialDrawer({
  gestureTarget,
  surface,
  drawer,
  drawerMask,
  dim,
  getFollowers,
  getSurface,
  side,
  phone,
  getOpen,
  setOpen,
  holdPresentation,
  ignoreSelector = "[data-mobile-drawer-ignore]",
}: {
  gestureTarget: HTMLElement;
  surface: HTMLElement;
  drawer: HTMLElement;
  drawerMask: HTMLElement;
  dim?: HTMLElement | null;
  // Layers that must share the peek translate but must not live inside
  // `surface`. iOS pins bottom chrome of a transformed full-screen ancestor
  // to the visual viewport; those pieces need their own translate3d.
  getFollowers?: () => Array<HTMLElement | null | undefined>;
  getSurface?: () => HTMLElement | null | undefined;
  side: MobileSpatialDrawerSide;
  phone: boolean;
  getOpen: () => boolean;
  setOpen: (open: boolean) => void;
  holdPresentation?: () => () => void;
  ignoreSelector?: string;
}): MobileSpatialDrawerBinding {
  const openingSign = side === "left" ? 1 : -1;
  let gesture: {
    x: number;
    y: number;
    lastX: number;
    lastAt: number;
    velocity: number;
    locked: boolean;
    prepared: boolean;
    startOffset: number;
    startOpen: boolean;
    width: number;
    lockPx: number;
    preparePx: number;
    dominance: number;
    thresholdHaptic: boolean;
    samples: DrawerVelocitySample[];
  } | null = null;
  let settleTimer = 0;
  let settleGen = 0;
  let pendingSettle = false;
  let pendingThresholdHaptic = false;
  let currentOffset = 0;
  let commit = false;
  let directManipulationActive = false;
  let presentationArmed = false;
  let releaseFrame = 0;
  let releaseIdle: number | undefined;
  let releasePresentation: (() => void) | undefined;
  let presentationWidth = 1;
  let lastPublishedProgress: string | null = null;
  let stopFollowingDetachedStream: () => void = () => undefined;
  const drawerWidth = (): number => {
    const width = gestureTarget.clientWidth || surface.clientWidth;
    return mobileSpatialDrawerWidth(width, phone, side);
  };
  const publishProgress = (offset: number): void => {
    const width = Math.max(1, presentationWidth);
    const next = drawerProgressAttribute(Math.abs(offset) / width);
    if (next === lastPublishedProgress) return;
    lastPublishedProgress = next;
    if (next) {
      gestureTarget.setAttribute("data-mobile-drawer-progress", next);
    } else {
      gestureTarget.removeAttribute("data-mobile-drawer-progress");
    }
  };
  const publishDrawerWidth = (width: number): void => {
    gestureTarget.style.setProperty(
      "--mobile-drawer-width",
      `${String(width)}px`,
    );
  };
  const origin = side === "left" ? "left center" : "right center";
  const page = (): HTMLElement => getSurface?.() ?? surface;
  const followerLayers = (): HTMLElement[] => {
    const seen = new Set<HTMLElement>([page(), drawerMask]);
    const layers: HTMLElement[] = [];
    for (const layer of getFollowers?.() ?? []) {
      if (!layer || seen.has(layer)) continue;
      seen.add(layer);
      layers.push(layer);
    }
    return layers;
  };
  const slidingLayers =
    (): HTMLElement[] => [page(), drawerMask, ...followerLayers()];
  const animatedLayers = (): HTMLElement[] => [drawer, ...slidingLayers()];
  const prepareLayer = (layer: HTMLElement): void => {
    layer.style.transformOrigin = origin;
  };
  const promoteLayer = (layer: HTMLElement): void => {
    if (layer === dim) return;
    layer.style.willChange = "transform";
  };
  const demoteLayer = (layer: HTMLElement): void => {
    layer.style.removeProperty("will-change");
  };
  const applySlide = (offset: number, instant = false): void => {
    const pageX = `${String(openingSign * offset)}px`;
    const railX = `${
      String(openingSign * mobileDrawerRailOffset(offset, presentationWidth))
    }px`;
    const pageTransform = `translate3d(${pageX}, 0, 0)`;
    // Touchmove writes only transform (and transition:none). Origin and
    // will-change are armed before the first tracking frame so this loop
    // cannot rebuild the compositor tree under the finger.
    for (const layer of slidingLayers()) {
      if (instant) layer.style.transition = "none";
      layer.style.transform = pageTransform;
    }
    if (instant) drawer.style.transition = "none";
    drawer.style.transform = `translate3d(${railX}, 0, 0)`;
  };
  const applyOpenDepth = (): void => {
    // Never clip or shadow the full session surface. On iPhone, WebKit then
    // re-composites the Transcript/CodeMirror viewport while its transform is
    // changing, which punches holes in the peek and drops frames. The mask is
    // an opaque, content-free layer that follows the same offset, so its
    // narrow shadow preserves the depth cue without touching the heavy
    // foreground raster.
    drawerMask.style.boxShadow = mobileSpatialDrawerShadow(side);
  };
  const clearOpenDepth = (): void => {
    if (shouldKeepDrawerDepth(getOpen(), currentOffset)) {
      applyOpenDepth();
      return;
    }
    drawerMask.style.removeProperty("box-shadow");
  };
  const render = (offset: number, instant = false): void => {
    currentOffset = offset;
    // Touch callback writes only compositor properties. Flatten and store
    // holds happen in prepare(), before the first translate.
    const visual = mobileDrawerCardVisual(offset, presentationWidth, phone);
    applySlide(offset, instant);
    if (dim) {
      if (instant) dim.style.transition = "none";
      dim.style.opacity = String(visual.dim);
    }
  };
  const armPresentation = (): void => {
    if (presentationArmed || directManipulationActive) return;
    presentationArmed = true;
    // Hold store and promote the heavy peek before the 2 px claim. Followers
    // stay unpromoted until the swipe is owned — will-change on bottom chrome
    // at rest lets iOS pin them to the visual viewport.
    releasePresentation ??= holdPresentation?.();
    promoteLayer(page());
    promoteLayer(drawerMask);
  };
  const disarmPresentation = (): void => {
    if (directManipulationActive) return;
    presentationArmed = false;
    demoteLayer(page());
    demoteLayer(drawerMask);
    releasePresentation?.();
    releasePresentation = undefined;
  };
  const beginDirectManipulation = (): void => {
    // A release still queued from the previous stream must not land under
    // this one: cancel it before deciding the freeze is already owned.
    if (releaseFrame !== 0) cancelAnimationFrame(releaseFrame);
    releaseFrame = 0;
    cancelScheduledIdle(releaseIdle);
    releaseIdle = undefined;
    if (directManipulationActive) return;
    settleGen += 1;
    globalThis.clearTimeout(settleTimer);
    armPresentation();
    for (const layer of animatedLayers()) {
      layer.style.transition = "none";
    }
    if (dim) dim.style.transition = "none";
    for (const layer of followerLayers()) promoteLayer(layer);
    promoteLayer(drawer);
    gestureTarget.setAttribute("data-mobile-drawer-moving", "true");
    applyOpenDepth();
    directManipulationActive = true;
    globalThis.dispatchEvent(
      new CustomEvent("cowboy:transcript-direct-manipulation-start"),
    );
  };
  const clearTransitions = (): void => {
    for (const layer of animatedLayers()) {
      layer.style.removeProperty("transition");
    }
    if (dim) dim.style.removeProperty("transition");
  };
  const applyRestOpen = (open: boolean): void => {
    if (open) {
      setOpen(true);
      gestureTarget.setAttribute("data-mobile-drawer-open", "true");
      applyOpenDepth();
      return;
    }
    setOpen(false);
    gestureTarget.removeAttribute("data-mobile-drawer-open");
    clearOpenDepth();
  };
  // `settle()` bumps `settleGen` so an in-flight close/open finish is skipped
  // when a new drag starts. A later touch that never locks (vertical scroll)
  // must still land the interrupted rest state, or `data-mobile-drawer-open`
  // and React `drawerOpen` stay true with the peek visually closed — and
  // `pointer-events: none` on the transcript freezes vertical scrolling.
  const restoreInterruptedSettle = (): void => {
    if (!pendingSettle) return;
    pendingSettle = false;
    const width = presentationWidth > 1 ? presentationWidth : drawerWidth();
    presentationWidth = width;
    const open = currentOffset > width / 2;
    render(open ? width : 0);
    clearTransitions();
    applyRestOpen(open);
  };
  const releaseDirectManipulation = (): void => {
    const finish = (): void => {
      releaseIdle = undefined;
      directManipulationActive = false;
      presentationArmed = false;
      for (const layer of animatedLayers()) demoteLayer(layer);
      gestureTarget.removeAttribute("data-mobile-drawer-moving"); gestureTarget.removeAttribute("data-mobile-drawer-claimed");
      releasePresentation?.();
      releasePresentation = undefined;
      globalThis.dispatchEvent(
        new CustomEvent("cowboy:transcript-direct-manipulation-end"),
      );
    };
    releaseFrame = requestAnimationFrame(() => {
      releaseFrame = 0;
      if (typeof globalThis.requestIdleCallback === "function") {
        releaseIdle = globalThis.requestIdleCallback(finish, { timeout: 180 });
      } else {
        releaseIdle = globalThis.setTimeout(finish, 32);
      }
    });
  };
  // Drop a recognizer that never claimed the swipe, together with every
  // ownership signal it published: the finger-down store hold, or the 2 px
  // prepare's moving freeze (`overflow: hidden` + `pointer-events: none` on
  // the transcript). Every unclaimed exit must come through here.
  const abandonUnclaimed = (): void => {
    if (gesture?.prepared === true) releaseDirectManipulation();
    else disarmPresentation();
    restoreInterruptedSettle();
    gesture = null;
    commit = false;
  };
  const settle: MobileSpatialDrawerSettle = (
    open,
    releaseVelocity = 0,
    onSettled,
    cachedWidth,
  ): void => {
    globalThis.clearTimeout(settleTimer);
    // Publish gesture ownership synchronously, before React state/effects can
    // run. Closing a left drawer uses the same direction as Agent -> Review;
    // closing a right drawer uses the same direction as Review -> Agent. Keep
    // the drawer marked open through its complete close animation so the
    // outer product pager can never steal either gesture.
    if (open) {
      gestureTarget.setAttribute("data-mobile-drawer-open", "true");
      dismissMobileSoftwareKeyboardForSwipe();
    }
    const releaseOffset = currentOffset;
    const width = cachedWidth ?? drawerWidth();
    // Read geometry before invalidating styles. CodeMirror makes a forced
    // layout here particularly expensive on Review, and Agent benefits from
    // keeping the same read-then-write phase ordering.
    applyOpenDepth();
    presentationWidth = width;
    publishDrawerWidth(width);
    const targetOffset = open ? width : 0;
    publishProgress(targetOffset);
    if (pendingThresholdHaptic) {
      pendingThresholdHaptic = false;
      requestAnimationFrame(() => navigationHaptic());
    }
    if (open) setOpen(true);
    pendingSettle = true;
    globalThis.clearTimeout(settleTimer);
    const generation = settleGen += 1;
    const remaining = Math.min(
      1,
      Math.abs(targetOffset - releaseOffset) / Math.max(1, width),
    );
    const duration = mobileDrawerSettleDurationMs(remaining, releaseVelocity);
    const transition = `transform ${
      String(duration)
    }ms ${MOBILE_DRAWER_SETTLE_EASING}`;
    for (const layer of animatedLayers()) {
      if (layer === dim) continue;
      layer.style.transition = transition;
    }
    if (dim) {
      dim.style.transition = `transform ${
        String(duration)
      }ms ${MOBILE_DRAWER_SETTLE_EASING}, opacity ${
        String(duration)
      }ms ${MOBILE_DRAWER_SETTLE_EASING}`;
    }
    const finish = (): void => {
      if (generation !== settleGen) return;
      pendingSettle = false;
      globalThis.clearTimeout(settleTimer);
      render(targetOffset);
      clearTransitions();
      if (!open) {
        // A closed surface is the native full-screen viewport. Let UIKit and
        // WKWebView clip it to the real device corners instead of leaving a
        // guessed phone/tablet radius that cuts a visible wedge from iPad.
        applyRestOpen(false);
      }
      onSettled?.();
    };
    render(targetOffset);
    if (releaseOffset !== targetOffset) presentUiResponse("view");
    settleTimer = globalThis.setTimeout(finish, duration + 20);
  };

  // A peek that sits neither open nor closed, with no gesture and no settle in
  // flight, is a wedge: a claimed swipe lost its stream before touchend. The
  // tracking transform is inline and `data-mobile-drawer-moving` stays set, so
  // the transcript keeps its frozen overflow and the product pager keeps
  // yielding. Land the rest state on the next touch.
  const restoreWedgedPeek = (): void => {
    if (gesture || pendingSettle) return;
    // A prepared recognizer that lost its stream before claiming translated
    // nothing, so there is no peek to land; release its moving freeze alone.
    if (
      directManipulationActive && releaseFrame === 0 &&
      releaseIdle === undefined
    ) releaseDirectManipulation();
    else if (presentationArmed) disarmPresentation();
    const width = presentationWidth > 1 ? presentationWidth : drawerWidth();
    const open = getOpen();
    if (Math.abs(currentOffset - (open ? width : 0)) <= 0.5) return;
    presentationWidth = width;
    settle(open, 0, releaseDirectManipulation, width);
  };
  const onTouchStart = (event: TouchEvent): void => {
    // Keep a claimed swipe on the finger that claimed it. iOS starts a fresh
    // stream for a second contact (a palm included); rebuilding `gesture` here
    // drops `locked`, and the touchend that follows then returns without
    // settling, freezing the peek part-way.
    if (gesture?.locked === true && event.touches.length > 1) return;
    stopFollowingDetachedStream();
    if (gesture?.locked === true) {
      // A single new contact while a swipe is still claimed means the previous
      // stream never delivered its end. Revert that swipe, like a cancel.
      const orphan = gesture;
      gesture = null;
      commit = false;
      settle(orphan.startOpen, 0, releaseDirectManipulation, orphan.width);
    } else if (gesture !== null) abandonUnclaimed();
    restoreWedgedPeek();
    const touch = event.touches[0];
    const target = event.target instanceof Element ? event.target : null;
    const inputOverlay = target?.closest("[data-mobile-keyboard-open]");
    const focusedInputOverlayOwnsGesture = inputOverlayOwnsDrawerGesture(
      inputOverlay?.getAttribute("data-mobile-keyboard-open") === "true",
      inputOverlay?.matches(":focus-within") === true,
    );
    if (
      !touch ||
      expandedSelection(globalThis.getSelection?.() ?? null) ||
      focusedInputOverlayOwnsGesture ||
      drawerIgnoresTouch(target, ignoreSelector) ||
      hasHorizontalScroller(event.target, gestureTarget)
    ) {
      abandonUnclaimed();
      return;
    }
    const now = performance.now();
    const scrollable = hasVerticalScroller(event.target, gestureTarget);
    const startOpen = getOpen();
    const width = presentationWidth > 1 ? presentationWidth : drawerWidth();
    presentationWidth = width;
    publishDrawerWidth(width);
    prepareNavigationHaptic();
    // Session-row taps and interactive buttons keep a tap-sized slop.
    const { lockPx, preparePx } = drawerTouchThresholds(target !== null && drawer.contains(target), target, scrollable);
    gesture = {
      x: touch.clientX,
      y: touch.clientY,
      lastX: touch.clientX,
      lastAt: now,
      velocity: 0,
      locked: false,
      prepared: false,
      startOffset: startOpen ? width : 0,
      startOpen,
      width,
      lockPx,
      preparePx,
      dominance: obsidianDrawerDominance(scrollable),
      thresholdHaptic: false,
      samples: [{ t: now, x: touch.clientX }],
    };
    commit = startOpen;
    // A peek re-render can replace the node this finger started on. Keep the
    // rest of the stream, or a claimed swipe freezes part-way open.
    stopFollowingDetachedStream = followDetachedTouchStream(event.target, {
      move: onTouchMove,
      end: onTouchEnd,
      cancel: onTouchCancel,
    });
    // Assemble the peek layer on finger-down, before the 2 px claim writes
    // the first translate. Obsidian's workspace is already that layer.
    armPresentation();
  };
  const onTouchMove = (event: TouchEvent): void => {
    const touch = event.touches[0];
    if (!gesture || !touch) return;
    if (
      !gesture.locked &&
      expandedSelection(globalThis.getSelection?.() ?? null)
    ) {
      // iOS long-press text selection: finger tremor can prepare the drawer
      // before the selection appears. Returning without releasing left the
      // transcript frozen and unscrollable until a later claimed swipe.
      abandonUnclaimed();
      return;
    }
    const deltaX = touch.clientX - gesture.x;
    const deltaY = touch.clientY - gesture.y;
    if (!gesture.locked && obsidianDrawerAbandonsToScroll(deltaX, deltaY)) {
      abandonUnclaimed();
      // Preserve the transcript's native vertical scroll while preventing a
      // parent horizontal recognizer from seeing the same touch stream.
      event.stopPropagation();
      return;
    }
    const normalizedDelta = deltaX * openingSign;
    const opening = !gesture.startOpen;
    const towardOpen = opening ? normalizedDelta > 0 : normalizedDelta < 0;
    if (
      !gesture.prepared &&
      obsidianDrawerShouldPrepare(normalizedDelta, deltaY, towardOpen, gesture.preparePx)
    ) {
      // Assemble one compositor layer before the first translate. Obsidian's
      // workspace is already that layer; doing this at lock time hitchs.
      gesture.prepared = true;
      beginDirectManipulation();
    }
    const swipe = gesture.locked
      ? {
        direction: normalizedDelta < 0 ? "left" as const : "right" as const,
        distance: Math.abs(normalizedDelta),
      }
      : obsidianDrawerClaimsSwipe(
        normalizedDelta,
        deltaY,
        gesture.lockPx,
        gesture.dominance,
      );
    if (
      !swipe ||
      (opening && swipe.direction !== "right") ||
      (!opening && swipe.direction !== "left")
    ) return;
    const claimed = !gesture.locked;
    if (!gesture.locked) {
      gesture.locked = true;
      gestureTarget.setAttribute("data-mobile-drawer-claimed", "true");
      publishProgress(gesture.startOffset + normalizedDelta);
    }
    event.preventDefault();
    event.stopPropagation();
    const now = performance.now();
    pushDrawerVelocitySample(gesture.samples, now, touch.clientX);
    gesture.velocity = obsidianDrawerVelocityPxPerMs(
      gesture.samples,
      openingSign,
    );
    gesture.lastX = touch.clientX;
    gesture.lastAt = now;
    const width = gesture.width;
    const offset = obsidianDrawerRubberOffset(
      gesture.startOffset + normalizedDelta,
      width,
    );
    const progress = Math.max(0, Math.min(1, offset / width));
    const nextCommit = progress >= OBSIDIAN_DRAWER_COMMIT_PROGRESS;
    if (nextCommit !== commit && !gesture.thresholdHaptic) {
      gesture.thresholdHaptic = true;
      pendingThresholdHaptic = true;
    }
    commit = nextCommit;
    render(offset, true);
    noteStallInteraction("swipe");
    if (claimed) dismissMobileSoftwareKeyboardForSwipe();
    if (pendingThresholdHaptic) {
      pendingThresholdHaptic = false;
      navigationHaptic();
    }
  };
  const onTouchEnd = (): void => {
    stopFollowingDetachedStream();
    if (!gesture) { if (presentationArmed) disarmPresentation(); return; }
    if (!gesture.locked) {
      abandonUnclaimed();
      return;
    }
    const width = gesture.width;
    const releaseVelocity = gesture.velocity;
    const progress = Math.max(0, Math.min(1, currentOffset / width));
    const shouldOpen = obsidianDrawerShouldOpen(progress, releaseVelocity);
    if (shouldOpen !== commit && !gesture.thresholdHaptic) {
      navigationHaptic();
    }
    gesture = null;
    commit = false;
    settle(shouldOpen, releaseVelocity, releaseDirectManipulation, width);
  };
  const onTouchCancel = (): void => {
    stopFollowingDetachedStream();
    if (gesture?.locked !== true) {
      abandonUnclaimed();
      return;
    }
    const { startOpen, width } = gesture;
    gesture = null;
    commit = false;
    settle(startOpen, 0, releaseDirectManipulation, width);
  };
  const onResize = (): void => {
    presentationWidth = drawerWidth(); publishDrawerWidth(presentationWidth); render(getOpen() ? presentationWidth : 0);
  };

  if (getOpen()) {
    gestureTarget.setAttribute("data-mobile-drawer-open", "true");
    applyOpenDepth();
  } else {
    gestureTarget.removeAttribute("data-mobile-drawer-open");
    clearOpenDepth();
  }
  presentationWidth = drawerWidth();
  publishDrawerWidth(presentationWidth);
  drawer.style.isolation = "isolate";
  surface.style.removeProperty("border-radius");
  surface.style.removeProperty("overflow");
  for (const layer of slidingLayers()) prepareLayer(layer);
  render(getOpen() ? presentationWidth : 0);
  gestureTarget.addEventListener("touchstart", onTouchStart, { passive: true });
  gestureTarget.addEventListener("touchmove", onTouchMove, { passive: false });
  gestureTarget.addEventListener("touchend", onTouchEnd, { passive: true });
  gestureTarget.addEventListener("touchcancel", onTouchCancel, { passive: true });
  const releaseHoldGuards = bindTouchHoldSafetyGuards(gestureTarget, {
    onUnclaimedEnd: () => { if (gesture?.locked === true) return; stopFollowingDetachedStream(); if (gesture) abandonUnclaimed(); else if (presentationArmed) disarmPresentation(); },
    onInterrupt: () => { if (gesture) onTouchCancel(); else restoreWedgedPeek(); },
  });
  globalThis.addEventListener("resize", onResize);

  return {
    settle,
    dispose: () => {
      releaseHoldGuards();
      stopFollowingDetachedStream();
      if (gesture?.locked || directManipulationActive) {
        globalThis.dispatchEvent(new CustomEvent("cowboy:transcript-direct-manipulation-end"));
      }
      releasePresentation?.();
      gestureTarget.removeEventListener("touchstart", onTouchStart);
      gestureTarget.removeEventListener("touchmove", onTouchMove);
      gestureTarget.removeEventListener("touchend", onTouchEnd);
      gestureTarget.removeEventListener("touchcancel", onTouchCancel);
      globalThis.removeEventListener("resize", onResize);
      globalThis.clearTimeout(settleTimer);
      pendingSettle = false;
      gestureTarget.removeAttribute("data-mobile-drawer-moving"); gestureTarget.removeAttribute("data-mobile-drawer-claimed");
      gestureTarget.style.removeProperty("--mobile-drawer-width");
      drawer.style.removeProperty("transform");
      drawer.style.removeProperty("isolation");
      for (const layer of slidingLayers()) {
        layer.style.removeProperty("will-change");
        if (layer !== surface && layer !== drawerMask) {
          layer.style.removeProperty("transform");
          layer.style.removeProperty("transform-origin");
        }
      }
      lastPublishedProgress = null;
      if (releaseFrame !== 0) cancelAnimationFrame(releaseFrame);
      cancelScheduledIdle(releaseIdle);
      if (!shouldKeepDrawerDepth(getOpen(), currentOffset)) {
        gestureTarget.removeAttribute("data-mobile-drawer-open");
        gestureTarget.removeAttribute("data-mobile-drawer-progress");
        drawerMask.style.removeProperty("box-shadow");
      }
    },
  };
}
