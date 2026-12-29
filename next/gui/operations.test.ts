import { expect, test } from "bun:test";
import { operationalRead } from "./operations.ts";

test("release evidence comes from the running programs only", async () => {
  const request = new Request("https://example.test/api/upgrades/overview?compact=false");
  const row = { machine: "test", connected: true, used: 1, since_ms: 42, generation: "worker-42", version: "2.3" };
  const snapshot = { machines: [row], about: "1.0 " + "a".repeat(64) };
  const response = await operationalRead(request, async path => {
    expect(path).toBe("/v1/settings/upgrades");
    return Response.json(snapshot);
  });
  expect(await response?.json()).toMatchObject({
    machines: [{ active_acp_generation: "worker-42", components: [{ version: "2.3" }], active_sessions: 1 }],
    summary: { machines_online: 1 },
  });
  await expect(operationalRead(request, async () => Response.json({}))).rejects.toThrow();
  await expect(operationalRead(request, async () => new Response(null, { status: 403 }))).rejects.toThrow();
});

test("maintenance keeps policies read-only, shows real occupancy and fails closed offline", async () => {
  const request = new Request("https://example.test/api/session-maintenance");
  const read = async () => Response.json({ machines: [
    { machine: "demo", connected: true, maximum: 3, used: 2, since_ms: 1 },
  ] });
  await expect(operationalRead(request, read)).rejects.toThrow();
  const response = await operationalRead(request, read, async () => []);
  expect(await response?.json()).toMatchObject([{
    can_configure: false, machine: { active_sessions: 2, capacity: { max_sessions: 3 } },
  }]);
  expect(await operationalRead(new Request(request, { method: "PUT" }), read)).toBeUndefined();
});

test("only verified browser rows are returned to the account screen", async () => {
  const request = new Request("https://example.test/api/auth/sessions");
  const grant = { current: true, expires_ms: 10000 };
  const read = (sessions: unknown[]) => operationalRead(request, async () => Response.json({ sessions }));
  expect(await (await read([grant]))?.json()).toEqual({ sessions: [{ current: true, expires_at_ms: 10000 }] });
  for (const rows of [[], [grant, grant], [{ ...grant, credential: "private" }]]) {
    await expect(read(rows)).rejects.toThrow();
  }
});

test("only a disabled empty registry can show the empty state", async () => {
  const list = new Request("https://example.test/api/experiments");
  const read = (enabled: boolean, total: number) =>
    operationalRead(list, async () => Response.json({ enabled, total }));
  expect(await (await read(false, 0))?.json()).toMatchObject({
    experiments: [], next_cursor: null, pending_proposals_total: 0, policy: { enabled: false },
  });
  await expect(read(true, 0)).rejects.toThrow();
  await expect(read(false, 1)).rejects.toThrow();
  await expect(operationalRead(list, async () => new Response(null, { status: 403 }))).rejects.toThrow();
  for (const action of ["pause", "fence", "approve"]) {
    const request = new Request(list.url + "/missing/" + action, { method: "POST" });
    const response = await operationalRead(request, async () => { throw new Error("Unexpected write"); });
    expect(response?.status).toBe(409);
    expect(await response?.text()).toContain("no experiments");
  }
});

test("absent settings retain the original not-found response while unreadable settings fail", async () => {
  for (const path of ["experiments", "evals/overview", "upgrades/overview", "observability/overview", "logs", "auth/sessions"]) {
    const request = new Request("https://example.test/api/" + path);
    const answer = (status: number) => operationalRead(request, async () => new Response(null, { status }));
    const absent = await answer(404);
    expect(absent?.status).toBe(404);
    expect(absent?.statusText).toBe("Not Found");
    await expect(answer(503)).rejects.toThrow();
  }
});

test("the CLI device list never treats a browser grant as a revocable client", async () => {
  const path = "https://example.test/api/auth/devices";
  const refuse = async (): Promise<Response> => { throw Error("unexpected read"); };
  const response = await operationalRead(new Request(path), refuse);
  expect(await response?.json()).toEqual({ devices: [] });
  expect(await operationalRead(new Request(path + "/browser", { method: "DELETE" }), refuse)).toBeUndefined();
});
