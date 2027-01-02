import { test } from "../../next/gui/fixture/time.ts";
import { assertEquals } from "../../tools/test-assert.ts";

test("typing keyup does not initialize audio, but pointerdown still unlocks it", async () => {
  // Isolate the module's one-time gesture listeners from other store tests.
  const child = Bun.spawn([process.execPath, "-e", `
    const events = new EventTarget();
    globalThis.addEventListener = events.addEventListener.bind(events);
    globalThis.removeEventListener = events.removeEventListener.bind(events);
    let constructed = 0;
    globalThis.AudioContext = class {
      constructor() { constructed++; }
      state = "suspended";
      resume() { return Promise.resolve(); }
    };
    const { setNotifySetting } = await import("./turnNotify.ts");
    setNotifySetting(true);
    events.dispatchEvent(new Event("keyup"));
    await new Promise(resolve => setTimeout(resolve, 20));
    if (constructed !== 0) throw new Error("keyup initialized audio");
    events.dispatchEvent(new Event("pointerdown"));
    if (constructed !== 1) throw new Error("pointerdown did not unlock audio");
  `], { cwd: import.meta.dir, stdout: "pipe", stderr: "pipe" });
  const error = await new Response(child.stderr).text();
  assertEquals(await child.exited, 0, error);
});
