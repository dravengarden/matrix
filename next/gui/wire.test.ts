import { textBody } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";
import { shown, type Json } from "./wire.ts";

import { session, summary, listing, history, object, parse, stored, frame, update, page, client } from "./wireFixtures.ts";
test("recorded turn matches the server projection including tool payloads and native usage", async () => {
  const rows = (await Bun.file(import.meta.dir + "/fixture/recorded.jsonl").text())
    .trim()
    .split("\n");
  const expected: Json[] = [];
  const frames = rows.map((frame, i) => ({
    position: i + 1,
    frame,
    ...(i === 5 ? { prompt: "op" } : {}),
  }));
  for (const [index, raw] of rows.entries()) {
    const seq = index + 1;
    const event = object(object(parse(raw)["frame"])["event"]);
    const base = { session_id: session, seq };
    const result = shown(
      session,
      stored({ position: seq, frame: raw, ...(seq === 6 ? { prompt: "op" } : {}) }),
    );

    if (seq === 5) continue; // Repeated busy after turn_started.
    if ([1, 2].includes(seq)) expect(result.tag).toBe("nothing");
    else if ([3, 4, 35].includes(seq))
      expected.push({
        ...base,
        kind: "lifecycle",
        status: seq === 4 ? "busy" : "running",
        detail: null,
      });
    else if ([11, 14, 17, 31].includes(seq))
      expect(result).toEqual({
        tag: "context",
        used: Number(event["used"]),
        size: Number(event["size"]),
        raw: event["raw"],
        at: Number(event["observed_at_ms"]),
      });
    else if (seq === 34)
      expected.push({ ...base, kind: "turn_end", stop_reason: "EndTurn", usage: event["usage"] });
    else
      expected.push({
        ...base,
        kind: "update",
        update:
          seq === 6
            ? { ...object(event["update"]), promptOrigin: { actor: "human", source: "composer" } }
            : event["update"],
        ...(seq === 6 ? { cmid: "op" } : {}),
      });
  }
  expect(rows).toHaveLength(35);
  const line = client((body) => (body["tag"] === "history" ? history : page(frames)));
  const messages = (await line.bootstrap(session))?.["messages"];
  if (!Array.isArray(messages)) throw new Error("missing snapshot");
  expect(object(messages[0])["events"]).toEqual(expected);
  expect((await line.older(session, 36))["events"]).toEqual(expected);
});

test("worker errors are separate from envelopes, permission shapes survive and absent usage is omitted", () => {
  const project = (event: Json) => shown(session, frame(1, event));
  const base = { session_id: session, seq: 1 };
  const question = {
    request_id: "r",
    tool_call: { toolCallId: "a" },
    options: [{ optionId: "yes" }],
  };
  expect(project({ event: "permission_request", ...question })).toEqual({
    tag: "envelope",
    envelope: { ...base, kind: "permission_request", ...question },
  });
  expect(project({ event: "permission_resolved", request_id: "r", option_id: null })).toEqual({
    tag: "envelope",
    envelope: { ...base, kind: "permission_resolved", request_id: "r", option_id: "rejected (cancelled)" },
  });
  expect(project({ event: "turn_ended", stop_reason: "Cancelled", usage: null })).toStrictEqual({
    tag: "envelope",
    envelope: { ...base, kind: "turn_end", stop_reason: "Cancelled" },
  });
  for (const event of ["error", "command_rejected"])
    expect(project({ event, message: "failed" })).toEqual({ tag: "error", message: "failed" });
  expect(project({ event: "status", state: "draining" })).toEqual({
    tag: "envelope",
    envelope: { ...base, kind: "lifecycle", status: "running", detail: null },
  });
  expect(shown(session, stored({ ...frame(1, update), prompt: "other" }))).toEqual({
    tag: "envelope",
    envelope: { ...base, kind: "update", update: update.update },
  });
});

test("foreign frames, wrong directions and duplicate positions cannot be relabelled", async () => {
  expect(() => shown(session, frame(1, update, "n-foreign"))).toThrow();
  expect(() =>
    shown(
      session,
      stored({ position: 1, frame: '{"type":"command","frame":{"event":{"event":"ready"}}}' }),
    ),
  ).toThrow();
  const service = new Service(async () =>
    Response.json(page([frame(1, update), frame(1, update)])),
  );
  await expect(service.transcript(session, {})).rejects.toThrow();
});
test("all list pages without per-session reads, never publish a partial list", async () => {
  for (const fail of [false, true]) {
    const calls: unknown[] = [];
    const line = client((body) => {
      calls.push(textBody(body["tag"]));
      if (body["tag"] !== "list") return history;
      if (body["after"] === undefined) return { ...listing, next: { position: 1 } };
      if (fail) throw new Error("offline");
      return { ...listing, sessions: [{ ...summary, session: "n-b" }] };
    });
    const messages: Json[] = [];
    const connected = line.connect((m) => messages.push(m));
    if (fail) {
      await expect(connected).rejects.toThrow();
      expect(messages).toEqual([]);
    } else {
      await connected;
      expect(messages[0]?.["sessions"]).toHaveLength(2);
    }
    expect(calls).toEqual(["list", "list"]);
  }
});
test("POST watch decodes split notices and cancels its reader", async () => {
  let method: string | undefined;
  let cancelled = false;
  const service = new Service(async (_, init) => {
    method = init.method;
    return new Response(
      new ReadableStream<Uint8Array>({
        start(c) {
          for (const chunk of ['{}\n{"sess', 'ion":"n-a"}\n'])
            c.enqueue(new TextEncoder().encode(chunk));
        },
        cancel() {
          cancelled = true;
        },
      }),
    );
  });
  const notices = service.watch(new AbortController().signal);
  expect((await notices.next()).value).toBeNull();
  expect((await notices.next()).value).toBe("n-a");
  await notices.return(undefined);
  expect(method).toBe("POST");
  expect(cancelled).toBe(true);
});
test("concurrent notices across epochs deliver live options and every update once", async () => {
  const messages: Json[] = [];
  const line = client((body) => {
    if (body["tag"] === "list") return listing;
    if (body["tag"] === "history") return history;
    if (body["after"] === undefined) return page([frame(1, update)]);
    if (body["after"] === 1)
      return page([frame(2, { event: "config_options", options: [{ id: "model" }] })], 4);
    if (body["after"] === 2)
      return page(
        [frame(3, update, session, "two"), frame(4, { event: "error", message: "failed" })],
        4,
      );
    return page([], 4);
  });
  await line.connect((m) => messages.push(m));
  await line.bootstrap(session);
  await Promise.all([line.changed(session), line.changed(session)]);
  expect(messages.filter((m) => m["type"] === "event")).toHaveLength(1);
  expect(messages.filter((m) => m["type"] === "config_options")).toHaveLength(1);
  expect(messages.filter((m) => m["type"] === "error")).toHaveLength(1);
});
test("history follows empty command pages to the current approval", async () => {
  const calls: Json[] = [];
  const line = client((body) => {
    calls.push(body);
    if (body["tag"] === "list") return listing;
    if (body["tag"] === "approve")
      return { tag: "accepted", session, operation: body["operation"] };
    if (body["tag"] !== "history") return page([]);
    if (body["after"] === undefined) return { ...history, next: { position: 32 } };
    return {
      ...history,
      items: [
        {
          prompt: "op",
          text: "question",
          state: {
            tag: "running",
            approval: {
              tag: "approval",
              epoch: 2,
              sequence: 4,
              request: "q",
              question: "ask",
              options: ["yes"],
            },
          },
        },
      ],
    };
  });
  await line.connect(() => {});
  await line.bootstrap(session);
  await line.receive({
    type: "permission",
    session_id: session,
    request_id: "q",
    option_id: "yes",
  });
  expect(calls.find((c) => c["tag"] === "approve")).toMatchObject({
    session,
    epoch: 2,
    sequence: 4,
    request: "q",
    option: "yes",
  });
});
test("an ambiguous submit only looks up its receipt and a mixed attachment never becomes plain text", async () => {
  const calls: unknown[] = [];
  const line = client((body) => {
    calls.push(textBody(body["tag"]));
    if (body["tag"] === "list") return listing;
    throw new Error("cut");
  });
  await line.connect(() => {});
  const msg = { type: "submit", session_id: session, cmid: crypto.randomUUID(), text: "question" };
  await line.receive(msg);
  await line.receive(msg);
  await line.receive({ ...msg, cmid: "img", content: [{ type: "image", data: "x" }] });
  expect(calls).toEqual(["list", "prompt", "lookup"]);
});
test("only a definitive write refusal rejects an outbox item", async () => {
  for (const rule of [
    "outcome unknown, look up the same operation ID before acting",
    "still in progress",
    "not accepted: session held",
  ]) {
    const service = new Service(async () =>
      Response.json({ tag: "error", field: "operation", value: "", rule }, { status: 409 }),
    );
    const answer = await service.command({
      tag: "prompt",
      session,
      operation: "op",
      text: "hello",
    });
    expect(answer.tag).toBe(rule.startsWith("not accepted:") ? "refused" : "unknown");
  }
});
test("unknown and held prompts stay visible with their reason", async () => {
  const items = [
    { prompt: "one", text: "hold", state: { tag: "held", reason: "Check first" } },
    {
      prompt: "two",
      text: "uncertain",
      state: { tag: "unknown", attempt_id: "attempt", link: "lookup" },
    },
  ];
  const line = client((body) =>
    body["tag"] === "list" ? listing : body["tag"] === "history" ? { ...history, items } : page([]),
  );
  await line.connect(() => {});
  const snapshot = JSON.stringify(await line.bootstrap(session));
  expect(snapshot).toContain("Check first");
  expect(snapshot).toContain("uncertain");
  expect(snapshot).toContain("unconfirmed");
});
test("the heartbeat recovers lost notices over 20,000 positions and two epochs", async () => {
  const messages: Json[] = [];
  let count = 0;
  const line = new Matrix(
    new Service(async (path, init) => {
      if (path === "/v1/watch") {
        // The greeting and two successive heartbeats arrive in separate reads.
        // Adjacent list hints in one read intentionally trigger only one refresh.
        return new Response(
          new ReadableStream<Uint8Array>({
            start(controller) {
              for (let i = 0; i < 3; i++) controller.enqueue(new TextEncoder().encode("{}\n"));
              controller.close();
            },
          }),
        );
      }
      const body = parse(init.body);
      if (body["tag"] === "list")
        return Response.json({ ...listing, sessions: [{ ...summary, last: count }] });
      if (body["tag"] === "history")
        return Response.json({ ...history, summary: { ...summary, last: count } });
      const after = Number(body["after"] ?? 0);
      return Response.json(
        page(
          Array.from({ length: Math.min(128, count - after) }, (_, i) => {
            const pos = after + i + 1;
            return frame(pos, update, session, pos > 10000 ? "two" : "one");
          }),
          count,
        ),
      );
    }),
  );
  const { signal } = new AbortController();
  const notices = line.watch(signal);
  await notices.next();
  await line.connect((m) => messages.push(m));
  await line.bootstrap(session);
  count = 20000;
  // A service that cannot tell a sign of life from a change of the list.
  for (let i = 0; i < 2; i++) {
    const { value } = await notices.next();
    expect(value).toBeNull();
    await line.follow(null, signal);
  }
  await notices.return(undefined);
  const seq = messages
    .filter((m) => m["type"] === "event")
    .map((m) => object(m["envelope"])["seq"]);
  expect(seq.length).toBe(count);
  expect(seq.every((value, i) => value === i + 1)).toBe(true);
});
test("a hidden tail page keeps the last visible row reachable", async () => {
  const line = client((body) => {
    if (body["tag"] === "history") return history;
    if (body["before"] === 2) return page([frame(1, update)], 2);
    return page([frame(2, { event: "agent_session_id", agent_session_id: "worker" })], 2);
  });
  expect(await line.older(session, 3)).toMatchObject({
    reached_start: true,
    next_before_seq: null,
    events: [{ seq: 1, kind: "update" }],
  });
});

test("a fresh page checks the same operation and confirms only a matching receipt", async () => {
  const sent: Json[] = [];
  const saved = new Map<string, string>();
  const storage = {
    getItem: (key: string) => saved.get(key) ?? null,
    setItem: (key: string, value: string) => {
      saved.set(key, value);
    },
  };
  const messages: Json[] = [];
  const operation = "op1";
  const message = { type: "submit", session_id: session, cmid: operation, text: "body" };
  const make = async () => {
    const line = new Matrix(
      new Service(async (_, init) => {
        const request = parse(init.body);
        if (request["tag"] === "list") return Response.json(listing);
        const receipt = {
          ...history,
          items: [
            {
              prompt: operation,
              text: "body",
              state: { tag: "waiting", reason: { tag: "queued" } },
            },
          ],
        };
        if (request["tag"] === "history") return Response.json(receipt);
        sent.push(request);
        if (request["tag"] === "prompt") throw new Error("cut");
        return Response.json({ tag: "lookup_result", operation, record: receipt });
      }),
      storage,
    );
    await line.connect((m) => messages.push(m));
    return line;
  };
  const previous = await make();
  const navigation = Promise.withResolvers<void>();
  const waiting = Promise.withResolvers<void>();
  previous.navigation = () => {
    waiting.resolve();
    return navigation.promise;
  };
  const outgoing = previous.receive(message);
  await Promise.race([waiting.promise, outgoing]);
  previous.close();
  navigation.resolve();
  await outgoing;
  expect(sent).toEqual([]);
  expect(saved.size).toBe(0);
  await (await make()).receive(message);
  await (await make()).receive({ ...message, text: "other" });
  await (await make()).receive(message);
  expect(sent.map((row) => row["tag"])).toEqual(["prompt", "lookup", "lookup"]);
  expect(messages.filter((m) => JSON.stringify(m["confirmed"]) === '["op1"]')).toHaveLength(1);
  expect([...saved.keys(), ...saved.values()].join(" ")).not.toContain("body");
});
test("an approval with the same request ID on two active entries cannot choose an epoch", async () => {
  const calls: unknown[] = [];
  const line = client((body) => {
    if (body["tag"] === "list") return listing;
    if (body["tag"] === "history")
      return {
        ...history,
        items: [1, 2].map((epoch) => ({
          prompt: "op" + String(epoch),
          text: "ask",
          state: {
            tag: "running",
            approval: {
              tag: "approval",
              epoch,
              sequence: 2,
              request: "q",
              question: "ask",
              options: ["yes"],
            },
          },
        })),
      };
    if (body["tag"] === "approve") calls.push(body);
    return page([]);
  });
  await line.connect(() => {});
  await line.bootstrap(session);
  await line.receive({
    type: "permission",
    session_id: session,
    request_id: "q",
    option_id: "yes",
  });
  expect(calls).toEqual([]);
});

test("a Codex authentication refusal explains how to recover without resending", async () => {
  const messages: Json[] = [];
  const line = client((body) => {
    if (body["tag"] === "list") return listing;
    if (body["tag"] === "history") return history;
    if (body["after"] === undefined) return page([frame(1, update)]);
    if (body["after"] === 1) return page([frame(2, { event: "error", message: "Authentication required" })], 2);
    return page([], 2);
  });
  await line.connect((m) => messages.push(m));
  await line.bootstrap(session);
  await line.changed(session);
  expect(messages.filter((m) => m["type"] === "error").map(m => m["message"])).toEqual([
    "Codex refused this sign-in. Check Accounts & sign-in before sending again.",
  ]);
});
