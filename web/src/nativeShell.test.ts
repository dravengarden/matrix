import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import {
  nativeClipboardImageFiles,
  nativeClipboardImageStatus,
  nativeClipboardPasteAvailable,
  readNativeClipboardImageOutcome,
  readNativeClipboardImages,
  readNativeClipboardText,
  supportsNativeClipboardImages,
} from "./nativeShell.ts";

test("native clipboard image payloads become ordinary image Files", async () => {
  const files = nativeClipboardImageFiles({
    changeCount: 7,
    images: [
      {
        name: "screenshot.png",
        mimeType: "image/png",
        data: btoa("png-bytes"),
      },
      { name: "not-an-image.txt", mimeType: "text/plain", data: btoa("no") },
      { name: "broken.png", mimeType: "image/png", data: "%%%" },
    ],
  });

  assertEquals(files.length, 1);
  assertEquals(files[0]?.name, "screenshot.png");
  assertEquals(files[0]?.type, "image/png");
  assertEquals(await files[0]?.text(), "png-bytes");
});

test("native image read outcome distinguishes empty and malformed replies", async () => {
  const root = globalThis as typeof globalThis & {
    __cowboyReadClipboardImages?: () => Promise<unknown>;
  };
  const previousRead = root.__cowboyReadClipboardImages;
  try {
    root.__cowboyReadClipboardImages = () =>
      Promise.resolve({ images: [], changeCount: 11 });
    assertEquals(await readNativeClipboardImageOutcome(), {
      files: [],
      payloadCount: 0,
      changeCount: 11,
      state: "empty",
    });

    root.__cowboyReadClipboardImages = () =>
      Promise.resolve({ images: [{ mimeType: "image/png", data: "%%%" }] });
    const malformed = await readNativeClipboardImageOutcome();
    assertEquals(malformed.files, []);
    assertEquals(malformed.payloadCount, 1);
    assertEquals(malformed.state, "invalid_payload");

    root.__cowboyReadClipboardImages = () =>
      Promise.reject(new Error("denied"));
    assertEquals(
      (await readNativeClipboardImageOutcome()).state,
      "bridge_error",
    );
  } finally {
    if (previousRead === undefined) delete root.__cowboyReadClipboardImages;
    else root.__cowboyReadClipboardImages = previousRead;
  }
});

test("image paste stays disabled without both native clipboard bridges", () => {
  assertEquals(supportsNativeClipboardImages(), false);
});

test("image status probes metadata without reading clipboard payloads", async () => {
  const root = globalThis as typeof globalThis & {
    __cowboyReadClipboard?: () => Promise<unknown>;
    __cowboyClipboardImageStatus?: () => Promise<unknown>;
    __cowboyReadClipboardImages?: () => Promise<unknown>;
  };
  const previousTextRead = root.__cowboyReadClipboard;
  const previousStatus = root.__cowboyClipboardImageStatus;
  const previousRead = root.__cowboyReadClipboardImages;
  let payloadReads = 0;
  root.__cowboyClipboardImageStatus = () =>
    Promise.resolve({
      hasImages: true,
      hasText: true,
      imageCount: 2,
      changeCount: 9,
    });
  root.__cowboyReadClipboard = () => {
    payloadReads += 1;
    return Promise.resolve("clipboard text");
  };
  root.__cowboyReadClipboardImages = () => {
    payloadReads += 1;
    return Promise.resolve({
      images: [{
        name: "clipboard.png",
        mimeType: "image/png",
        data: btoa("image"),
      }],
    });
  };

  try {
    assertEquals(supportsNativeClipboardImages(), true);
    assertEquals(await nativeClipboardImageStatus(), {
      supported: true,
      hasImages: true,
      hasText: true,
      canReadText: true,
      textAvailabilityKnown: true,
      imageCount: 2,
      changeCount: 9,
    });
    assertEquals(payloadReads, 0);
    assertEquals(await readNativeClipboardText(), "clipboard text");
    assertEquals(payloadReads, 1);
    assertEquals((await readNativeClipboardImages()).length, 1);
    assertEquals(payloadReads, 2);
  } finally {
    if (previousTextRead === undefined) {
      delete root.__cowboyReadClipboard;
    } else {
      root.__cowboyReadClipboard = previousTextRead;
    }
    if (previousStatus === undefined) {
      delete root.__cowboyClipboardImageStatus;
    } else {
      root.__cowboyClipboardImageStatus = previousStatus;
    }
    if (previousRead === undefined) {
      delete root.__cowboyReadClipboardImages;
    } else {
      root.__cowboyReadClipboardImages = previousRead;
    }
  }
});

test("legacy native image status defaults an available clipboard to one image", async () => {
  const root = globalThis as typeof globalThis & {
    __cowboyClipboardImageStatus?: () => Promise<unknown>;
    __cowboyReadClipboardImages?: () => Promise<unknown>;
  };
  const previousStatus = root.__cowboyClipboardImageStatus;
  const previousRead = root.__cowboyReadClipboardImages;
  root.__cowboyClipboardImageStatus = () =>
    Promise.resolve({ hasImages: true, changeCount: 3 });
  root.__cowboyReadClipboardImages = () => Promise.resolve({ images: [] });
  try {
    assertEquals(await nativeClipboardImageStatus(), {
      supported: true,
      hasImages: true,
      hasText: false,
      canReadText: false,
      textAvailabilityKnown: true,
      imageCount: 1,
      changeCount: 3,
    });
  } finally {
    if (previousStatus === undefined) delete root.__cowboyClipboardImageStatus;
    else root.__cowboyClipboardImageStatus = previousStatus;
    if (previousRead === undefined) delete root.__cowboyReadClipboardImages;
    else root.__cowboyReadClipboardImages = previousRead;
  }
});

test("legacy native shells keep explicit text Paste available", async () => {
  const root = globalThis as typeof globalThis & {
    __cowboyReadClipboard?: () => Promise<unknown>;
    __cowboyClipboardImageStatus?: () => Promise<unknown>;
    __cowboyReadClipboardImages?: () => Promise<unknown>;
  };
  const previousTextRead = root.__cowboyReadClipboard;
  const previousStatus = root.__cowboyClipboardImageStatus;
  const previousImageRead = root.__cowboyReadClipboardImages;
  root.__cowboyReadClipboard = () => Promise.resolve("legacy text");
  root.__cowboyClipboardImageStatus = () =>
    Promise.resolve({ hasImages: false, imageCount: 0, changeCount: 4 });
  root.__cowboyReadClipboardImages = () => Promise.resolve({ images: [] });
  try {
    const status = await nativeClipboardImageStatus();
    assertEquals(status, {
      supported: true,
      hasImages: false,
      hasText: false,
      canReadText: true,
      textAvailabilityKnown: false,
      imageCount: 0,
      changeCount: 4,
    });
    assertEquals(nativeClipboardPasteAvailable(status), true);
    assertEquals(await readNativeClipboardText(), "legacy text");
  } finally {
    if (previousTextRead === undefined) delete root.__cowboyReadClipboard;
    else root.__cowboyReadClipboard = previousTextRead;
    if (previousStatus === undefined) delete root.__cowboyClipboardImageStatus;
    else root.__cowboyClipboardImageStatus = previousStatus;
    if (previousImageRead === undefined) {
      delete root.__cowboyReadClipboardImages;
    } else root.__cowboyReadClipboardImages = previousImageRead;
  }
});

test("current native shell disables Paste for a known empty clipboard", async () => {
  const root = globalThis as typeof globalThis & {
    __cowboyReadClipboard?: () => Promise<unknown>;
    __cowboyClipboardImageStatus?: () => Promise<unknown>;
    __cowboyReadClipboardImages?: () => Promise<unknown>;
  };
  const previousTextRead = root.__cowboyReadClipboard;
  const previousStatus = root.__cowboyClipboardImageStatus;
  const previousImageRead = root.__cowboyReadClipboardImages;
  root.__cowboyReadClipboard = () => Promise.resolve("");
  root.__cowboyClipboardImageStatus = () =>
    Promise.resolve({
      hasImages: false,
      hasText: false,
      imageCount: 0,
      changeCount: 5,
    });
  root.__cowboyReadClipboardImages = () => Promise.resolve({ images: [] });
  try {
    const status = await nativeClipboardImageStatus();
    assertEquals(status.textAvailabilityKnown, true);
    assertEquals(status.canReadText, true);
    assertEquals(nativeClipboardPasteAvailable(status), false);
  } finally {
    if (previousTextRead === undefined) delete root.__cowboyReadClipboard;
    else root.__cowboyReadClipboard = previousTextRead;
    if (previousStatus === undefined) delete root.__cowboyClipboardImageStatus;
    else root.__cowboyClipboardImageStatus = previousStatus;
    if (previousImageRead === undefined) {
      delete root.__cowboyReadClipboardImages;
    } else root.__cowboyReadClipboardImages = previousImageRead;
  }
});

test("canonical __matrix native clipboard globals work and take precedence over legacy globals", async () => {
  const root = globalThis as typeof globalThis & {
    __matrixReadClipboard?: () => Promise<unknown>;
    __matrixClipboardImageStatus?: () => Promise<unknown>;
    __matrixReadClipboardImages?: () => Promise<unknown>;
  };
  root.__matrixReadClipboard = () => Promise.resolve("matrix text");
  root.__matrixClipboardImageStatus = () =>
    Promise.resolve({
      hasImages: true,
      hasText: true,
      imageCount: 1,
      changeCount: 42,
    });
  root.__matrixReadClipboardImages = () =>
    Promise.resolve({
      changeCount: 42,
      images: [{ name: "m.png", mimeType: "image/png", data: btoa("matrix-img") }],
    });
  try {
    assertEquals(supportsNativeClipboardImages(), true);
    assertEquals(await readNativeClipboardText(), "matrix text");
    const status = await nativeClipboardImageStatus();
    assertEquals(status.changeCount, 42);
    assertEquals(status.imageCount, 1);
    const images = await readNativeClipboardImages();
    assertEquals(images.length, 1);
    assertEquals(images[0]?.name, "m.png");
  } finally {
    delete root.__matrixReadClipboard;
    delete root.__matrixClipboardImageStatus;
    delete root.__matrixReadClipboardImages;
  }
});
