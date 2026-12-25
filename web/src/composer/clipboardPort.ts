// Product clipboard port. The composer dock never asks "are we native?".
// It asks a port: can I offer Paste, and what do I get when the user taps?
//
//   native  — WKWebView pasteboard bridges (status without reading payload)
//   web     — navigator.clipboard after a user gesture (Safari / PWA)
//
// Offering Paste means the API exists; emptiness is discovered on the tap.
// `status()` may run only for a press on Paste: the native shell asks
// UIPasteboard on the app's main thread. The keyboard, touches and painting
// stand still until it answers, and repeated questions queue up behind it.

import { readNativeFunction } from "../nativeBridge";
import {
  nativeClipboardImageStatus,
  nativeClipboardPasteAvailable,
  readNativeClipboardImageOutcome,
  readNativeClipboardText,
  supportsNativeClipboardImages,
} from "../nativeShell";
import { readWebClipboard, supportsWebClipboardRead } from "./webClipboard";

export type ClipboardSurface = "native" | "web";

export interface ClipboardAvailability {
  surface: ClipboardSurface;
  pasteAvailable: boolean;
  /** True when the next tap should stage image placeholders first. */
  stageImagesFirst: boolean;
  imageCount: number;
}

export interface ClipboardContents {
  text: string;
  files: File[];
}

export interface ClipboardPort {
  readonly surface: ClipboardSurface;
  /** Whether Paste can work here at all. Never touches the pasteboard. */
  offersPaste(): boolean;
  status(): Promise<ClipboardAvailability>;
  read(): Promise<ClipboardContents>;
}

export function hasNativeClipboardBridge(
  root: {
    __matrixReadClipboard?: unknown;
    __matrixClipboardImageStatus?: unknown;
    __matrixReadClipboardImages?: unknown;
    __cowboyReadClipboard?: unknown;
    __cowboyClipboardImageStatus?: unknown;
    __cowboyReadClipboardImages?: unknown;
  } = globalThis as Record<string, unknown>,
): boolean {
  const host = root as Record<string, unknown>;
  return readNativeFunction("__matrixReadClipboard", "__cowboyReadClipboard", host) !== undefined ||
    (readNativeFunction("__matrixClipboardImageStatus", "__cowboyClipboardImageStatus", host) !==
        undefined &&
      readNativeFunction("__matrixReadClipboardImages", "__cowboyReadClipboardImages", host) !==
        undefined);
}

export function createClipboardPort(): ClipboardPort {
  return hasNativeClipboardBridge() ? nativeClipboardPort() : webClipboardPort();
}

export function nativeClipboardPort(): ClipboardPort {
  return {
    surface: "native",
    offersPaste: () => true,
    async status() {
      const status = await nativeClipboardImageStatus();
      return {
        surface: "native",
        pasteAvailable: nativeClipboardPasteAvailable(status),
        stageImagesFirst: status.hasImages,
        imageCount: status.imageCount,
      };
    },
    async read() {
      if (supportsNativeClipboardImages()) {
        const images = await readNativeClipboardImageOutcome();
        if (images.files.length > 0) {
          return { text: "", files: images.files };
        }
      }
      return { text: await readNativeClipboardText(), files: [] };
    },
  };
}

export function webClipboardPort(): ClipboardPort {
  return {
    surface: "web",
    offersPaste: supportsWebClipboardRead,
    async status() {
      const available = supportsWebClipboardRead();
      return {
        surface: "web",
        pasteAvailable: available,
        stageImagesFirst: false,
        imageCount: 0,
      };
    },
    read: () => readWebClipboard(),
  };
}

/** One question about the pasteboard for one press on Paste. */
export interface PasteProbe {
  /** Ask at finger-down, so the answer is usually there at finger-up. */
  start(): void;
  cancel(): void;
  /** The answer of this press, at once when it is already known. */
  take(): ClipboardAvailability | Promise<ClipboardAvailability>;
}

export function createPasteProbe(port: Pick<ClipboardPort, "status">): PasteProbe {
  let current: { answer: Promise<ClipboardAvailability>; known?: ClipboardAvailability } | null =
    null;
  const start = (): NonNullable<typeof current> => {
    const probe: NonNullable<typeof current> = { answer: port.status() };
    probe.answer.then(
      (known) => {
        probe.known = known;
      },
      () => {
        // Whoever takes this answer sees the failure.
      },
    );
    current = probe;
    return probe;
  };
  return {
    start: () => void start(),
    cancel: () => {
      current = null;
    },
    take() {
      const probe = current ?? start();
      current = null;
      return probe.known ?? probe.answer;
    },
  };
}
