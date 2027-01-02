import { fieldAt, readObject, objects } from "./fixture/inspect.ts";
import { expect } from "bun:test";
import { sleep, test } from "./fixture/time.ts";
import { commands, completionUpdate } from "./commands.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const SESSION = "n-one";
const update = (...names: unknown[]): Json => ({
  sessionUpdate: "available_commands_update",
  availableCommands: names.map((name) => ({ name, description: "What it does", input: null })),
});
const frame = (value: Json): string =>
  JSON.stringify({
    type: "runtime",
    frame: {
      type: "worker_event",
      session_id: SESSION,
      worker_epoch: "w",
      runtime_seq: 1,
      event: { event: "update", update: value, cmid: null },
    },
  });

test("what cannot be carried is held with its reason, behind the rest", () => {
  const rows = commands(
    update("logout", "status", "mcp", "goal", "plan", "$mine", "compact", "new-one", "rename"),
  );
  expect(rows.filter((row) => row.held === undefined).map((row) => row.name)).toEqual([
    "status", "goal", "plan",
    "$mine",
    "compact", "new-one", "rename",
  ]);
  const held = new Map(rows.map((row) => [row.name, row.held]));
  expect(held.get("logout")).toContain("sign the account out");
  expect(held.get("mcp")).toContain("sign-in");
  for (const name of ["goal", "plan", "new-one", "rename"])
    expect(held.get(name)).toBeUndefined();
});

test("a name that is none never reaches the page", () => {
  const long = "x".repeat(129);
  expect(
    commands(update("", "two words", "a/b", "a\u0000", long, 7, "status", "status")),
  ).toHaveLength(1);
  for (const wrong of [undefined, {}, { availableCommands: "status" }, update()])
    expect(commands(wrong)).toEqual([]);
});

/** One session whose worker has named its commands `position` times. */
function conversation(position: () => number | undefined) {
  const asked: unknown[] = [];
  const open: (() => void)[] = [];
  let broken = false;
  const summary = (): Json => ({
    session: SESSION,
    provider: "codex",
    title: "One",
    created_ms: 1,
    changed_ms: 1,
    last: position() ?? 0,
    activity: "idle",
    approvals: 0,
    questions: 0,
    queued: 0,
    start: { tag: "ready" },
    ...(position() === undefined ? {} : { commands: position() }),
  });
  const service = new Service(async (path, init) => {
    const body: Json = readObject(init.body);
    if (path === "/v1/transcript") {
      const last = position() ?? 0;
      const at = Number(body["after"] ?? 0) + 1;
      if (body["limit"] !== 1) {
        const events = [];
        for (let n = at; n <= last; n++) events.push({ position: n, frame: frame(update("plan", "status")) });
        return Response.json({ events, first: Math.min(1, last), last });
      }
      asked.push(at);
      await new Promise<void>((resolve) => open.push(resolve));
      return broken
        ? new Response("", { status: 502 })
        : Response.json({
            events: [{ position: at, frame: frame(update("status", "$at" + String(at))) }],
            first: 1,
            last,
          });
    }
    return Response.json(
      body["tag"] === "list"
        ? { tag: "listing", sessions: [summary()] }
        : { tag: "record", summary: summary(), items: [] },
    );
  });
  const line = new Matrix(service);
  const sent: Json[] = [];
  const shown = (message: Json | undefined): unknown =>
    message?.["session"] == null ? undefined : fieldAt(message,"session","next_commands");
  return {
    line,
    asked,
    sent,
    breaks: (value: boolean) => (broken = value),
    /** The commands of the last row the page got. */
    row: () => shown(sent.filter((m) => m["type"] === "session_updated").at(-1)),
    first: (view: Json | undefined) =>
      shown((objects(view?.["messages"])).find((m) => m["type"] === "session_updated")),
    async answer() {
      open.shift()?.();
      await sleep(1);
    },
  };
}

test("an open conversation reads the newest list and never waits for it", async () => {
  let position: number | undefined = 3;
  const it = conversation(() => position);
  await it.line.connect((message) => it.sent.push(message));
  // A row of the list alone asks for nothing.
  expect(it.asked).toEqual([]);
  const view = await it.line.bootstrap(SESSION);
  expect(it.first(view)).toBe("Reading the commands of the agent");
  expect(it.asked).toEqual([3]);
  await it.answer();
  const names = () => objects(it.row()).map((row) => row["name"]);
  expect(names()).toEqual(["status", "$at3"]);
  await it.line.changed(SESSION);
  expect(it.asked).toEqual([3]);
  // The old list stays until the newer one is here.
  position = 9;
  await it.line.changed(SESSION);
  expect(it.asked).toEqual([3, 9]);
  expect(names()).toEqual(["status", "$at3"]);
  await it.answer();
  expect(names()).toEqual(["status", "$at9"]);
});

test("a list that cannot be read is said and read again later", async () => {
  const it = conversation(() => 3);
  it.breaks(true);
  await it.line.connect((message) => it.sent.push(message));
  await it.line.bootstrap(SESSION);
  await it.answer();
  expect(it.row()).toBe("The commands could not be read");
  it.breaks(false);
  // Not by itself, only with the next look at the session.
  expect(it.asked).toEqual([3]);
  await it.line.changed(SESSION);
  expect(it.asked).toEqual([3, 3]);
  await it.answer();
  expect(it.row()).toBeArray();
});

test("no report and no offer are two things", async () => {
  let position: number | undefined = 0;
  const it = conversation(() => position);
  await it.line.connect((message) => it.sent.push(message));
  expect(it.first(await it.line.bootstrap(SESSION))).toContain("has not reported");
  position = undefined;
  expect(it.first(await it.line.bootstrap(SESSION))).toBeUndefined();
  expect(it.asked).toEqual([]);
});

test("legacy completions preserve worker inputs and exclude held or unoffered actions", () => {
  const input = { hint: "branch" };
  const review = { name: "review-branch", description: "Review", input };
  const event = { sessionUpdate: "available_commands_update", availableCommands: [
    { name: "logout" }, review, { name: "plan" }, { name: "$mine" }, { name: "mcp" },
  ] };
  expect(completionUpdate(event, false)["availableCommands"]).toEqual([]);
  expect(completionUpdate(event, true)["availableCommands"]).toEqual([review, { name: "plan" }, { name: "$mine" }]);
  expect(event.availableCommands).toHaveLength(5);
});

test("live slash report precedes its history refresh and still reaches the original picker", async () => {
  let position = 0;
  const it = conversation(() => position);
  await it.line.connect(message => it.sent.push(message));
  await it.line.bootstrap(SESSION);
  position = 1;
  await it.line.changed(SESSION);
  expect(it.sent.find(m => m["type"] === "event")).toMatchObject({
    envelope: { update: { availableCommands: [{ name: "plan" }, { name: "status" }] } },
  });
  await it.answer();
});
