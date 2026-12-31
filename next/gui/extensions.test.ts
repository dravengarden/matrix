import { readObject } from "./fixture/inspect.ts";
import { isTruthy } from "./truth.ts";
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
    const body: Json = readObject(init.body);
    requests.push(body);
    return Response.json(isTruthy(body["resource"]) ? { type: "page", items: [], nextPage: null } :
      { type: "inventory", extensions: [], remotes: [] });
  });
  const checkout = new Checkout(service, (id) => ({ tree: false, changes: false, extensions: id === session }), async () => ({ files: [] }));
  const read = (id: string, resource?: Record<string,string>) => {
    const what = resource != null ? "extensions/resources" : "extensions";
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

test("PR reads require their offer and forward repository and revision together", async () => {
  const requests: Json[] = [];
  const service = new Service(async (path, init) => {
    if (path === "/v1/extensions") return Response.json({type:"inventory", extensions:[{views:[{discovery:true,review:"pull_request"}]}]});
    expect(path).toBe("/v1/pulls");
    requests.push(readObject(init.body));
    return Response.json({type:"unavailable",code:"review_changed"});
  });
  const checkout = new Checkout(service, (id) => ({tree:false, changes:false, extensions:true, pulls:id===session}), async () => ({ files: [] }));
  const read = async (id: string, extra?: Record<string,string>) : Promise<unknown> => (await checkout.answer({
    session:id, what: extra != null ? "extensions/resources" : "extensions",
    query:new URLSearchParams(isTruthy(extra) ? {...params, ...extra} : undefined), signal:new AbortController().signal,
  })).json();
  const discover = {discovery:"true", currentRepository:"true", relation:"branches", state:"open"};
  expect(await read("n-off")).toMatchObject({extensions:[{views:[{discovery:false, review:null}]}]});
  expect(await read("n-off",discover)).toMatchObject({code:"invalid_request"});
  expect(await read(session,{...discover,review:"true"})).toMatchObject({code:"invalid_request"});
  await read(session,discover);
  await read(session,{review:"true",item:"7",page:"2",repositoryId:"42",revision:"c".repeat(64)});
  expect(requests).toHaveLength(2);
  expect(requests[0]).toMatchObject({discovery:{relation:"branches",state:"open",current:true}});
  expect(requests[1]).toMatchObject({resource:{item:"7",page:2},review:{repository_id:"42",revision:"c".repeat(64)}});
});
