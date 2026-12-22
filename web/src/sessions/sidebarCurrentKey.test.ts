import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import { isManagedChild } from "../managedCalls";
import type { SessionMeta } from "../protocol";
import { sidebarCurrentKey } from "./sidebarCurrentKey";

const session = (id: string, extra: Partial<SessionMeta> = {}) =>
  ({ id, title: id, provider: "codex", status: "running", ...extra }) as SessionMeta;

test("a focused managed call keeps its owner current; a linked child has its own row", () => {
  const review = session("review", {
    execution_binding: { schema: 1, phase: "managed_child", parent_session_id: "root" },
  } as Partial<SessionMeta>);
  assertEquals(isManagedChild(review), true);
  const sessions = new Map(
    [session("root"), session("fork", { forked_from: "root" }), review].map((s) => [s.id, s]),
  );
  const parents = new Map([
    ["fork", "root"],
    ["review", "root"],
  ]);
  const current = (id: string | null) => sidebarCurrentKey("root", id, sessions, parents);
  assertEquals(current("review"), "root");
  assertEquals(current("fork"), "fork");
  assertEquals(current("root"), "root");
  assertEquals(current(null), "root");
  assertEquals(current("gone"), "root");
});
