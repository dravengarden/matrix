import { expect, test } from "bun:test";
import { Both, route, type Shelf, type Side } from "./both.ts";
import type { Json } from "./wire.ts";

const all: ReadonlySet<Side> = new Set<Side>(["old", "new"]);
const shelf = (): Shelf => {
  const kept = new Map<Side, readonly Json[]>();
  return { read: (side) => kept.get(side), write: (side, rows) => void kept.set(side, rows) };
};

test("a command goes to the owner of its session or nowhere", () => {
  for (const type of ["submit", "cancel", "permission", "set_config_option"]) {
    expect(route({ type, session_id: "n-1" }, all)).toEqual({ tag: "to", side: "new" });
    expect(route({ type, session_id: "sess-1" }, all)).toEqual({ tag: "to", side: "old" });
    expect(route({ type, session_id: "n-1" }, new Set<Side>(["old"])).tag).toBe("refused");
    expect(route({ type, session_id: "sess-1" }, new Set<Side>(["new"])).tag).toBe("refused");
  }
  expect(route({ type: "sync", state: "queue:n-1", args: {} }, all)).toEqual({ tag: "to", side: "new" });
  expect(route({ type: "sync", state: "order", args: { ids: ["sess-1", "n-1"] } }, all).tag).toBe("refused");
});

test("a side that is away keeps its sessions in the list", () => {
  const kept = shelf();
  const seen: Json[] = [];
  const first = new Both(kept, (message) => seen.push(message));
  first.receive("old", { type: "sessions", sessions: [{ id: "sess-1" }] });
  first.receive("old", { type: "bootstrap_complete" });
  // A list without the other side would make the GUI delete drafts.
  expect(seen).toEqual([]);
  first.receive("new", { type: "sessions", sessions: [{ id: "n-1" }] });
  first.receive("new", { type: "bootstrap_complete" });
  expect(seen[0]).toEqual({ type: "sessions", sessions: [{ id: "sess-1" }, { id: "n-1" }] });

  seen.length = 0;
  const second = new Both(kept, (message) => seen.push(message));
  second.missing("old");
  second.receive("new", { type: "sessions", sessions: [{ id: "n-1" }] });
  second.receive("new", { type: "bootstrap_complete" });
  expect(seen[0]?.["sessions"]).toMatchObject([
    { id: "sess-1", history_unavailable: "The old Matrix cannot be reached" },
    { id: "n-1" },
  ]);
});

test("a message about a session of the other side is dropped", () => {
  const seen: Json[] = [];
  const both = new Both(shelf(), (message) => seen.push(message));
  both.missing("old");
  both.receive("new", { type: "bootstrap_complete" });
  seen.length = 0;
  both.receive("new", { type: "session_removed", session_id: "sess-1" });
  expect(seen).toEqual([]);
});
