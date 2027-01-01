import { createHash } from "node:crypto";
import { expect, test } from "bun:test";
import { readObject } from "./fixture/inspect.ts";
import { Service } from "./service.ts";

test("a short opening accepts one complete exchange while keeping the legacy limit", async () => {
  const service = new Service(async (_path, init) => {
    expect(readObject(init.body)).toEqual({session: "n-a", limit: 32});
    expect(new Headers(init.headers).get("matrix-reads")?.split(",")).toContain("complete64");
    expect(new Headers(init.headers).get("matrix-reads")?.split(",")).toContain("screen160");
    return Response.json({first: 1, last: 58, events: Array.from({length: 58}, (_, i) => ({
      position: i + 1, frame: "{}",
    }))});
  });
  const reply = await service.transcript("n-a", {limit:32});
  expect(reply.events.length).toBe(58);
});

test("a short phone page restores the exact worker bytes and prompt ownership", async () => {
  const worker = '{"frame":{"type":"worker_event","runtime_seq":';
  const tail = ',"event":{"event":"update","text":';
  const pieces = [
    {position: 1, frame: '1,"event":{"event":"turn_started"}}}', prompt: "prompt-1"},
    {position: 2, seq: 2, left: "", middle: tail, right: "}}}", text_first: false, texts: ['"Hi"', '"!"']},
  ];
  const read = (prefix: string) => new Service(async () =>
    Response.json({first: 1, last: 3, worker: prefix, pieces})).transcript("n-a", {limit:32});
  expect<unknown>((await read(worker)).events).toEqual([
    {position: 1, frame: worker + '1,"event":{"event":"turn_started"}}}', prompt: "prompt-1"},
    {position: 2, frame: worker + "2" + tail + '"Hi"}}}'},
    {position: 3, frame: worker + "3" + tail + '"!"}}}'},
  ]);
  await expect(read("x".repeat(513) + worker)).rejects.toThrow();
  await expect(read("broken")).rejects.toThrow();
});

test("the opening screen checks both packets, including the connecting positions", async () => {
  const part = (start: number, count: number) => ({first:1,last:160,events:Array.from({length:count},
    (_,i)=>({position:start+i,frame:"{}"}))});
  const read = (start: number, count: number, older = false) =>
    new Service(async () => Response.json({screen:[part(start,count), part(33,128)]}))
      .transcript("n-a", older ? {before:161,limit:32} : {limit:32});
  expect((await read(1,32)).events.length).toBe(160);
  await expect(read(1,31)).rejects.toThrow();
  await expect(read(1,33)).rejects.toThrow();
  await expect(read(1,32,true)).rejects.toThrow();
});

test("a reload reuses decoded events after a packed opening or a 37 overlap", async () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, "sessionStorage");
  const entries = new Map<string, string>();
  Object.defineProperty(globalThis, "sessionStorage", { configurable: true, value: {
    getItem: (key: string) => entries.get(key),
    setItem: (key: string, value: string) => entries.set(key, value),
    removeItem: (key: string) => entries.delete(key),
  }});
  try {
    const hints: (string | null)[] = [];
    const open = () => new Service(async (_, init) => {
      hints.push(new Headers(init.headers).get("matrix-tail"));
      if (hints.length === 1) return Response.json({first: 1, last: 3, pieces: [
        {frame: "{}", position: 1},
        {position: 2, seq: 2, left: "[", middle: ",", right: "]", text_first: false, texts: ["1", "2"]},
      ]});
      if (hints.length === 2) return Response.json({first: 1, last: 4, reuse: 3,
        events: [{frame: "{}", position: 4}]});
      return Response.json({first: 1, last: 4, reuse: 4, events: []});
    }, undefined, undefined, undefined, undefined, undefined, () => "one").transcript("n-a", {limit: 32});
    const events = ["{}", "[2,1]", "[3,2]", "{}"].map((frame, i) => ({position: i + 1, frame}));
    await open();
    await open();
    expect<unknown>((await open()).events).toEqual(events);
    for (const size of [3, 4]) {
      const digest = createHash("sha256").update(JSON.stringify(events.slice(0, size))).digest("hex");
      expect(hints[size - 2]).toBe("1-" + String(size) + ":" + digest);
    }
  } finally {
    if (previous != null) Object.defineProperty(globalThis, "sessionStorage", previous);
    else Reflect.deleteProperty(globalThis, "sessionStorage");
  }
});
