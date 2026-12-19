import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import { mobileSpatialDrawerShadow } from "./mobileDrawerDepth.ts";
import { readAppSource } from "./appSource.test.ts";

const drawerSource = await readFile(
  new URL("./mobileSpatialDrawer.ts", import.meta.url), "utf8",
);
const appSource = await readAppSource();
const productShellSource = await readFile(
  new URL("./mobile/shell/MobileProductShell.tsx", import.meta.url), "utf8",
);
const reviewDrawerSource = await readFile(
  new URL("./mobile/review/ReviewDrawerShell.tsx", import.meta.url), "utf8",
);

test("dispose keeps seam shadow while a drawer is still translated", () => {
  assert(
    drawerSource.includes("shouldKeepDrawerDepth(getOpen(), currentOffset)"),
  );
  assert(drawerSource.includes("data-mobile-drawer-progress"));
});

test("mobile drawer keeps clipping and shadows off the heavy surface", () => {
  assertEquals(drawerSource.includes("surface.style.boxShadow"), false);
  assertEquals(drawerSource.includes("surface.style.borderRadius"), false);
  assertEquals(drawerSource.includes("applyCardChrome"), false);
  assert(drawerSource.includes("drawerMask.style.boxShadow"));
  assert(drawerSource.includes("mobileDrawerCardVisual"));
  assert(drawerSource.includes('layer.style.willChange = "transform"'));
  assert(drawerSource.includes("getFollowers"));
  assert(drawerSource.includes("getSurface"));
  assert(
    drawerSource.includes("gestureTarget.clientWidth || surface.clientWidth"),
  );
  assert(drawerSource.includes("mobileDrawerRailOffset"));
  assert(drawerSource.includes("--mobile-drawer-width"));
  assertEquals(drawerSource.includes("scheduleRender"), false);
  assertEquals(drawerSource.includes("drawerParallax"), false);
  assertEquals(drawerSource.includes("scale("), false);
  assertEquals(drawerSource.includes("stepDrawerSpring"), false);
  assert(drawerSource.includes("MOBILE_DRAWER_SETTLE_EASING"));
  assert(drawerSource.includes("mobileDrawerSettleDurationMs"));
  assert(drawerSource.includes("obsidianDrawerShouldPrepare"));
  assert(drawerSource.includes("obsidianDrawerClaimsSwipe"));
  assert(
    drawerSource.includes("hasVerticalScroller(event.target, gestureTarget)"),
  );
  assert(drawerSource.includes("gesture.dominance"));
  assert(drawerSource.includes("obsidianDrawerShouldOpen"));
  assert(drawerSource.includes("obsidianDrawerRubberOffset"));
  assert(drawerSource.includes("drawer.contains(target)"));
  assert(drawerSource.includes("gesture.prepared = true"));
  assert(drawerSource.includes("armPresentation"));
  assert(drawerSource.includes("disarmPresentation"));
  assert(
    drawerSource.includes("applySlide = (offset: number, instant = false)"),
  );
  assert(drawerSource.includes('if (instant) layer.style.transition = "none"'));
  assert(drawerSource.includes("render(offset, true)"));
  assert(drawerSource.includes("promoteLayer(layer)"));
  assert(drawerSource.includes("demoteLayer(layer)"));
  assert(drawerSource.includes("armPresentation();"));
  const armAt = drawerSource.indexOf("armPresentation();");
  const firstTranslate = drawerSource.indexOf("render(offset, true)");
  assert(armAt >= 0 && firstTranslate > armAt);
  const widthAt = drawerSource.indexOf("publishDrawerWidth(width)");
  const translateAt = drawerSource.indexOf("render(offset, true)");
  assert(widthAt >= 0 && translateAt > widthAt);
});

test("spatial drawer swipe dismisses the software keyboard on claim", () => {
  assert(drawerSource.includes("dismissMobileSoftwareKeyboardForSwipe"));
  const lockAt = drawerSource.indexOf("gesture.locked = true");
  const renderAt = drawerSource.indexOf("render(offset, true)");
  const claimDismissAt = drawerSource.indexOf(
    "if (claimed) dismissMobileSoftwareKeyboardForSwipe()",
  );
  assert(lockAt >= 0 && renderAt > lockAt && claimDismissAt > renderAt);
  const settleStart = drawerSource.indexOf(
    "const settle: MobileSpatialDrawerSettle",
  );
  const settleOpen = drawerSource.indexOf(
    'if (open) {\n      gestureTarget.setAttribute("data-mobile-drawer-open", "true");\n      dismissMobileSoftwareKeyboardForSwipe();\n    }',
    settleStart,
  );
  assert(settleStart >= 0 && settleOpen > settleStart);
});

test("finger swipe fires a navigation haptic at the commit threshold", () => {
  assertEquals(drawerSource.includes("prepareNavigationHaptic()"), true);
  assertEquals(drawerSource.includes("navigationHaptic()"), true);
  assertEquals(drawerSource.includes("thresholdHaptic"), true);
  assertEquals(productShellSource.includes("prepareNavigationHaptic()"), true);
  assertEquals(
    productShellSource.includes("if (changed) navigationHaptic()"),
    true,
  );
});

test("drawer join is a hard paper|page edge", () => {
  assertEquals(mobileSpatialDrawerShadow("left"), "none");
  assertEquals(mobileSpatialDrawerShadow("right"), "none");
});

test("Agent drawer publishes pager ownership synchronously", () => {
  const bindingStart = appSource.indexOf(
    "const binding = bindMobileSpatialDrawer({",
  );
  const bindingEnd = appSource.indexOf(
    "holdPresentation: holdStorePresentation",
    bindingStart,
  );
  assert(bindingStart >= 0 && bindingEnd > bindingStart);
  const binding = appSource.slice(bindingStart, bindingEnd);
  const refUpdate = binding.indexOf("drawerOpenRef.current = open");
  const parentUpdate = binding.indexOf("onMobileDrawerOpenChange?.(open)");
  const reactUpdate = binding.indexOf("setDrawerOpen(open)");
  assert(refUpdate >= 0);
  assert(parentUpdate > refUpdate);
  assert(reactUpdate > parentUpdate);
  assertEquals(
    appSource.includes("onMobileDrawerOpenChange?.(drawerOpen)"),
    false,
  );
  assertEquals(
    appSource.includes(
      "}, [activeId, mobile, onMobileDrawerOpenChange, phone]);",
    ),
    false,
  );
  assert(appSource.includes("drawerOpenRef.current = false;"));
  assert(appSource.includes("settleMobileDrawerRef.current(false);"));
});

test("interrupted drawer settle restores rest state instead of leaking open", () => {
  assert(drawerSource.includes("restoreInterruptedSettle"));
  assert(drawerSource.includes("pendingSettle"));
  assert(drawerSource.includes("currentOffset > width / 2"));
  assert(drawerSource.includes("restoreInterruptedSettle();"));
  // Every unclaimed exit (scroll abandon, unlocked end, cancel, selection)
  // shares one helper, which lands the interrupted settle.
  const helperAt = drawerSource.indexOf("const abandonUnclaimed = (): void => {");
  const helperRestore = drawerSource.indexOf(
    "restoreInterruptedSettle();",
    helperAt,
  );
  assert(helperAt >= 0 && helperRestore > helperAt);
  assert(helperRestore < drawerSource.indexOf("};", helperAt));
  const abandonAt = drawerSource.indexOf(
    "obsidianDrawerAbandonsToScroll(deltaX, deltaY)",
  );
  const unlockedEnd = drawerSource.indexOf("if (!gesture.locked) {");
  assert(
    abandonAt >= 0 &&
      drawerSource.indexOf("abandonUnclaimed();", abandonAt) > abandonAt,
  );
  assert(
    unlockedEnd >= 0 &&
      drawerSource.indexOf("abandonUnclaimed();", unlockedEnd) > unlockedEnd,
  );
});

test("settled drawers retain declarative depth and pager ownership", () => {
  assert(appSource.includes(
    'data-mobile-drawer-presented={mobile && drawerOpen ? "true" : undefined}',
  ));
  assert(
    /boxShadow: drawerOpen\s*\? mobileSpatialDrawerShadow\("left"\)/u.test(
      appSource,
    ),
  );
  assert(reviewDrawerSource.includes(
    'data-mobile-drawer-presented={open ? "true" : undefined}',
  ));
  assert(reviewDrawerSource.includes(
    'boxShadow: open ? mobileSpatialDrawerShadow("right") : "none"',
  ));
  assert(productShellSource.includes(
    "\"[data-mobile-drawer-presented='true']",
  ));
  assert(productShellSource.includes("translatedSurfaceOwnsPagerGesture"));
  assert(productShellSource.includes("drawerProgressOwnsPagerGesture"));
  assert(
    appSource.includes(
      'data-mobile-drawer-surface={mobile ? "true" : undefined}',
    ),
  );
  assert(appSource.includes("mobileLayerRef.current ?? columnRef.current"));
  assert(reviewDrawerSource.includes('data-mobile-drawer-surface="true"'));
  assert(appSource.includes("width: 28"));
  assert(reviewDrawerSource.includes("width: 28"));
  assert(appSource.includes(
    "width: MOBILE_SESSION_DRAWER_WIDTH",
  ));
  assert(reviewDrawerSource.includes(
    'pl: "calc(100% - var(--mobile-drawer-width, min(84%, 360px)))"',
  ));
  assert(appSource.includes('bgcolor: "background.default"'));
  assert(reviewDrawerSource.includes('bgcolor: "background.default"'));
  assert(
    appSource.includes(
      'data-mobile-session-footer={mobile ? "true" : undefined}',
    ),
  );
});

test("drawer and pager settle a stream whose start node was re-rendered", () => {
  for (const source of [drawerSource, productShellSource]) {
    assert(source.includes("followDetachedTouchStream(event.target, {"));
    assert(source.includes("move: onTouchMove,"));
    assert(source.includes("end: onTouchEnd,"));
    assert(source.includes("cancel: onTouchCancel,"));
    const end = source.slice(
      source.indexOf("const onTouchEnd = (): void => {"),
    );
    assert(end.indexOf("stopFollowingDetachedStream();") < end.indexOf("if ("));
  }
});

test("a second contact cannot restart or strand a claimed drawer swipe", () => {
  const start = drawerSource.slice(
    drawerSource.indexOf("const onTouchStart = (event: TouchEvent): void => {"),
  );
  const guard = start.indexOf("event.touches.length > 1");
  const teardown = start.indexOf("stopFollowingDetachedStream();");
  // The extra-contact guard runs before the recognizer drops its state and its
  // detached-node backstop; a single new contact reverts the orphaned claim.
  assert(guard >= 0 && guard < teardown);
  assert(start.includes(
    "settle(orphan.startOpen, 0, releaseDirectManipulation, orphan.width);",
  ));
  assert(start.includes("restoreWedgedPeek();"));
  const restore = drawerSource.slice(
    drawerSource.indexOf("const restoreWedgedPeek = (): void => {"),
  );
  // A settle in flight already holds the rest state; only a stranded offset is
  // healed, and it lands the open state React still believes in.
  assert(restore.indexOf("if (gesture || pendingSettle) return;") >= 0);
  assert(restore.indexOf("const open = getOpen();") > 0);
});

test("an iOS long-press selection releases an unclaimed drawer and pager", () => {
  // Finger tremor during a long-press prepares the drawer (moving freeze +
  // store hold) before iOS expands the selection. Every unclaimed exit must
  // release what the recognizer published, or the transcript stays
  // overflow-hidden with pointer-events none and cannot scroll.
  const move = drawerSource.slice(
    drawerSource.indexOf("const onTouchMove = (event: TouchEvent): void => {"),
  );
  const selection = move.indexOf("expandedSelection(");
  assert(selection >= 0);
  assert(
    move.indexOf("abandonUnclaimed();", selection) <
      move.indexOf("return;", selection),
  );
  const helper = drawerSource.slice(
    drawerSource.indexOf("const abandonUnclaimed = (): void => {"),
  );
  assert(helper.indexOf("releaseDirectManipulation();") >= 0);
  assert(helper.indexOf("disarmPresentation();") >= 0);
  for (const exit of ["const onTouchEnd", "const onTouchCancel"]) {
    const body = drawerSource.slice(drawerSource.indexOf(exit));
    assert(body.indexOf("abandonUnclaimed();") >= 0);
  }
  // Defence in depth: a prepared recognizer that lost its stream is healed
  // on the next touch even though it never translated a peek.
  const restore = drawerSource.slice(
    drawerSource.indexOf("const restoreWedgedPeek = (): void => {"),
  );
  assert(restore.indexOf("directManipulationActive && releaseFrame === 0") > 0);
  const pagerMove = productShellSource.slice(
    productShellSource.indexOf(
      "const onTouchMove = (event: TouchEvent): void => {",
    ),
  );
  const pagerSelection = pagerMove.indexOf("expandedSelection(");
  assert(
    pagerMove.indexOf("else disarmPagerPresentation();", pagerSelection) <
      pagerMove.indexOf("return;", pagerSelection),
  );
});

test("ignored touches, fast settles, and missing touchend never leak presentation holds", async () => {
  // Both drawer and pager must wire safety guards (pointerup, selectionchange,
  // visibilitychange, pagehide) so a dropped touchend cannot freeze the store.
  assert(drawerSource.includes("bindTouchHoldSafetyGuards(gestureTarget,"));
  assert(productShellSource.includes("bindTouchHoldSafetyGuards(shell,"));

  // Starting a touch on an ignored target (e.g. focused composer or Send) must
  // release any orphaned unclaimed hold instead of clearing gesture silently.
  const drawerStart = drawerSource.slice(
    drawerSource.indexOf("const onTouchStart = (event: TouchEvent): void => {"),
    drawerSource.indexOf("const onTouchMove = (event: TouchEvent): void => {"),
  );
  const drawerIgnoreBranch = drawerStart.slice(
    drawerStart.indexOf("hasHorizontalScroller("),
  );
  assert(drawerIgnoreBranch.includes("abandonUnclaimed();"));
  assertEquals(drawerIgnoreBranch.includes("gesture = null;"), false);

  const pagerStart = productShellSource.slice(
    productShellSource.indexOf("const onTouchStart = (event: TouchEvent): void => {"),
    productShellSource.indexOf("const onTouchMove = (event: TouchEvent): void => {"),
  );
  const pagerIgnoreBranch = pagerStart.slice(
    pagerStart.indexOf("!shouldReservePagerStart("),
  );
  assert(pagerIgnoreBranch.includes("disarmPagerPresentation();"));

  // A fast pager flick settling before bookkeepingFrame fires must cancel the
  // pending frame and release the finger-down presentation hold.
  const pagerSettle = productShellSource.slice(
    productShellSource.indexOf("const settle = ("),
    productShellSource.indexOf("const restoreWedgedPage ="),
  );
  assert(pagerSettle.includes("cancelAnimationFrame(bookkeepingFrame)"));
  assert(pagerSettle.includes("else disarmPagerPresentation();"));

  // Sheet presentation hold must observe subtree removal, not only attribute edits.
  const motionSource = await readFile(
    new URL("./mobilePresentationMotion.ts", import.meta.url),
    "utf8",
  );
  const observeAt = motionSource.indexOf("observer.observe(root,");
  assert(observeAt >= 0);
  assert(motionSource.slice(observeAt, observeAt + 160).includes("childList: true"));
});
