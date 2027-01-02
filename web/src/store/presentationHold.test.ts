import { afterEach } from "bun:test";
import { test } from "../../../next/gui/fixture/time.ts";
import { assertEquals } from "../../../tools/test-assert.ts";
import "../store";
import {
  flushNotify,
  holdStorePresentation,
  rt,
  setInteractiveState,
  waitForPresentedState,
} from "./state";

let savedState = rt.state;
let savedPresented = rt.presentedState;

afterEach(() => {
  rt.state = savedState;
  rt.presentedState = savedPresented;
  rt.notifyScheduled = false;
  rt.presentationHoldCount = 0;
});

test("waitForPresentedState rescues a stranded presentation hold once canonical delivery is visible", async () => {
  savedState = rt.state;
  savedPresented = rt.presentedState;
  const sessionId = "sess-hold-rescue";
  const cmid = "c-hold-rescue";

  // Simulate a leaked finger-down gesture hold that never releases.
  const leakedRelease = holdStorePresentation();
  assertEquals(rt.presentationHoldCount, 1);

  const optimisticMessages = new Map(rt.state.optimisticMessages);
  optimisticMessages.set(sessionId, [
    { id: `opt-${cmid}`, text: "hello", attachments: [], cmid, origin: "composer" },
  ]);
  setInteractiveState({ ...rt.state, optimisticMessages });

  // Canonical state has the row, while presentedState is still frozen.
  const hasRow = (snapshot: typeof rt.state): boolean =>
    snapshot.optimisticMessages.get(sessionId)?.some((row) => row.cmid === cmid) === true;
  assertEquals(hasRow(rt.state), true);
  assertEquals(hasRow(rt.presentedState), false);

  await waitForPresentedState(hasRow, "Send message", 20);

  // The stranded hold was released and presentedState caught up instead of timing out at 10s.
  assertEquals(rt.presentationHoldCount, 0);
  assertEquals(hasRow(rt.presentedState), true);

  // A subsequent late call to the leaked release must be a safe no-op and never underflow
  // or drop a newer legitimate hold.
  const freshRelease = holdStorePresentation();
  assertEquals(rt.presentationHoldCount, 1);
  leakedRelease();
  assertEquals(rt.presentationHoldCount, 1);
  freshRelease();
  assertEquals(rt.presentationHoldCount, 0);
  flushNotify();
});

test("waitForPresentedState waits for a normal brief presentation hold without forced release", async () => {
  savedState = rt.state;
  savedPresented = rt.presentedState;
  const sessionId = "sess-hold-normal";
  const cmid = "c-hold-normal";

  const release = holdStorePresentation();
  const optimisticMessages = new Map(rt.state.optimisticMessages);
  optimisticMessages.set(sessionId, [
    { id: `opt-${cmid}`, text: "brief", attachments: [], cmid, origin: "composer" },
  ]);
  setInteractiveState({ ...rt.state, optimisticMessages });

  const hasRow = (snapshot: typeof rt.state): boolean =>
    snapshot.optimisticMessages.get(sessionId)?.some((row) => row.cmid === cmid) === true;
  let settled = false;
  const waiting = waitForPresentedState(hasRow, "Send message", 500).then(() => {
    settled = true;
  });

  await new Promise((resolve) => setTimeout(resolve, 15));
  assertEquals(settled, false);

  release();
  await waiting;
  assertEquals(settled, true);
  assertEquals(rt.presentationHoldCount, 0);
  assertEquals(hasRow(rt.presentedState), true);
});
