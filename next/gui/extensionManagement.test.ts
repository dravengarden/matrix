import { readObject } from "./fixture/inspect.ts";
import { expect, test } from "bun:test";
import { ExtensionManagement } from "./extensionManagement.ts";
import type { Call } from "./service.ts";

const base = "https://example.test/api/";
const install = new Request(base + "machines/demo/plugins/tools", { method: "POST", body: JSON.stringify({
  operation_id: "installation-test", version: "1.2.3", digest: "sha256:" + "a".repeat(64),
}) });

test("no dispatch without a displayed target, no replay on loss or expired verification", async () => {
  const manager = new ExtensionManagement();
  const seen: string[] = [];
  const call: Call = async (path, init) => {
    if (path === "/v1/extension-management")
      return Response.json({ machines: { demo: { targets: { tools: "revision" } } }, plugins: [] });
    expect(path).toBe("/v1/extension-management/demo/tools/install");
    if (typeof init.body !== "string") throw new Error("Expected JSON");
    const body: unknown = await install.clone().json();
    expect(readObject(init.body)).toEqual({ target: "revision", install: body });
    seen.push(path);
    if (seen.length === 1) throw new Error("Lost");
    return new Response(null, { status: 428 });
  };
  const send = () => manager.answer(install.clone(), call, () => undefined);
  expect((await send())?.status).toBe(409);
  expect(seen.length).toBe(0);
  await manager.answer(new Request(base + "plugins"), call, () => undefined);
  await expect(send()).rejects.toThrow("Lost");
  expect(seen.length).toBe(1);
  expect((await send())?.status).toBe(428);
  expect(seen.length).toBe(2);
});

test("sign-out retires both displayed and in-flight extension catalogs", async () => {
  const manager = new ExtensionManagement();
  const catalog = Promise.withResolvers<Response>();
  const pending = manager.answer(new Request(base+"plugins"), () => catalog.promise, () => {
    throw new Error("published after sign-out");
  });
  manager.clear();
  catalog.resolve(Response.json({machines:{demo:{targets:{tools:"old"}}},plugins:[]}));
  expect((await pending)?.status).toBe(409);
  expect((await manager.answer(install.clone(), () => { throw new Error("stale target"); }, () => undefined))?.status).toBe(409);
});
