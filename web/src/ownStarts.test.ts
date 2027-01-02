// The count lives in an inline script, so run that script in one fake tab.
import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import { deriveSyncStatus, STARTS_HELD_DETAIL, syncStatusDetail } from "./syncStatus.ts";

const html = await readFile(new URL("../index.html", import.meta.url), "utf8");
const script = [...html.matchAll(/<script>([\s\S]*?)<\/script>/g)]
  .map((match) => match[1]!)
  .find((text) => text.includes("window.matrixStartAgain ="))!;

interface Shell { matrixStartAgain(onlyAsk?: boolean): boolean; matrixStartsHeld?: boolean }

function tab(denied = false) {
  const kept = new Map<string, string>();
  const clock = { now: 1_000_000 };
  const told: string[] = [];
  const storage = {
    getItem: (key: string) => kept.get(key) ?? null,
    setItem: (key: string, value: string) => {
      if (denied) throw new Error("denied");
      kept.set(key, value);
    },
  };
  const load = (): Shell => {
    const window: Partial<Shell> = {};
    new Function("window", "sessionStorage", "Date", "dispatchEvent", script)(
      window, storage, { now: () => clock.now }, (event: Event) => told.push(event.type),
    );
    return window as Shell;
  };
  return { clock, load, told };
}

test("the third start of its own within a minute is held until a press", () => {
  const { clock, load, told } = tab();
  assertEquals(load().matrixStartAgain(), true);
  clock.now += 20_000;
  assertEquals(load().matrixStartAgain(), true);
  clock.now += 20_000;
  const held = load();
  assertEquals([held.matrixStartAgain(true), held.matrixStartsHeld], [false, undefined]);
  assertEquals([held.matrixStartAgain(), held.matrixStartsHeld, told], [false, true, ["matrix-starts-held"]]);
  // Time alone does not start this page again.
  clock.now += 3_600_000;
  assertEquals(held.matrixStartAgain(), false);
  assertEquals(load().matrixStartAgain(), true);
});

test("starts that are a minute apart are free, and asking counts nothing", () => {
  const { clock, load } = tab();
  for (let start = 0; start < 5; start++) {
    const page = load();
    for (let n = 0; n < 5; n++) assertEquals(page.matrixStartAgain(true), true);
    assertEquals(page.matrixStartAgain(), true);
    clock.now += 31_000;
  }
});

test("a page that cannot count its starts does not start again", () => {
  assertEquals(tab(true).load().matrixStartAgain(), false);
});

test("a held page says so and asks for a press", () => {
  const status = deriveSyncStatus({
    connected: true, socket: "open", online: true, attempts: 0, pausedForAuth: false, fenced: false,
    startsHeld: true, silenceMs: 0, outbox: { pending: 0, held: 0, sessions: [] }, updateReady: false,
  }, undefined, 1);
  assertEquals([status.phase, syncStatusDetail(status, 1)], ["fenced", STARTS_HELD_DETAIL]);
});
