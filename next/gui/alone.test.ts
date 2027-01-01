import { expect, jest, test } from "bun:test";
import { Alone } from "./alone.ts";

test("a watch that stays silent after the other stream ended is renewed once in a minute", () => {
  jest.useFakeTimers();
  try {
    const alone = new Alone();
    const end = new AbortController();
    let renewed = 0;
    const ended = (): void => alone.ended(end.signal, () => { renewed++; });
    ended();
    alone.said();
    jest.advanceTimersByTime(5000);
    expect(renewed).toBe(0);
    ended();
    jest.advanceTimersByTime(1000);
    expect(renewed).toBe(1);
    ended();
    jest.advanceTimersByTime(1000);
    expect(renewed).toBe(1);
    // The line ended in the meantime, as it does in other browsers.
    const other = new Alone();
    other.ended(end.signal, () => { renewed++; });
    end.abort();
    jest.advanceTimersByTime(1000);
    expect(renewed).toBe(1);
  } finally {
    jest.useRealTimers();
  }
});
