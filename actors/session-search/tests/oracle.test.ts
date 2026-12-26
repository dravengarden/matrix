import recorded from "./oracle.json";
import { test, expect } from "bun:test";
import { decodeAnswer, Refusal, type T_Answer } from "../contract.generated.ts";
import worker from "../worker.ts";

function record(value: unknown): value is Readonly<Record<string, unknown>> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function array(value: unknown): value is readonly unknown[] {
  return Array.isArray(value);
}

test("the worker matches every complete Rust page or error byte for byte", async () => {
  const cases: unknown = recorded;
  if (!array(cases)) throw new Error("missing Rust cases");
  expect(cases.length).toBe(41);
  for (const [index, row] of cases.entries()) {
    if (!record(row) || !record(row["input"])) throw new Error("invalid oracle record");
    const fact = adapt(row["input"]);
    const response = await worker.fetch(
      new Request("https://view.invalid/view", {
        method: "POST",
        body: JSON.stringify({ nowMs: 0, facts: [fact] }),
      }),
    );
    expect(response.status, "case " + index).toBe(200);
    const raw: unknown = await response.json();
    const answer = decodeAnswer(raw);
    if (answer instanceof Refusal) throw new Error("invalid response " + index);
    const expected = answer.tag === "error" ? row["error"] : row["bytes"];
    if (typeof expected !== "string") throw new Error("unexpected " + answer.tag + " for " + index);
    expect(bytes(answer), "case " + index).toBe(expected);
  }
});
function adapt(input: Readonly<Record<string, unknown>>): unknown {
  return input;
}
function bytes(answer: T_Answer): string {
  return answer.tag === "error" ? answer.error : JSON.stringify(answer.value);
}
