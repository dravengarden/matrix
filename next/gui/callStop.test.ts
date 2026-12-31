import { readObject } from "./fixture/inspect.ts";
import { test, expect } from "bun:test";
import { inspect } from "./paths.ts";
import { stopCall } from "./callStop.ts";
import { offered } from "./manage.ts";

test("only the parent and call name cross the stop boundary once", async () => {
  const path = "/api/sessions/n-parent/calls/c-one/cancel";
  const url = "https://fixture.invalid" + path;
  expect(offered({})["call_stop"]).toBeUndefined();
  expect(offered({ call_stop: true })["call_stop"]).toBe(true);
  expect(await inspect(new Request(url, { method: "POST" }))).toBe("new");
  expect(await inspect(new Request(url + "?child=n-other", { method: "POST" }))).toBe("refused");
  const sent: unknown[] = [];
  await expect(stopCall((endpoint, init) => {
    expect(endpoint).toBe("/v1/calls/stop");
    sent.push(readObject(init.body));
    return Promise.reject(new Error("lost"));
  }, path, new AbortController().signal)).rejects.toThrow();
  expect(sent).toHaveLength(1);
  expect(sent[0]).toMatchObject({ session: "n-parent", call: "c-one" });
});
