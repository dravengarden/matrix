import { expect } from "bun:test";
import { rest, sleep, test } from "./fixture/time.ts";
import { followMachines, foregroundRead } from "./occupancy.ts";

test("reads that fail in one moment do not add up to a long wait", async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, "document");
  const window = Object.getOwnPropertyDescriptor(globalThis, "window");
  Object.defineProperty(globalThis, "document", { configurable: true, value: Object.assign(new EventTarget(), { hidden: false }) });
  Object.defineProperty(globalThis, "window", { configurable: true, value: new EventTarget() });
  const end = new AbortController();
  try {
    let down = true;
    const shown: unknown[] = [];
    const refresh = followMachines(end.signal, () => true, async () => down ? undefined : ["machine"], rows => shown.push(rows));
    for (let i = 0; i < 4; i++) { await rest(); refresh(); }
    await rest();
    down = false;
    await sleep(4000);
    await rest();
    expect(shown.at(-1)).toEqual(["machine"]);
  } finally {
    end.abort();
    for (const [name, value] of [["document", original], ["window", window]] as const)
      if (value != null) Object.defineProperty(globalThis, name, value); else Reflect.deleteProperty(globalThis, name);
  }
});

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
