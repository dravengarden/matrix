import { test } from "bun:test";
import { assertEquals } from "../../../../tools/test-assert.ts";
import { desktopSwitcherItems } from "./desktopSwitcher.ts";

const recent = (...keys: string[]) =>
  keys.map((key, at) => ({ key, kind: "session" as const, title: key, detail: "", at }));
const waiting = (sessionId: string, kind: "permission" | "question" | "call" = "permission") => ({
  kind,
  sinceMs: 1,
  owner: { sessionId, sessionLabel: sessionId, provider: "codex", who: "", where: "columbus" },
});

test("waiting sessions lead and Enter still means the previous item", () => {
  const list = desktopSwitcherItems([waiting("w"), waiting("w", "question")], recent("a", "b"));
  assertEquals(
    list.items.map((item) => [item.key, item.waiting]),
    [
      ["w", "Approval"],
      ["a", undefined],
      ["b", undefined],
    ],
  );
  assertEquals(list.initial, 1);
});

test("a previous session that is waiting appears once and stays selected", () => {
  const list = desktopSwitcherItems([waiting("w"), waiting("a", "question")], recent("a", "b"));
  assertEquals(
    list.items.map((item) => item.key),
    ["w", "a", "b"],
  );
  assertEquals(list.initial, 1);
});

test("nine rows at most, with room left for Recent", () => {
  const many = ["1", "2", "3", "4", "5", "6", "7"].map((id) => waiting(id));
  const list = desktopSwitcherItems(many, recent("a", "b", "c", "d", "e"));
  assertEquals(
    list.items.map((item) => item.key),
    ["1", "2", "3", "4", "5", "a", "b", "c", "d"],
  );
  assertEquals(desktopSwitcherItems([], []), { items: [], initial: 0 });
});
