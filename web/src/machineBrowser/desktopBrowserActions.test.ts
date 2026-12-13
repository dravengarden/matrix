import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import { splitBrowserActions } from "./DesktopBrowserActions";
import type { BrowserMenuItem } from "./MachineBrowserToolbar";

const items = ["hibernate", "snapshot", "detach", "reset", "paste", "copy", "refresh", "close"].map(
  (key): BrowserMenuItem => ({ key, label: key, destructive: key === "reset", onSelect() {} }),
);

function split(width: number, actions = items) {
  const { inline, overflow } = splitBrowserActions(actions, width);
  return [inline.map(({ item }) => item.key), overflow.map((item) => item.key)];
}

test("browser actions consume spare width in priority order and retain menu order", () => {
  for (const width of [0, 34, 76]) assertEquals(split(width), [[], items.map((item) => item.key)]);
  assertEquals(split(77), [
    ["paste"],
    ["hibernate", "snapshot", "detach", "reset", "copy", "refresh", "close"],
  ]);
  assertEquals(split(153), [
    ["paste", "copy", "snapshot"],
    ["hibernate", "detach", "reset", "refresh", "close"],
  ]);
  assertEquals(split(1000), [
    ["paste", "copy", "snapshot", "hibernate", "detach", "refresh", "close"],
    ["reset"],
  ]);
});

test("More yields its slot to the final action only when nothing must stay in the menu", () => {
  const standalone = items.filter((item) =>
    ["paste", "copy", "hibernate", "close"].includes(item.key),
  );
  assertEquals(split(152, standalone), [
    ["paste", "copy"],
    ["hibernate", "close"],
  ]);
  assertEquals(split(153, standalone), [["paste", "copy", "hibernate", "close"], []]);
  assertEquals(split(1000, [...standalone, { key: "restart", label: "Restart", onSelect() {} }]), [
    ["paste", "copy", "hibernate", "close"],
    ["restart"],
  ]);
  assertEquals(split(1000, [{ key: "reset", label: "Reset", onSelect() {} }]), [[], ["reset"]]);
});
