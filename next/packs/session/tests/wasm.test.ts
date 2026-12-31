import { expect, test } from "bun:test";
import {
  decodeActorInput,
  Refusal,
} from "../../../contract/contract.generated.ts";
import { propose, turn } from "../index.ts";
import { fake } from "./fake.ts";

// A constant response for one held start exercises the actual memory boundary.
// It is deliberately incapable of implementing the dispatch policy.
function heldModule(): WebAssembly.Module {
  const bytes = new TextEncoder().encode(
    JSON.stringify({
      code: "held",
      state: {
        phase: "cold",
        queue: [],
        stopped: false,
        epoch: 0,
        through: 0,
        missing_until: 0,
        starts: 0,
      },
    }),
  );
  const length = (n: number) => [128 + (n & 127), n >> 7];
  const section = (id: number, data: number[]) => [
    id,
    ...length(data.length),
    ...data,
  ];
  const name = (s: string) => [s.length, ...new TextEncoder().encode(s)];
  const constant = (n: number) => [5, 0, 65, ...length(n), 11];
  return new WebAssembly.Module(
    new Uint8Array([
      0,
      97,
      115,
      109,
      1,
      0,
      0,
      0,
      ...section(
        1,
        [3, 96, 1, 127, 1, 127, 96, 2, 127, 127, 1, 127, 96, 0, 1, 127],
      ),
      ...section(3, [3, 0, 1, 2]),
      ...section(5, [1, 0, 1]),
      ...section(7, [
        4,
        ...name("memory"),
        2,
        0,
        ...name("alloc"),
        0,
        0,
        ...name("decide"),
        0,
        1,
        ...name("result_len"),
        0,
        2,
      ]),
      // alloc returns 1024. decide returns the reply at address zero.
      ...section(10, [
        3,
        ...constant(1024),
        ...constant(0),
        ...constant(bytes.length),
      ]),
      ...section(11, [1, 0, 65, 0, 11, ...length(bytes.length), ...bytes]),
    ]),
  );
}

test("the host entry calls the supplied module and has no fallback", () => {
  const input = decodeActorInput({
    state: "",
    input_id: "create",
    now_ms: 0,
    input: {
      tag: "message",
      payload: JSON.stringify({
        tag: "create",
        session: "s",
        provider: { id: "sample", enabled: true, digest: "a".repeat(64) },
        admission: { held: true, spaced: true, brake: false },
      }),
    },
  });
  if (input instanceof Refusal) throw new Error("bad test input");
  const expected = propose(input, fake);
  expect(expected).not.toBeInstanceOf(Refusal);
  expect(turn(input, new Map())).toBeInstanceOf(Refusal);
  const module = heldModule();
  expect(turn(input, new Map([["bad", module]]))).toBeInstanceOf(Refusal);
  expect(turn(input, new Map([["b".repeat(64), module]]))).toEqual(expected);
});
