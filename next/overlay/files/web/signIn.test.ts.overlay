import { test, expect } from "bun:test";
import { assertEquals } from "../tools/test-assert.ts";
import type { ProductMe } from "./src/auth/authApi";
import { signInAnswer } from "./src/auth/probeLater";
import { currentSessionProtectionItems } from "./src/auth/sessionProtection";
import { authNavigationReady } from "./src/authNavigation";

const me: ProductMe = {
  account: "demo",
  role: "owner",
  passkey_count: 1,
  passkey_reauth_enabled: true,
  passkey_reauth_due_at_ms: 4 * 60 * 60 * 1_000,
  session_idle_due_at_ms: 60 * 60 * 1_000,
  primary_reauth_due_at_ms: 30 * 24 * 60 * 60 * 1_000,
  session_server_now_ms: 0,
};
test("the page of the new Matrix shows no name and no state it was not told", () => {
  Object.assign(globalThis, { matrixOnlyNew: true });
  try {
    assertEquals(currentSessionProtectionItems(me, undefined, undefined, 0), [
      { label: "Full sign-in", value: "Due in 30d" },
    ]);
  } finally {
    Object.assign(globalThis, { matrixOnlyNew: false });
  }
});

test("a refused sign-in names its reason once and leaves the address", () => {
  const at = "https://fixture.invalid/";
  assertEquals(signInAnswer(`${at}?session=n-1`), { message: null, href: `${at}?session=n-1` });
  assertEquals(signInAnswer(`${at}?session=n-1&sign-in=cancelled`), {
    message: "Sign-in was cancelled. Nothing changed.",
    href: `${at}?session=n-1`,
  });
  for (const odd of ["constructor", "<b>x</b>", ""])
    assertEquals(
      signInAnswer(`${at}?sign-in=${encodeURIComponent(odd)}`).message,
      "Sign-in did not work. Try again.",
    );
});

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
