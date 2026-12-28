import { expect, test } from "bun:test";
import { confirmLeave } from "./held.ts";

test("leaving an uncertain creation needs a current positive answer", () => {
  const stop = new AbortController();
  const leave = (ask: (message: string) => boolean) => confirmLeave("Leave?", "Still unconfirmed", stop.signal, ask);
  expect(leave(message => message === "Leave?\n\nStill unconfirmed")).toBe(true);
  expect(leave(() => false)).toBe(false);
  expect(leave(() => { throw Error("dismissed"); })).toBe(false);
  expect(leave(() => { stop.abort(); return true; })).toBe(false);
  let asked = false;
  expect(leave(() => (asked = true))).toBe(false);
  expect(asked).toBe(false);
});
