import assert from "node:assert/strict";
import { test } from "bun:test";
import { PressLog } from "./arrivalPressGuard.ts";

/** The panel takes presses from this moment on. */
const OPEN_AT = 1_000;

function after(...events: [type: string, timeStamp: number, pointerId?: number][]): PressLog {
  const log = new PressLog();
  for (const [type, timeStamp, pointerId = 1] of events) log.record({ type, timeStamp, pointerId });
  return log;
}

const click = (timeStamp: number, detail = 1) => ({ type: "click", timeStamp, detail });

test("a press that began in time answers", () => {
  const log = after(["pointerdown", 1_001], ["pointerup", 1_050]);
  assert.equal(log.refuses(click(1_051), OPEN_AT), false);
});

test("a press that began too early is refused however late it is released", () => {
  const log = after(["pointerdown", 999]);
  assert.equal(log.refuses({ type: "mousedown", timeStamp: 999, detail: 1 }, OPEN_AT), true);
  log.record({ type: "pointerup", timeStamp: 60_000, pointerId: 1 });
  assert.equal(log.refuses(click(60_001), OPEN_AT), true);
});

test("the tap after a refused mouse press answers, though WebKit gives both one id", () => {
  const log = after(
    ["pointerdown", 900, 1],
    ["pointerup", 1_100, 1],
    ["pointerdown", 1_200, 2],
    ["pointerup", 1_220, 2],
  );
  assert.equal(log.refuses({ ...click(1_221), pointerId: 1 }, OPEN_AT), false);
});

test("a second finger does not lend its later start to the first", () => {
  const log = after(["pointerdown", 900, 1], ["pointerdown", 1_100, 2], ["pointerup", 1_200, 1]);
  assert.equal(log.refuses(click(1_201), OPEN_AT), true);
});

test("a release nobody saw begin counts as an early press", () => {
  assert.equal(after(["pointerup", 1_100]).refuses(click(1_101), OPEN_AT), true);
});

test("a click no pointer made passes at any time", () => {
  assert.equal(after().refuses(click(500), OPEN_AT), false);
  // A key on the focused button while the mouse is still down elsewhere.
  assert.equal(after(["pointerdown", 400]).refuses(click(500, 0), OPEN_AT), false);
  // Assistive technology, long after the last real press.
  const idle = after(["pointerdown", 100], ["pointerup", 150]);
  assert.equal(idle.refuses(click(5_000), OPEN_AT), false);
});
