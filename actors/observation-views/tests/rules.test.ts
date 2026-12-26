import { expect, test } from "bun:test";
import { decodeCommand, Refusal } from "../contract.generated.ts";
import { view } from "../rules.ts";

function selected(data: string, args: unknown): unknown {
  const command = decodeCommand({ nowMs: 1, facts: [{ tag: "select", data, args }] });
  if (command instanceof Refusal) return command;
  const answer = view(command);
  if (answer instanceof Refusal || answer.tag !== "page") return answer;
  return answer.value.data;
}

test("raw descendants preserve integer spelling, object order and prototype-like keys", () => {
  const text = '{"10":9007199254740993,"2":18446744073709551615,"__proto__":null}';
  expect(selected(text, { describe: false })).toBe(text);
  expect(selected('{"a":1,"a":2}', {})).toBeInstanceOf(Refusal);
  expect(selected("[1", {})).toBeInstanceOf(Refusal);
  expect(selected('{"key":"\\ud800"}', {})).toBeInstanceOf(Refusal);
});
test("string pages clamp at 4000 scalars without splitting surrogate pairs", () => {
  const data = JSON.stringify("🦀".repeat(4001));
  expect(selected(data, { describe: false, chars: 4001 })).toBe(JSON.stringify("🦀".repeat(4000)));
});
