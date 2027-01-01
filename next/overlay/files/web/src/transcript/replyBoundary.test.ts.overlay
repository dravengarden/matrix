import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import { derive } from "../derive";
import type { Envelope } from "../protocol";
import { readableRows } from "./replyBoundary";

const chunk = (seq: number, text: string, id: string): Envelope => ({
  session_id: "n-history", seq, kind: "update",
  update: { sessionUpdate: "agent_message_chunk", messageId: id, content: { type: "text", text } },
});

test("a page edge never turns a trailing fragment into a new answer", () => {
  const tail = [chunk(5, "with energy.\n5. Dance", "a"), chunk(6, "1. Song", "b")];
  const rows = derive(tail);
  assertEquals(readableRows(rows, false).map((item) => item.key), ["6"]);
  assertEquals(readableRows(rows, true), rows);
  const only = derive(tail.slice(0, 1));
  assertEquals(readableRows(only, false), [{ ...only[0], partialStart: true }]);
  assertEquals(readableRows(only, true), only);
});
