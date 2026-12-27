import assert from "node:assert/strict";
import { expect, test } from "bun:test";
import { decodeAttempt, decodeActorInput, decodeCommit, decodeManifest, decodeProposal, decodeTurn, Refusal } from "./contract.generated.ts";
import { strictJson } from "./strict-json.ts";
import cases from "./tests/cases.json";

test("shared cases", () => {
  for (const [name, ok, value] of cases) {
    const decoder = name === "Attempt" ? decodeAttempt : name === "ActorInput" ? decodeActorInput : name === "Turn" ? decodeTurn :
      name === "Manifest" ? decodeManifest : name === "Commit" ? decodeCommit : undefined;
    if (decoder === undefined) throw new Error("unknown fixture");
    const parsed = decoder(value);
    if (ok === true) assert.deepEqual(parsed, value);
    else expect(parsed).toBeInstanceOf(Refusal);
  }
});

test("limits and invalid wire data", () => {
  const proposal = {state:"", log:Array<string>(128).fill(""), messages:[], timers:[], effects:[]};
  assert.deepEqual(decodeProposal(proposal), proposal);
  proposal.log.push("over");
  expect(decodeProposal(proposal)).toBeInstanceOf(Refusal);
  expect(() => strictJson("9007199254740992", 100, 4)).toThrow();
  expect(() => strictJson('{"a":1,"a":2}', 100, 4)).toThrow();
  expect(() => strictJson('"🌱"', 5, 4)).toThrow();
  expect(() => strictJson('[[[]]]', 100, 1)).toThrow();
});

test("nested errors identify the rejected field, rule and value", () => {
  const effect = { effect_id: "e", kind: "signal", class: "automatic", payload: "" };
  const result = decodeProposal({ state: "", messages: [], timers: [], effects: [effect], log: [] });
  expect(result).toBeInstanceOf(Refusal);
  if (result instanceof Refusal) {
    expect(result.field).toBe("effects.0.class");
    expect(result.rule).toContain("never_repeat");
    expect(result.value).toBe("automatic");
  }
});

test("state and payload fit in one wire call even at maximum escape expansion", () => {
  const state = "\0".repeat(106496);
  const id = "a".repeat(256);
  const input = { tag: "timer", timer_id: id, payload: "\0".repeat(65536) };
  const call = { state, input_id: id, now_ms: Number.MAX_SAFE_INTEGER, input };
  const wire = JSON.stringify(call);
  assert.deepEqual(decodeActorInput(strictJson(wire, 1048576, 32)), call);
  const proposal = { state, log: [], messages: [], timers: [], effects: [] };
  assert.deepEqual(decodeProposal(proposal), proposal);
  expect(decodeProposal({ ...proposal, state: state + "x" })).toBeInstanceOf(Refusal);
  expect(decodeActorInput({ ...call, state: state + "x" })).toBeInstanceOf(Refusal);
  input.payload += "x";
  expect(decodeActorInput(call)).toBeInstanceOf(Refusal);
  expect(decodeProposal({ ...proposal, timers: [{ due_ms: 0, timer: input }] })).toBeInstanceOf(Refusal);
});
