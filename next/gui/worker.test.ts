import { test, expect } from "bun:test";
import { runInNewContext } from "node:vm";
import { readFileSync } from "node:fs";
function listener(file: string, kind?: string) {
  let receive: (event: unknown) => void = () => {
    throw new Error("No handler");
  };
  const notifications: unknown[] = [];
  const self = {
    location: { origin: "https://fixture.invalid" },
    registration: {
      showNotification: (title: string, data: unknown) => {
        notifications.push([title, data]);
      },
    },
    addEventListener: (type: string, fn: typeof receive) => {
      if (kind === undefined || kind === type) receive = fn;
    },
  };
  runInNewContext(readFileSync(new URL(file, import.meta.url), "utf8"), { self, URL, Response });
  return { receive, notifications };
}
test("retired worker blocks image requests locally without another read", () => {
  const { receive } = listener("off-worker.js");
  const replies: number[] = [];
  receive({
    request: new Request("https://fixture.invalid/api/artifacts/" + "a".repeat(64) + ".png"),
    respondWith: (r: Response) => replies.push(r.status),
    stopImmediatePropagation: () => {},
  });
  expect(replies).toEqual([410]);
});
test("a new worker never replaces one that has pages", () => {
  const { receive } = listener("off-worker.js", "install");
  let stopped = 0;
  // The shell worker behind it would call skipWaiting.
  receive({ stopImmediatePropagation: () => stopped++ });
  expect(stopped).toBe(1);
});
test("only a new session notice reaches the new push handler and includes no message text", () => {
  const { receive, notifications } = listener("push-worker.js");
  for (const session of ["old", "n-real"])
    receive({
      data: { json: () => ({ session, kind: "finished", text: "private" }) },
      stopImmediatePropagation: () => {},
      waitUntil: () => {},
    });
  expect(notifications).toEqual([["Turn finished", { data: { sessionId: "n-real" } }]]);
});
