import { expect, test } from "bun:test";
import {
  Refusal,
  decodeActorInput,
} from "../../../contract/contract.generated.ts";
import { propose } from "../index.ts";
import { fake } from "./fake.ts";

test("escaped prompt fits creation and Stop, oversized text is refused", () => {
  const id = "x".repeat(256);
  const create = {
    tag: "create",
    session: id,
    provider: { id, digest: "a".repeat(64), enabled: true },
    admission: { held: false, spaced: true, brake: false },
    first: { id, text: "\0".repeat(8192), by: "person" },
  };
  const frame = (state: string, payload: unknown) => ({
    state,
    input_id: id,
    now_ms: 1,
    input: { tag: "message", payload: JSON.stringify(payload) },
  });
  const answer = propose(frame("", create), fake);
  if (answer instanceof Refusal) throw new Error(answer.rule);
  const stop = frame(answer.state, { tag: "stop", prompt: id });
  expect(decodeActorInput(stop)).not.toBeInstanceOf(Refusal);
  expect(propose(stop, fake)).not.toBeInstanceOf(Refusal);
  create.first.text += "x";
  const refused = propose(frame("", create), fake);
  if (refused instanceof Refusal) throw new Error("missing answer");
  expect<unknown>(refused.answer?.tag).toBe("not_accepted");
  if (refused.answer?.tag === "not_accepted")
    expect<unknown>(refused.answer.reason).toContain("8192");
});
