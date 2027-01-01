import { expect, test } from "bun:test";
import { Matrix } from "./line.ts";
import { inspect } from "./paths.ts";
import { Service } from "./service.ts";
import { parse, session, summary } from "./wireFixtures.ts";
import type { Json } from "./wire.ts";

const choice = (id: string, currentValue: string, values: readonly string[], nextValue?: string): Json => ({
  id, name: id, type: "select", currentValue, options: values.map((value) => ({ value, name: value })),
  ...(nextValue === undefined ? {} : { nextValue }),
});
const MODELS = ["small", "large"], EFFORTS = ["low", "high"];

async function opened(row: Json, refuse?: string) {
  const sent: Json[] = [];
  const line = new Matrix(new Service(async (_path, init) => {
    const body = parse(init.body);
    if (body["tag"] === "list") return Response.json({ tag: "listing", sessions: [{ ...summary, order: 7, ...row }] });
    sent.push(body);
    return refuse !== undefined && body["option"] === refuse
      ? Response.json({ tag: "error", field: "option", rule: "not accepted: agent options are fixed", value: "" }, { status: 409 })
      : Response.json({ tag: "stored", session, operation: body["operation"] });
  }));
  await line.connect(() => undefined, { session_options: true });
  return { line, sent };
}

test("Back names what the worker still has and sets it again, the model first", async () => {
  const { line, sent } = await opened({
    mode: "read-only",
    options: [choice("mode", "default", ["default", "read-only"]), choice("model", "small", MODELS, "large"),
      choice("reasoning_effort", "low", EFFORTS, "high"), choice("other", "x", ["x", "y"], "y")],
  });
  expect(await (await line.revert(session, "GET")).json())
    .toEqual({ revision: 7, values: { mode: "default", model: "small", reasoning_effort: "low" } });
  const back = await line.revert(session, "POST");
  expect(back.status).toBe(200);
  expect(await back.json()).toEqual({ revision: 7, values: {} });
  expect(sent.map(({ tag, option, value }) => [tag, option, value])).toEqual([
    ["set_option", "mode", "default"], ["set_option", "model", "small"], ["set_option", "reasoning_effort", "low"],
  ]);
});

test("once a message took the change over there is nothing to go back to", async () => {
  const { line, sent } = await opened({ options: [choice("model", "large", MODELS, "large")] });
  expect(await (await line.revert(session, "GET")).json()).toEqual({ revision: 7, values: {} });
  const back = await line.revert(session, "POST");
  expect([back.status, await back.text()]).toEqual([409, "Nothing to go back to: a message was sent since the change"]);
  expect(sent).toEqual([]);
});

test("a refused value stops Back with its reason, and Trash takes none", async () => {
  const options = [choice("model", "small", MODELS, "large"), choice("reasoning_effort", "low", EFFORTS, "high")];
  const { line, sent } = await opened({ options }, "model");
  const back = await line.revert(session, "POST");
  expect(back.status).toBe(409);
  expect(await back.text()).toContain("agent options are fixed");
  expect(sent).toHaveLength(1);
  const trashed = await opened({ options, trashed_ms: 5 });
  expect((await trashed.line.revert(session, "POST")).status).toBe(409);
  expect(trashed.sent).toEqual([]);
});

test("only the exact requests of Back reach a new session", async () => {
  const at = (path: string, method: string) => inspect(new Request("https://fixture.invalid/api/sessions/n-a/" + path, { method }));
  expect(await at("config-revert", "GET")).toBe("new");
  expect(await at("config-revert/restore", "POST")).toBe("new");
  expect(await at("config-revert", "POST")).toBe("refused");
  expect(await at("config-revert/restore", "GET")).toBe("refused");
  expect(await at("queue/a/wrap-up", "POST")).toBe("new");
});
