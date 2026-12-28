import { expect, test } from "bun:test";
import { Waiting } from "./waiting.ts";

const settle = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));
const row = (id: string, waits: boolean) => ({ id, ...(waits ? { attention: {} } : {}) });

test("the icon counts what waits, and settled or read notices go away", async () => {
  let badge = -1;
  let looking: string | undefined;
  const open = new Set(["n-asks", "n-done", "n-gone"]);
  const notice = (sessionId: string, waits: boolean): Notification =>
    ({
      data: { sessionId, waits },
      close: () => open.delete(sessionId),
    }) as unknown as Notification;
  const waiting = new Waiting({
    badge: async (count) => void (badge = count),
    notices: async () => [notice("n-asks", true), notice("n-done", false), notice("n-gone", true)],
    looking: () => looking,
  });
  // Rows of the shelf prove nothing.
  waiting.take({ type: "sessions", partial: true, sessions: [row("n-asks", false)] });
  await settle();
  expect([badge, open.size]).toEqual([-1, 3]);
  waiting.take({ type: "sessions", sessions: [row("n-asks", true), row("n-done", false)] });
  await settle();
  expect([badge, open.size]).toEqual([1, 3]);
  looking = "n-done";
  waiting.take({ type: "session_updated", session: row("n-asks", false) });
  await settle();
  // A session the list does not know proves nothing either.
  expect([badge, [...open]]).toEqual([0, ["n-gone"]]);
  await waiting.clear();
  expect([badge, open.size]).toEqual([0, 0]);
});
