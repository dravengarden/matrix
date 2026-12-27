import assert from "node:assert/strict";
import { test } from "bun:test";
import * as wire from "./contract.generated.ts";
import cases from "./tests/commands.json";

const decoders: Readonly<Record<string, (input: unknown) => unknown>> = {
  PromptRef: wire.decodePromptRef,
  ReplyRef: wire.decodeReplyRef,
  CommandAnswer: wire.decodeCommandAnswer,
  Proposal: wire.decodeProposal,
  Resume: wire.decodeResume,
  PromptState: wire.decodePromptState,
  StartState: wire.decodeStartState,
};

for (const [name, fixtures] of Object.entries(cases)) {
  test("command boundary " + name, () => {
    const decode = decoders[name];
    assert.ok(decode !== undefined);
    for (const [valid, input] of fixtures) {
      const result = decode(input);
      if (valid === true) assert.deepEqual(result, input);
      else assert.ok(result instanceof wire.Refusal);
    }
  });
}
