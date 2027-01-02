// Parts of the app that the first conversation does not need. They are asked
// for once it can be read, or at once when somebody wants one. A new phone then
// reads its text before it reads these.
import { useSyncExternalStore } from "react";
import { inBackground } from "./lazyParts";

const LOOK_MS = 250;
const LONGEST_WAIT_MS = 60_000;
/** Without a conversation there is no text to wait for. */
const NOTHING_OPENS_MS = 2000;
const LONGEST_PAUSE_MS = 30_000;
const pause = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));

async function screen(whole: boolean): Promise<void> {
  if (typeof document === "undefined") return;
  const started = Date.now();
  let shown = 0;
  while (Date.now() - started < LONGEST_WAIT_MS) {
    await pause(LOOK_MS);
    if (document.getElementById("app-splash") || document.querySelector("[data-boot-loading]")) continue;
    shown ||= Date.now();
    if (whole) {
      // The adapter says so while a conversation is on its way (next/gui/install.ts).
      if ((globalThis as { matrixOpening?: boolean }).matrixOpening) continue;
      // Raw text can be read, but its own formatter goes first.
      if (document.querySelector("[data-markdown-fallback]")) continue;
    }
    if (document.querySelector("[data-transcript-message-body]") || Date.now() - shown > NOTHING_OPENS_MS) return;
  }
}

let text: Promise<void> | undefined;
/** Resolves when the first conversation can be read. */
export const afterText = (): Promise<void> => text ??= screen(false);

let read: Promise<void> | undefined;
/** Resolves when nothing of the first conversation is missing any more. */
export const afterReading = (): Promise<void> => read ??= screen(true);

export interface LaterPart<T> {
  /** The part, once it is here. */
  readonly now: () => T | undefined;
  /** Waits for it, without asking. */
  readonly here: () => Promise<T>;
  /** Asks for it at once. */
  readonly want: () => void;
  /** The part, once it is here. Draws again when it arrives. */
  readonly use: () => T | undefined;
}

/** A pause that ends early when the device has a network again. */
const untilLine = (ms: number): Promise<void> => new Promise((resolve) => {
  const done = (): void => {
    clearTimeout(timer);
    globalThis.removeEventListener("online", done);
    resolve();
  };
  const timer = setTimeout(done, ms);
  globalThis.addEventListener("online", done);
});

/** A failed read is repeated with growing pauses for as long as the page lives,
 *  and at once when the network returns. */
export function laterPart<T>(load: () => Promise<T>, after: () => Promise<void> = afterReading, rest = untilLine): LaterPart<T> {
  let part: T | undefined;
  let asked = false;
  const arrived = Promise.withResolvers<T>();
  const listeners = new Set<() => void>();
  const ask = (later: boolean): void => {
    if (asked) return;
    asked = true;
    void (async () => {
      for (let ms = 1000; ; ms = Math.min(ms * 2, LONGEST_PAUSE_MS)) {
        try {
          part = await (later ? inBackground(load) : load());
          break;
        } catch {
          await rest(ms);
        }
      }
      arrived.resolve(part);
      for (const listener of listeners) listener();
    })();
  };
  void after().then(() => ask(true));
  const want = (): void => ask(false);
  const subscribe = (listener: () => void): (() => void) => {
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  };
  const now = (): T | undefined => part;
  return { now, want, here: () => arrived.promise, use: () => useSyncExternalStore(subscribe, now, now) };
}
