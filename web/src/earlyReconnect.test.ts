import { expect, test } from "bun:test";
import { createEarlyReconnect, earlyReconnectDelay } from "./earlyReconnect.ts";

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
