import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { assert, assertEquals } from "../../../tools/test-assert.ts";
import { createDraftText, draftTextState } from "./draftText";
import { sameShortLine } from "./nativeTextareaFit";

test("12 ordinary keys reach the editor without changing compact toolbar state or height", () => {
  const draft = createDraftText("a");
  let previous = draft.read();
  let editorUpdates = 0;
  let toolbarChanges = 0;
  let measurements = 0;
  const unsubscribe = draft.subscribe((text) => {
    editorUpdates++;
    if (draftTextState(text) !== draftTextState(previous)) toolbarChanges++;
    if (!sameShortLine(previous, text, 14)) measurements++;
    previous = text;
  });
  for (const key of "bcdefghijklm") draft.publish(draft.read() + key);
  assertEquals(draft.read(), "abcdefghijklm");
  assertEquals([editorUpdates, toolbarChanges, measurements], [12, 0, 0]);
  draft.publish(" ");
  draft.publish("");
  draft.publish("你");
  assertEquals(toolbarChanges, 3);
  unsubscribe();
  draft.publish("later");
  assertEquals(editorUpdates, 15);
});

test("native fit keeps explicit lines, wraps, clears and uncertain glyphs on the measurement path", () => {
  assertEquals(sameShortLine("first\na", "first\nab", 2), true);
  for (const [before, after] of [
    ["a", "a\n"], ["a", ""], ["ab", "abc"], ["abc", "ab"],
    ["a", "你"], ["a", "\t"], ["a\nb", "b\nb"], ["a\nb", "ab"],
  ] as const) {
    assertEquals(sameShortLine(before, after, 2), false);
  }
  assertEquals(sameShortLine("a", "ab", 0), false);
});

test("[PERF-CI] ComposerMobileEditorAndExpand keeps expand chrome outside the live text subscription", async () => {
  const src = await readFile(new URL("./ComposerMobileCard.tsx", import.meta.url), "utf8");
  const editorAndExpand = src.slice(
    src.indexOf("function ComposerMobileEditorAndExpand"),
    src.indexOf("export function ComposerMobileCard"),
  );
  assert(editorAndExpand.length > 0, "ComposerMobileEditorAndExpand must exist");
  assert(
    !editorAndExpand.includes("useSyncExternalStore"),
    "ComposerMobileEditorAndExpand must not subscribe directly to live text",
  );
  assert(
    src.includes("function ComposerMobileNativeEditor"),
    "native editor leaf must own the touch-only text subscription",
  );
});
