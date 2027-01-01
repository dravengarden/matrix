// A stand-in for the provider on loopback. It gives each block back behind a
// Chinese word, piece by piece, and costs nothing. Only tests start it.
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { setTimeout as pause } from "node:timers/promises";
import { record } from "../contract/contract.generated.ts";

export interface Asked {
  readonly blocks: readonly string[];
  readonly instructions: string;
  readonly store: unknown;
  readonly key: string;
}
export interface Fake {
  readonly url: string;
  readonly asked: Asked[];
  /** An HTTP status that the next requests get. */
  refuse: number | undefined;
  /** Between two pieces of an answer. */
  pace: number;
  /** What is done to a block before it is given back. */
  edit: (source: string) => string;
  close(): void;
}

const inner = (raw: unknown): string => {
  const content = record(raw) ? raw["content"] : undefined;
  const first: unknown = Array.isArray(content) ? content[0] : undefined;
  return record(first) && typeof first["text"] === "string" ? first["text"] : "";
};

export async function fakeOpenai(port = 0): Promise<Fake> {
  const asked: Asked[] = [];
  const fake = { url: "", asked, refuse: undefined, pace: 2, edit: (source: string) => source, close: () => { server.close(); server.closeAllConnections(); } } as Fake & { url: string };
  const server = createServer((request, response) => {
    void (async () => {
      let text = "";
      for await (const part of request) text += String(part);
      const body: unknown = JSON.parse(text);
      if (!record(body)) throw new Error("no request");
      const given: unknown = body["input"];
      const parts: unknown[] = Array.isArray(given) ? given : [];
      const input = typeof given === "string" ? given : inner(parts[1]);
      const instructions = typeof body["instructions"] === "string" ? body["instructions"] : inner(parts[0]);
      const code = /<<(\w+) 1>>/.exec(input)?.[1] ?? "";
      const found = [...input.matchAll(new RegExp(`<<${code} (\\d+)>>\\n([\\s\\S]*?)(?=\\n<<${code} |$)`, "g"))];
      asked.push({ blocks: found.map((one) => one[2] ?? ""), instructions, store: body["store"], key: request.headers.authorization ?? "" });
      if (fake.refuse !== undefined) return void response.writeHead(fake.refuse, { "content-type": "application/json" }).end("{}");
      response.writeHead(200, { "content-type": "text/event-stream" });
      const say = (value: unknown): unknown => response.write(`data: ${JSON.stringify(value)}\n\n`);
      const piece = async (delta: string): Promise<void> => {
        say({ type: "response.output_text.delta", delta });
        if (fake.pace > 0) await pause(fake.pace);
      };
      for (const [, index, source = ""] of found) {
        await piece(`<<${code} ${String(index)}>>\n译文：`);
        for (const word of fake.edit(source).split(/(?<= )/)) await piece(word);
        await piece("\n");
      }
      await piece(`<<${code} end>>`);
      say({ type: "response.completed", response: { usage: { input_tokens: 1000, output_tokens: 1000 } } });
      response.end();
    })().catch(() => response.destroy());
  });
  await new Promise<void>((ready) => server.listen(port, "127.0.0.1", ready));
  fake.url = `http://127.0.0.1:${String((server.address() as AddressInfo).port)}/v1`;
  return fake;
}

if (process.argv[2] === "--serve") {
  const fake = await fakeOpenai(Number(process.argv[3]));
  fake.pace = Number(process.argv[4] ?? "2");
  console.log(fake.url);
}
