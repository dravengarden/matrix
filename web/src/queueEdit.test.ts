import { expect, test } from "bun:test";
import { movedOrder, openEdit, type QueueEdit, rowFixed, saveOpenEdit, setOpenEdit } from "./queueEdit";

test("a move changes one place and stops at the edges", () => {
  expect(movedOrder(["a", "b", "c"], "b", -1)).toEqual(["b", "a", "c"]);
  expect(movedOrder(["a", "b", "c"], "b", 1)).toEqual(["a", "c", "b"]);
  expect(movedOrder(["a", "b"], "a", -1)).toBeNull();
  expect(movedOrder(["a", "b"], "x", 1)).toBeNull();
});

test("a message on its way and a call notice are not editable", () => {
  const offer = { prompts: ["a", "b"], fixed: ["b"] };
  expect(rowFixed(offer, "a", "text")).toBeUndefined();
  expect(rowFixed(offer, "b", "text")).toContain("call notice");
  expect(rowFixed(offer, "b", "order")).toBeUndefined();
  expect(rowFixed(offer, "gone", "order")).toContain("on its way");
});

test("an unclear save keeps the text and is only looked up again", async () => {
  const asked: QueueEdit[] = [];
  setOpenEdit("n-1", { prompt: "a", text: "typed", busy: false });
  await saveOpenEdit("n-1", async (_, edit) => {
    asked.push(edit);
    return { state: "unclear", operation: "c-1" };
  });
  expect(openEdit("n-1")).toMatchObject({ text: "typed", operation: "c-1", busy: false });
  await saveOpenEdit("n-1", async (_, edit) => {
    asked.push(edit);
    return { state: "done" };
  });
  expect(asked).toEqual([
    { kind: "replace", prompt: "a", text: "typed" },
    { kind: "check", operation: "c-1" },
  ]);
  expect(openEdit("n-1")).toBeUndefined();
});

test("a refused save keeps the text and can be saved again", async () => {
  setOpenEdit("n-2", { prompt: "a", text: "typed", busy: false });
  await saveOpenEdit("n-2", async () => ({ state: "refused", reason: "No." }));
  expect(openEdit("n-2")).toEqual({ prompt: "a", text: "typed", busy: false, note: "No." });
});
