import { expect, test } from "bun:test";
import { offered } from "./manage.ts";

for (const key of [
  "documents",
  "worker_subagents",
  "work_tabs",
  "conversation_branches",
  "conversation_pages",
  "message_document",
]) {
  test(`${key} needs its own explicit offer`, () => {
    expect(offered({ [key]: true })).toEqual({ ...offered({}), [key]: true });
    expect(offered({ [key]: "true" })[key]).toBeUndefined();
  });
}
