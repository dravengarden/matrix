import { expect, test } from "bun:test";
import { decodeCommand, Refusal, type T_Answer } from "../contract.generated.ts";
import { view } from "../rules.ts";
import worker from "../worker.ts";

function run(input: unknown): T_Answer | Refusal {
  const command = decodeCommand({ nowMs: 0, facts: [input] });
  if (command instanceof Refusal) return command;
  return view(command);
}

const event = (seq: number, text = "abc") => ({
  seq,
  revision: "digest",
  strings: [{ parts: ["a~b", "/", "0"], text }],
});
const search = {
  tag: "search",
  source: "durable",
  args: { query: "x" },
  start: false,
  events: [event(91)],
};

test("a short storage page and a full scan both continue from the last event examined", () => {
  for (const size of [1, 4096]) {
    const events = Array.from({ length: size }, (_, i) => event(5000 - i));
    expect(JSON.stringify(run({ ...search, events }))).toBe(
      JSON.stringify({
        tag: "search",
        value: {
          matches: [],
          scanned: size,
          next_before: 5001 - size,
          reached_start: false,
          source: "durable",
        },
      }),
    );
  }
  expect(run({ ...search, events: [event(1), event(1)] })).toBeInstanceOf(Refusal);
  expect(
    run({ ...search, events: Array.from({ length: 4097 }, (_, i) => event(5000 - i)) }),
  ).toBeInstanceOf(Refusal);
});

test("one hit per event, escaped path, original offset, last hit at start", () => {
  const text = "🦀".repeat(42) + "İΣ!";
  const input = {
    ...search,
    start: true,
    args: { query: "\u0307σ", chars: 2, limit: 1 },
    events: [event(3, text)],
  };
  expect(JSON.stringify(run(input))).toBe(
    JSON.stringify({
      tag: "search",
      value: {
        matches: [{ seq: 3, path: "/a~0b/~1/0", text: "İΣ", offset: 42, revision: "digest" }],
        scanned: 1,
        next_before: null,
        reached_start: true,
        source: "durable",
      },
    }),
  );
});

test("the view worker has a bounded read-only endpoint", async () => {
  const request = (facts: unknown) =>
    worker.fetch(
      new Request("https://view.invalid/view", {
        method: "POST",
        body: JSON.stringify({ nowMs: 1, facts }),
      }),
    );
  expect((await request([search])).status).toBe(200);
  expect((await request([search, search])).status).toBe(422);
  expect((await request([{ ...search, secret: "unexpected" }])).status).toBe(422);
  expect((await request(["x".repeat(1048576)])).status).toBe(413);
});
