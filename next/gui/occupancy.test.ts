import { expect, test } from "bun:test";
import { foregroundRead } from "./occupancy.ts";

test("a hidden tab defers auxiliary reads and drops expired ones without holding a write", async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "document");
  const screen = Object.assign(new EventTarget(), { hidden: true });
  Object.defineProperty(globalThis, "document", { configurable: true, value: screen });
  try {
    const controller = new AbortController();
    let requests = 0;
    const read = async (path: string, init: RequestInit = {}) => {
      await foregroundRead(path, init);
      requests++;
    };
    const pending = [
      read("/v1/pins/list", { method: "POST" }),
      read("/v1/settings/usage"),
      read("/v1/settings/providers"),
      read("/v1/drafts/library"),
    ];
    const expired = read("/v1/settings/providers", { signal: controller.signal });
    controller.abort();
    await expect(expired).rejects.toThrow();
    await read("/v1/drafts/library/mutations", { method: "POST" });
    await read("/v1/watch");
    expect(requests).toBe(2);
    screen.hidden = false;
    screen.dispatchEvent(new Event("visibilitychange"));
    await Promise.all(pending);
    expect(requests).toBe(6);
  } finally {
    if (original != null) Object.defineProperty(globalThis, "document", original);
    else Reflect.deleteProperty(globalThis, "document");
  }
});
