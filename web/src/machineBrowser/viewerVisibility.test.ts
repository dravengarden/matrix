import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import { canDetachHiddenViewer, viewerVisibility } from "./viewerVisibility";

test("hidden_view_detaches_after_ten_minutes", () => {
  const actions: string[] = [];
  let expire: (() => void) | undefined;
  let scheduled = 0;
  const view = viewerVisibility(
    () => {
      actions.push("detach");
      return true;
    },
    () => actions.push("resume"),
    (run, delay) => {
      assertEquals(delay, 600_000);
      scheduled++;
      expire = run;
      return () => {
        expire = undefined;
      };
    },
  );
  view.update(false, true);
  view.update(true, true);
  assertEquals(expire, undefined);
  view.update(true, false);
  view.update(false, false);
  view.update(false, true);
  assertEquals(scheduled, 2);
  assertEquals(actions, []);
  expire?.();
  view.update(true, false);
  assertEquals(actions, ["detach"]);
  view.update(true, true);
  view.update(true, true);
  assertEquals(actions, ["detach", "resume"]);
  view.update(false, true);
  view.dispose();
  assertEquals(expire, undefined);
});

test("sign-in verification stays attached when hidden", () => {
  assertEquals(canDetachHiddenViewer(true, "sign_in"), false);
  assertEquals(canDetachHiddenViewer(true), true);
  assertEquals(canDetachHiddenViewer(false, "tab"), false);
});
