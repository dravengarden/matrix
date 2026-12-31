import { readObject } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { reviews } from "./reviews.ts";
import { offered } from "./manage.ts";

test("a lost review answer is never posted again and reads use the original parent", async () => {
  expect(offered({ reviews: true })["reviews"]).toBe(true);
  expect(offered({})["reviews"]).toBeUndefined();
  const paths: string[] = [];
  const client = reviews((path, init) => {
    paths.push(path);
    if (path === "/v1/reviews") return Promise.reject(new Error("lost"));
    expect(readObject(init.body)).toEqual({ session: "n-parent" });
    return Promise.resolve(Response.json({ calls: [] }));
  });
  await expect(
    client.start({
      session: "n-parent",
      operation: "review-1",
      request: {
        provider: "codex",
        title: "Review",
        purpose: "review",
        text: "check",
        base: "a".repeat(40),
        commit: "b".repeat(40),
      },
    }),
  ).rejects.toThrow();
  expect((await client.list("n-parent")).calls).toEqual([]);
  expect(paths).toEqual(["/v1/reviews", "/v1/reviews/read"]);
});
