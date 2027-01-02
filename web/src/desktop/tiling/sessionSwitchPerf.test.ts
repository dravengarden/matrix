import { expect } from "bun:test";
import { test } from "../../../../next/gui/fixture/time.ts";
import { surfaceKey } from "./DesktopTilingWorkStage";
import { createInactiveHistoryTrimmer } from "../../app/useAppWorkspaceState";

test("surface keys distinguish surface identity, not object property order", () => {
  expect(surfaceKey({ kind: "doc", sessionId: "a:b", itemId: "c" })).not.toBe(surfaceKey({ kind: "doc", sessionId: "a", itemId: "b:c" }));
  expect(surfaceKey({ kind: "session", sessionId: "a" })).toBe(surfaceKey({ sessionId: "a", kind: "session" }));
  expect(surfaceKey(null)).not.toBe(surfaceKey({ kind: "session", sessionId: "a" }));
});

test("returning to a session cancels its pending history trim", async () => {
  const released: string[] = [];
  const trims = createInactiveHistoryTrimmer(id => released.push(id), 5);
  trims.visit("a");
  trims.visit("b");
  trims.visit("a");
  await new Promise(resolve => setTimeout(resolve, 20));
  expect(released).toEqual(["b"]);
  trims.visit("c");
  trims.clear();
  await new Promise(resolve => setTimeout(resolve, 20));
  expect(released).toEqual(["b"]);
});
