import { readStoreSource } from "./appSource.test.ts";
import { test } from "bun:test";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import {
  EDITOR_ENGAGEMENT_MS,
  editorHoldsUpdate,
  RECENT_INPUT_MS,
} from "./updateIdleGate.ts";

const typing = {
  focusedEditable: true,
  windowFocused: true,
  composing: false,
  sinceInputMs: 2_000,
};

test("an editor being typed in holds a client update", () => {
  assertEquals(editorHoldsUpdate(typing), true);
  assertEquals(
    editorHoldsUpdate({ ...typing, focusedEditable: false, sinceInputMs: RECENT_INPUT_MS }),
    false,
  );
});

test("clicking another session right after typing does not open the gate", () => {
  // The pointer took the focus out of the composer; the user is still writing.
  assertEquals(editorHoldsUpdate({ ...typing, focusedEditable: false }), true);
  assertEquals(
    editorHoldsUpdate({ ...typing, focusedEditable: false, windowFocused: false }),
    false,
  );
});

test("a caret resting in the Desktop composer does not hold an update forever", () => {
  assertEquals(
    editorHoldsUpdate({ ...typing, sinceInputMs: EDITOR_ENGAGEMENT_MS }),
    false,
  );
  // The user switched to another window; the caret never left the composer.
  assertEquals(editorHoldsUpdate({ ...typing, windowFocused: false }), false);
});

test("an open IME composition holds an update however long it has been idle", () => {
  assertEquals(
    editorHoldsUpdate({
      ...typing,
      composing: true,
      windowFocused: false,
      sinceInputMs: 10 * EDITOR_ENGAGEMENT_MS,
    }),
    true,
  );
});

test("the store's update gate asks the editor engagement policy", async () => {
  const store = await readStoreSource();
  const gate = store.slice(store.indexOf("export function canApplyUpdateNow()"));
  assert(gate.slice(0, 1_400).includes("editorHoldsUpdate({"));
});
