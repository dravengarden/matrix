import { test } from "bun:test";
import { assertEquals, assertStrictEquals } from "../../tools/test-assert.ts";
import {
  ATTACHMENT_TOKEN_SCHEME,
  attachmentDisplayParts,
  type Attachment,
  blocksToAttachments,
  clipboardFiles,
  containsAttachmentToken,
  fileToAttachment,
  formatAttachmentToken,
  imageBlockPreviewUrl,
  isAttachmentTokenUrl,
  LEGACY_ATTACHMENT_TOKEN_SCHEME,
  pendingClipboardImageAttachment,
  IMG_TOKEN_RE,
  isLoadablePreviewUrl,
  promoteUnplacedImageTokens,
  reconcileDeletedInlineImages,
  settlePendingAttachments,
  dropOrphanImageTokens,
  stripImageTokens,
} from "./attachments.ts";

function setRasterMock(name: string, value: unknown): () => void {
  const previous = Object.getOwnPropertyDescriptor(globalThis, name);
  Object.defineProperty(globalThis, name, { configurable: true, writable: true, value });
  return () => {
    if (previous) Object.defineProperty(globalThis, name, previous);
    else Reflect.deleteProperty(globalThis, name);
  };
}

test("encoding retires the detached resize canvas after producing the exact raster", async () => {
  const canvas = {
    width: 1,
    height: 1,
    getContext: () => ({ drawImage() {} }),
    toDataURL: () => "data:image/jpeg;base64,eA==",
  };
  let closed = 0;
  const restoreDocument = setRasterMock("document", { createElement: () => canvas });
  const restoreDecoder = setRasterMock("createImageBitmap", async () => ({
    width: 1024,
    height: 1024,
    close: () => { closed++; },
  }));
  try {
    const encoded = await fileToAttachment(new File(["png"], "fixture.png", { type: "image/png" }), "resize");
    assertEquals(encoded.block, { type: "image", data: "eA==", mimeType: "image/jpeg" });
    assertEquals(closed, 1);
    assertEquals(canvas.width * canvas.height, 0);
  } finally {
    restoreDecoder();
    restoreDocument();
  }
});

test("a bitmap that arrives after resize timeout is closed while the fallback bytes remain exact", async () => {
  const originalTimeout = globalThis.setTimeout;
  const bitmap = Promise.withResolvers<{ close: () => void }>();
  let closed = 0;
  const restoreTimer = setRasterMock("setTimeout", (callback: () => void, delay: number) =>
    originalTimeout(callback, delay === 4000 ? 0 : delay)
  );
  const restoreDecoder = setRasterMock("createImageBitmap", () => bitmap.promise);
  const restoreReader = setRasterMock("FileReader", class {
    result = "data:image/png;base64,eA==";
    onload: (() => void) | undefined;
    readAsDataURL() { this.onload?.(); }
  });
  try {
    const fallback = await fileToAttachment(new File(["x"], "fixture.png", { type: "image/png" }), "late");
    assertEquals(fallback.block, { type: "image", data: "eA==", mimeType: "image/png" });
    bitmap.resolve({ close: () => { closed++; } });
    await bitmap.promise;
    assertEquals(closed, 1);
  } finally {
    restoreReader();
    restoreDecoder();
    restoreTimer();
  }
});

test("native clipboard placeholders reserve image ids without fake bytes", () => {
  const pending = pendingClipboardImageAttachment(1, "clipboard-two");
  assertEquals(pending, {
    id: "clipboard-two",
    name: "pasted-image-2.png",
    mimeType: "image/png",
    isImage: true,
    block: { type: "image", data: "", mimeType: "image/png" },
    pending: true,
  });
});

test("clipboard files include iOS item-only images without duplicates", () => {
  const direct = new File(["direct"], "direct.png", { type: "image/png" });
  const itemOnly = new File(["item"], "item.png", { type: "image/png" });
  const clipboard = {
    files: [direct],
    items: [
      { kind: "file", getAsFile: () => direct },
      { kind: "file", getAsFile: () => itemOnly },
      { kind: "string", getAsFile: () => null },
    ],
  } as unknown as Pick<DataTransfer, "files" | "items">;
  assertEquals(clipboardFiles(clipboard), [direct, itemOnly]);
});

test("clipboard files dedupe Chromium's distinct wrappers", () => {
  const direct = new File(["same bytes"], "image.png", {
    type: "image/png",
    lastModified: 123,
  });
  const itemWrapper = new File(["same bytes"], "image.png", {
    type: "image/png",
    lastModified: 123,
  });
  const clipboard = {
    files: [direct],
    items: [{ kind: "file", getAsFile: () => itemWrapper }],
  } as unknown as Pick<DataTransfer, "files" | "items">;

  assertEquals(clipboardFiles(clipboard), [direct]);
});

test("clipboard files dedupe parallel Chromium wrappers with divergent metadata", () => {
  const direct = new File(["same bytes"], "Screenshot 2026-08-20.png", {
    type: "image/png",
    lastModified: 123,
  });
  const itemWrapper = new File(["same bytes"], "image.png", {
    type: "image/png",
    lastModified: 0,
  });
  const clipboard = {
    files: [direct],
    items: [{ kind: "file", getAsFile: () => itemWrapper }],
  } as unknown as Pick<DataTransfer, "files" | "items">;

  assertEquals(clipboardFiles(clipboard), [direct]);
});

test("clipboard files preserve multiple equal-metadata files", () => {
  const file = (): File =>
    new File(["same bytes"], "image.png", {
      type: "image/png",
      lastModified: 123,
    });
  const direct = [file(), file()];
  const clipboard = {
    files: direct,
    items: [
      { kind: "file", getAsFile: file },
      { kind: "file", getAsFile: file },
    ],
  } as unknown as Pick<DataTransfer, "files" | "items">;

  assertEquals(clipboardFiles(clipboard), direct);
});

function attachment(id: string, isImage: boolean): Attachment {
  return {
    id,
    name: `${id}.png`,
    mimeType: isImage ? "image/png" : "text/plain",
    isImage,
    block: { type: isImage ? "image" : "resource" },
  };
}

test("settling one image paste batch preserves newer pending images", () => {
  const firstPending = { ...attachment("first", true), pending: true };
  const secondPending = { ...attachment("second", true), pending: true };
  const firstCompleted = attachment("first", true);
  const existing = attachment("existing", false);

  assertEquals(
    settlePendingAttachments(
      [existing, firstPending, secondPending],
      [firstPending],
      [firstCompleted],
    ),
    [existing, firstCompleted, secondPending],
  );
});

test("deleted inline tokens remove only their image attachments", () => {
  const inline = attachment("inline", true);
  const gallery = attachment("gallery", true);
  const file = attachment("file", false);
  const previous = "before\n![shot](cowboy-att:inline)\nafter";

  assertEquals(
    reconcileDeletedInlineImages(previous, "before\nafter", [inline, gallery, file]),
    [gallery, file],
  );
});

test("undo restores exact deleted image bytes from the editor's attachment lookup", () => {
  const inline = attachment("inline", true);
  const token = "![shot](cowboy-att:inline)";

  const deleted = reconcileDeletedInlineImages(token, "", [inline]);
  assertEquals(deleted, []);
  assertEquals(
    reconcileDeletedInlineImages(
      "",
      token,
      deleted,
      (id) => id === inline.id ? inline : undefined,
    ),
    [inline],
  );
});

test("an image attachment remains while any matching token remains", () => {
  const inline = attachment("inline", true);
  const previous = "![one](cowboy-att:inline)\n![two](cowboy-att:inline)";
  const next = "![two](cowboy-att:inline)";

  const attachments = [inline];
  assertStrictEquals(
    reconcileDeletedInlineImages(previous, next, attachments),
    attachments,
  );
});

test("ordinary text input preserves attachment state identity", () => {
  const attachments = [attachment("file", false)];
  assertStrictEquals(
    reconcileDeletedInlineImages("hello", "hello!", attachments),
    attachments,
  );
});

test("legacy unplaced images regain deterministic inline positions", () => {
  const placed = attachment("placed", true);
  const legacy = attachment("legacy", true);
  const file = attachment("notes", false);
  assertEquals(
    promoteUnplacedImageTokens(
      "before\n![placed.png](cowboy-att:placed)\nafter",
      [placed, legacy, file],
    ),
    "before\n![placed.png](cowboy-att:placed)\nafter\n" +
      "![legacy.png](matrix-att:legacy)\n",
  );
});

test("local message display keeps image bytes at their inline position", () => {
  const image = attachment("shot", true);
  image.previewUrl = "data:image/png;base64,c2hvdA==";
  const file = attachment("notes", false);

  assertEquals(
    attachmentDisplayParts(
      "before\n![image.png](cowboy-att:shot)\nafter",
      [image, file],
    ),
    [
      { type: "text", text: "before\n" },
      { type: "attachment", attachment: image },
      { type: "text", text: "\nafter" },
      { type: "attachment", attachment: file },
    ],
  );
});

test("stripImageTokens hides cowboy-att source even after a prior global scan", () => {
  const token =
    "![pasted-image-1.png](cowboy-att:att-f6da137a-d97f-4f24-bcfd-36945ab21a3d)";
  IMG_TOKEN_RE.lastIndex = token.length;
  assertEquals(
    stripImageTokens(`${token}\n移动端这里没有触发 Obsidian 的渲染吧？`),
    "\n移动端这里没有触发 Obsidian 的渲染吧？",
  );
});

test("dropOrphanImageTokens changes nothing but the orphaned token", () => {
  const kept = "![k](cowboy-att:kept)";
  const code = `def f():\n    return  1   # runs  of spaces\n${kept}  end`;
  assertEquals(dropOrphanImageTokens(code, new Set(["kept"])), code);
  assertEquals(
    dropOrphanImageTokens(`a  b ![x](cowboy-att:gone) c  d ${kept}`, new Set(["kept"])),
    `a  b c  d ${kept}`,
  );
  assertEquals(dropOrphanImageTokens("![x](cowboy-att:gone)\n  next", new Set()), "\n  next");
  assertEquals(
    dropOrphanImageTokens("![x](cowboy-att:g1) ![y](cowboy-att:g2) tail", new Set()),
    " tail",
  );
});

test("empty and cowboy-att preview URLs are not loadable", () => {
  assertEquals(isLoadablePreviewUrl(undefined), false);
  assertEquals(isLoadablePreviewUrl(""), false);
  assertEquals(isLoadablePreviewUrl("cowboy-att:att-1"), false);
  assertEquals(isLoadablePreviewUrl("data:image/png;base64,"), false);
  assertEquals(isLoadablePreviewUrl("data:image/heic;base64,AAAA"), false);
  assertEquals(isLoadablePreviewUrl("data:image/png;base64,c2hvdA=="), true);
  assertEquals(isLoadablePreviewUrl("/api/artifacts/ab.jpg"), true);
});

test("history-externalized image blocks keep the artifact URL", () => {
  assertEquals(
    imageBlockPreviewUrl(
      { type: "image", url: "/api/artifacts/ab.jpg", mimeType: "image/jpeg" },
      "image/jpeg",
    ),
    "/api/artifacts/ab.jpg",
  );
  assertEquals(
    imageBlockPreviewUrl(
      { type: "image", data: "", mimeType: "image/png" },
      "image/png",
    ),
    undefined,
  );
  const restored = blocksToAttachments(
    [{ type: "image", url: "/api/artifacts/ab.jpg", mimeType: "image/jpeg" }],
    "![shot](cowboy-att:att-1)",
  );
  assertEquals(restored[0]?.id, "att-1");
  assertEquals(restored[0]?.previewUrl, "/api/artifacts/ab.jpg");
});

test("local attachment-only messages render the attachment, not fallback text", () => {
  const image = attachment("shot", true);
  image.previewUrl = "data:image/png;base64,c2hvdA==";

  assertEquals(attachmentDisplayParts("", [image]), [
    { type: "attachment", attachment: image },
  ]);
});

test("canonical matrix-att and legacy attachment markers both parse, strip, clean, and render while new markers emit matrix-att", () => {
  const canonicalUrl = `${ATTACHMENT_TOKEN_SCHEME}a1`;
  const legacyUrl = `${LEGACY_ATTACHMENT_TOKEN_SCHEME}a2`;
  const canonicalToken = formatAttachmentToken("first.png", "a1");
  const legacyToken = `![second.png](${legacyUrl})`;

  assertEquals(canonicalToken, "![first.png](matrix-att:a1)");
  assertEquals(isAttachmentTokenUrl(canonicalUrl), true);
  assertEquals(isAttachmentTokenUrl(legacyUrl), true);
  assertEquals(isAttachmentTokenUrl("https://example.com/a.png"), false);
  assertEquals(isLoadablePreviewUrl(canonicalUrl), false);
  assertEquals(isLoadablePreviewUrl(legacyUrl), false);
  assertEquals(containsAttachmentToken(`before ${canonicalToken}`), true);
  assertEquals(containsAttachmentToken(`before ${legacyToken}`), true);
  assertEquals(containsAttachmentToken("plain text"), false);

  const mixed = `top\n${canonicalToken}\nmid\n${legacyToken}\nend`;
  assertEquals(stripImageTokens(mixed), "top\n\nmid\n\nend");
  assertEquals(
    dropOrphanImageTokens(mixed, new Set(["a1"])),
    `top\n${canonicalToken}\nmid\n\nend`,
  );
  assertEquals(
    dropOrphanImageTokens(mixed, new Set(["a2"])),
    `top\n\nmid\n${legacyToken}\nend`,
  );

  const first = attachment("a1", true);
  const second = attachment("a2", true);
  assertEquals(attachmentDisplayParts(mixed, [first, second]), [
    { type: "text", text: "top\n" },
    { type: "attachment", attachment: first },
    { type: "text", text: "\nmid\n" },
    { type: "attachment", attachment: second },
    { type: "text", text: "\nend" },
  ]);
  assertEquals(
    reconcileDeletedInlineImages(mixed, `top\n${canonicalToken}\nmid\n\nend`, [first, second]).map(
      (a) => a.id,
    ),
    ["a1"],
  );
  assertEquals(
    promoteUnplacedImageTokens("note", [first]),
    "note\n![a1.png](matrix-att:a1)\n",
  );
});
