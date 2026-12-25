import { test } from "bun:test";
import { assertEquals } from "../../../tools/test-assert.ts";
import {
  type ClipboardAvailability,
  createClipboardPort,
  createPasteProbe,
  hasNativeClipboardBridge,
  nativeClipboardPort,
  webClipboardPort,
} from "./clipboardPort.ts";

test("clipboard port picks native only when a pasteboard bridge exists", () => {
  assertEquals(hasNativeClipboardBridge({}), false);
  assertEquals(
    hasNativeClipboardBridge({ __cowboyReadClipboard: () => Promise.resolve("") }),
    true,
  );
  assertEquals(createClipboardPort().surface, "web");
});

test("web clipboard port offers Paste without probing the pasteboard", async () => {
  const previous = globalThis.navigator;
  Object.defineProperty(globalThis, "navigator", {
    configurable: true,
    value: {
      clipboard: {
        readText: () => Promise.resolve("from-web"),
      },
    },
  });
  try {
    const port = webClipboardPort();
    assertEquals(port.surface, "web");
    assertEquals(await port.status(), {
      surface: "web",
      pasteAvailable: true,
      stageImagesFirst: false,
      imageCount: 0,
    });
    assertEquals(await port.read(), { text: "from-web", files: [] });
  } finally {
    Object.defineProperty(globalThis, "navigator", {
      configurable: true,
      value: previous,
    });
  }
});

const IMAGE: ClipboardAvailability = {
  surface: "native",
  pasteAvailable: true,
  stageImagesFirst: true,
  imageCount: 1,
};

test("offering Paste in the native shell does not ask the pasteboard", () => {
  const root = globalThis as Record<string, unknown>;
  let asked = 0;
  const ask = () => {
    asked += 1;
    return Promise.resolve({});
  };
  root["__matrixClipboardImageStatus"] = ask;
  root["__matrixReadClipboardImages"] = ask;
  root["__matrixReadClipboard"] = ask;
  try {
    assertEquals(nativeClipboardPort().offersPaste(), true);
    createPasteProbe(nativeClipboardPort());
    assertEquals(asked, 0);
  } finally {
    delete root["__matrixClipboardImageStatus"];
    delete root["__matrixReadClipboardImages"];
    delete root["__matrixReadClipboard"];
  }
});

test("a press asks once and has the answer when the finger lifts", async () => {
  let asked = 0;
  const probe = createPasteProbe({
    status: () => {
      asked += 1;
      return Promise.resolve(IMAGE);
    },
  });
  probe.start();
  await Promise.resolve();
  await Promise.resolve();
  // Synchronous: the placeholder must be staged inside the originating tap.
  assertEquals(probe.take(), IMAGE);
  assertEquals(asked, 1);
});

test("a slow answer, and a press without a finger, are waited for", async () => {
  let asked = 0;
  let answer: (value: ClipboardAvailability) => void = () => {};
  const probe = createPasteProbe({
    status: () => {
      asked += 1;
      return new Promise((resolve) => {
        answer = resolve;
      });
    },
  });
  probe.start();
  const slow = probe.take();
  assertEquals(slow instanceof Promise, true);
  answer(IMAGE);
  assertEquals(await slow, IMAGE);
  const click = probe.take();
  answer(IMAGE);
  assertEquals(await click, IMAGE);
  assertEquals(asked, 2);
});

test("a cancelled press leaves no answer for the next one", async () => {
  const answers = [IMAGE, { ...IMAGE, stageImagesFirst: false, imageCount: 0 }];
  const probe = createPasteProbe({ status: () => Promise.resolve(answers.shift()!) });
  probe.start();
  await Promise.resolve();
  probe.cancel();
  assertEquals((await probe.take()).stageImagesFirst, false);
});
