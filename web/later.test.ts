import { test } from "../next/gui/fixture/time.ts";
import { assertEquals } from "../tools/test-assert.ts";
import { laterPart } from "./later";

const turn = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));

test("a later part waits for the conversation, or comes at once when wanted", async () => {
  let loads = 0;
  const read = Promise.withResolvers<void>();
  const load = (): Promise<number> => Promise.resolve(++loads);
  const waiting = laterPart(load, () => read.promise);
  const wanted = laterPart(load, () => read.promise);
  wanted.want();
  await turn();
  assertEquals([waiting.now(), wanted.now()], [undefined, 1]);
  read.resolve();
  await turn();
  assertEquals([waiting.now(), wanted.now(), loads], [2, 1, 2]);
});

test("a part that fails is asked for again", async () => {
  let loads = 0;
  const pauses: number[] = [];
  const part = laterPart(
    () => ++loads < 8 ? Promise.reject(new Error("cut")) : Promise.resolve("here"),
    () => Promise.resolve(),
    (ms) => { pauses.push(ms); return Promise.resolve(); },
  );
  await turn();
  await turn();
  assertEquals(part.now(), "here");
  assertEquals(pauses, [1000, 2000, 4000, 8000, 16_000, 30_000, 30_000]);
});

test("a part that failed comes at once when the network returns", async () => {
  let online = false;
  const part = laterPart(() => online ? Promise.resolve("here") : Promise.reject(new Error("offline")), () => Promise.resolve());
  await turn();
  await turn();
  online = true;
  globalThis.dispatchEvent(new Event("online"));
  await turn();
  assertEquals(part.now(), "here");
});
