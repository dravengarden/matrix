// A service, its real edge, a line that can be cut or stand still, and the gateway.
// Everything is on loopback and made up.
import { spawn, execFileSync, type ChildProcess } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer, type IncomingMessage, type ServerResponse, type Server } from "node:http";
import * as http2 from "node:http2";
import * as net from "node:net";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

export const here = dirname(fileURLToPath(import.meta.url));
/** The service has one name, here and there. */
export const NAME = "service.test", PAGE = `https://${NAME}`;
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

/** What the unit of a line starts, with other names, ports and files. */
export function lineArgs(at: { readonly known: string; readonly key: string; readonly proxy: string; readonly listen: string; readonly edge: string; readonly user: string }): string[] {
  const command = /^ExecStart=\S+ (.*)$/m.exec(readFileSync(join(here, "matrix-place-link@.service"), "utf8"))?.[1];
  if (command === undefined) throw new Error("the unit starts nothing");
  const filled = command.replace("/etc/matrix-place/known_hosts", at.known).replace("%d/key", at.key)
    .replace("/usr/bin/nc", need("NC")).replace("${PROXY}", at.proxy).replaceAll("%%", "%")
    .replace("${LISTEN}", at.listen).replace("${EDGE}", at.edge).replace("matrix-place-link@${HOST}", at.user);
  return [...filled.matchAll(/"([^"]*)"|(\S+)/g)].map(([, quoted, plain]) => quoted ?? plain ?? "");
}
/** `sshd.conf` for one user of this host and one edge, as a whole configuration. */
export function sshdRules(user: string, key: string, edge: string, door: string): string {
  const rules = readFileSync(join(here, "sshd.conf"), "utf8").replace("matrix-place-link\n", `${user}\n`)
    .replace("/etc/matrix-place/link.pub", key).replace("100.64.0.2:443", edge);
  return `${door}\nStrictModes no\nPidFile none\nUsePAM no\nPerSourcePenalties no\n${rules}`;
}
/** SOCKS5 without a password, as the local door to an exit. */
export const socksDoor = (held?: Set<net.Socket>): net.Server => net.createServer({ noDelay: true }, (near) => {
  held?.add(near);
  near.on("error", () => undefined); near.on("close", () => held?.delete(near));
  near.once("data", () => {
    near.write(Buffer.from([5, 0]));
    near.once("data", (ask: Buffer) => {
      const size = ask[4] ?? 0;
      const [host, port] = ask[3] === 1 ? [ask.subarray(4, 8).join("."), ask.readUInt16BE(8)] : [ask.subarray(5, 5 + size).toString(), ask.readUInt16BE(5 + size)];
      const far = net.connect({ host, port, noDelay: true }, () => { near.write(Buffer.from([5, 0, 0, 1, 0, 0, 0, 0, 0, 0])); near.pipe(far); far.pipe(near); });
      far.on("error", () => near.destroy()); far.on("close", () => near.destroy()); near.on("close", () => far.destroy());
    });
  });
});

/** Passes bytes on until it is told to cut or to stand still. */
export class Wire {
  readonly #server: net.Server;
  readonly #pairs = new Set<[net.Socket, net.Socket]>();
  #stuck = false;
  /** Each way, in ms. */
  delay = 0;
  /** Bytes come back no faster than this, per second. */
  rate: number | undefined;
  #free = 0;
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
        const late: { readonly data: Buffer; readonly due: number }[] = [];
        const next = (): void => {
          while (late[0] !== undefined && late[0].due <= Date.now()) {
            const one = late.shift();
            if (one !== undefined && !this.#stuck) into.write(one.data);
          }
          if (late[0] !== undefined) setTimeout(next, Math.max(1, late[0].due - Date.now()));
        };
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
          if (this.delay > 0 || this.rate !== undefined || late.length > 0) {
            const now = Date.now();
            if (this.rate !== undefined) this.#free = Math.max(now, this.#free) + data.length * 1000 / this.rate;
            // Never before what came first, also when the delay changes.
            late.push({ data, due: Math.max(now + this.delay, this.#free, late.at(-1)?.due ?? 0) });
            if (late.length === 1) setTimeout(next, this.delay);
            return;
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
  #ports = { service: 0, edge: 0, gateway: 0, door: 0 };
  /** Two ways, each with a line for calls and a long one, and the phone's. */
  aCalls!: Wire; aLong!: Wire; bCalls!: Wire; bLong!: Wire; near!: Wire;
  /** Where the gateway finds the lines, when they are not the wires. */
  at: Record<"A_CALLS" | "A_LONG" | "B_CALLS" | "B_LONG", string> | undefined;
  /** Where a node of the service is on this host. */
  node: string | undefined;
  /** With the program that chooses the way. */
  choose = false;
  /** Where `watch.py` or a test listens. */
  watch = "127.0.0.1:9";
  readonly state = join(this.dir, "state");
  readonly page = join(this.dir, "page");
  get edgePort(): number { return this.#ports.edge; }
  /** Is a phone refused before it can say anything? */
  refuses(): Promise<boolean> {
    return new Promise((done) => {
      const probe = net.connect(this.#ports.gateway, "127.0.0.1", () => { probe.destroy(); done(false); });
      probe.on("error", (error: NodeJS.ErrnoException) => done(error.code === "ECONNREFUSED"));
    });
  }
  readonly #wires: Wire[] = [];
  get a(): Wire[] { return [this.aCalls, this.aLong]; }
  get b(): Wire[] { return [this.bCalls, this.bLong]; }
  get lines(): Wire[] { return [...this.a, ...this.b]; }
  get lineEnv(): Record<string, string> {
    const at = (wire: Wire): string => `127.0.0.1:${wire.port}`;
    return this.at ?? { A_CALLS: at(this.aCalls), A_LONG: at(this.aLong), B_CALLS: at(this.bCalls), B_LONG: at(this.bLong) };
  }
  /** Is b the better way now? */
  get prefersB(): boolean { return existsSync(join(this.state, "prefer-b")); }

  async start(): Promise<this> {
    mkdirSync(this.state); mkdirSync(join(this.page, "assets"), { recursive: true });
    const file = join(this.dir, NAME);
    execFileSync("openssl", ["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "2",
      "-subj", `/CN=${NAME}`, "-addext", `subjectAltName=DNS:${NAME}`, "-keyout", `${file}.key`, "-out", `${file}.crt`], { stdio: "ignore" });
    this.#ports = { service: await free(), edge: await free(), gateway: await free(), door: await free() };
    for (const name of ["aCalls", "aLong", "bCalls", "bLong"] as const) this[name] = await new Wire(() => this.#ports.edge).listen();
    this.near = await new Wire(() => this.#ports.gateway).listen();
    this.#wires.push(...this.lines, this.near);
    await this.startService();
    await this.startEdge();
    if (this.choose) this.startChoice();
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
      .replace("{$PUBLIC_NAME} {", `https://${NAME}:${this.#ports.edge} {\n\tbind 127.0.0.1\n\ttls ${this.dir}/${NAME}.crt ${this.dir}/${NAME}.key`);
    writeFileSync(file, installed);
    await this.#run("edge", need("CADDY"), ["run", "--adapter", "caddyfile", "--config", file],
      { XDG_DATA_HOME: this.dir, XDG_CONFIG_HOME: this.dir }, this.#ports.edge);
  }
  async startGateway(): Promise<void> {
    await this.#run("gateway", need("CADDY"), ["run", "--adapter", "caddyfile", "--config", process.env["PLACE_CONFIG"] ?? join(here, "Caddyfile"), "--pidfile", join(this.dir, "pid")], {
      XDG_DATA_HOME: this.dir, XDG_CONFIG_HOME: this.dir, ...this.lineEnv,
      PLACE_NAME: NAME, PLACE_ADDRESS: `https://${NAME}:${this.#ports.gateway}`, PLACE_BIND: "127.0.0.1", PLACE_FROM: "127.0.0.1",
      PLACE_CERT: join(this.dir, `${NAME}.crt`), PLACE_KEY: join(this.dir, `${NAME}.key`),
      PLACE_STATE: this.state, PLACE_PAGE: this.page, PLACE_WATCH: this.watch,
      ...(this.node === undefined ? {} : { PLACE_ANSWERS: "node", PLACE_NODE: this.node }), PLACE_MAIN_PORT: String(this.#ports.door),
      SERVICE_TRUST: `tls_trust_pool file ${join(this.dir, `${NAME}.crt`)}`,
    }, this.#ports.gateway, true);
    // As its unit: once `prefer.py` has ended it, it waits for a way.
    const child = this.#children.get("gateway");
    if (this.choose) child?.once("exit", () => {
      if (this.#children.get("gateway") !== child) return;
      this.#children.delete("gateway");
      void (async () => {
        await until("a way is back", () => !this.shut || this.#over, 600_000);
        if (!this.#over) await this.startGateway();
      })();
    });
  }
  /** Does no way lead to the service? */
  get shut(): boolean { return existsSync(join(this.state, "no-way")); }
  #over = false;
  /** `prefer.py`, as its unit starts it. */
  startChoice(): void {
    const child = spawn(need("PYTHON"), ["-I", "-B", join(here, "prefer.py")], { stdio: ["ignore", "pipe", "inherit"], env: {
      ...process.env, ...this.lineEnv, PLACE_NAME: NAME, PLACE_CA: join(this.dir, `${NAME}.crt`), PLACE_NODE: this.node ?? "", PLACE_STATE: this.state, PLACE_WATCH: this.watch, PLACE_PID: join(this.dir, "pid") } });
    child.stdout.on("data", (data: Buffer) => { this.said += data.toString(); });
    this.#children.set("choice", child);
  }
  /** What `prefer.py` wrote about its changes. */
  said = "";
  pid(name: string): number { return this.#children.get(name)?.pid ?? 0; }
  async stop(name: "edge" | "gateway" | "choice", signal: NodeJS.Signals = "SIGKILL"): Promise<void> {
    const child = this.#children.get(name);
    if (child === undefined) return;
    this.#children.delete(name);
    if (child.exitCode !== null) return;
    const gone = new Promise((done) => child.once("exit", done));
    child.kill(signal);
    await gone;
  }
  get gatewayPort(): number { return this.#ports.gateway; }
  /** One phone: one HTTP/2 connection through the gateway, or straight to the edge. */
  phone(straight = false): Phone {
    return new Phone(straight ? this.#ports.edge : this.near.port, NAME, readFileSync(join(this.dir, `${NAME}.crt`)));
  }
  async end(): Promise<void> {
    this.#over = true;
    await this.stop("choice"); await this.stop("gateway"); await this.stop("edge"); await this.stopService();
    for (const wire of this.#wires) wire.end();
    rmSync(this.dir, { recursive: true, force: true });
  }
}

export interface Reply { status: number; headers: http2.IncomingHttpHeaders; body: Buffer; /** Ended as it should. */ whole: boolean }
export class Phone {
  readonly session: http2.ClientHttp2Session;
  readonly #name: string;
  constructor(port: number, name: string, ca: Buffer) {
    this.#name = name;
    this.session = http2.connect(`https://${name}:${port}`, { ca, servername: name, lookup: (_host, options, done) => {
      if (typeof options === "object" && options.all === true) (done as unknown as (e: null, a: object[]) => void)(null, [{ address: "127.0.0.1", family: 4 }]);
      else done(null, "127.0.0.1", 4);
    } });
    this.session.on("error", () => undefined);
  }
  open(path: string, headers: Record<string, string> = {}, body?: string | null): http2.ClientHttp2Stream {
    const stream = this.session.request({
      ":method": body === undefined ? "GET" : "POST", ":path": path, ":authority": this.#name,
      origin: PAGE, cookie: "__Host-session=very-secret", ...(body === undefined ? {} : { "content-type": "application/json", ...(typeof body === "string" ? { "content-length": String(Buffer.byteLength(body)) } : {}) }), ...headers,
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
export type Row = Record<string, string | number> & { event: string };
/** Stands in for the collector of Vela on the same host. */
export class Collector {
  readonly rows: Row[] = [];
  raw = "";
  readonly path: string;
  readonly #server = createServer((request, response) => {
    let body = "";
    request.on("data", (part: Buffer) => { body += part.toString(); });
    request.on("end", () => {
      this.raw += body;
      const report = JSON.parse(body) as { resourceLogs: { scopeLogs: { logRecords: { eventName: string; traceId?: string; spanId?: string; attributes: { key: string; value: Record<string, string | number> }[] }[] }[] }[] };
      for (const record of report.resourceLogs[0]?.scopeLogs[0]?.logRecords ?? [])
        this.rows.push({ event: record.eventName, trace: record.traceId ?? "", span: record.spanId ?? "", ...Object.fromEntries(record.attributes.map(({ key, value }) => {
          const [kind, one = ""] = Object.entries(value)[0] ?? [];
          return [key, kind === "stringValue" ? one : Number(one)];
        })) });
      response.writeHead(200).end("{}");
    });
  });
  constructor(path: string) { this.path = path; }
  async open(): Promise<this> { await new Promise<void>((done) => this.#server.listen(this.path, done)); return this; }
  async close(): Promise<void> { this.#server.closeAllConnections(); await new Promise((done) => this.#server.close(done)); }
}
