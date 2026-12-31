// The reading fonts (src/fonts.ts) come after the text. A page uses a font from
// its start or not at all: one that is not on this device yet is stored after
// the app, and the next page opens with it. So no text moves while it is read,
// and a Chinese font of 1.5 MB does not hold back the conversation. A font that
// is chosen in Settings comes at once.
import { afterReading } from "./later";
import { inAdvance } from "./lazyParts";

type Load = () => Promise<unknown>;
const LOOK_MS = 2000;
const LONGEST_PAUSE_MS = 60_000;
const pause = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));
const stored = (path: string): Promise<Response | undefined> => caches.match(path).catch(() => undefined);

/** Chinese faces are large. Only a device that shows Chinese text gets them. */
const chinese = (): boolean => [...document.querySelectorAll("[data-transcript-message-body]")]
  .some((text) => /\p{Script=Han}/u.test(text.textContent ?? ""));

async function until(ready: () => boolean | Promise<boolean>): Promise<void> {
  while (!await ready()) await pause(LOOK_MS);
}

/** The saved screen (src/bootSnapshot.ts) takes its fonts from the rules of the
 *  page. It has to open with this font too, and this page may not use it. */
function announce(css: string): void {
  const rules = document.createElement("style");
  rules.media = "not all";
  rules.textContent = css;
  document.head.append(rules);
}

let line = Promise.resolve();
async function store(load: Load, file: string): Promise<void> {
  await afterReading();
  await until(async () => Boolean(navigator.serviceWorker.controller && await stored("/")));
  if (file.includes("-chinese-")) await until(chinese);
  line = line.then(async () => {
    for (let ms = 1000; ; ms = Math.min(ms * 2, LONGEST_PAUSE_MS)) {
      try {
        const styles = await inAdvance(load);
        const answer = await fetch(`${file}?later`, { credentials: "omit" });
        if (!answer.ok) throw new Error("No such font.");
        await answer.arrayBuffer();
        for (const path of styles) {
          const css = await stored(path);
          if (css) announce(await css.text());
        }
        return;
      } catch {
        await pause(ms);
      }
    }
  });
}

let started = false;
let chosen = false;
/** `file` is the part of the font that nearly every text needs. */
export async function readingFont(load: Load, file: string): Promise<unknown> {
  if (!started) {
    started = true;
    // The parts of one font are asked for together.
    queueMicrotask(() => { chosen = true; });
  }
  if (chosen || typeof caches === "undefined" || !globalThis.navigator?.serviceWorker || await stored(file)) return load();
  void store(load, file);
  return undefined;
}
