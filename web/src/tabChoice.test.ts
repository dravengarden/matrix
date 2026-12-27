import { afterEach, expect, test } from "bun:test";
// Load the store before its importer: a module may not register tests inside one.
import "./store";

const names = ["localStorage", "sessionStorage"] as const;
const real = names.map((name) => Object.getOwnPropertyDescriptor(globalThis, name));
const install = (name: (typeof names)[number], value: Storage): void => {
  Object.defineProperty(globalThis, name, { configurable: true, value });
};
function storage(records: Record<string, string>): Storage {
  const map = new Map(Object.entries(records));
  return {
    get length(): number {
      return map.size;
    },
    key: (index) => [...map.keys()][index] ?? null,
    getItem: (key) => map.get(key) ?? null,
    setItem: (key, value) => void map.set(key, value),
    removeItem: (key) => void map.delete(key),
    clear: () => map.clear(),
  };
}
afterEach(() => {
  names.forEach((name, index) => {
    const descriptor = real[index];
    if (descriptor) Object.defineProperty(globalThis, name, descriptor);
    else Reflect.deleteProperty(globalThis, name);
  });
});

test("a reload keeps the choice of its own tab", async () => {
  const shared = storage({ "matrix:active-session": "n-other" });
  const own = storage({ "matrix:tab-session": "n-mine" });
  install("localStorage", shared);
  install("sessionStorage", own);
  const mine: typeof import("./controlPlane") = await import(`./controlPlane?tab=mine`);
  expect(mine.getActiveSessionId()).toBe("n-mine");
  mine.setActiveSessionId("n-next");
  expect(own.getItem("matrix:tab-session")).toBe("n-next");
  expect(shared.getItem("matrix:active-session")).toBe("n-next");
  install("sessionStorage", storage({}));
  const fresh: typeof import("./controlPlane") = await import(`./controlPlane?tab=fresh`);
  expect(fresh.getActiveSessionId()).toBe("n-next");
});
