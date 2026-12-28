import { expect, test } from "bun:test";
import { Checkout, checkoutRead } from "./checkout.ts";
import { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const session = "n-one";
const params = { pluginId: "fixture", pluginVersion: "1", generationDigest: "digest", remote: "origin", view: "items" };
test("extension reads carry an exact installation and reject other inputs", async () => {
  const requests: Json[] = [];
  const service = new Service(async (path, init) => {
    expect(path).toBe("/v1/extensions");
    const body: Json = JSON.parse(String(init.body));
    requests.push(body);
    return Response.json(body["resource"] ? { type: "page", items: [], nextPage: null } :
      { type: "inventory", extensions: [], remotes: [] });
  });
  const checkout = new Checkout(service, (id) => ({ tree: false, changes: false, extensions: id === session }), async () => ({ files: [] }));
  const read = (id: string, resource?: Record<string,string>) => {
    const what = resource ? "extensions/resources" : "extensions";
    expect(checkoutRead("/api/code/sessions/" + id + "/" + what)).toEqual({ session: id, what });
    return checkout.answer({ session: id, what, query: new URLSearchParams(resource), signal: new AbortController().signal });
  };
  expect((await read("n-other")).status).toBe(409);
  expect((await read(session)).headers.get("cache-control")).toBe("no-store");
  expect(await (await read(session, params)).json()).toMatchObject({ type: "page" });
  for (const extra of [{ root: "/tmp" }, { page: "0" }, { page: "1001" }, { pluginId: "" }, { review: "true" }])
    expect(await (await read(session, { ...params, ...extra })).json()).toMatchObject({ code: "invalid_request" });
  expect(requests).toEqual([{session}, {session, resource: {plugin:"fixture",version:"1",digest:"digest",remote:"origin",view:"items",page:1}}]);
});
