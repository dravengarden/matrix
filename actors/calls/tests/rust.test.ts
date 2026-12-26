import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import { decodeCommand, Refusal } from "../contract.generated.ts";
import { view } from "../rules.ts";
import samples from "./replay.json";

test("the Calls view matches every recorded Rust projection", () => {
  const tags = new Set<string>();
  for (const turn of samples.turns) {
    const command = decodeCommand({ ...turn.input, nowMs: turn.nowMs });
    if (turn.expect === "refuse") {
      assert(command instanceof Refusal || view(command) instanceof Refusal, turn.opId);
      continue;
    }
    assert(!(command instanceof Refusal), turn.opId);
    const actual = view(command);
    assert(!(actual instanceof Refusal), turn.opId);
    assertEquals({ state: null, events: [actual] }, turn.expect, turn.opId);
    if (turn.opId.startsWith("rust-")) tags.add(actual.tag);
  }
  assertEquals([...tags].sort(), [
    "display",
    "outcome",
    "preferences",
    "rank",
    "review_line",
    "rounds",
    "routing",
    "tasks",
  ]);
});
