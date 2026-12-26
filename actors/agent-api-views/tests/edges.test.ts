/// <reference types="bun" />
import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import { decodeCommand, Refusal } from "../contract.generated";
import { render } from "../rules";
import edges from "./edges.json";

// Only repeated input is compressed. All expected fields come from the Rust reader.
for (const edge of edges) {
  test(edge.name, () => {
    const { input, repeat } = edge;
    const data =
      repeat === 0
        ? input
        : input.tag === "events"
          ? {
              ...input,
              window: Array.from({ length: repeat }, (_, i) => ({
                seq: i + 1,
                kind: "agent",
                text: "x",
              })),
            }
          : {
              ...input,
              rows: Array.from({ length: repeat }, (_, i) => ({
                ref: "session:" + String(i).padStart(4, "0"),
                kind: "session",
                rev: "1",
                name: "n",
                state: "ok",
                summary: "",
              })),
            };
    const command = decodeCommand({ ...data, nowMs: 1 });
    if (command instanceof Refusal) throw new Error("unexpected refusal for " + edge.name);
    assertEquals(render(command), edge.expected);
  });
}
