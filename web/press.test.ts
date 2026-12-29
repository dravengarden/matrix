import { expect, mock, test } from "bun:test";

type Args = Record<string, unknown>;
const rows: { id: string; args: Args }[] = [];
let stored = Promise.resolve();
// The store writes some time after the press.
const write = async (session: string, name: string, args: Args, id: string) => {
  await stored;
  (await import("./pressedCore")).mutateQueueDurably(session, name as never, args as never, id);
};
mock.module("./src/store/queueCore", () => ({
  mutateQueueDurably: (_session: string, _name: string, args: Args, id: string) => void rows.push({ id, args }),
}));
mock.module("./src/store/types", () => ({ newCmid: () => "new" }));
const submit = (session: string, text: string, _files: unknown, id: string) => write(session, "submitPrompt", { text }, id);
mock.module("./src/store/queueActions", () => ({
  submitPrompt: submit, frontPrompt: submit,
  wrapUpPrompt: (session: string, text: string, _files: unknown, _target: unknown, id: string) => submit(session, text, _files, id),
  activateDraft: (session: string, id: string) => write(session, "activateDraft", { id }, "sent-" + id),
  activateAllDrafts: async (session: string) => {
    await write(session, "activateDraft", { id: "one" }, "sent-one");
    seen = "later";
    await write(session, "activateDraft", { id: "two" }, "sent-two");
  },
  pauseQueueConfirmed: async () => { await stored; },
}));
let seen = "first";
Reflect.set(globalThis, "matrixPress", (session: string) => session.startsWith("n-") ? { pause_mark: seen } : undefined);
const page = await import("./press");
const press = (id: string) => rows.findLast(row => row.id === id)?.args["press"];

test("the row keeps what was known at the press, not at the write", async () => {
  const slow = Promise.withResolvers<void>();
  seen = "first";
  stored = slow.promise;
  const sent = page.submitPrompt("n-a", "text", [], "a" as never);
  seen = "stopped elsewhere";
  slow.resolve();
  await sent;
  expect(press("a")).toEqual({ pause_mark: "first" });
  await page.submitPrompt("n-a", "text", [], "b" as never);
  expect(press("b")).toEqual({ pause_mark: "stopped elsewhere" });
});

test("only the text of Send & pause belongs to its pause", async () => {
  stored = Promise.resolve();
  seen = "before";
  await page.pauseQueueConfirmed("n-a");
  const first = page.submitPrompt("n-a", "behind", [], "c" as never);
  const other = page.submitPrompt("n-a", "free", [], "d" as never);
  await Promise.all([first, other]);
  expect(press("c")).toEqual({ pause_mark: "before", held: true });
  expect(press("d")).toEqual({ pause_mark: "before" });
  // A pause without a text leaves nothing behind.
  await page.pauseQueueConfirmed("n-a");
  await Bun.sleep(5);
  await page.submitPrompt("n-a", "free", [], "e" as never);
  expect(press("e")).toEqual({ pause_mark: "before" });
});

test("all drafts of one press carry the same", async () => {
  seen = "first";
  await page.activateAllDrafts("n-a");
  expect(press("sent-one")).toEqual({ pause_mark: "first" });
  expect(press("sent-two")).toEqual({ pause_mark: "first" });
});

test("a session of the old Matrix gets no new field", async () => {
  await page.submitPrompt("old", "text", [], "f" as never);
  expect(rows.at(-1)?.args).toEqual({ text: "text" });
});
