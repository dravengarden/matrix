import { expect, test } from "bun:test";
import { operationalRead } from "./operations.ts";

test("release evidence comes from the running programs only", async () => {
  const request = new Request("https://example.test/api/upgrades/overview?compact=false");
  const row = { machine: "test", connected: true, used: 1, since_ms: 42, version: "2.3" };
  const snapshot = { machines: [row], about: "1.0 " + "a".repeat(64) };
  const response = await operationalRead(request, async path => {
    expect(path).toBe("/v1/settings/upgrades");
    return Response.json(snapshot);
  });
  expect(await response?.json()).toMatchObject({
    machines: [{ components: [{ version: "2.3" }], active_sessions: 1 }],
    summary: { machines_online: 1 },
  });
  await expect(operationalRead(request, async () => Response.json({}))).rejects.toThrow();
  await expect(operationalRead(request, async () => new Response(null, { status: 403 }))).rejects.toThrow();
});
