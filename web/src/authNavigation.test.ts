import { test, expect } from "bun:test";
import { authNavigationReady } from "./authNavigation";

test("old worker cannot release sign-in until the replacement controls the page", async () => {
  const old = { postMessage() {} };
  const workers = Object.assign(new EventTarget(), {
    controller: old,
    getRegistration: async () => undefined,
  });
  const container = workers as unknown as ServiceWorkerContainer;
  expect(await authNavigationReady(container, 10)).toBe(false);
  const pending = authNavigationReady(container, 500);
  Object.assign(workers, { controller: {
    postMessage(message: unknown, [port]: [MessagePort]) {
      expect(message).toEqual({ type: "matrix.auth-navigation" });
      port.postMessage({ ready: true });
      port.close();
    },
  } });
  workers.dispatchEvent(new Event("controllerchange"));
  expect(await pending).toBe(true);
});
