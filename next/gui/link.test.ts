import { expect, test } from "bun:test";
import { Service } from "./service.ts";
import { prepare } from "./uploads.ts";
import { policy } from "./link.ts";

const table = {
  min: 0, max: 2, weak_ms: 250, fast_ms: 80, weak_bps: 150000, fast_bps: 1000000,
  weak: { frames: 32, timeout_ms: 30000 },
  ordinary: { frames: 64, timeout_ms: 20000 },
  fast: { frames: 128, timeout_ms: 15000 },
};
test("passive observations need sustained improvement and obey bounds", () => {
  const link = policy({ link: table });
  if (!link) throw new Error("bad policy");
  link.observe(300, 50);
  expect(Number(link.step.frames)).toBe(64);
  link.observe(500, 32000);
  expect(Number(link.step.frames)).toBe(32);
  for (let i = 0; i < 3; i++) link.observe(10, 100);
  expect(Number(link.step.frames)).toBe(32);
  link.observe(10, 100);
  expect(Number(link.step.frames)).toBe(64);
  link.failed();
  expect(Number(link.step.frames)).toBe(32);
  const fixed = policy({ link: { ...table, min: 2 } });
  if (!fixed) throw new Error("bad policy");
  fixed.failed();
  expect(Number(fixed.step.frames)).toBe(128);
});

test("only redundant notices in the same batch collapse, never across a heartbeat", async () => {
  for (const enabled of [false, true]) {
    const service = new Service(async () => new Response(
      '{}\n{"session":"n-a"}\n{"session":"n-a"}\n{"session":"n-b"}\n{}\n{"session":"n-b"}\n',
    ));
    service.configure(enabled ? { link: table } : {});
    const rows = await Array.fromAsync(service.watch(new AbortController().signal));
    expect(rows).toEqual([null, "n-a", ...(enabled ? [] : ["n-a"]), "n-b", null, "n-b"]);
  }
});

test("a confirmed upload survives reconnect only in the same enabled page cache", async () => {
  const [file] = await prepare([{ type: "image", mimeType: "image/png", data: "AQID" }], "");
  if (!file) throw new Error("missing image");
  let reads = 0;
  const cache = new Map<string, Blob>();
  const connect = (on: boolean) => {
    const service = new Service(async (_, init) => {
      if (init.method === "PUT")
        return Response.json({ digest: file.part.digest, bytes: 3, media: file.media });
      reads++;
      return new Response(file.bytes, { headers: { "content-type": file.media } });
    }, cache);
    service.configure(on ? { link: table } : {});
    return service;
  };
  expect(await connect(true).upload(file)).toBe(true);
  expect((await connect(true).attachment(file.part))["data"]).toBe("AQID");
  expect(reads).toBe(0);
  await connect(false).attachment(file.part);
  expect(reads).toBe(1);
});

test("bad offers stay off, fixed limits only shrink the initial window", async () => {
  const limits: number[] = [];
  const service = new Service(async (_, init) => {
    const body: unknown = JSON.parse(String(init.body));
    if (typeof body === "object" && body && "limit" in body)
      limits.push(Number(body.limit));
    return Response.json({ first: 0, last: 0, events: [] });
  });
  for (const link of [undefined, { ...table, min: 2, max: 0 }, { ...table, max: 0 }]) {
    service.configure({ link });
    await service.transcript("n-a", {});
  }
  await service.transcript("n-a", { after: 0 });
  await service.transcript("n-a", { before: 1 });
  expect(limits).toEqual([128, 128, 32, 128, 128]);
});

test("failed writes are never retried by the policy", async () => {
  let calls = 0;
  const service = new Service(async () => {
    calls++;
    throw new Error("cut");
  });
  service.configure({ link: table });
  const result = await service.command({ tag: "prompt", session: "n-a", operation: "once", text: "one" });
  expect(result.tag).toBe("unknown");
  expect(calls).toBe(1);
});
