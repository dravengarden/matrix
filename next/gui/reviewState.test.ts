import { expect, test } from "bun:test";
import { route } from "./both.ts";
import { decodeShownFile, Refusal } from "../crates/service/contract.generated.ts";
import { ReviewState } from "./reviewState.ts";

function shown(path: string, revision: number, line?: number) {
  const file = decodeShownFile({ path, revision, ...(line === undefined ? {} : { line }) });
  if (file instanceof Refusal) throw new Error("fixture");
  return file;
}

test("review tabs are confirmed only for the listed checkout and replay once", () => {
  const state = new ReviewState();
  const open = {
    type: "sync",
    state: "mobile-review:n-one",
    name: "open",
    id: "m1",
    args: { path: "src/a", reveal: true, line: 4 },
  };
  expect(route(open, new Set(["new"]), true)).toEqual({ tag: "to", side: "new" });
  expect(route({ ...open, session_id: "n-two" }, new Set(["new"]), true).tag).toBe("refused");
  expect(state.apply(open)).toBeUndefined();
  expect(state.seed("n-one", true)).toMatchObject({ value: { mode: "files" } });
  const first = state.apply(open);
  expect(first).toMatchObject({
    confirmed: ["m1"],
    value: { active: "src/a", reveal: { line: 4, revision: 1 } },
  });
  expect(state.apply(open)).toEqual(first);
  expect(
    state.apply({ ...open, id: "m2", name: "setPinned", args: { path: "src/a", pinned: true } }),
  ).toMatchObject({ value: { tabs: [{ path: "src/a", pinned: true }] } });
  expect(state.apply({ ...open, id: "m3", name: "close" })).toMatchObject({ value: { tabs: [] } });
  expect(
    state.apply({ ...open, id: "m4", name: "setMode", args: { mode: "other" } }),
  ).toBeUndefined();
});

test("a file that an agent shows opens once, and an older wish never again", () => {
  const state = new ReviewState();
  const wish = shown("src/a", 10, 4);
  expect(state.seed("n-one", false, wish)).toMatchObject({
    value: { mode: "files", active: "src/a", reveal: { line: 4, revision: 1 } },
  });
  expect(state.asked("n-one", wish)).toBeUndefined();
  expect(state.asked("n-one", shown("src/b", 11))).toMatchObject({
    value: { active: "src/b", reveal_revision: 2, directory: null },
  });
  expect(state.asked("n-one", wish)).toBeUndefined();
  expect(state.seed("n-one", false, shown("src/b", 11))).toMatchObject({
    value: { reveal_revision: 2 },
  });
});

test("a file that the person closed stays closed after a reload", () => {
  const kept = new Map<string, string>();
  const storage = {
    getItem: (key: string) => kept.get(key) ?? null,
    setItem: (key: string, value: string) => void kept.set(key, value),
  };
  const wish = shown("src/a", 10);
  const state = new ReviewState(storage);
  expect(state.seed("n-one", false, wish)).toMatchObject({ value: { reveal: { agent: true } } });
  const close = { type: "sync", state: "mobile-review:n-one", name: "close", id: "m1" };
  state.apply({ ...close, args: { path: "src/a" } });
  const after = new ReviewState(storage);
  expect(after.seed("n-one", false, wish)).toMatchObject({ value: { tabs: [] } });
  expect(after.asked("n-one", shown("src/a", 11))).toMatchObject({
    value: { active: "src/a" },
  });
  // What the person opens is no wish of an agent.
  expect(after.reveal("n-one", "src/b")?.["value"]).not.toHaveProperty("reveal.agent");
});
