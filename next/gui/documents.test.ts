import { expect, test } from "bun:test";
import { documents } from "./documents.ts";

test("the document list follows decreasing cursors and preserves the original message", async () => {
  const pages: unknown[] = [];
  const req = new Request("https://fixture.invalid/api/pinned-docs?include_trashed=true");
  const reply = await documents((_, init) => {
    pages.push(JSON.parse(String(init.body)));
    return Promise.resolve(Response.json(pages.length === 1 ? { docs: [], before: 12 } : {
      docs: [{ session: "n-one", id: "n-pin-1", first: 2, last: 6, created: 7,
        title: "Headline", digest: "a".repeat(64) }],
    }));
  }, req);
  expect(pages).toEqual([{ trashed: true }, { trashed: true, before: 12 }]);
  expect(await reply.json()).toMatchObject({ docs: [
    { id: "n-pin-1", session_id: "n-one", message_id: "reply-2-6", title: "Headline" },
  ] });
  expect((await documents(() => Promise.resolve(Response.json({ docs: [], before: 1 })), req)).status).toBe(409);
});
