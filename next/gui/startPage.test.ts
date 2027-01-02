import { expect } from "bun:test";
import { sleep, test } from "./fixture/time.ts";
import { readIdentity } from "./startPage.ts";

const person = { person: "fixture", expires_ms: 123456 };

test("a quick identity answer needs only one GET", async () => {
  let count = 0;
  const result = await readIdentity(async (path, init) => {
    count++;
    expect(path).toBe("/v1/me");
    expect(init.method ?? "GET").toBe("GET");
    expect(init.cache).toBe("no-store");
    return Response.json(person);
  }, AbortSignal.timeout(2000), true, 5);
  expect(result).toEqual(person);
  expect(count).toBe(1);
});

test("a stalled body loses to a signed-out answer, even if the body arrives later", async () => {
  let count = 0;
  let first: AbortSignal | null | undefined;
  const body = Promise.withResolvers<unknown>();
  const result = await readIdentity(async (_path, init) => {
    if (++count === 1) {
      first = init.signal;
      return Object.assign(new Response(), { json: () => body.promise });
    }
    return new Response(null, { status: 401 });
  }, AbortSignal.timeout(2000), true, 5);
  body.resolve(person);
  expect(first?.aborted).toBe(true);
  expect(count).toBe(2);
  expect(result).toBeNull();
});

test("an unavailable second read cannot defeat the first or start a third", async () => {
  const first = Promise.withResolvers<Response>();
  const second = Promise.withResolvers<void>();
  let count = 0;
  const result = readIdentity(async () => {
    if (++count === 1) return first.promise;
    second.resolve();
    return new Response(null, { status: 503 });
  }, AbortSignal.timeout(2000), true, 5);
  await second.promise;
  await sleep(10);
  first.resolve(Response.json(person));
  expect(await result).toEqual(person);
  expect(count).toBe(2);
});
