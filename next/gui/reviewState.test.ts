import { expect, test } from "bun:test";
import { route } from "./both.ts";
import { ReviewState } from "./reviewState.ts";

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
