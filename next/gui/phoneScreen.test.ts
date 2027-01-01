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
