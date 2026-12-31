import { expect, test } from "bun:test";
import { OpenFirst } from "./openFirst.ts";
import { Matrix } from "./line.ts";
import { Service } from "./service.ts";

test("switching cancels both reads, resumes the same list page and never blocks Stop", async () => {
  const priority = new OpenFirst();
  const pending: AbortSignal[] = [];
  const requests: string[] = [];
  const service = new Service(async (path, init) => {
    if (typeof init.body !== "string") throw Error(path);
    const body = init.body;
    requests.push(body);
    if (body.includes('"stop"')) return Response.json({tag:"accepted",session:"n-b",operation:"stop-b"});
    if (body.includes('"list"') && requests.length > 1) return Response.json({tag:"listing",sessions:[]});
    const signal = init.signal;
    if (signal == null) throw Error(path);
    pending.push(signal);
    await new Promise<void>(resolve => signal.addEventListener("abort", () => resolve(), {once:true}));
    throw Error("aborted");
  }, undefined, undefined, undefined, undefined, priority);
  const line = new Matrix(service);
  const listing = service.command({tag:"list",after:{position:12}});
  await Bun.sleep(0);
  expect(pending).toHaveLength(1);
  const a = priority.open("n-a", signal => line.bootstrap("n-a", undefined, signal)).catch(() => undefined);
  await Bun.sleep(0);
  expect(pending).toHaveLength(3);
  expect(pending.map(signal => signal.aborted)).toEqual([true,false,false]);
  await priority.open("n-b", async () => {
    expect(pending.map(signal => signal.aborted)).toEqual([true,true,true]);
    expect((await service.command({tag:"stop",session:"n-b",operation:"stop-b",prompt:"p"})).tag).toBe("ok");
    expect(requests).toHaveLength(4);
  });
  expect(await a).toBeUndefined();
  expect((await listing).tag).toBe("ok");
  expect(requests).toHaveLength(5);
  expect(requests[4]).toBe(requests[0]);
  line.close();
});

test("a saved session needs both authorized reads even before the list arrives", async () => {
  for (const status of [403, 404]) {
    for (const denied of ["/v1/commands", "/v1/transcript"]) {
      let revoked = false;
      const service = new Service(async path => {
        if (revoked && path === denied) return new Response(null, { status });
        if (path === "/v1/transcript") return Response.json({ events: [], first: 0, last: 0 });
        return Response.json({
          tag: "record", items: [],
          summary: {
            session: "n-a", title: "Previously readable", created_ms: 1, changed_ms: 2,
            activity: "idle", approvals: 0, questions: 0, queued: 0, last: 0,
            provider: "codex", start: { tag: "ready" },
          },
        });
      });
      const line = new Matrix(service);
      const priority = new OpenFirst();
      const read = () => priority.open("n-a", signal => line.bootstrap("n-a", undefined, signal));
      expect(await read()).toBeDefined();
      revoked = true;
      await expect(read()).rejects.toThrow();
      line.close();
    }
  }
});
