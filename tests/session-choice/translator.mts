// The real companion with a stand-in for the provider, behind the service's
// paths. The service itself is in the join test of next/crates/service.
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { request, type IncomingMessage, type ServerResponse } from "node:http";
import { connect } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pause } from "./clock.mts";

interface Fake {
  readonly url: string;
  readonly asked: { readonly blocks: readonly string[] }[];
  refuse: number | undefined;
  pace: number;
  close(): void;
}
const hidden = (text: string): string => createHash("sha256").update(text).digest("hex");
const long = 420;
/** Long enough that only what is near the screen is translated. */
export const longText = ["# Long plan", "```sh\nrun --this 42\n```", ...Array.from({ length: long }, (_, n) =>
  `Paragraph ${String(n)} keeps \`code --flag-${String(n)}\`, [the link ${String(n)}](https://docs.example.invalid/${String(n)}) and ${String(n * 7)} units. ` +
  "It goes on with plain words about a plan that nobody has to read to the end. ".repeat(3).trim())].join("\n\n");
export const lastParagraph = `Paragraph ${String(long - 1)} keeps`;

export class Translator {
  readonly fake: Fake;
  readonly #dir: string;
  readonly #bundle: string;
  #child: ChildProcess | undefined;
  /** Bytes in a second that reach the page. */
  rate = Infinity;

  private constructor(fake: Fake, dir: string, bundle: string) {
    this.fake = fake;
    this.#dir = dir;
    this.#bundle = bundle;
  }
  static async start(): Promise<Translator> {
    const next = new URL("../../next/translator/", import.meta.url).pathname;
    execFileSync(join(next, "build.sh"), { stdio: ["ignore", "ignore", "inherit"] });
    const bundle = join(next, ".test");
    const { fakeOpenai } = (await import(join(bundle, "fake-openai.js"))) as { fakeOpenai: () => Promise<Fake> };
    const fake = await fakeOpenai();
    const dir = await mkdtemp(join(tmpdir(), "tr-"));
    await writeFile(join(dir, "key"), "a-key-that-is-none-at-all", { mode: 0o600 });
    await writeFile(join(dir, "spending.sqlite"), "");
    await writeFile(join(dir, "settings.json"), JSON.stringify({
      provider: fake.url, model: "stand-in", price: { input: 0.1, cachedInput: 0.01, cacheWrite: 0.125, output: 0.5 },
      limits: { dailyUsd: 1, monthlyUsd: 5 }, concurrency: 4, database: join(dir, "texts.sqlite"), spending: join(dir, "spending.sqlite"), max_database_mb: 64,
      api_key_file: join(dir, "key"), wiki: null,
    }));
    const translator = new Translator(fake, dir, bundle);
    await translator.run();
    return translator;
  }
  get #socket(): string { return join(this.#dir, "socket"); }
  get destination(): string { return new URL(this.fake.url).host; }

  async run(): Promise<void> {
    await rm(this.#socket, { force: true });
    this.#child = spawn(process.execPath, [join(this.#bundle, "main.js"), join(this.#dir, "settings.json"), "--socket", this.#socket],
      { stdio: ["ignore", "ignore", "pipe"] });
    let said = "";
    this.#child.stderr?.on("data", (part: Buffer) => { said += String(part); });
    for (let tries = 0; ; tries++) {
      const line = connect(this.#socket);
      const ready = await once(line, "connect").then(() => true, () => false);
      line.destroy();
      if (ready) return;
      const ended = this.#child.exitCode !== null;
      if (ended || tries >= 200) {
        this.#child.kill("SIGKILL");
        this.fake.close();
        throw new Error("the companion does not start: " + said);
      }
      await pause(50);
    }
  }
  /** As a crash: nothing is said and nothing is finished. */
  async kill(): Promise<void> {
    const gone = once(this.#child!, "exit");
    this.#child!.kill("SIGKILL");
    await gone;
  }
  async close(): Promise<void> {
    await this.kill();
    this.fake.close();
    await rm(this.#dir, { recursive: true, force: true });
  }

  /** What the service does with a request of the page. */
  async answer(method: string, target: string, body: string, reply: ServerResponse): Promise<void> {
    const path = target.replace("/v1/translation/documents", "/v1/translations").replace("/v1/translation/usage", "/v1/usage");
    let sent = body;
    if (path === "/v1/translations") {
      const asked = JSON.parse(body) as { library: string; path: string };
      sent = JSON.stringify({ ...asked, library: hidden(asked.library + asked.path), path: hidden(asked.path) });
    }
    const line = request({ socketPath: this.#socket, method, path, headers: {
      "x-torres-owner": hidden("person"), "x-destination": this.destination, "content-type": "application/json" } });
    reply.once("close", () => line.destroy());
    const got = once(line, "response") as Promise<[IncomingMessage]>;
    line.end(sent === "" ? undefined : sent);
    const [answer] = await got.catch(() => [undefined]);
    if (answer === undefined) return void reply.writeHead(503).end();
    const type = answer.headers["content-type"];
    reply.writeHead(answer.statusCode ?? 503, type === undefined ? {} : { "content-type": type });
    try {
      for await (const part of answer) {
        const bytes = part as Buffer;
        for (let at = 0; at < bytes.length; at += 1024) {
          const piece = bytes.subarray(at, at + 1024);
          if (this.rate !== Infinity) await pause((piece.length / this.rate) * 1000);
          reply.write(piece);
        }
      }
    } catch { /* One of both ends is gone. */ }
    reply.end();
  }
}
