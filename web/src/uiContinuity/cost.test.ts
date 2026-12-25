import { expect, test } from "bun:test";
import { readdirSync, readFileSync } from "node:fs";
import { act, createElement, Profiler, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { LoadingSurface } from "../ui/primitives/Loading";
import { continuityPage, workspace } from "./continuityFixture";
import { noteNavigation } from "./marks";

const HERE = new URL(".", import.meta.url).pathname;
const sources = [
  "../ui/primitives/loadingMarks.ts",
  ...readdirSync(HERE).filter((name) => /^(?!.*(?:test|Fixture)\.).*\.ts$/.test(name)),
].map((name) => [name, readFileSync(`${HERE}${name}`, "utf8")] as const);

/** React on a host without a DOM: enough for effects and commits. */
function reactRoot() {
  const doc = Object.assign(new EventTarget(), { nodeType: 9 });
  const host = Object.assign(new EventTarget(), {
    nodeType: 1,
    ownerDocument: doc,
    tagName: "DIV",
  });
  const fakes = {
    IS_REACT_ACT_ENVIRONMENT: true,
    document: doc,
    window: Object.assign(new EventTarget(), { document: doc, HTMLIFrameElement: class {} }),
  };
  const globals = Object.keys(fakes).map(
    (key) => [key, Object.getOwnPropertyDescriptor(globalThis, key)] as const,
  );
  Object.assign(globalThis, fakes);
  return {
    root: createRoot(host as unknown as Element),
    restore() {
      for (const [key, descriptor] of globals) {
        if (descriptor) Object.defineProperty(globalThis, key, descriptor);
        else Reflect.deleteProperty(globalThis, key);
      }
    },
  };
}

test("[PERF-CI-21] typing, scrolling and streaming read no geometry and commit nothing", async () => {
  const page = continuityPage();
  const { composer } = workspace(page);
  const stop = page.start();
  const { root, restore } = reactRoot();
  let commits = 0;
  try {
    await act(async () => {
      root.render(
        createElement(
          Profiler,
          { id: "app", onRender: () => void (commits += 1) },
          createElement(LoadingSurface, { name: "conversation", children: null }),
        ),
      );
    });
    await page.run(3_000);
    const before = { ...page.counts, commits };
    expect(commits).toBeGreaterThan(0);

    // Ten seconds of each. The Prompt grows a line every second, and a
    // streaming reply moves no watched region.
    for (let tick = 0; tick < 200; tick += 1) {
      for (const type of ["keydown", "beforeinput"]) page.fire(page.document, type);
      if (tick % 20 === 0) composer.rect = { ...composer.rect, top: composer.rect.top - 20 };
      await page.run(50);
    }
    const typed = { ...page.counts };
    for (let tick = 0; tick < 625; tick += 1) {
      page.fire(page.document, "scroll");
      await page.run(16);
    }
    const scrolled = { ...page.counts };
    await page.run(10_000);

    expect(page.counts.geometry).toBe(0);
    expect(commits).toBe(before.commits);
    // Typing: one waiting timer, renewed at most once a second, and no DOM
    // lookup or observer until the reader pauses.
    expect(typed.timers - before.timers).toBeLessThanOrEqual(11);
    expect(typed.lookups).toBe(before.lookups);
    expect(typed.observers).toBe(before.observers);
    // The pause after typing takes new references once; scrolling itself and
    // the streaming after it add nothing.
    expect(scrolled.timers - typed.timers).toBeLessThanOrEqual(1);
    expect(scrolled.observers - typed.observers).toBeLessThanOrEqual(6);
    expect(page.counts).toEqual(scrolled);
    expect(page.signals).toEqual([]);
  } finally {
    await act(async () => root.unmount());
    stop();
    restore();
  }
});

test("the shared placeholder counts once under StrictMode, by the time it was on screen", async () => {
  const page = continuityPage();
  const stop = page.start();
  const { root, restore } = reactRoot();
  const shown = async (ms: number): Promise<void> => {
    const surface = createElement(LoadingSurface, { name: "session_list", children: null });
    await act(async () => root.render(createElement(StrictMode, null, surface)));
    await page.run(ms);
    await act(async () => root.render(null));
    await page.run(16);
  };
  try {
    await shown(2_000);
    expect(page.signals).toEqual([]);
    noteNavigation("workspace");
    await page.run(2_000);
    await shown(48);
    expect(page.signals).toEqual([
      { signal: "placeholder_flash", fields: { region: "session_list", visible_ms: 50, count: 1 } },
    ]);
  } finally {
    await act(async () => root.unmount());
    stop();
    restore();
  }
});

test("[PERF-CI-21] no continuity module can force a layout or hold React state", () => {
  for (const [name, source] of sources) {
    const code = source.replace(/\/\*[\s\S]*?\*\/|\/\/.*$/gm, "");
    expect([
      name,
      code.match(
        /getBoundingClientRect|getClientRects|getComputedStyle|checkVisibility|elementFromPoint|\b(?:offset|client|scroll|inner)(?:Top|Left|Width|Height|Text)\b/,
      ),
    ]).toEqual([name, null]);
    expect([name, code.match(/from "react"|useState|useSyncExternalStore/)]).toEqual([name, null]);
  }
  // The shared primitives only mark a mount and an unmount.
  const loading = readFileSync(`${HERE}../ui/primitives/Loading.tsx`, "utf8");
  expect(loading.match(/useState|useReducer|useSyncExternalStore|useLayoutEffect/)).toBeNull();
});

test("[PERF-CI-22] an idle or hidden page keeps no timer, frame or poll", async () => {
  for (const [name, source] of sources)
    expect([name, source.includes("setInterval")]).toEqual([name, false]);
  const page = continuityPage();
  workspace(page);
  const stop = page.start();
  await page.run(2_000);
  const idle = { ...page.counts };
  await page.run(60_000);
  expect(page.pending()).toBe(0);
  expect(page.frames()).toBe(0);
  expect(page.watching()).toBe(3);
  expect(page.counts).toEqual(idle);

  // A native menu can take the release: nothing polls for it, and the next
  // release resumes.
  page.fire(page.document, "pointerdown");
  await page.run(2_000);
  const { timers } = page.counts;
  await page.run(60_000);
  expect(page.counts.timers).toBe(timers);
  expect(page.pending()).toBe(0);
  page.fire(page.document, "pointerup");
  await page.run(2_000);
  expect(page.pending()).toBe(0);
  expect(page.watching()).toBe(3);

  page.document.visibilityState = "hidden";
  page.fire(page.document, "visibilitychange");
  expect(page.watching()).toBe(0);
  expect(page.pending()).toBe(0);
  stop();

  // Nothing to watch: it asks a few times and then waits for the reader.
  const empty = continuityPage();
  const stopEmpty = empty.start();
  await empty.run(60_000);
  expect(empty.pending()).toBe(0);
  expect(empty.counts.timers).toBeLessThanOrEqual(8);
  stopEmpty();
});

test("[PERF-CI-22] something that keeps moving by itself stops being followed", async () => {
  const page = continuityPage();
  const { header } = workspace(page);
  const stop = page.start();
  await page.run(1_500);
  for (let step = 0; step < 100; step += 1) {
    page.move(header, { y: step % 2 === 0 ? 40 : -40 });
    await page.run(400);
  }
  const { observers, timers } = page.counts;
  expect(observers).toBeLessThanOrEqual(24);
  await page.run(10_000);
  expect(page.counts.observers).toBe(observers);
  expect(page.counts.timers).toBe(timers);
  expect(page.pending()).toBe(0);
  stop();
});
