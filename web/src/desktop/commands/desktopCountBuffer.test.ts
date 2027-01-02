import { sleep, test } from "../../../../next/gui/fixture/time.ts";
import assert from "node:assert/strict";
import { createDesktopCountBuffer } from "./desktopCountBuffer";
import { listPageTarget } from "./listNavigation";

function digit(code: string, extra: Partial<KeyboardEvent> = {}): KeyboardEvent {
  return { code, key: "Process", keyCode: 229, target: null, ...extra } as KeyboardEvent;
}

test("physical digits accumulate and motion consumes the count", () => {
  const buffer = createDesktopCountBuffer();
  assert.equal(buffer.feed(digit("Digit0")), false);
  assert.equal(buffer.feed(digit("Digit5")), true);
  assert.equal(buffer.snapshot(), "5");
  assert.equal(buffer.consume(), 5);
  assert.equal(buffer.feed(digit("Numpad1")), true);
  assert.equal(buffer.feed(digit("Digit0")), true);
  assert.equal(buffer.consume(), 10);
  assert.equal(buffer.consume(), 1);
});

test("count caps at 999 and clearing reports whether Escape can be consumed", () => {
  const buffer = createDesktopCountBuffer();
  for (let i = 0; i < 5; i++) buffer.feed(digit("Digit9"));
  assert.equal(buffer.peek(), 999);
  assert.equal(buffer.clear(), true);
  assert.equal(buffer.clear(), false);
});

test("composition and modified digits never arm a count", () => {
  const buffer = createDesktopCountBuffer();
  for (const extra of [
    { isComposing: true },
    { ctrlKey: true },
    { shiftKey: true },
    { metaKey: true },
    { altKey: true },
  ]) {
    assert.equal(buffer.feed(digit("Digit5", extra)), false);
  }
  assert.equal(buffer.peek(), null);
});

test("inactivity clears the count and notifies subscribers", async () => {
  const buffer = createDesktopCountBuffer();
  const readings: string[] = [];
  const unsubscribe = buffer.subscribe(() => readings.push(buffer.snapshot()));
  buffer.feed(digit("Digit1"));
  await sleep(1250);
  assert.deepEqual(readings, ["1", ""]);
  assert.equal(buffer.peek(), null);
  unsubscribe();
});

test("count multiplies page steps and clamps the target", () => {
  assert.equal(listPageTarget(2, 50, 10, "half-down", 5), 27);
  assert.equal(listPageTarget(4, 50, 10, "page-up", 10), 0);
});
