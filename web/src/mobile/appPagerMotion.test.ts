import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import {
  MOBILE_OPEN_PRODUCT_EVENT,
  mobileProductFromEvent,
  nextMobileProduct,
  pagerDirectionAllowed,
  pagerIgnoresAdditionalTouch,
  pagerOffset,
  pagerOffsetIsWedged,
  pagerTargetOffset,
  predictPagerOffset,
  shouldReservePagerStart,
} from "./appPagerMotion.ts";
import { obsidianDrawerAbandonsToScroll } from "../obsidianDrawerGesture.ts";

const pagerSource = await readFile(
  new URL("./shell/MobileProductShell.tsx", import.meta.url), "utf8",
);

test("pager prediction removes one-frame lag without escaping the rail", () => {
  assertEquals(predictPagerOffset(-120, -0.5, 16, 390), -128);
  assertEquals(predictPagerOffset(-380, -2, 24, 390), -390);
  assertEquals(predictPagerOffset(-8, 2, 24, 390), 0);
});

test("Agent left swipe and Review right swipe are the only app transitions", () => {
  assertEquals(pagerDirectionAllowed("agent", -40), true);
  assertEquals(pagerDirectionAllowed("agent", 40), false);
  assertEquals(pagerDirectionAllowed("review", 40), true);
  assertEquals(pagerDirectionAllowed("review", -40), false);
});

test("pager motion follows the finger and clamps at both products", () => {
  assertEquals(pagerOffset("agent", -120, 390), -120);
  assertEquals(pagerOffset("agent", -500, 390), -390);
  assertEquals(pagerOffset("review", 120, 390), -270);
  assertEquals(pagerOffset("review", 500, 390), 0);
  assertEquals(pagerTargetOffset("agent", 390), 0);
  assertEquals(pagerTargetOffset("review", 390), -390);
});

test("interactive content and open spatial drawers keep their gesture", () => {
  assertEquals(shouldReservePagerStart(false), true);
  assertEquals(shouldReservePagerStart(true), false);
  // Agent's left drawer closes leftward and Review's right drawer closes
  // rightward: both directions overlap the product pager, so drawer ownership
  // must disable pager reservation symmetrically.
  assertEquals(shouldReservePagerStart(false, true), false);
  assertEquals(shouldReservePagerStart(true, true), false);
});

test("product transitions are symmetric", () => {
  assertEquals(nextMobileProduct("agent"), "review");
  assertEquals(nextMobileProduct("review"), "agent");
});

test("an explicit Code tap asks the pager to settle without stealing swipe", () => {
  const event = new CustomEvent(MOBILE_OPEN_PRODUCT_EVENT, {
    detail: { product: "review" },
  });
  assertEquals(mobileProductFromEvent(event), "review");
  assertEquals(
    mobileProductFromEvent(new CustomEvent(MOBILE_OPEN_PRODUCT_EVENT)),
    null,
  );
  assert(pagerSource.includes("MOBILE_OPEN_PRODUCT_EVENT"));
  assert(pagerSource.includes("mobileProductFromEvent"));
  assert(pagerSource.includes("const agentOnly = draft.active || joined"));
  assert(pagerSource.includes('if (agentOnly) openMobileProduct("agent")'));
  assert(pagerSource.includes('draftActiveRef.current && next !== "agent"'));
});

test("product pager paints the touch sample without a frame of lag", () => {
  assertEquals(pagerSource.includes("scheduleRender"), false);
  assertEquals(pagerSource.includes("predictPagerOffset"), false);
  assert(pagerSource.includes("MOBILE_DRAWER_SETTLE_EASING"));
  assert(pagerSource.includes("pagerOffset(gesture.product, deltaX, gesture.width)"));
});

test("product pages keep an opaque backing store during the pager transform", () => {
  const agent = pagerSource.slice(
    pagerSource.indexOf("ref={agentPageRef}"),
    pagerSource.indexOf("ref={reviewPageRef}"),
  );
  const review = pagerSource.slice(pagerSource.indexOf("ref={reviewPageRef}"));
  assert(agent.includes('bgcolor: "background.default"'));
  assert(review.includes('bgcolor: "background.default"'));
  assert(agent.includes('overflow: "hidden"'));
  assert(review.includes('overflow: "hidden"'));
});

test("Agent to Code pager swipe dismisses the software keyboard on claim", () => {
  assert(pagerSource.includes("dismissMobileSoftwareKeyboardForSwipe"));
  const lockAt = pagerSource.indexOf("gesture.locked = true");
  const renderAt = pagerSource.indexOf(
    "pagerOffset(gesture.product, deltaX, gesture.width)",
  );
  const dismissAt = pagerSource.indexOf(
    "if (claimed && gesture.product === \"agent\")",
  );
  const dismissCallAt = pagerSource.indexOf(
    "dismissMobileSoftwareKeyboardForSwipe()",
    dismissAt,
  );
  assert(lockAt >= 0 && renderAt > lockAt);
  assert(dismissAt > renderAt && dismissCallAt > dismissAt);
  assert(pagerSource.includes('if (next === "review") dismissMobileSoftwareKeyboardForSwipe()'));
});

test("vertical transcript pans release horizontal recognizers", () => {
  assertEquals(obsidianDrawerAbandonsToScroll(10, 11), true);
  assertEquals(obsidianDrawerAbandonsToScroll(7, 13), true);
  assertEquals(obsidianDrawerAbandonsToScroll(30, 8), false);
  assertEquals(pagerSource.includes("obsidianDrawerClaimsSwipe"), true);
  assertEquals(pagerSource.includes("gesture.lockPx"), true);
  assertEquals(
    pagerSource.includes("hasVerticalScroller(event.target, shell)"),
    true,
  );
  assertEquals(
    pagerSource.includes("gesture.dominance"),
    true,
  );
});

test("an extra finger cannot restart a claimed pager swipe", () => {
  assertEquals(pagerIgnoresAdditionalTouch(true, 2), true);
  assertEquals(pagerIgnoresAdditionalTouch(true, 1), false);
  // An unclaimed start is still free to re-arm on the newest contact.
  assertEquals(pagerIgnoresAdditionalTouch(false, 3), false);
  const start = pagerSource.slice(
    pagerSource.indexOf("const onTouchStart = (event: TouchEvent): void => {"),
  );
  // The guard must precede the recognizer teardown, or the in-flight stream
  // loses both its state and its detached-node backstop.
  assert(
    start.indexOf("pagerIgnoresAdditionalTouch(") <
      start.indexOf("stopFollowingDetachedStream();"),
  );
});

test("a pager offset between products is a wedge that the next touch lands", () => {
  assertEquals(pagerOffsetIsWedged(0, "agent", 390), false);
  assertEquals(pagerOffsetIsWedged(-390, "review", 390), false);
  assertEquals(pagerOffsetIsWedged(-48, "agent", 390), true);
  assertEquals(pagerOffsetIsWedged(-342, "review", 390), true);
  // A page whose rest offset moved with the viewport is also reconciled.
  assertEquals(pagerOffsetIsWedged(-390, "review", 400), true);
  const start = pagerSource.slice(
    pagerSource.indexOf("const onTouchStart = (event: TouchEvent): void => {"),
  );
  assert(start.includes("restoreWedgedPage();"));
  // An orphaned claim settles its own page instead of being dropped.
  assert(start.includes("settle(orphan.product, 0, orphan.width);"));
});
