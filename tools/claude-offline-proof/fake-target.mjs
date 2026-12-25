// The execution target behind the launcher's proxies: files and processes of
// this machine, reached only over the launcher's own connection. Every request
// is logged, so what a side question caused on the target is visible.
import { spawn } from "node:child_process";
import {
  lstat,
  mkdir,
  readdir,
  readFile,
  realpath,
  rm,
  stat,
  writeFile,
} from "node:fs/promises";
import { randomUUID } from "node:crypto";
import { createServer } from "node:net";
import { createInterface } from "node:readline";
import { fileURLToPath, pathToFileURL } from "node:url";

export class FakeTarget {
  log = [];
  runs = [];
  sockets = new Set();
  jobs = new Map();
  sessionId = randomUUID();

  constructor({ home, cwd, token, environment }) {
    Object.assign(this, { home, cwd, token, environment });
  }

  async start() {
    this.server = createServer((socket) => this.accept(socket));
    await new Promise((resolve) => this.server.listen(0, "127.0.0.1", resolve));
    this.endpoint = `ws://127.0.0.1:${this.server.address().port}/`;
  }

  accept(socket) {
    let admitted = false;
    this.sockets.add(socket);
    socket.on("error", () => {});
    socket.on("close", () => this.sockets.delete(socket));
    createInterface({ input: socket }).on("line", async (line) => {
      const frame = JSON.parse(line);
      if (!admitted) {
        admitted = frame.Authorization === `Bearer ${this.token}`;
        if (!admitted) socket.destroy();
        return;
      }
      if (frame.id === undefined) return;
      const { id, method, params } = frame;
      this.log.push({ at: Date.now(), method, params });
      let reply;
      try {
        reply = { id, result: await this.answer(method, params) };
      } catch (error) {
        const message =
          error.code === "ENOENT" ? "No such file or directory (os error 2)" : error.message;
        reply = { id, error: { code: error.unknown ? -32601 : -32000, message } };
      }
      if (!socket.destroyed) socket.write(JSON.stringify(reply) + "\n");
    });
  }

  notify(method, params) {
    for (const socket of this.sockets) socket.write(JSON.stringify({ method, params }) + "\n");
  }

  disconnect() {
    for (const socket of this.sockets) socket.destroy();
  }

  async answer(method, params) {
    const path = params?.path ? fileURLToPath(params.path) : undefined;
    switch (method) {
      case "initialize":
        return {
          sessionId: this.sessionId,
          environmentInfo: {
            executorVersion: "0.159.3",
            platformOs: "linux",
            cwd: pathToFileURL(this.cwd).href,
            shell: { path: "/bin/bash" },
            userHomeDir: pathToFileURL(this.home).href,
          },
        };
      case "fs/getMetadata": {
        const link = await lstat(path);
        const real = link.isSymbolicLink() ? await stat(path) : link;
        return {
          isFile: real.isFile(),
          isDirectory: real.isDirectory(),
          isSymlink: link.isSymbolicLink(),
          size: real.size,
        };
      }
      case "fs/canonicalize":
        return { path: pathToFileURL(await realpath(path)).href };
      case "fs/readFile":
        return { dataBase64: (await readFile(path)).toString("base64") };
      case "fs/writeFile":
        await writeFile(path, Buffer.from(params.dataBase64, "base64"));
        return {};
      case "fs/createDirectory":
        await mkdir(path, { recursive: params.recursive === true });
        return {};
      case "fs/remove":
        await rm(path, { recursive: params.recursive === true, force: params.force === true });
        return {};
      case "fs/readDirectory":
        return {
          entries: (await readdir(path, { withFileTypes: true })).map((entry) => ({
            fileName: entry.name,
            isFile: entry.isFile(),
            isDirectory: entry.isDirectory(),
          })),
        };
      case "process/start":
        return this.begin(params);
      case "process/read":
        return await this.read(params);
      case "process/write": {
        const job = this.jobs.get(params.processId);
        if (!job || job.exited) throw new Error("unknown process");
        job.child.stdin.write(Buffer.from(params.chunk, "base64"));
        return { status: "accepted" };
      }
      case "process/terminate":
        this.kill(this.jobs.get(params.processId));
        return {};
    }
    throw Object.assign(new Error("Method not found"), { unknown: true });
  }

  begin({ processId, argv, cwd, pipeStdin, envPolicy }) {
    const child = spawn(argv[0], argv.slice(1), {
      cwd: fileURLToPath(cwd),
      env: { ...this.environment, ...envPolicy.set },
      stdio: [pipeStdin ? "pipe" : "ignore", "pipe", "pipe"],
      detached: true,
    });
    const run = { argv: argv.map((part) => part.slice(-600)), output: "" };
    this.runs.push(run);
    const job = { child, chunks: [], seq: 0, exited: false, wakes: new Set() };
    const wake = () => {
      for (const one of job.wakes) one();
    };
    child.stdin?.on("error", () => {});
    for (const stream of ["stdout", "stderr"]) {
      child[stream].on("data", (data) => {
        if (run.output.length < 2000) run.output += data;
        job.chunks.push({ seq: ++job.seq, stream, chunk: data.toString("base64") });
        this.notify("process/output", { processId, seq: job.seq });
        wake();
      });
    }
    const ended = (code) => {
      if (job.exited) return;
      run.code = code;
      Object.assign(job, { exited: true, code: code ?? 143 });
      this.notify("process/exited", { processId, seq: ++job.seq, exitCode: job.code });
      wake();
    };
    child.on("error", () => ended(127));
    child.on("close", ended);
    this.jobs.set(processId, job);
    return { processId };
  }

  async read({ processId, afterSeq, waitMs }) {
    const job = this.jobs.get(processId);
    if (!job) throw new Error("unknown process");
    const after = afterSeq ?? 0;
    const fresh = () => job.chunks.filter((chunk) => chunk.seq > after);
    if (!job.exited && !fresh().length && waitMs > 0) {
      await new Promise((resolve) => {
        const wake = () => {
          clearTimeout(timer);
          job.wakes.delete(wake);
          resolve();
        };
        const timer = setTimeout(wake, waitMs);
        job.wakes.add(wake);
      });
    }
    return {
      chunks: fresh(),
      exited: job.exited,
      closed: job.exited,
      exitCode: job.exited ? job.code : null,
    };
  }

  kill(job) {
    if (!job || job.exited) return;
    try {
      process.kill(-job.child.pid, "SIGKILL");
    } catch {
      // It ended by itself.
    }
  }

  stop() {
    for (const job of this.jobs.values()) this.kill(job);
    this.disconnect();
    this.server?.close();
  }
}
