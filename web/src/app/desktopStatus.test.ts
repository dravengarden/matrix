import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import type { SessionMeta } from "../protocol";
import {
  reuseUnchangedSessions,
  sameAppChromeSessions,
  sameDesktopLayoutSessions,
  sameSessionChromeMeta,
} from "../sessionIdentity";
import { sameSessionRowFacts } from "../sessions/sessionListRowFacts";

test("desktop status pushes invalidate four of 500 rows and leave the selected owner alone", () => {
  const layout = Array.from({ length: 500 }, (_, index) => ({
    id: String(index),
    status: index < 32 ? "busy" : "running",
  } as SessionMeta));
  let previous = layout;
  let rows = 0;
  let owners = 0;
  for (let frame = 0; frame < 8; frame++) {
    const next = reuseUnchangedSessions(previous, layout.map((session, index) => ({
      ...session,
      ...(index < 32 && { updated_at_ms: frame, context_used: frame }),
      ...(frame % 2 === 0 && index > 0 && index < 32 && index % 7 === 0 &&
        { status: "running" as const }),
    })));
    assertEquals(sameDesktopLayoutSessions(layout, next), true);
    assertEquals(sameAppChromeSessions(previous, next), false);
    if (!sameSessionChromeMeta(layout[0], next[0])) owners++;
    rows += next.filter((session, i) =>
      !sameSessionRowFacts([previous[i], undefined], [session, undefined])
    ).length;
    previous = next;
  }
  assertEquals({ owners, rows }, { owners: 0, rows: 32 });
  const active = layout[0]!;
  assertEquals(sameSessionChromeMeta(active, { ...active, status: "running" }), false);
  assertEquals(sameDesktopLayoutSessions(layout, layout.toReversed()), false);
  assertEquals(sameDesktopLayoutSessions(layout, layout.slice(1)), false);
  for (const change of [{ title: "renamed" }, { background_tasks: 1 }, { closing: true }]) {
    assertEquals(sameDesktopLayoutSessions([active], [{ ...active, ...change }]), false);
  }
});
