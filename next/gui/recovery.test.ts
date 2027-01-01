import { objects, readObject } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { decodeEvent, Refusal } from "../crates/service/contract.generated.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import { shown, type Json } from "./wire.ts";

const SESSION = "n-one";
const CAME_BACK = "The Machine came back without the agent's process. ";
const summary: Json = {
  session: SESSION, provider: "codex", project: "demo", title: "Old", created_ms: 1, changed_ms: 2, last: 0,
  activity: "idle", approvals: 0, questions: 0, queued: 0, start: { tag: "ready" },
};
const running = { prompt: "turn", text: "Work", state: { tag: "running" } };

async function open(start: Json, items: Json[] = []) {
  const at = { row: { ...summary, ...start }, items };
  const asked: Json[] = [], sent: Json[] = [];
  const line = new Matrix(new Service((path, init) => {
    if (path === "/v1/transcript") return Promise.resolve(Response.json({ events: [], first: 0, last: 0 }));
    const body = readObject(init.body);
    if (body["tag"] === "list") return Promise.resolve(Response.json({ tag: "listing", sessions: [at.row] }));
    if (body["tag"] === "history")
      return Promise.resolve(Response.json({ tag: "record", summary: at.row, items: at.items }));
    asked.push(body);
    if (body["tag"] === "stop") at.row = { ...at.row, activity: "stopping" };
    return Promise.resolve(Response.json({ tag: "accepted", session: SESSION, operation: body["operation"] }));
  }));
  await line.connect((m) => sent.push(m), { session_reload: true, queue_control: true });
  const row = (): Json | undefined => sent.flatMap((m) =>
    m["type"] === "sessions" ? objects(m["sessions"]) : m["type"] === "session_updated" ? objects([m["session"]]) : []).at(-1);
  return { line, asked, sent, row, at };
}

test("a crash shows the bar of the old page, and a wait only for a waiting message", async () => {
  const dead = { cut: "crashed", again: "offered", worker: { state: "available", attempt_id: "a" } };
  const alone = await open({ ...dead, issue: { input_id: "worker:1", state: "held", reason: "The agent crashed. Send a message to start it again." } });
  expect(alone.row()).toMatchObject({ status: "crashed" });
  expect(alone.row()).not.toHaveProperty("resource_wait");
  const reason = "The agent crashed and the queued messages wait. Press Send now on one of them, or Resume to go on with the first.";
  const waits = await open({ ...dead, queued: 2, issue: { input_id: "worker:1", state: "held", reason } });
  expect(waits.row()).toMatchObject({ status: "crashed" });
  // With a wait the page would keep the first one from the queue and its Send now.
  expect(waits.row()).not.toHaveProperty("resource_wait");
  const unsure = "The agent crashed. Nobody knows whether it got the last message.";
  const asks = await open({ ...dead, queued: 1, issue: { input_id: "worker:1", state: "held", reason: unsure } });
  expect(asks.row()).toMatchObject({ status: "crashed", resource_wait: unsure, resource_wait_action: "reload" });
  asks.line.close();
  const going = await open({ ...dead, again: "going", queued: 1,
    issue: { input_id: "worker:1", state: "waiting", reason: "The agent crashed. It starts again and then gets your message." } });
  expect(going.row()).toMatchObject({ status: "starting", next_wait_step: "Resuming the agent", resource_wait_kind: "transient" });
  for (const { line } of [alone, waits, going]) line.close();
});

test("an interrupted turn says so and the queued message waits for Send now", async () => {
  const cut = { cut: "interrupted", again: "offered", worker: { state: "ended", attempt_id: "a" } };
  const alone = await open(cut), waits = await open({ ...cut, queued: 1 },
    [{ prompt: "next", text: "Next", state: { tag: "held", reason: "stopped, waiting for a person to resume" } }]);
  expect(alone.row()).toMatchObject({ status: "interrupted" });
  expect(alone.row()).not.toHaveProperty("resource_wait");
  expect(waits.row()).toMatchObject({ status: "interrupted" });
  expect(waits.row()).not.toHaveProperty("resource_wait");
  for (const { line } of [alone, waits]) line.close();
  const frame = (detail: string) => {
    const event = decodeEvent({ position: 1, frame: JSON.stringify({ type: "runtime", frame: {
      type: "worker_event", session_id: SESSION, event: { event: "status", state: "crashed", detail } } }) });
    if (event instanceof Refusal) throw event;
    return shown(SESSION, event);
  };
  expect(frame("the agent's process was gone when its Machine came back — the turn never finished"))
    .toMatchObject({ envelope: { kind: "lifecycle", status: "interrupted" } });
  expect(frame("killed by signal 9")).toMatchObject({ envelope: { status: "crashed" } });
});

test("Reload after a Machine restart is stored at once, with Stop for a turn", async () => {
  const issue = { input_id: "worker:1", state: "waiting", reason: CAME_BACK + "Send a message to start it again." };
  const worker = { state: "unknown", attempt_id: "a" };
  const idle = await open({ issue, worker });
  expect((await idle.line.reload(SESSION, "POST", false)).status).toBe(202);
  expect(idle.asked.map((q) => q["tag"])).toEqual(["resume"]);
  const busy = await open({ issue, worker, activity: "busy" }, [running]);
  expect((await busy.line.reload(SESSION, "POST", false)).status).toBe(409);
  expect(busy.asked).toEqual([]);
  const lost = CAME_BACK + "If it does not report within a minute, this turn is interrupted.";
  for (const [reason, next_wait_step] of [
    [lost, "The agent is gone. The turn is interrupted within a minute"],
    ["Stop is kept. " + CAME_BACK, "Stop is kept. The turn ends within a minute"],
  ]) {
    const row = await open({ issue: { ...issue, reason }, worker, activity: "busy" }, [running]);
    expect(row.row()).toMatchObject({ status: "busy", next_wait_step, resource_wait: reason });
    expect(row.row()).not.toHaveProperty("resource_wait_action");
    row.line.close();
  }
  expect((await busy.line.reload(SESSION, "POST", true)).status).toBe(202);
  expect(busy.asked).toMatchObject([{ tag: "stop", prompt: "turn", turn_only: true }, { tag: "resume" }]);
  for (const { line } of [idle, busy]) line.close();
});

test("Stop while the Machine is away says that it is kept", async () => {
  const away = await open({ activity: "busy", issue: { input_id: "floor", state: "held", reason: "Machine disconnected" } }, [running]);
  expect(away.row()).not.toHaveProperty("resource_wait");
  await away.line.receive({ type: "cancel", session_id: SESSION });
  const text = "The Machine is not connected. Stop is kept and takes effect when it is back.";
  expect(away.asked).toMatchObject([{ tag: "stop", prompt: "turn" }]);
  expect(away.sent).toContainEqual({ type: "error", session_id: SESSION, message: text });
  expect(away.row()).toMatchObject({ status: "busy", resource_wait: text, next_wait_step: "Stop is kept until the Machine is back" });
  // Stop & reload gives the same reason.
  const answer = await away.line.reload(SESSION, "POST", true);
  expect([answer.status, await answer.text()]).toEqual([409, text]);
  away.line.close();
}, 15_000);
