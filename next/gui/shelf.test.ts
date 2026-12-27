import { test, expect } from "bun:test";
import { Saved, access } from "./shelf.ts";

test("expired sign-in hides new actions and preserves drafts across reload for the same principal", () => {
  const data = new Map<string, string>();
  const storage = {
    getItem: (k: string) => data.get(k) ?? null,
    setItem: (k: string, v: string) => {
      data.set(k, v);
    },
  };
  const open = (id: string) => new Saved(storage, id);
  const first = open("one");
  expect(access(first, { person: "a", expires_ms: 20 }, 10)).toBe("ready");
  first.write("new", [{ id: "n-x" }]);
  first.save("create:op", "first prompt");
  data.set("matrix:composer-draft:n-x", "unsent");
  expect(access(first, { person: "a", expires_ms: 20 }, 20)).toBe("signed-out");
  expect(access(first, null, 1)).toBe("signed-out");
  expect(access(open("one"), { person: "b", expires_ms: 30 }, 21)).toBe("away");
  expect(open("two").load("create:op")).toBeNull();
  expect(open("two").read("new")).toBeUndefined();
  expect(access(open("one"), { person: "a", expires_ms: 30 }, 21)).toBe("ready");
  expect(open("one").load("create:op")).toBe("first prompt");
  expect(open("one").read("new")).toEqual([{ id: "n-x" }]);
  expect(data.get("matrix:composer-draft:n-x")).toBe("unsent");
});
test("a full shelf never stops a live list or silently accepts a new binding", () => {
  const saved = new Saved(
    {
      getItem: () => null,
      setItem: () => {
        throw new Error("quota");
      },
    },
    "id",
  );
  expect(() => saved.write("old", [{ id: "sess-x" }])).not.toThrow();
  expect(access(saved, { person: "first", expires_ms: 5 }, 1)).toBe("away");
  expect(() => saved.save("create:key", "pending")).toThrow();
});
