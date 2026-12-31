import { readObject, textBody } from "./fixture/inspect.ts";
import { isTruthy } from "./truth.ts";
import { expect, test } from "bun:test";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";

const session = "n-1";
const busy = "not accepted: session busy, retry with the same operation ID";
type Race = "Claude" | "Pause" | "direct edit" | "Send & pause" | "other device" | "full Stop" | "in flight" | "reading";

async function race(stop: boolean, mode: Race) {
  let paused = !stop, stopped = stop, resumes = 0, stops = 0;
  const prompts = ["a"];
  const entered = Promise.withResolvers<void>();
  const release = Promise.withResolvers<void>();
  let reads = 0;
  let mark = "a".repeat(64);
  const posted: unknown[] = [];
  const line = new Matrix(new Service(async (_, init) => {
    const q = readObject(init.body);
    const summary = { session, title: "t", created_ms: 1, changed_ms: 1, last: 3, activity: "idle",
      approvals: 0, questions: 0, queued: prompts.length, start: { tag: "ready" }, provider: mode==="Claude"?"claude-code":"codex" };
    const receipt = { session, operation: q["operation"] };
    if (q["tag"] === "list") return Response.json({ tag: "listing", sessions: [{ ...summary, paused: true }] });
    if (q["tag"] === "history") {
      const items = prompts.map(prompt => ({ prompt, text: prompt, state: { tag: "waiting", reason: { tag: "queued" } } }));
      const answer = Response.json({ tag: "record", ...(mode === "other device" ? {pause_mark:mark} : {}), summary: { ...summary, paused: paused || undefined },
        items: mode === "full Stop" ? [...items, {prompt:"work",text:"work",state:{tag:"running"}}] : items, queue: { prompts }, ...(stopped ? { stopped_queue: { prompts: ["a"] } } : {}) });
      if (++reads === 3 && mode === "reading") {
        entered.resolve();
        await release.promise;
      }
      return answer;
    }
    if (q["tag"] === "pause" && isTruthy(q["paused"])) {
      paused = true;
      return Response.json({ tag: "stored", ...receipt });
    }
    if (q["tag"] === "stop") {
      stops++;
      stopped = true;
      return Response.json({ tag: "accepted", ...receipt });
    }
    if (q["tag"] !== (stop ? "resume" : "pause")) throw Error(textBody(q["tag"]));
    posted.push(q["pause_mark"]);
    resumes++;
    if (mode !== "reading") entered.resolve();
    if (mode === "in flight") await release.promise;
    else if (resumes <= 2)
      return Response.json({ tag: "error", field: "session", value: session, rule: busy }, { status: 409 });
    paused = stopped = false;
    return Response.json({ tag: stop ? "accepted" : "stored", ...receipt });
  }), undefined, 10000, 10);
  await line.connect(() => {}, { queue_control: true, session_reload: true });
  await line.changed(session);
  const press = (paused: boolean) => line.receive({ type: "set_paused", session_id: session, paused });
  const resume = press(false);
  await entered.promise;
  if (mode === "Claude") {
    await resume;
  } else if (mode === "other device") {
    paused = false;
    mark = "b".repeat(64);
    paused = true;
  } else if (mode === "full Stop") {
    await line.reload(session, "POST", true);
  } else {
    const pause = mode === "direct edit" ? line.edit(session, {kind: "pause", paused: true}) : press(true);
    if (mode === "in flight") await Promise.resolve();
    release.resolve();
    await pause;
    if (mode === "Send & pause") prompts.push("b");
  }
  await resume;
  line.close();
  expect(paused || stopped).toBe(true);
  expect(resumes).toBe(1);
  if (mode === "other device") expect(posted).toEqual(["a".repeat(64)]);
  expect(stops).toBe(mode === "full Stop" ? 1 : 0);
}

for (const stop of [false, true]) {
  for (const mode of ["Claude", "Pause", "other device", "direct edit", "Send & pause", "reading", "in flight", "full Stop"] as const)
    test(`${stop ? "Stop" : "Pause"} hold, Resume interrupted by ${mode}`, () => race(stop, mode));
}
