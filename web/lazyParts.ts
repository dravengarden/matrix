// Every import() of the app goes through this wrapper of Vite's preload helper
// (vite.config.ts). The files of a view are read whole before it is imported.
//
// WebKit keeps a failed or unanswered module for as long as the page lives: a
// second import() of it, or of anything that needs it, never asks again. A read
// can be repeated, and the import after it finds every file on this device.

type Load = () => Promise<unknown>;
export type Preload = (load: Load, paths?: readonly string[], importer?: string) => Promise<unknown>;

/** At least so often, and for at least this long. An attempt through the worker
 *  is long by itself; without one, a line that comes and goes fails at once. */
const TRIES = 4;
const PATIENCE_MS = 30_000;
const LONGEST_PAUSE_MS = 8000;
/** A phone that changes its network, or WebKit that starts its network process
 *  again, says for some seconds that it is offline. Only a longer time counts. */
const HANDOFF_MS = 5000;
const IMPORTS = 3;
const MISSING = /importing a module script failed|dynamically imported module|unable to preload css/i;
const QUIET_MS = 45_000;
/** Only saves time, so it may not take any. */
const LOOK_MS = 1000;
const wait = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));

let quiet = false;
let storing: ((files: readonly string[]) => void) | undefined;
/** Reads the files of a view without taking the line from anything else. The
 *  worker knows such a read by its address and asks for the file only once. */
export function inBackground<T>(load: () => T): T {
  quiet = true;
  try {
    return load();
  } finally {
    quiet = false;
  }
}
/** Reads the files of a view and leaves the view itself alone. */
export async function inAdvance(load: Load): Promise<readonly string[]> {
  let files: readonly string[] = [];
  storing = (read) => { files = read; };
  let done: Promise<unknown>;
  try {
    done = inBackground(load);
  } finally {
    storing = undefined;
  }
  await done;
  return files;
}
const readLater = (path: string): Promise<void> =>
  readWhole(navigator.serviceWorker?.controller ? `${path}?later` : path);

/** Rejects when nothing was heard for a while: a cut line can stay silent. */
export async function readWhole(path: string, quietMs = QUIET_MS): Promise<void> {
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
        }, quietMs);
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

/** The files the worker stored before it stored this page (public/sw.js). */
export async function storedParts(): Promise<ReadonlySet<string>> {
  try {
    const build = document.querySelector<HTMLMetaElement>('meta[name="cowboy-web-build"]')?.content;
    if (!build || !navigator.serviceWorker?.controller) return new Set();
    const shell = caches.match("/", { cacheName: `${build}-shell` });
    if (!await Promise.race([shell, wait(LOOK_MS)])) return new Set();
    return new Set(JSON.parse(document.getElementById("cowboy-boot-assets")?.textContent ?? "[]") as string[]);
  } catch {
    return new Set();
  }
}

/** Vite names no file for a view that is a single one. */
export function ownPart(load: Load): string | undefined {
  const name = /\bimport\(\s*["'`]\.\/([^"'`]+)["'`]\s*\)/.exec(String(load))?.[1];
  return name && `/assets/${name}`;
}

export interface LazyPartsOptions {
  readonly read?: (path: string) => Promise<void>;
  readonly stored?: () => Promise<ReadonlySet<string>>;
  readonly pause?: (ms: number) => Promise<void>;
  readonly offline?: () => boolean;
  readonly now?: () => number;
}

export function lazyParts(preload: Preload, {
  read,
  stored = storedParts,
  pause = wait,
  offline = () => navigator.onLine === false,
  now = Date.now,
}: LazyPartsOptions = {}): Preload {
  const here = new Map<string, Promise<void>>();
  const whole = async (path: string, later: boolean): Promise<void> => {
    const began = now();
    let gone: number | undefined;
    for (let attempt = 1; ; attempt++) {
      try {
        return await (read ?? (later ? readLater : readWhole))(path);
      } catch {
        gone = offline() ? gone ?? now() : undefined;
        // The words of the browsers, which the app takes for a missing part.
        if ((attempt >= TRIES && now() - began >= PATIENCE_MS) || (gone !== undefined && now() - gone >= HANDOFF_MS)) throw new Error(`Failed to fetch dynamically imported module: ${path}`);
        await pause(gone !== undefined ? 1000 : Math.min(1000 * 2 ** (attempt - 1), LONGEST_PAUSE_MS));
      }
    }
  };
  const once = (path: string, later: boolean): Promise<void> => {
    let part = here.get(path);
    if (!part) {
      part = whole(path, later);
      here.set(path, part);
      part.catch(() => here.delete(path));
    }
    return part;
  };
  return async (load, paths = [], importer) => {
    const later = quiet;
    const only = storing;
    const own = ownPart(load);
    const files = new Set([...paths.map((path) => `/${path}`), ...(own ? [own] : [])]);
    for (let attempt = 1; ; attempt++) {
      const kept = attempt > 1 || [...files].every((path) => here.has(path)) ? undefined : await stored();
      await Promise.all([...files].filter((path) => !kept?.has(path)).map((path) => once(path, later)));
      if (only) return only([...files]);
      try {
        return await preload(load, paths, importer);
      } catch (error) {
        if (attempt === IMPORTS || !MISSING.test(String(error))) throw error;
        await pause(1000 * attempt);
        for (const path of files) here.delete(path);
      }
    }
  };
}
