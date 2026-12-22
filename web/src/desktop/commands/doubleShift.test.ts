import { test } from "bun:test";
import { assertEquals } from "../../../../tools/test-assert.ts";
import { createDoubleShift } from "./doubleShift.ts";

const stroke = (timeStamp: number, extra: Partial<KeyboardEvent> = {}) =>
  ({
    key: "Shift",
    code: "ShiftLeft",
    repeat: false,
    ctrlKey: false,
    metaKey: false,
    altKey: false,
    timeStamp,
    ...extra,
  }) as KeyboardEvent;

test("two clean Shift taps fire once, on the second release", () => {
  const taps = createDoubleShift();
  taps.down(stroke(0));
  assertEquals(taps.up(stroke(60)), false);
  taps.down(stroke(200, { code: "ShiftRight" }));
  assertEquals(taps.up(stroke(260, { code: "ShiftRight" })), true);
  taps.down(stroke(400));
  assertEquals(taps.up(stroke(450)), false);
});

test("an idle input source that relabels Shift still counts", () => {
  const taps = createDoubleShift();
  taps.down(stroke(0, { key: "Process" }));
  taps.up(stroke(50));
  taps.down(stroke(150, { key: "Process" }));
  assertEquals(taps.up(stroke(200)), true);
});

test("holds, slow taps, modifiers, other keys and both Shifts start over", () => {
  const second = (between: (taps: ReturnType<typeof createDoubleShift>) => void, at = 200) => {
    const taps = createDoubleShift();
    taps.down(stroke(0));
    taps.up(stroke(60));
    between(taps);
    taps.down(stroke(at));
    return taps.up(stroke(at + 50));
  };
  assertEquals(
    second(() => {}),
    true,
  );
  assertEquals(
    second(() => {}, 361),
    false,
  );
  assertEquals(
    second((taps) => taps.down(stroke(100, { key: "a", code: "KeyA" }))),
    false,
  );
  assertEquals(
    second((taps) => taps.reset()),
    false,
  );

  const hold = createDoubleShift();
  hold.down(stroke(0));
  hold.up(stroke(60));
  hold.down(stroke(150));
  hold.down(stroke(400, { repeat: true }));
  assertEquals(hold.up(stroke(430)), false);

  // Two capitals in a row: Shift+A, Shift+B.
  const capitals = createDoubleShift();
  capitals.down(stroke(0));
  capitals.down(stroke(20, { key: "A", code: "KeyA" }));
  assertEquals(capitals.up(stroke(60)), false);
  capitals.down(stroke(100));
  capitals.down(stroke(120, { key: "B", code: "KeyB" }));
  assertEquals(capitals.up(stroke(160)), false);

  const both = createDoubleShift();
  both.down(stroke(0));
  both.up(stroke(40));
  both.down(stroke(100));
  both.down(stroke(110, { code: "ShiftRight" }));
  assertEquals(both.up(stroke(150)), false);
});
