import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { history, isolateHistory, redo, undo, undoDepth } from "@codemirror/commands";
import { EditorState, type StateCommand } from "@codemirror/state";
import { assertEquals, assertStrictEquals } from "../../tools/test-assert.ts";
import { type Attachment, pendingImageAttachment } from "./attachments";
import { finishInlineImageEncoding, getInlineAttachment, inlineImageField, insertInlineAttachments } from "./inlineImages";
import { retainPendingImageUrl } from "./pendingImageUrls";
import {
  imageDeletionRange,
  inlineImageInsertion,
  inlineImagePasteInsertion,
  isImageOnlyLine,
  mapImageDeletionPosition,
} from "./inlineImageSelection";

test("inline image paste replaces forward or backward selections and lands after the token", () => {
  const expected = {
    from: 6,
    to: 10,
    insert: "\n![shot.png](matrix-att:image-1)\n \n",
    caret: 40,
  };
  assertEquals(
    inlineImageInsertion(
      "alpha beta gamma",
      6,
      10,
      [{ id: "image-1", name: "shot].png" }],
    ),
    expected,
  );
  assertEquals(
    inlineImageInsertion(
      "alpha beta gamma",
      10,
      6,
      [{ id: "image-1", name: "shot].png" }],
    ),
    expected,
  );
});

test("a later paste does not replace an already placed image token", () => {
  const first = "![one.png](cowboy-att:image-1)\n ";
  const tokenEnd = first.indexOf(")") + 1;
  const edit = inlineImagePasteInsertion(
    first,
    0,
    first.length,
    [{ id: "image-2", name: "two.png" }],
  );
  assertEquals(edit.from, tokenEnd);
  assertEquals(edit.to, tokenEnd);
  const next = first.slice(0, edit.from) + edit.insert + first.slice(edit.to);
  assertEquals(next.includes("cowboy-att:image-1"), true);
  assertEquals(next.includes("matrix-att:image-2"), true);
});

test("a batch paste fills one image row instead of one row per picture", () => {
  const edit = inlineImageInsertion("", 0, 0, [
    { id: "image-1", name: "one.png" },
    { id: "image-2", name: "two.png" },
  ]);
  assertEquals(
    edit.insert,
    "![one.png](matrix-att:image-1)![two.png](matrix-att:image-2)\n ",
  );
});

test("a second paste joins the existing image row and reuses its landing line", () => {
  const first = "![one.png](cowboy-att:image-1)\n ";
  // The caret rests at the end of the landing line after the first paste.
  const edit = inlineImageInsertion(first, first.length, first.length, [
    { id: "image-2", name: "two.png" },
  ]);
  const next = first.slice(0, edit.from) + edit.insert + first.slice(edit.to);
  assertEquals(
    next,
    "![one.png](cowboy-att:image-1)![two.png](matrix-att:image-2)\n ",
  );
  assertEquals(edit.caret, next.length);
});

test("an image row still gains a landing line when it has none", () => {
  const row = "![one.png](cowboy-att:image-1)";
  const edit = inlineImageInsertion(row, row.length, row.length, [
    { id: "image-2", name: "two.png" },
  ]);
  const next = row.slice(0, edit.from) + edit.insert + row.slice(edit.to);
  assertEquals(
    next,
    "![one.png](cowboy-att:image-1)![two.png](matrix-att:image-2)\n ",
  );
  assertEquals(edit.caret, next.length);
});

test("a paste onto prose still opens its own image row", () => {
  const edit = inlineImageInsertion("notes", 5, 5, [
    { id: "image-1", name: "one.png" },
  ]);
  assertEquals(edit.insert, "\n![one.png](matrix-att:image-1)\n ");
});

test("an image row is every line that holds only image tokens", () => {
  assertEquals(isImageOnlyLine("![a](cowboy-att:1)"), true);
  assertEquals(isImageOnlyLine("![a](cowboy-att:1)![b](cowboy-att:2)"), true);
  assertEquals(isImageOnlyLine("look ![a](cowboy-att:1)"), false);
  assertEquals(isImageOnlyLine(" "), false);
});

test("image deletion removes the insertion line breaks", () => {
  assertEquals(imageDeletionRange(0, 14, 25), { from: 0, to: 15 });
  assertEquals(imageDeletionRange(7, 21, 30), { from: 6, to: 22 });
});

test("image decorations stay an inline token replace without a presentation branch", async () => {
  const source = await readFile(new URL("./inlineImages.ts", import.meta.url), "utf8");
  assertEquals(source.includes("block: true"), false);
  assertEquals(source.includes("side: 1"), false);
  assertEquals(source.includes("Decoration.replace({"), true);
  assertEquals(source.includes("atomicRanges"), true);
  assertEquals(source.includes('userSelect: "none"'), true);
  assertEquals(source.includes('widget.contentEditable = "false"'), true);
  assertEquals(source.includes("createInlineImageField"), false);
  assertEquals(source.includes("touchInlineImageField"), false);
  assertEquals(source.includes("tr.reconfigured"), false);
  assertEquals(source.includes("inlineImagePresentation"), false);
});

function attachment(id: string): Attachment {
  return {
    id, name: "Fixture", mimeType: "image/png", isImage: true,
    previewUrl: `data:image/png;base64,${id}`,
    block: { type: "image", data: id, mimeType: "image/png" },
  };
}

test("100 delete, Undo and Redo cycles release each retired editor's image ownership", () => {
  const extensions = [inlineImageField, history({ minDepth: 4 })];
  let state = EditorState.create({ extensions });
  const run = (command: StateCommand): boolean =>
    command({ state, dispatch: (transaction) => { state = transaction.state; } });
  const isolate = isolateHistory.of("full");
  for (let cycle = 0; cycle < 100; cycle++) {
    const image = attachment(`image-${cycle}`);
    const token = `![Fixture](cowboy-att:${image.id})`;
    state = state.update({
      changes: { from: 0, insert: token },
      effects: insertInlineAttachments([image]),
      annotations: isolate,
    }).state;
    assertStrictEquals(getInlineAttachment(state, image.id), image);
    assertEquals(getInlineAttachment(EditorState.create({ doc: token, extensions }), image.id), undefined);
    state = state.update({ changes: { from: 0, to: token.length }, annotations: isolate }).state;
    assertEquals(getInlineAttachment(state, image.id), undefined);
    assertEquals(run(undo), true);
    assertStrictEquals(getInlineAttachment(state, image.id), image);
    assertEquals(run(redo), true);
    assertEquals(getInlineAttachment(state, image.id), undefined);
  }
  assertEquals(undoDepth(state) <= 24, true);
  while (run(undo)) {
    assertEquals(state.doc.toString().includes("cowboy-att:image-0)"), false);
    assertEquals(getInlineAttachment(state, "image-0"), undefined);
  }
});

test("encoding that finishes while the token is deleted updates its existing Undo entry", () => {
  const image = attachment("late");
  const pending = { ...image, block: { ...image.block, data: "" }, pending: true };
  const isolate = isolateHistory.of("full");
  const token = "![Fixture](cowboy-att:late)";
  let state = EditorState.create({ extensions: [inlineImageField, history()] }).update({
    changes: { from: 0, insert: token },
    effects: insertInlineAttachments([pending]),
    annotations: isolate,
  }).state;
  state = state.update({ changes: { from: 0, to: token.length }, annotations: isolate }).state;
  finishInlineImageEncoding([pending], [image]);
  assertEquals(getInlineAttachment(state, image.id), undefined);
  assertEquals(undo({ state, dispatch: (transaction) => { state = transaction.state; } }), true);
  assertEquals(state.doc.toString(), token);
  assertStrictEquals(getInlineAttachment(state, image.id), image);
});

test("completed pasted blobs release after every mounted consumer retires", async () => {
  for (let cycle = 0; cycle < 100; cycle++) {
    const pending = pendingImageAttachment(new File(["preview"], "fixture.png", { type: "image/png" }));
    const source = pending.previewUrl!;
    const releaseThumbnail = retainPendingImageUrl(source)!;
    const releaseLightbox = retainPendingImageUrl(source)!;
    try {
      finishInlineImageEncoding([pending], [attachment(pending.id)]);
      releaseThumbnail();
      releaseThumbnail();
      assertEquals(await (await fetch(source)).text(), "preview");
    } finally {
      releaseThumbnail();
      releaseLightbox();
    }
    assertEquals(await fetch(source).then(() => true, () => false), false);
  }
});

test("image deletion maps carets before, inside, and after the removed block", () => {
  const from = 6;
  const to = 20;
  assertEquals(mapImageDeletionPosition(5, from, to), 5);
  assertEquals(mapImageDeletionPosition(from, from, to), from);
  assertEquals(mapImageDeletionPosition(12, from, to), from);
  assertEquals(mapImageDeletionPosition(to, from, to), from);
  assertEquals(mapImageDeletionPosition(to + 5, from, to), from + 5);
});
