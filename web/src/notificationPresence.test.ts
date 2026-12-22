import { expect, spyOn, test } from "bun:test";
import { createNotificationPresence } from "./notificationPresence";

test("reporting runs only between start and stop", () => {
  const timers = spyOn(globalThis, "setInterval").mockImplementation((() => 7) as never);
  const cleared = spyOn(globalThis, "clearInterval").mockImplementation(() => undefined);
  const listeners = spyOn(globalThis, "addEventListener");
  let reads = 0;
  try {
    const presence = createNotificationPresence(() => {
      reads++;
      return null;
    });
    expect(timers).not.toHaveBeenCalled();
    expect(listeners).not.toHaveBeenCalled();

    const stop = presence.start();
    expect(timers).toHaveBeenCalledTimes(1);
    globalThis.dispatchEvent(new Event("focus"));
    expect(reads).toBe(1);

    stop();
    expect(cleared).toHaveBeenCalledWith(7);
    globalThis.dispatchEvent(new Event("focus"));
    expect(reads).toBe(1);
  } finally {
    timers.mockRestore();
    cleared.mockRestore();
    listeners.mockRestore();
  }
});
