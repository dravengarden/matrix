import { assert } from "../../../tools/test-assert.ts";
import { decodeCommand, Refusal, type T_Answer } from "../contract.generated";
import { view } from "../rules";
export function run(facts: unknown): T_Answer {
  const request = decodeCommand({ nowMs: 1, facts: [facts] });
  assert(!(request instanceof Refusal), "invalid recorded command");
  const answer = view(request);
  assert(!(answer instanceof Refusal), "invalid answer");
  return answer;
}
