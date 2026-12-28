import { expect, test } from "bun:test";
import { pins } from "./pins.ts";
import { offered } from "./manage.ts";
import { side } from "./side.ts";

test("message positions are scoped to the original session and no text is uploaded", async () => {
  const requests: unknown[] = [];
  const client = pins((_path, init) => {
    requests.push(JSON.parse(String(init.body)));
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
    expect(JSON.parse(String(init.body))).toEqual({
      session: "n-a",
      operation: "side1",
    });
    return Promise.resolve(
      Response.json({ operation: "side1", state: "unclear" }),
    );
  });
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

test("the page receives a document for the exact reply that was saved", async () => {
  const doc = {
    id: "n-pin-1",
    session: "n-a",
    first: 11,
    last: 15,
    title: "Title",
    digest: "a".repeat(64),
    created: 1,
  };
  const client = pins((path) =>
    Promise.resolve(Response.json(path.endsWith("/list") ? { docs: [doc] } : { doc, text: "Reply" })),
  );
  const saved = await client.pin("n-a", 11, 15);
  expect(saved.doc.message_id).toBe("reply-11-15");
  expect(String(saved.doc.snapshot_sha)).toBe(doc.digest);
  expect(await client.documents("n-a")).toEqual([saved.doc]);
  expect(await client.document(doc.id, false)).toEqual(saved);
});
