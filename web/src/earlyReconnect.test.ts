import { expect, test } from "bun:test";
import { createEarlyReconnect, earlyReconnectDelay, returnDelay } from "./earlyReconnect.ts";

function fixture() {
  let time = 100_000;
  const early = createEarlyReconnect(() => time);
  return { early, now: () => time, advance: (ms: number) => { time += ms; } };
}

test("a resume allows one attempt at once and one more when the server answers", () => {
  const { early, now, advance } = fixture();
  early.hint("apple_foreground");
  early.lost();
  expect([early.takeResumed(), early.takeResumed()]).toEqual([true, false]);
  advance(800);
  // The request may have started before the dead socket was noticed.
  expect([early.takeReached(now() - 900), early.takeReached(now())]).toEqual([true, false]);
  // visibilitychange, pageshow and online for one return grant nothing more.
  early.hint("network_online");
  expect([early.takeResumed(), early.takeReached(now())]).toEqual([false, false]);
  early.hint("delivery_unconfirmed");
  advance(5_000);
  early.hint("delivery_unconfirmed");
  expect(early.takeResumed()).toBe(false);
  early.hint("network_online");
  expect(early.takeResumed()).toBe(true);
});

test("a stream of HTTP answers without sockets stays bounded", () => {
  const { early, now, advance } = fixture();
  let attempts = 0;
  for (let ms = 0; ms < 60_000; ms += 100) {
    early.lost();
    advance(100);
    if (early.takeReached(now())) attempts++;
  }
  expect(attempts).toBe(4);
});

test("an answer already under way at the loss and a capacity wait end no wait", () => {
  const { early, now, advance } = fixture();
  advance(10);
  early.lost();
  expect(early.takeReached(now() - 5)).toBe(false);
  early.waiting(true);
  early.hint("apple_foreground");
  expect([early.takeResumed(), early.takeReached(now())]).toEqual([false, false]);
  early.waiting(false);
  expect(early.takeResumed()).toBe(true);
});

test("early attempts of many clients stay spread", () => {
  expect([earlyReconnectDelay(() => 0), earlyReconnectDelay(() => 0.5), earlyReconnectDelay(() => 1)]).toEqual([0, 125, 250]);
});

test("foreground retries grow with jitter and background tabs start spread out", () => {
  // While a release may still run, the page is back within two seconds of it.
  let down = 0;
  for (let n = 0; down < 9000; n++) {
    const wait = returnDelay(n, false, () => 1);
    expect(wait).toBeLessThan(2000);
    down += wait;
  }
  expect([8, 9, 100].map(n => returnDelay(n, false, () => 1))).toEqual([8000, 10000, 10000]);
  expect(returnDelay(0, true, () => 0)).toBe(6000);
  expect(returnDelay(100, false, () => 0)).toBe(9000);
});

test("a burst of taps and successful reads grants one retry and respects capacity", () => {
  const { early, advance } = fixture();
  early.waiting(true);
  expect(early.takeActivity()).toBe(false);
  early.waiting(false);
  expect(early.takeActivity()).toBe(true);
  advance(999);
  expect(early.takeActivity()).toBe(false);
  advance(1);
  expect(early.takeActivity()).toBe(true);
});
