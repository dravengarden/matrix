import { test, expect } from "bun:test";
import { command, Refused, approval } from "./api.ts";
import {
  decodeApproval,
  Refusal,
} from "../crates/service/contract.generated.ts";

const prompt = { tag: "prompt", operation: "op", session: "s", text: "hello" };
const receipt = { tag: "accepted", session: "s", operation: "op" };
const summary = { session: "s", provider: "fixture", start: { tag: "ready" } };
function answer(data: unknown, status = 200) {
  return async () => Response.json(data, { status });
}

test("changes use one POST without redirects or automatic retry", async () => {
  let calls = 0;
  await expect(
    command(prompt, async (url, init) => {
      calls++;
      expect(url).toBe("/v1/commands");
      expect(init.method).toBe("POST");
      expect(init.redirect).toBe("error");
      expect(init.body).toBe(JSON.stringify(prompt));
      throw new Error("lost");
    }),
  ).rejects.toThrow("lost");
  expect(calls).toBe(1);
});
test("accept only a matching receipt, including the start attempt", async () => {
  expect<unknown>(await command(prompt, answer(receipt))).toEqual(receipt);
  for (const extra of [
    { operation: "other" },
    { session: "other" },
    { start: { tag: "ready" } },
    { extra: 1 },
  ]) {
    await expect(
      command(prompt, answer({ ...receipt, ...extra })),
    ).rejects.toThrow();
  }
  await expect(
    command(
      { tag: "create", session: "s", provider: "fixture", operation: "op" },
      answer({
        ...receipt,
        start: { tag: "unknown", attempt_id: "other", link: "link" },
      }),
    ),
  ).rejects.toThrow();
});
test("malformed and duplicate records never replace history", async () => {
  const request = { tag: "history", session: "s" };
  const entry = {
    prompt: "op",
    text: "hi",
    state: { tag: "kept", reason: "stopped" },
  };
  for (const items of [
    [entry, entry],
    [{ ...entry, state: { tag: "other" } }],
  ]) {
    await expect(
      command(request, answer({ tag: "record", summary, items })),
    ).rejects.toThrow();
  }
  await expect(
    command(
      request,
      answer({
        tag: "record",
        summary: { ...summary, session: "other" },
        items: [],
      }),
    ),
  ).rejects.toThrow();
  await expect(
    command(
      { tag: "list" },
      async () => new Response('{"tag":"listing","sessions":[],"sessions":[]}'),
    ),
  ).rejects.toThrow();
});
test("approval binds request, sequence, epoch and chosen option", () => {
  const question = decodeApproval({
    tag: "approval",
    epoch: 3,
    sequence: 4,
    request: "q",
    question: "OK?",
    options: ["yes", "no"],
  });
  if (question instanceof Refusal) throw new Error("bad fixture");
  expect(approval(question, "no")).toEqual({
    tag: "approve",
    epoch: 3,
    sequence: 4,
    request: "q",
    option: "no",
  });
});
test("only a definite refusal permits correction", async () => {
  const error = {
    tag: "error",
    field: "text",
    rule: "too long",
    value: "private",
  };
  await expect(command(prompt, answer(error, 409))).rejects.toBeInstanceOf(
    Refused,
  );
  await expect(command(prompt, answer(error, 500))).rejects.toThrow(
    "No confirmed response",
  );
  await expect(
    command({ ...prompt, text: "a".repeat(8193) }),
  ).rejects.toBeInstanceOf(Refused);
});

test("lookup is scoped to the operation and session", async () => {
  const query = { tag: "lookup", session: "s", operation: "attempt" };
  const result = {
    tag: "lookup_result",
    operation: "attempt",
    record: { tag: "record", summary, items: [] },
  };
  expect<unknown>(await command(query, answer(result))).toEqual(result);
  await expect(
    command({ ...query, session: "other" }, answer(result)),
  ).rejects.toThrow();
  await expect(
    command({ ...query, operation: "other" }, answer(result)),
  ).rejects.toThrow();
});

test("resume is session scoped and carries neither prompt nor identity", async () => {
  const resume = { tag: "resume", session: "s", operation: "op" };
  expect<unknown>(
    await command(resume, async (_, init) => {
      expect(init.body).toBe(JSON.stringify(resume));
      return Response.json(receipt);
    }),
  ).toEqual(receipt);
  await expect(
    command({ ...resume, caller: "other" }, answer(receipt)),
  ).rejects.toBeInstanceOf(Refused);
  await expect(
    command(resume, answer({ ...receipt, operation: "other" })),
  ).rejects.toThrow();
});
test("progress carries reasons and preserves every prompt, invalid states fail closed", async () => {
  const q = { tag: "history", session: "s" };
  const items = ["sending", "running", "ended"].map((tag) => ({
    prompt: tag,
    text: "x".repeat(8100),
    state: { tag, reason: "progress" },
  }));
  for (const tag of ["held", "waiting", "starting", "refused"]) {
    const record = {
      tag: "record",
      summary: { ...summary, paused: true, start: { tag, reason: "capacity" } },
      items,
    };
    expect<unknown>(await command(q, answer(record))).toEqual(record);
    await expect(
      command(
        q,
        answer({ ...record, summary: { ...record.summary, paused: 1 } }),
      ),
    ).rejects.toThrow();
    await expect(
      command(
        q,
        answer({
          ...record,
          items: [
            {
              ...items[0],
              state: { tag: "running", reason: "ok", extra: true },
            },
          ],
        }),
      ),
    ).rejects.toThrow();
  }
});
