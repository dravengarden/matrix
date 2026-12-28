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
  expect(route({ type: "sync", state: "queue:n-1", args: {} }, all)).toEqual({
    tag: "to",
    side: "new",
  });
  expect(route({ type: "sync", state: "order", args: { ids: ["sess-1", "n-1"] } }, all).tag).toBe(
    "refused",
  );
});

test("a page without an old side never speaks of one", () => {
  const only = new Set<Side>(["new"]);
  for (const up of [only, new Set<Side>()])
    for (const type of ["submit", "cancel", "permission", "set_config_option", "sync", "rename"])
      for (const named of [
        { session_id: "sess-1" },
        { session_id: "n-1" },
        { session_id: "n-1", ids: ["sess-1"] },
        { state: "order", args: { ids: ["n-1", "sess-1"] } },
        { state: "queue:sess-1" },
        {},
      ]) {
        const target = route({ type, ...named }, up, true);
        expect(JSON.stringify(target)).not.toMatch(/old|across/i);
        if (target.tag === "to") expect(target.side).toBe("new");
      }
  expect(route({ type: "cancel", session_id: "sess-1" }, only, true)).toMatchObject({
    tag: "refused",
    reason: "This conversation is read only. Nothing was sent.",
  });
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

test("a list without an answer of the new side says so", () => {
  const kept = shelf();
  kept.write("new", [{ id: "n-1" }]);
  const seen: Json[] = [];
  const cut = new Both(kept, (message) => seen.push(message));
  cut.deviceOnly([]);
  cut.missing("new");
  expect(seen[0]).toMatchObject({ type: "sessions", sessions: [{ id: "n-1" }], partial: true });
  seen.length = 0;
  const live = new Both(kept, (message) => seen.push(message));
  live.deviceOnly([]);
  live.receive("new", { type: "sessions", sessions: [{ id: "n-1" }] });
  live.receive("new", { type: "bootstrap_complete" });
  expect(seen[0]).toEqual({ type: "sessions", sessions: [{ id: "n-1" }] });
});

test("a message about a session of the other side is dropped", () => {
  const seen: Json[] = [];
  const both = new Both(shelf(), (message) => seen.push(message));
  both.missing("old");
  both.receive("new", { type: "sessions", sessions: [] });
  both.receive("new", { type: "bootstrap_complete" });
  seen.length = 0;
  both.receive("new", { type: "session_removed", session_id: "sess-1" });
  expect(seen).toEqual([]);
});

test("secondary IDs and session arrays cannot cross the boundary", () => {
  for (const message of [
    { type: "move_draft", session_id: "sess-a", to_session: "n-b" },
    { type: "purge_items", session_ids: ["n-b", "sess-a"] },
    { type: "submit", session_id: "n-a", refs: [{ session_id: "sess-a" }] },
    { type: "new_session", provider: "codex" },
  ])
    expect(route(message, all).tag).toBe("refused");
  expect(route({ type: "submit", session_id: "sess-a", text: "n-b" }, all)).toEqual({
    tag: "to",
    side: "old",
  });
});

test("a truncated bootstrap never replaces a complete shelf or prunes its drafts", () => {
  for (const side of ["old", "new"] as const) {
    const kept = shelf();
    kept.write("old", [{ id: "sess-a" }]);
    kept.write("new", [{ id: "n-b" }]);
    const seen: Json[] = [];
    const both = new Both(kept, (x) => seen.push(x));
    both.missing(side === "old" ? "new" : "old");
    both.receive(side, { type: "sessions", sessions: [{}] });
    both.receive(side, { type: "bootstrap_complete" });
    expect(both.up.has(side)).toBe(false);
    both.missing(side);
    expect(seen[0]?.["sessions"]).toMatchObject([{ id: "sess-a" }, { id: "n-b" }]);
    both.receive(side, {
      type: "event",
      envelope: { session_id: side === "old" ? "n-b" : "sess-a" },
    });
    expect(seen.some((x) => x["type"] === "event")).toBe(false);
  }
});

test("cut before the list or before completion keeps both drafts across restart", () => {
  for (const side of ["new", "old"] as const)
    for (const listed of [false, true]) {
      const other = side === "new" ? "old" : "new";
      const store = shelf();
      const ids = { old: "sess-a", new: "n-b" };
      for (const s of all) store.write(s, [{ id: ids[s] }]);
      const seen: Json[] = [];
      const both = new Both(store, (x) => seen.push(x));
      both.receive(other, { type: "sessions", sessions: store.read(other) });
      both.receive(other, { type: "bootstrap_complete" });
      if (listed) both.receive(side, { type: "sessions", sessions: [] });
      both.receive(side, { type: "session_removed", session_id: ids[side] });
      both.missing(side);
      both.receive(side, { type: "bootstrap_complete" });
      expect(seen[0]?.["sessions"]).toMatchObject([{ id: "sess-a" }, { id: "n-b" }]);
      expect(seen).toHaveLength(2);
      expect(store.read(side)).toEqual([{ id: ids[side] }]);
    }
});

test("a wrong-side envelope in a snapshot and mixed queue addresses are refused", () => {
  const seen: Json[] = [];
  const both = new Both(shelf(), (m) => seen.push(m));
  both.receive("old", { type: "sessions", sessions: [{ id: "sess-a" }] });
  both.receive("old", { type: "bootstrap_complete" });
  both.missing("new");
  seen.length = 0;
  both.receive("old", { type: "snapshot", session_id: "sess-a", events: [{ session_id: "n-z" }] });
  expect(seen).toEqual([]);
  expect(route({ type: "sync", state: "queue:n-x", session_id: "sess-a" }, all).tag).toBe(
    "refused",
  );
  expect(route({ type: "submit", session_id: "sess-a", args: { target: "n-b" } }, all).tag).toBe(
    "refused",
  );
});

test("a worker subagent id is local to its parent even without a Matrix prefix", () => {
  const cancel = { type: "cancel_subagent", session_id: "n-a", subagent_session_id: "native-child" };
  expect(route(cancel, all)).toEqual({ tag: "to", side: "new" });
  expect(route(cancel, new Set(["old"])).tag).toBe("refused");
  expect(route({ ...cancel, other_session_id: "sess-b" }, all).tag).toBe("refused");
});
