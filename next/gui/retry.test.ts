import { expect, test } from "bun:test";
import { type T_Request, decodeSummary, decodeRequest, decodeResponse, Refusal } from "../crates/service/contract.generated.ts";
import { retry, unsent } from "./retry.ts";

function checked<T>(value: T | Refusal): T {
  if (value instanceof Refusal) throw Error("invalid fixture");
  return value;
}
const row = checked(decodeSummary({
  title: "one",
  created_ms: 1,
  changed_ms: 2,
  activity: "idle",
  approvals: 0,
  questions: 0,
  queued: 0,
  last: 1,
  session: "n-one",
  provider: "claude-code",
  start: { tag: "ready" },
  issue: { input_id: "unsent:command:one", state: "held", reason: "Not sent." },
}));

test("only a command the service holds back offers Retry", () => {
  expect(unsent(row)?.input).toBe("unsent:command:one");
  for (const issue of [
    { input_id: "worker:1", state: "held", reason: "Worker crashed" },
    { input_id: "unsent:command:one", state: "waiting", reason: "later" },
  ] as const)
    expect(unsent(checked(decodeSummary({ ...row, issue })))).toBeUndefined();
});

test("one press is one request, whatever the answer", async () => {
  const held = unsent(row);
  if (held === undefined) throw new Error("expected a held command");
  for (const [answer, text] of [
    ["accepted", ""],
    ["refused", "Account held."],
    ["unknown", "Retry unconfirmed. Check the conversation before you press again."],
  ] as const) {
    const sent: T_Request[] = [];
    const result = await retry(
      {
        command: async (raw) => {
          const request = checked(decodeRequest(raw));
          sent.push(request);
          if (answer === "refused") return { tag: "refused", reason: text };
          if (answer === "unknown") return { tag: "unknown" };
          if (!("operation" in request)) throw new Error("no operation");
          return {
            tag: "ok",
            response: checked(decodeResponse({ tag: "accepted", session: "n-one", operation: request.operation })),
          };
        },
      },
      held,
    );
    expect(result).toBe(text);
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({
      tag: "reevaluate",
      session: "n-one",
      input_id: "unsent:command:one",
    });
  }
});
