import { test, expect } from "bun:test";
import { linked, linkedIds } from "./linked.ts";
import { inspect } from "./paths.ts";
import { offered } from "./manage.ts";

test("context cannot cross to the legacy service or name another field", async () => {
  const create = (more: object) => new Request("https://fixture.invalid/api/sessions", {
    method: "POST", body: JSON.stringify({ context_sources: ["n-one"], ...more }),
  });
  expect(await inspect(create({}))).toBe("refused");
  expect(await inspect(create({}), true)).toBe("create");
  expect(await inspect(create({ source: "n-two" }), true)).toBe("refused");
  expect(linkedIds(["n-a","n-a"])).toBe(false);
  expect(linkedIds(["other"])).toBe(false);
  expect(linkedIds(Array.from({ length: 33 }, (_, i) => "n-" + String(i)))).toBe(false);
  expect(offered({create_context:true}, false)["create_context"]).toBeUndefined();
  expect(offered({create_context:true})["create_context"]).toBe(true);
});

test("a pending source becomes a link only on claim", async () => {
  for (const claimed of [false,true]) {
    const result = await linked(async () => Response.json({claimed, sources:[{session:"n-a",available:true,before:3}]}), "n-b", new AbortController().signal);
    expect(await result.json()).toMatchObject({
      pending_links: claimed ? [] : ["n-a"], links: claimed ? [{id:"n-a",before:3}] : [],
    });
  }
});
