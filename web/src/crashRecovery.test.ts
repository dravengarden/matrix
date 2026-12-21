import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import {
  downloadCleanShell,
  offersCleanRestart,
  prepareCleanRestart,
  readCrashRecovery,
  recordCrashRecovery,
  recoveryProbeDelayMs,
  resetCrashedView,
  settleCrashRecovery,
} from "./crashRecovery";

function memory(entries: Record<string, string> = {}) {
  const values = new Map(Object.entries(entries));
  return {
    values,
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => void values.set(key, value),
    removeItem: (key: string) => void values.delete(key),
  };
}

const offline = (() => Promise.reject(new TypeError("offline"))) as unknown as typeof fetch;
const online = ((input: unknown) =>
  Promise.resolve(
    String(input).includes("/assets/")
      ? new Response("export {};", { headers: { "content-type": "text/javascript" } })
      : new Response('<script type="module" src="/assets/main-1.js"></script>'),
  )) as unknown as typeof fetch;

test("presses made offline do not use up the automatic reload", () => {
  const storage = memory();
  for (let press = 0; press < 3; press++) recordCrashRecovery("manual", 1000 + press, storage);
  const ledger = readCrashRecovery(2000, storage);
  assertEquals([ledger.automatic, ledger.manual], [0, 3]);
});

test("a clean restart is offered after two recoveries led back to the card", () => {
  const storage = memory();
  assertEquals(offersCleanRestart(readCrashRecovery(1000, storage)), false);
  recordCrashRecovery("automatic", 1000, storage);
  assertEquals(offersCleanRestart(readCrashRecovery(1000, storage)), false);
  recordCrashRecovery("manual", 1001, storage);
  assertEquals(offersCleanRestart(readCrashRecovery(1001, storage)), true);
  settleCrashRecovery(storage);
  assertEquals(offersCleanRestart(readCrashRecovery(1002, storage)), false);
});

test("an old or unreadable ledger counts as empty", () => {
  const storage = memory();
  recordCrashRecovery("automatic", 1000, storage);
  assertEquals(readCrashRecovery(1000 + 31 * 60_000, storage).automatic, 0);
  storage.values.set("matrix:crash-recovery", "{");
  assertEquals(readCrashRecovery(1000, storage).automatic, 0);
});

test("a device that cannot record an attempt reports it, so no loop can start", () => {
  assertEquals(recordCrashRecovery("automatic", 1, { ...memory(), setItem: () => { throw new Error("denied"); } }), false);
  assertEquals(recordCrashRecovery("automatic", 1, { ...memory(), setItem: () => undefined }), false);
});

test("probes back off to thirty seconds", () => {
  assertEquals([0, 1, 2, 3, 4, 50].map(recoveryProbeDelayMs), [2000, 4000, 8000, 16000, 30000, 30000]);
});

test("leaving the crashed screen keeps drafts and settings", () => {
  const storage = memory({ "matrix:active-session": "one", "matrix:composer-draft:one": "text", "matrix:vim": "1" });
  resetCrashedView(storage);
  assertEquals(Object.fromEntries(storage.values), {
    "matrix:active-session": "",
    "matrix:composer-draft:one": "text",
    "matrix:vim": "1",
    "matrix:mobile-product": "agent",
  });
});

const page = "https://matrix.example/?session=one#drafts";
const prepare = (fetchRecovery: typeof fetch, resetView: boolean) =>
  prepareCleanRestart({ currentUrl: page, resetView, worker: undefined, fetchRecovery, onProgress() {} });

test("a clean restart goes nowhere while Matrix is unreachable", async () => {
  assertEquals(await prepare(offline, true), undefined);
});

test("a clean restart leaves the open session only after a render crash", async () => {
  const kept = new URL((await prepare(online, false))!);
  assertEquals([kept.searchParams.get("session"), kept.hash], ["one", "#drafts"]);
  const reset = new URL((await prepare(online, true))!);
  assertEquals([reset.searchParams.get("session"), reset.hash], [null, ""]);
});

test("the page tells progress, failure and an older worker apart", async () => {
  const seen: number[][] = [];
  const answer = (...replies: unknown[]) => ({
    postMessage(_message: unknown, transfer: Transferable[]) {
      for (const reply of replies) (transfer[0] as MessagePort).postMessage(reply);
    },
  });
  const progress = (done: number, total: number) => void seen.push([done, total]);
  const start = { type: "progress", done: 0, total: 0 };
  assertEquals(await downloadCleanShell(answer(start, { type: "progress", done: 3, total: 9 }, { ok: true }), progress), true);
  assertEquals(seen, [[3, 9]]);
  assertEquals(await downloadCleanShell(answer(start, { ok: false }), progress), false);
  assertEquals(await downloadCleanShell(answer(), progress, 5), undefined);
  assertEquals(await downloadCleanShell(answer(start), progress, 5, 5), false);
});
