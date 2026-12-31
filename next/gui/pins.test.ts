import { readObject, textBody } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { pins } from "./pins.ts";
import { offered } from "./manage.ts";
import { side } from "./side.ts";

test("message positions are scoped to the original session and no text is uploaded", async () => {
  const requests: unknown[] = [];
  const client = pins((_path, init) => {
    requests.push(readObject(init.body));
    return Promise.resolve(
      Response.json({
        doc: {
          id: "n-pin-1",
          session: "n-b",
          first: 11,
          last: 15,
          title: "Title",
          digest: "a".repeat(64),
          created: 1,
        },
        text: "Another reply",
      }),
    );
  });
  await expect(client.save("n-a", 11, 15)).rejects.toThrow(
    "Unexpected pinned reply",
  );
  expect(requests).toEqual([{ session: "n-a", first: 11, last: 15 }]);
});

test("a lost side question can only be read back by its operation", async () => {
  const paths: string[] = [];
  const client = side((path, init) => {
    paths.push(path);
    if (path === "/v1/side") return Promise.reject(new Error("lost"));
    expect(readObject(init.body)).toEqual({
      session: "n-a",
      operation: "side1",
    });
    return Promise.resolve(
      Response.json({ operation: "side1", state: "unclear" }),
    );
  }, () => false);
  await expect(
    client.ask({
      session: "n-a",
      operation: "side1",
      worker: "w",
      question: "Why?",
    }),
  ).rejects.toThrow();
  expect((await client.read("n-a", "side1")).state).toBe("unclear");
  expect(paths).toEqual(["/v1/side", "/v1/side/read"]);
});

test("side polls only reach a known Codex session", async () => {
  const sessions: string[] = [];
  const client = side(
    (_, init) => {
      sessions.push(textBody(readObject(init.body)["session"]));
      return Promise.resolve(Response.json({ state: "ready" }));
    },
    (session) => session === "n-codex",
  );
  await expect(client.read("n-other")).rejects.toThrow("No side question provider");
  expect((await client.read("n-codex")).state).toBe("ready");
  expect(sessions).toEqual(["n-codex"]);
});

test("a service has to offer each action separately", () => {
  for (const name of [
    "reviews",
    "activity",
    "side_questions",
    "message_pins",
  ]) {
    expect(offered({})[name]).toBeUndefined();
    expect(offered({ [name]: true })).toEqual({
      ...offered({}),
      [name]: true,
    });
  }
});
