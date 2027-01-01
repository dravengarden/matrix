// A service, its real edge, a line that can be cut or stand still, and the gateway.
// Everything is on loopback and made up.
import { spawn, execFileSync, type ChildProcess } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer, type IncomingMessage, type ServerResponse, type Server } from "node:http";
import * as http2 from "node:http2";
import * as net from "node:net";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

export const here = dirname(fileURLToPath(import.meta.url));
export const NAME = "gateway.test", SERVICE = "service.test", PAGE = `https://${SERVICE}`;
export const need = (name: string): string => {
  const value = process.env[name];
  if (value === undefined || value === "") throw new Error(`${name} is not set`);
  return value;
};
export const sleep = (ms: number): Promise<void> => new Promise((done) => setTimeout(done, ms));
export async function until(what: string, good: () => boolean | Promise<boolean>, ms = 15_000): Promise<number> {
  const from = Date.now();
  while (!(await good())) {
    if (Date.now() - from > ms) throw new Error(`waited ${ms} ms for: ${what}`);
    await sleep(20);
  }
  return Date.now() - from;
}
export const free = (): Promise<number> => new Promise((done) => {
  const probe = net.createServer().listen(0, "127.0.0.1", () => {
    const { port } = probe.address() as net.AddressInfo;
    probe.close(() => done(port));
  });
});

/** Passes bytes on until it is told to cut or to stand still. */
export class Wire {
  readonly #server: net.Server;
  readonly #pairs = new Set<[net.Socket, net.Socket]>();
  #stuck = false;
  #closed = false;
  opened = 0;
  /** Bytes towards the service since the last look. */
  up = 0;
  /** Cut as soon as so many bytes went towards the service or came back. */
  limit: { up?: number; down?: number } | undefined;
  port = 0;
  constructor(to: () => number) {
    this.#server = net.createServer({ noDelay: true }, (near) => {
      if (this.#closed) { near.destroy(); return; }
      this.opened++;
      const far = net.connect({ port: to(), host: "127.0.0.1", noDelay: true });
      const pair: [net.Socket, net.Socket] = [near, far];
      this.#pairs.add(pair);
      const pass = (from: net.Socket, into: net.Socket, way: "up" | "down"): void => {
        from.on("data", (data: Buffer) => {
          if (this.#stuck) return;
          if (way === "up") this.up += data.length;
          const left = this.limit?.[way];
          if (left !== undefined) {
            if (data.length >= left) {
              into.write(data.subarray(0, left));
              this.limit = undefined;
              setTimeout(() => this.cut(), 5);
              return;
            }
            this.limit = { ...this.limit, [way]: left - data.length };
          }
          if (!into.write(data)) { from.pause(); into.once("drain", () => from.resume()); }
        });
        const end = (): void => {
          if (this.#stuck) return;
          near.destroy(); far.destroy(); this.#pairs.delete(pair);
        };
        from.on("close", end); from.on("error", () => undefined);
      };
      pass(near, far, "up"); pass(far, near, "down");
    });
  }
  async listen(): Promise<this> {
    await new Promise<void>((done) => this.#server.listen(0, "127.0.0.1", done));
    this.port = (this.#server.address() as net.AddressInfo).port;
    return this;
  }
  get open(): number { return this.#pairs.size; }
  cut(): void { for (const pair of this.#pairs) for (const socket of pair) socket.resetAndDestroy(); this.#pairs.clear(); }
  /** Connections stay open and nothing moves, as on a line without a route. */
  stick(): void { this.#stuck = true; }
  /** New connections are refused as well. */
  close(): void { this.#closed = true; this.cut(); }
  /** After a test that ended early. */
  release(): void { if (this.#stuck || this.#closed) this.restore(); }
  restore(): void { this.#stuck = false; this.#closed = false; this.cut(); }
  end(): void { this.cut(); this.#server.close(); }
}

export interface Seen { readonly path: string; readonly headers: IncomingMessage["headers"]; readonly body: string; ended: boolean; closed: boolean }
export type Handle = (request: IncomingMessage, response: ServerResponse, seen: Seen) => void;

export class Stand {
  readonly dir = mkdtempSync(join(tmpdir(), "gateway-"));
  readonly seen: Seen[] = [];
  /** Operations that the service has carried out. */
  readonly done: string[] = [];
  handle: Handle | undefined;
  log = "";
  #service: Server | undefined;
  readonly #children = new Map<string, ChildProcess>();
  #ports = { service: 0, edge: 0, gateway: 0 };
  /** The line for calls, the one for streams and uploads, and the phone's. */
  far!: Wire; long!: Wire; near!: Wire;
  /** Where the gateway finds the lines, when they are not the wires. */
  at: readonly [string, string] | undefined;
  get edgePort(): number { return this.#ports.edge; }
  readonly #wires: Wire[] = [];
  get lines(): Wire[] { return [this.far, this.long]; }

  async start(): Promise<this> {
    for (const name of [NAME, SERVICE]) {
      const file = join(this.dir, name);
      execFileSync("openssl", ["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "2",
        "-subj", `/CN=${name}`, "-addext", `subjectAltName=DNS:${name}`, "-keyout", `${file}.key`, "-out", `${file}.crt`], { stdio: "ignore" });
    }
    this.#ports = { service: await free(), edge: await free(), gateway: await free() };
    this.far = await new Wire(() => this.#ports.edge).listen();
    this.long = await new Wire(() => this.#ports.edge).listen();
    this.near = await new Wire(() => this.#ports.gateway).listen();
    this.#wires.push(...this.lines, this.near);
    await this.startService();
    await this.startEdge();
    await this.startGateway();
    return this;
  }
  async startService(): Promise<void> {
    const server = this.#service = createServer((request, response) => {
      const parts: Buffer[] = [];
      const seen: Seen = { path: request.url ?? "", headers: request.headers, body: "", ended: false, closed: false };
      if (seen.path === "/healthz") { response.writeHead(200).end(); return; }
      this.seen.push(seen);
      response.on("close", () => { seen.closed = true; });
      request.on("error", () => undefined);
      request.on("data", (part: Buffer) => parts.push(part));
      request.on("end", () => {
        Object.assign(seen, { body: Buffer.concat(parts).toString(), ended: true });
        const operation = /"operation":"([^"]+)"/.exec(seen.body)?.[1];
        if (operation !== undefined) this.done.push(operation);
        if (this.handle !== undefined) { this.handle(request, response, seen); return; }
        response.writeHead(200, { "content-type": "application/json", "matrix-ledger": "abc", "cache-control": "no-store" });
        response.end(JSON.stringify({ tag: "accepted", operation }));
      });
    });
    server.keepAliveTimeout = 65_000;
    await new Promise<void>((done) => server.listen(this.#ports.service, "127.0.0.1", done));
  }
  async stopService(): Promise<void> {
    const server = this.#service;
    if (server === undefined) return;
    this.#service = undefined;
    server.closeAllConnections();
    await new Promise((done) => server.close(done));
  }
  async #run(name: string, program: string, args: string[], env: NodeJS.ProcessEnv, port: number, keep = false): Promise<void> {
    const child = spawn(program, args, { env: { ...process.env, ...env }, stdio: ["ignore", "pipe", "pipe"] });
    this.#children.set(name, child);
    let said = "";
    for (const stream of [child.stdout, child.stderr]) stream.on("data", (data: Buffer) => {
      said += data.toString();
      if (keep) this.log += data.toString();
    });
    await until(`${name} on ${port}`, () => {
      if (child.exitCode !== null) throw new Error(`${name} ended: ${said}`);
      return new Promise((done) => {
        const probe = net.connect({ port, host: "127.0.0.1" }, () => { probe.destroy(); done(true); });
        probe.on("error", () => done(false));
      });
    });
  }
  async startEdge(): Promise<void> {
    const file = join(this.dir, "Caddyfile");
    // The installed edge, with a made-up certificate and port.
    const installed = readFileSync(join(here, "../install/Caddyfile"), "utf8")
      .replace("log default {", "admin off\n\tauto_https off\n\tpersist_config off\n\tlog default {")
      .replace("127.0.0.1:8081", `127.0.0.1:${this.#ports.service}`)
      .replace("{$PUBLIC_NAME} {", `https://${SERVICE}:${this.#ports.edge} {\n\tbind 127.0.0.1\n\ttls ${this.dir}/${SERVICE}.crt ${this.dir}/${SERVICE}.key`);
    writeFileSync(file, installed);
    await this.#run("edge", need("CADDY"), ["run", "--adapter", "caddyfile", "--config", file],
      { XDG_DATA_HOME: this.dir, XDG_CONFIG_HOME: this.dir }, this.#ports.edge);
  }
  async startGateway(): Promise<void> {
    await this.#run("gateway", need("CADDY"), ["run", "--adapter", "caddyfile", "--config", process.env["PLACE_CONFIG"] ?? join(here, "Caddyfile")], {
      XDG_DATA_HOME: this.dir, XDG_CONFIG_HOME: this.dir, PAGE_ORIGIN: PAGE, SERVICE_NAME: SERVICE,
      PLACE_ADDRESS: `https://${NAME}:${this.#ports.gateway}`, PLACE_BIND: "127.0.0.1", PLACE_CERT: join(this.dir, `${NAME}.crt`), PLACE_KEY: join(this.dir, `${NAME}.key`),
      SERVICE_TRUST: `tls_trust_pool file ${join(this.dir, `${SERVICE}.crt`)}`, LINE_A: this.at?.[0] ?? `127.0.0.1:${this.far.port}`, LINE_B: this.at?.[1] ?? `127.0.0.1:${this.long.port}`,
    }, this.#ports.gateway, true);
  }
  pid(name: string): number { return this.#children.get(name)?.pid ?? 0; }
  async stop(name: "edge" | "gateway", signal: NodeJS.Signals = "SIGKILL"): Promise<void> {
    const child = this.#children.get(name);
    if (child === undefined) return;
    this.#children.delete(name);
    if (child.exitCode !== null) return;
    const gone = new Promise((done) => child.once("exit", done));
    child.kill(signal);
    await gone;
  }
  /** One phone: one HTTP/2 connection through the gateway, or straight to the edge. */
  phone(straight = false): Phone {
    return new Phone(straight ? this.#ports.edge : this.near.port, straight ? SERVICE : NAME, readFileSync(join(this.dir, `${straight ? SERVICE : NAME}.crt`)));
  }
  async end(): Promise<void> {
    await this.stop("gateway"); await this.stop("edge"); await this.stopService();
    for (const wire of this.#wires) wire.end();
    rmSync(this.dir, { recursive: true, force: true });
  }
}

export interface Reply { status: number; headers: http2.IncomingHttpHeaders; body: Buffer; /** Ended as it should. */ whole: boolean }
export class Phone {
  readonly session: http2.ClientHttp2Session;
  readonly #name: string;
  readonly #straight: boolean;
  readonly #host: string;
  constructor(port: number, name: string, ca: Buffer) {
    this.#name = name;
    this.#straight = name === SERVICE;
    // The edge of the service here goes by its name alone, as on its real port.
    this.#host = name;
    this.session = http2.connect(`https://${name}:${port}`, { ca, servername: name, lookup: (_host, options, done) => {
      if (typeof options === "object" && options.all === true) (done as unknown as (e: null, a: object[]) => void)(null, [{ address: "127.0.0.1", family: 4 }]);
      else done(null, "127.0.0.1", 4);
    } });
    this.session.on("error", () => undefined);
  }
  open(path: string, headers: Record<string, string> = {}, body?: string | null): http2.ClientHttp2Stream {
    const stream = this.session.request({
      ":method": body === undefined ? "GET" : "POST", ":path": path, ":authority": this.#host,
      origin: PAGE, cookie: this.#straight ? "__Host-session=very-secret" : "other=word; __Secure-place=very-secret", ...(body === undefined ? {} : { "content-type": "application/json", ...(typeof body === "string" ? { "content-length": String(Buffer.byteLength(body)) } : {}) }), ...headers,
    }, { endStream: body === undefined });
    stream.on("error", () => undefined);
    if (typeof body === "string") stream.end(body);
    return stream;
  }
  ask(path: string, headers: Record<string, string> = {}, body?: string): Promise<Reply> { return answer(this.open(path, headers, body)); }
  end(): void { this.session.destroy(); }
}
export function answer(stream: http2.ClientHttp2Stream): Promise<Reply> {
  return new Promise((done) => {
    const reply: Reply = { status: 0, headers: {}, body: Buffer.alloc(0), whole: false };
    const parts: Buffer[] = [];
    let ended = false;
    stream.on("response", (headers) => { reply.headers = headers; reply.status = Number(headers[":status"]); });
    stream.on("data", (part: Buffer) => parts.push(part));
    stream.on("end", () => { ended = true; });
    stream.on("close", () => done({ ...reply, body: Buffer.concat(parts), whole: ended && stream.rstCode === 0 && reply.status !== 0 }));
  });
}
