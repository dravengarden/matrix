import { test, expect } from "bun:test";
import { decodeCommand, Refusal } from "../contract.generated.ts";
import { view, encode } from "../rules.ts";

function run(parts: unknown, args: unknown = {}) {
  const cmd = decodeCommand({ facts: [{ parts, args }], nowMs: 0 });
  if (cmd instanceof Refusal) return cmd;
  return view(cmd);
}

test("explicit windows reconstruct every scalar, including quotes and newlines", () => {
  const value = '🦀"中\n'.repeat(3000);
  let offset: number | null = 0;
  let text = "";
  while (offset !== null) {
    const answer = run([{ tag: "text", value }], { offset, chars: 12000 });
    if (answer instanceof Refusal || answer.tag !== "result" || answer.range === undefined)
      throw new Error("missing page");
    const json = encode(answer.fields);
    expect(new TextEncoder().encode(json).length).toBeLessThanOrEqual(14336);
    const page: unknown = JSON.parse(json);
    if (
      typeof page !== "object" ||
      page === null ||
      !("text" in page) ||
      typeof page.text !== "string"
    )
      throw new Error("missing text");
    text += page.text;
    expect(page.text.length).toBeGreaterThan(0);
    offset = answer.range.next;
  }
  expect(text).toBe(value);
});
test("duplicate, mistyped and invalid field fragments cannot replace the page", () => {
  const bad = { tag: "field", key: "text", json: '"abc"' };
  const text = { tag: "text", value: "x" };
  for (const parts of [[bad], [text, text], [{ ...bad, key: "extra", json: "{}{}" }]])
    expect(run(parts)).toBeInstanceOf(Refusal);
});
