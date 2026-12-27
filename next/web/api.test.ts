import { strictJson } from "../contract/strict-json.ts";
import { test, expect } from "bun:test";
import {
  promptState,
  promptLabels,
  startLabels,
  command,
  Refused,
  InProgress,
  approval,
} from "./api.ts";
import {
  decodeApproval,
  decodeEntry,
  Refusal,
} from "../crates/service/contract.generated.ts";

const prompt = { tag: "prompt", operation: "op", session: "s", text: "hello" };
const receipt = { tag: "accepted", session: "s", operation: "op" };
const summary = { session: "s", provider: "fixture", title: "s", created_ms: 0, changed_ms: 0, last: 0, activity: "idle", approvals: 0, questions: 0, queued: 0, start: { tag: "ready" } };
function answer(data: unknown, status = 200) {
  return async () => Response.json(data, { status });
}

test("transport errors never trigger redirects or automatic retry", async () => {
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
        start: { tag: "unknown", attempt_id: "other", link: "/sessions/other" },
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
  const no = question.options[1];
  if (no === undefined) throw new Error("missing option");
  expect<unknown>(approval(question, no)).toEqual({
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
      if (typeof init.body !== "string") throw new Error("missing request");
      expect<unknown>(strictJson(init.body, 4096, 4)).toEqual(resume);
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
test("a command refusal gives its reason but bare acceptance is no receipt", async () => {
  const denial = { tag: "not_accepted", reason: "session busy" };
  for (const status of [200, 409])
    await expect(command(prompt, answer(denial, status))).rejects.toThrow(
      "session busy",
    );
  for (const data of [
    { tag: "accepted" },
    { ...denial, reason: "  " },
    { ...denial, extra: true },
  ]) {
    await expect(command(prompt, answer(data))).rejects.toThrow(
      "Unexpected service reply",
    );
  }
  await expect(command(prompt, answer(denial, 500))).rejects.toThrow(
    "Unexpected service reply",
  );
});
test("fixture evidence maps to generated prompt and start labels", () => {
  for (const [state, label] of [
    [{ tag: "delivered", reply: "" }, "Ended without a reply"],
    [{ tag: "delivered", reply: "text" }, "Answered"],
    [{ tag: "kept", reason: "stopped" }, "Not sent"],
    [{ tag: "waiting", reason: { tag: "queued" } }, "Waiting"],
    [
      {
        tag: "waiting",
        reason: { tag: "unknown", attempt_id: "op", link: "/sessions/s" },
      },
      "Delivery unknown",
    ],
  ]) {
    const entry = decodeEntry({ prompt: "op", text: "x".repeat(8100), state });
    if (entry instanceof Refusal) throw new Error("invalid fixture");
    const stateLabel = promptState(entry);
    if (typeof stateLabel !== "string") throw new Error("unexpected hold");
    expect<unknown>(promptLabels[stateLabel]).toBe(label);
  }
  expect(startLabels.unknown).toBe("Start unknown");
  expect(promptLabels.being_sent).toBe("Being sent");
});

test("start attempt belongs to the requested session and need not equal the operation", async () => {
  const create = {
    tag: "create",
    session: "s",
    provider: "fixture",
    operation: "op",
  };
  const start = {
    tag: "unknown",
    attempt_id: "start:one",
    link: "/sessions/s",
  };
  await command(create, answer({ ...receipt, start }));
  await expect(
    command(
      create,
      answer({
        ...receipt,
        start: { ...start, attempt_id: "op", link: "/sessions/other" },
      }),
    ),
  ).rejects.toThrow();
});

test("history keeps held, running, ended and referenced answers distinct", async () => {
  const states = [
    { tag: "held", reason: "Stopped" },
    { tag: "running" },
    { tag: "ended", reason: "Stopped" },
    { tag: "delivered", reply: "extract", reference: "/sessions/s/replies/p" },
  ];
  const history = {
    tag: "record",
    summary,
    items: states.map((state, i) => ({
      state,
      text: "text",
      prompt: "p" + String(i),
    })),
  };
  const page = await command({ tag: "history", session: "s" }, answer(history));
  if (page.tag !== "record") throw new Error("expected history");
  expect<unknown>(page.items.map(promptState)).toEqual([
    states[0],
    "running",
    "ended_without_reply",
    "answered",
  ]);
  expect<unknown>(page).toEqual(history);
});

for (const request of [prompt, { tag: "resume", operation: "op", session: "s" }]) {
  test(request.tag + " retries only explicit contention and stops after three posts", async () => {
    for (const [status, reason, succeed, expected] of [
      [409, "session busy", true, 3],
      [409, "session changed", false, 3],
      [409, "something else", false, 1],
      [500, "session busy", false, 1],
    ] as const) {
      let calls = 0;
      const result = command(request, async (_, init) => {
        calls++;
        expect(init.body).toBe(JSON.stringify(request));
        if (succeed && calls === 3) return Response.json(receipt);
        return Response.json(
          {
            tag: "error",
            field: "operation",
            value: "",
            rule: `not accepted: ${reason}, retry with the same operation ID`,
          },
          { status },
        );
      });
      if (succeed) expect<unknown>(await result).toEqual(receipt);
      else if (status === 409) await expect(result).rejects.toBeInstanceOf(Refused);
      else await expect(result).rejects.toThrow("No confirmed response");
      expect(calls).toBe(expected);
    }
  });
}

test("End uses the selected worker attempt and accepts only a matching receipt", async () => {
  const end = {
    tag: "end_worker",
    session: prompt.session,
    operation: prompt.operation,
    attempt_id: "worker-attempt",
  };
  expect<unknown>(
    await command(end, async (_, init) => {
      if (typeof init.body !== "string") throw new Error("Expected JSON");
      expect<unknown>(strictJson(init.body, 1024, 4)).toEqual(end);
      return Response.json(receipt);
    }),
  ).toEqual(receipt);
  await expect(
    command(end, answer({ ...receipt, session: "other" })),
  ).rejects.toThrow();
});

test("only a valid explicit worker target enables End and state is independent of prompt progress", async () => {
  for (const state of ["available", "ending", "ended", "unknown"]) {
    const worker = { state, attempt_id: "attempt", reason: "check worker" };
    const history = {
      tag: "record",
      summary: { ...summary, worker },
      items: [
        { prompt: "different", text: "hello", state: { tag: "running" } },
      ],
    };
    const read = { tag: "history", session: "s" };
    const result = await command(read, answer(history));
    if (result.tag !== "record") throw new Error("missing session");
    expect<unknown>(result.worker).toEqual(worker);
    const broken = await command(
      read,
      answer({ ...history, summary: { ...summary, worker: { state } } }),
    );
    if (broken.tag !== "record") throw new Error("missing history");
    expect(broken.worker).toBeUndefined();
    expect<unknown>(broken.items).toEqual(history.items);
  }
});

test("in-progress writes and lookups stay unconfirmed without a retry", async () => {
  let calls = 0;
  for (const request of [prompt, { tag: "lookup", session: "s", operation: "op" }]) {
    await expect(
      command(request, async () => {
        calls++;
        return Response.json(
          { tag: "error", field: "operation", rule: "still in progress", value: "" },
          { status: 409 },
        );
      }),
    ).rejects.toBeInstanceOf(InProgress);
  }
  expect(calls).toBe(2);
});

test("stored confirms only the requested session option", async () => {
  const edit = { tag: "set_option", session: "s", operation: "op", option: "model", value: "small" };
  const stored = { ...receipt, tag: "stored" };
  expect<unknown>(await command(edit, answer(stored))).toEqual(stored);
  for (const wrong of [receipt, { ...stored, session: "other" }, { ...stored, operation: "other" }]) {
    await expect(command(edit, answer(wrong))).rejects.toThrow();
  }
  await expect(command(prompt, answer(stored))).rejects.toThrow();
});
