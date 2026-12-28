// The files a conversation needs beyond the first screen (Markdown and the code
// highlighter), read whole before they are imported.
//
// WebKit keeps a failed or unanswered module for as long as the page lives: a
// second import() of it, or of anything that needs it, never asks again. A read
// can be repeated. The import after it finds every file on this device.

const QUIET_MS = 20_000;
const WORKER_MS = 15_000;
const LONGEST_PAUSE_MS = 30_000;

const wait = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));

export interface ReadingPartsOptions {
  readonly read?: (path: string) => Promise<void>;
  readonly worker?: () => Promise<unknown>;
  readonly pause?: (ms: number) => Promise<void>;
}

/** Rejects when nothing was heard for a while: a cut line can stay silent. */
async function readWhole(path: string): Promise<void> {
  const stop = new AbortController();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const heard = <T>(step: Promise<T>): Promise<T> => {
    clearTimeout(timer);
    return Promise.race([
      step,
      new Promise<never>((_, reject) => {
        timer = setTimeout(() => {
          reject(new Error("No answer."));
          stop.abort();
        }, QUIET_MS);
      }),
    ]);
  };
  try {
    const response = await heard(fetch(path, { credentials: "omit", signal: stop.signal }));
    const type = response.headers.get("content-type") ?? "";
    if (!response.ok || !/javascript|text\/css/i.test(type) || !response.body) throw new Error("No such file.");
    const reader = response.body.getReader();
    while (!(await heard(reader.read())).done);
  } finally {
    clearTimeout(timer);
  }
}

/** A new installation gets its worker right after the first screen. Files that
 *  go through it are downloaded once, for the page and for the stored app. */
async function workerReady(): Promise<unknown> {
  const container = globalThis.navigator?.serviceWorker;
  if (!container || container.controller) return undefined;
  // A forced reload runs without the worker that is already there.
  if ((await container.getRegistration().catch(() => undefined))?.active) return undefined;
  const taken = new Promise<void>((resolve) =>
    container.addEventListener("controllerchange", () => resolve(), { once: true }));
  return Promise.race([taken, wait(WORKER_MS)]);
}

function listed(): string[] {
  try {
    const list: unknown = JSON.parse(globalThis.document?.getElementById("cowboy-reading-assets")?.textContent ?? "[]");
    return Array.isArray(list) ? list.filter((path): path is string => typeof path === "string") : [];
  } catch {
    return [];
  }
}

/** Resolves once every file is here. A file that fails is asked for again after
 *  a growing pause; the page is never reloaded for it. */
export async function readingParts(
  paths: readonly string[] = listed(),
  { read = readWhole, worker = workerReady, pause = wait }: ReadingPartsOptions = {},
): Promise<void> {
  if (paths.length === 0) return;
  await worker();
  await Promise.all(paths.map(async (path) => {
    for (let ms = 1000; ; ms = Math.min(ms * 2, LONGEST_PAUSE_MS)) {
      try {
        return await read(path);
      } catch {
        await pause(ms);
      }
    }
  }));
}
