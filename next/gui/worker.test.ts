import { expect } from "bun:test";
import { test } from "./fixture/time.ts";
import { runInNewContext } from "node:vm";
import { readFileSync } from "node:fs";
function listener(file: string, kind?: string) {
  let receive: (event: unknown) => void = () => {
    throw new Error("No handler");
  };
  const self = {
    location: { origin: "https://fixture.invalid" },
    addEventListener: (type: string, fn: typeof receive) => {
      if (kind === undefined || kind === type) receive = fn;
    },
  };
  runInNewContext(readFileSync(new URL(file, import.meta.url), "utf8"), { self, URL, Response });
  return { receive };
}
test("retired worker blocks image requests locally without another read", () => {
  const { receive } = listener("off-worker.js", "fetch");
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
/** The push worker with a device that keeps its notices, as `tag` replaces them. */
function device(refuses = false) {
  type Shown = { title: string; tag: string; data: unknown; close(): void };
  let shown: Shown[] = [];
  let badge = 0;
  const went: string[] = [];
  const handlers = new Map<string, (event: unknown) => void>();
  const window = {
    navigate: async (to: string) => {
      if (refuses) throw new TypeError("not controlled");
      went.push("navigate " + to);
      return { focus: () => went.push("focus") };
    },
  };
  const self = {
    location: { origin: "https://fixture.invalid" },
    navigator: { setAppBadge: async (count: number) => void (badge = count) },
    clients: {
      matchAll: async () => [window],
      openWindow: async (to: string) => went.push("open " + to),
    },
    registration: {
      getNotifications: async () => shown,
      showNotification: async (title: string, { tag, data }: { tag: string; data: unknown }) => {
        shown = shown.filter((notice) => notice.tag !== tag);
        const notice = {
          title,
          tag,
          data,
          close: () => (shown = shown.filter((n) => n !== notice)),
        };
        shown.push(notice);
      },
    },
    addEventListener: (type: string, fn: (event: unknown) => void) => handlers.set(type, fn),
  };
  runInNewContext(readFileSync(new URL("push-worker.js", import.meta.url), "utf8"), { self, URL });
  const fire = async (type: string, event: object): Promise<void> => {
    const work: Promise<unknown>[] = [];
    handlers.get(type)?.({
      ...event,
      stopImmediatePropagation: () => {},
      waitUntil: (task: Promise<unknown>) => work.push(task),
    });
    await Promise.all(work);
  };
  return {
    push: (session: string, kind: string) =>
      fire("push", { data: { json: () => ({ session, kind, text: "private" }) } }),
    click: (at: number) => fire("notificationclick", { notification: shown[at] }),
    seen: () => ({ titles: shown.map(({ title }) => title), badge }),
    went,
  };
}
test("one notice per session, without message text, and a count of what waits", async () => {
  const { push, seen } = device();
  await push("old", "finished");
  await push("n-one", "approval");
  await push("n-two", "question");
  expect(seen()).toEqual({ titles: ["Your answer is needed", "Your answer is needed"], badge: 2 });
  await push("n-one", "finished");
  expect(seen()).toEqual({ titles: ["Your answer is needed", "Turn finished"], badge: 1 });
});
test("a press opens its session, also when the open page cannot be moved", async () => {
  for (const refuses of [false, true]) {
    const { push, click, went } = device(refuses);
    await push("n-one", "finished");
    await click(0);
    const to = "https://fixture.invalid/?session=n-one";
    expect(went).toEqual(refuses ? ["open " + to] : ["navigate " + to, "focus"]);
  }
});

type Bundle = (hashes: object, types: object) => {
  learn: (html: string, response: Response) => void; download: (url: string, cache: string, read: (path: string) => Promise<Response>) => Promise<Response>;
};
/** The part of the worker that checks files. `near` is what the place near the person hands out. */
async function bundle(near: string, service: string): Promise<{ readonly asked: string[]; readonly ready: Promise<string> }> {
  const text = "let part = 1;", path = "/assets/part-12345678.js";
  const digest = btoa(String.fromCharCode(...new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text)))));
  const html = `<script type="application/json" id="bundle-hashes">${JSON.stringify({ [path]: digest })}</script>`;
  const shell = new Response(html, { headers: { "content-type": "text/html" } });
  Object.defineProperty(shell, "url", { value: "https://service.test/" });
  const context: { verifiedBundle?: Bundle; [name: string]: unknown } = {
    self: { location: { origin: "https://service.test" } }, URL, TypeError, Uint8Array, crypto, btoa,
    isShellResponse: () => true, cachedShell: () => Promise.resolve(undefined),
  };
  runInNewContext(readFileSync(new URL("../install/bundle/worker.js", import.meta.url), "utf8"), context);
  const made = context.verifiedBundle?.({}, { js: ["text/javascript"] });
  if (made === undefined) throw new Error("the worker has no bundle part");
  made.learn(html, shell);
  const asked: string[] = [];
  const read = (file: string): Promise<Response> => {
    asked.push(file);
    return Promise.resolve(new Response(file.endsWith("?from=service") ? service : near, { headers: { "content-type": "text/javascript" } }));
  };
  return { asked, ready: made.download(path, "default", read).then(async (reply) => reply.text()) };
}
test("a wrong file of the place is never used, the service itself is asked for it", async () => {
  const good = await bundle("let part = 1;", "let part = 2;");
  expect(await good.ready).toBe("let part = 1;");
  expect(good.asked).toEqual(["/assets/part-12345678.js"]);
  const repaired = await bundle("let part = 2;", "let part = 1;");
  expect(await repaired.ready).toBe("let part = 1;");
  const wrong = await bundle("let part = 2;", "let part = 2;");
  await expect(wrong.ready).rejects.toThrow("Invalid file");
});
