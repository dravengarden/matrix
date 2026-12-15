// Remote SubprocessRuntime provider for DeepSeek Harness over Matrix execution JSON-RPC.
// Runs every workspace shell, search (ripgrep), and background job on the bound
// execution Machine without leaking OVH host credentials or paths.
import { randomUUID } from "node:crypto";
import { posix } from "node:path";
import { PassThrough } from "node:stream";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  SubprocessError,
  SubprocessExecutableNotFoundError,
  SubprocessRuntime,
} from "@deepseek-ai/dsh-subprocess";
import { OutputCollector } from "@deepseek-ai/dsh-subprocess-local/output";
import { isUncertainTransportError } from "./remote-fs.mjs";

const READ_PAGE_BYTES = 1024 * 1024;
const ACTIVE_READ_WAIT_MS = 1000;
const QUIET_READS_BEFORE_WAIT = 3;
const QUIET_NOTIFICATION_WAIT_MS = 15000;
const MAX_INLINE_STDIN_BYTES = 64 * 1024;
const MAX_WRITE_CHUNK_BYTES = 64 * 1024;
const WRITE_STARTING_MAX_RETRIES = 40;
const WRITE_STARTING_DELAY_MS = 50;
const TEARDOWN_WAIT_MS = 5000;
const MAX_TIMER_DELAY_MS = 2147483647;

function fileUrlOf(absPath) {
  return pathToFileURL(absPath).href;
}

export function isBundledRipgrepPath(program) {
  if (typeof program !== "string" || !posix.isAbsolute(program)) return false;
  const base = posix.basename(program);
  if (base !== "rg" && base !== "rg.exe") return false;
  return program.includes("@vscode/ripgrep") || program.includes("-rg");
}

export function translateRemoteArgv(argv, targetShell) {
  if (!Array.isArray(argv) || argv.length === 0) return argv;
  const [program, ...rest] = argv;
  if (isBundledRipgrepPath(program)) {
    return ["rg", ...rest];
  }
  if (program === "bash" && typeof targetShell === "string" && targetShell.endsWith("/bash")) {
    return [targetShell, ...rest];
  }
  return [...argv];
}

export function buildEnvPolicy(specEnv) {
  const set = {};
  const exclude = [];
  if (specEnv && typeof specEnv === "object") {
    for (const [key, value] of Object.entries(specEnv)) {
      if (value === undefined) exclude.push(key);
      else if (typeof value === "string") set[key] = value;
    }
  }
  return {
    inherit: "all",
    ignoreDefaultExcludes: true,
    exclude,
    set,
    includeOnly: [],
  };
}

function validateSpec(spec) {
  if (!Array.isArray(spec.argv) || spec.argv.length === 0 || !spec.argv[0]) {
    throw new SubprocessError("subprocess argv must name an executable", "SUBPROCESS_INVALID_ARGV");
  }
  for (const arg of spec.argv) {
    if (typeof arg !== "string" || arg.includes("\0")) {
      throw new SubprocessError(
        "subprocess argv contains an invalid argument",
        "SUBPROCESS_INVALID_ARGV",
      );
    }
  }
  if (typeof spec.cwd !== "string" || !posix.isAbsolute(spec.cwd) || spec.cwd.includes("\0")) {
    throw new SubprocessError("subprocess cwd must be an absolute path", "SUBPROCESS_SPAWN_FAILED");
  }
  if (!Number.isFinite(spec.graceMs) || spec.graceMs <= 0 || spec.graceMs > MAX_TIMER_DELAY_MS) {
    throw new SubprocessError("subprocess graceMs is out of range", "SUBPROCESS_SPAWN_FAILED");
  }
}

function mapSpawnError(program, error) {
  if (error instanceof SubprocessError) return error;
  const detail = error?.remote?.message ?? error?.message ?? String(error);
  if (/No such file|not found|ENOENT/i.test(detail)) {
    return new SubprocessError(
      `cannot start ${JSON.stringify(program)}: the program or the working directory does not exist (${detail})`,
      "SUBPROCESS_SPAWN_NOT_FOUND",
      { cause: error },
    );
  }
  return new SubprocessError(
    `cannot start ${JSON.stringify(program)}: ${detail}`,
    "SUBPROCESS_SPAWN_FAILED",
    {
      cause: error,
    },
  );
}

function wrapBatchStdinArgv(argv, data) {
  return [
    "/bin/sh",
    "-c",
    'data=$1; prog=$2; shift 2; printf "%s" "$data" | exec "$prog" "$@"',
    "cowboy-stdin",
    data,
    argv[0],
    ...argv.slice(1),
  ];
}

function wrapTempFileStdinArgv(argv, tempFile) {
  return [
    "/bin/sh",
    "-c",
    'file=$1; shift; exec 0<"$file" && rm -f -- "$file" && exec "$@"',
    "cowboy-stdin",
    tempFile,
    ...argv,
  ];
}

/** One remote process managed via Matrix `process/*` RPCs. */
class RemoteSubprocessHandle {
  constructor(execution, spec, onSettled) {
    this.execution = execution;
    this.spec = spec;
    this.onSettled = onSettled;
    this.processId = `dsh-${randomUUID()}`;
    this.control = undefined;
    this.dispatchedStart = false;
    this.started = false;
    this.terminated = false;
    this.confirmedClosed = false;
    this.quiescent = false;
    this.observationFailure = undefined;
    this.termination = undefined;
    this.stagedStdinFile = undefined;

    this.stdinStream = spec.stdio.stdin === "pipe" ? new PassThrough() : undefined;
    this.stdoutStream = spec.stdio.stdout === "pipe" ? new PassThrough() : undefined;
    this.stderrStream = spec.stdio.stderr === "pipe" ? new PassThrough() : undefined;
    this.stdin = this.stdinStream;
    this.stdout = this.stdoutStream;
    this.stderr = this.stderrStream;

    for (const stream of [this.stdinStream, this.stdoutStream, this.stderrStream]) {
      stream?.on("error", () => {});
    }

    this.collectors = {};
    const collected = {};
    for (const name of ["stdout", "stderr"]) {
      const mode = spec.stdio[name];
      if (mode && typeof mode === "object") {
        // Never create OVH-local spill files that target tools cannot read.
        const collector = new OutputCollector(mode.maxBytes, name, undefined);
        this.collectors[name] = collector;
        collected[name] = { readFrom: (fromByte) => collector.readFrom(fromByte) };
      }
    }
    this.collected = collected;

    this.stdinQueue = Promise.resolve();
    if (this.stdinStream) {
      this.stdinStream.on("data", (chunk) => {
        const buffer = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
        this.stdinQueue = this.stdinQueue
          .then(() => this.writeStdinChunk(buffer))
          .catch((error) => {
            if (this.stdinStream && !this.stdinStream.destroyed) {
              this.stdinStream.destroy(error instanceof Error ? error : new Error(String(error)));
            }
          });
      });
    }

    const onAbort = () => this.terminate();
    spec.signal?.addEventListener("abort", onAbort, { once: true });
    this.detachAbort = () => spec.signal?.removeEventListener("abort", onAbort);

    this.done = this.run()
      .then((outcome) => {
        this.confirmedClosed = true;
        this.quiescent = true;
        this.onSettled();
        return outcome;
      })
      .catch((error) => {
        if (!this.dispatchedStart) {
          this.confirmedClosed = true;
          this.quiescent = true;
          this.onSettled();
        } else {
          this.observationFailure = error instanceof Error ? error : new Error(String(error));
        }
        throw error;
      })
      .finally(() => {
        this.detachAbort();
        this.endOutputStreams();
      });
    // Callers may observe via waitForExit() or terminate() before awaiting done.
    this.done.catch(() => {});
  }

  get connection() {
    return this.execution.connection;
  }

  async rpc(method, params, { mutating = false, options, onDispatch } = {}) {
    let dispatched = false;
    try {
      return await this.connection.call(method, params, {
        ...options,
        beforeSend: () => {
          dispatched = true;
          onDispatch?.();
        },
      });
    } catch (error) {
      if (mutating && isUncertainTransportError(error, dispatched)) {
        this.execution.reportUncertain(method);
      }
      throw error;
    }
  }

  async writeStdinChunk(buffer) {
    await this.startGate;
    if (!this.started || this.quiescent) {
      throw new SubprocessError(
        "cannot write stdin: remote process is not running",
        "SUBPROCESS_RUNNER_FAILED",
      );
    }
    for (let offset = 0; offset < buffer.length; offset += MAX_WRITE_CHUNK_BYTES) {
      const slice = buffer.subarray(offset, offset + MAX_WRITE_CHUNK_BYTES);
      const writeId = randomUUID();
      const payload = slice.toString("base64");
      for (let attempt = 0; ; attempt += 1) {
        const res = await this.rpc(
          "process/write",
          {
            processId: this.processId,
            chunk: payload,
            writeId,
          },
          { mutating: true },
        );
        if (res?.status === "accepted") break;
        if (res?.status === "starting" && attempt < WRITE_STARTING_MAX_RETRIES) {
          await new Promise((resolve) => setTimeout(resolve, WRITE_STARTING_DELAY_MS));
          continue;
        }
        throw new SubprocessError(
          `remote stdin write refused with status ${JSON.stringify(res?.status ?? "unknown")}`,
          "SUBPROCESS_RUNNER_FAILED",
        );
      }
    }
  }

  deliverOutput(streamName, bytes) {
    const mode = this.spec.stdio[streamName];
    if (mode === "pipe") {
      const target = streamName === "stdout" ? this.stdoutStream : this.stderrStream;
      if (!target || target.destroyed || target.writableEnded) return undefined;
      if (target.write(bytes)) return undefined;
      return new Promise((resolve) => {
        const done = () => {
          target.off("drain", done);
          target.off("close", done);
          target.off("error", done);
          if (this.wakeBackpressure === done) this.wakeBackpressure = undefined;
          resolve();
        };
        this.wakeBackpressure = done;
        target.once("drain", done);
        target.once("close", done);
        target.once("error", done);
      });
    }
    if (mode === "inherit") {
      // In ACP mode stdout is reserved for ACP JSON-RPC frames; keep inherited output on stderr.
      process.stderr.write(bytes);
      return undefined;
    }
    this.collectors[streamName]?.push(bytes);
    return undefined;
  }

  endOutputStreams() {
    for (const stream of [this.stdoutStream, this.stderrStream]) {
      if (stream && !stream.destroyed && !stream.writableEnded) stream.end();
    }
    for (const collector of Object.values(this.collectors)) {
      collector.seal();
    }
  }

  waitForNotification(timeoutMs) {
    const listeners = this.connection.listeners;
    if (!listeners) {
      return new Promise((resolve) => setTimeout(resolve, timeoutMs));
    }
    return new Promise((resolve) => {
      let settled = false;
      const done = () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        listeners.delete(onFrame);
        if (this.wakeNotification === done) this.wakeNotification = undefined;
        resolve();
      };
      this.wakeNotification = done;
      const onFrame = (frame) => {
        if (frame.method === "closed" || frame.method === "connected") {
          done();
          return;
        }
        if (
          (frame.method === "process/output" ||
            frame.method === "process/exited" ||
            frame.method === "process/closed") &&
          frame.params?.processId === this.processId
        ) {
          done();
        }
      };
      const timer = setTimeout(done, timeoutMs);
      timer.unref?.();
      listeners.add(onFrame);
    });
  }

  async prepareArgv() {
    const targetShell = this.connection.info?.shell?.path;
    const translated = translateRemoteArgv(this.spec.argv, targetShell);
    const stdinMode = this.spec.stdio.stdin;
    if (stdinMode && typeof stdinMode === "object") {
      const data = stdinMode.data;
      if (data.length === 0) {
        return { argv: translated, pipeStdin: false };
      }
      if (Buffer.byteLength(data, "utf8") <= MAX_INLINE_STDIN_BYTES && !data.includes("\0")) {
        return { argv: wrapBatchStdinArgv(translated, data), pipeStdin: false };
      }
      const tempDirUrl = this.connection.info?.tempDir;
      const tempDir = tempDirUrl ? fileURLToPath(tempDirUrl) : "/tmp";
      const staged = posix.join(tempDir, `dsh-stdin-${this.processId}`);
      await this.rpc(
        "fs/writeFile",
        { path: fileUrlOf(staged), dataBase64: Buffer.from(data, "utf8").toString("base64") },
        { mutating: true },
      );
      this.stagedStdinFile = staged;
      return { argv: wrapTempFileStdinArgv(translated, staged), pipeStdin: false };
    }
    return { argv: translated, pipeStdin: stdinMode === "pipe" };
  }

  async cleanupStagedStdin() {
    if (!this.stagedStdinFile) return;
    const path = this.stagedStdinFile;
    this.stagedStdinFile = undefined;
    await this.rpc(
      "fs/remove",
      { path: fileUrlOf(path), recursive: false, force: true },
      { mutating: true },
    ).catch(() => {});
  }

  async run() {
    let releaseStart;
    this.startGate = new Promise((resolve) => {
      releaseStart = resolve;
    });
    try {
      if (this.terminated || this.spec.signal?.aborted) {
        throw this.spec.signal?.reason ?? new Error("Remote subprocess cancelled before launch");
      }
      const { argv, pipeStdin } = await this.prepareArgv();
      if (this.terminated || this.spec.signal?.aborted) {
        await this.cleanupStagedStdin();
        throw this.spec.signal?.reason ?? new Error("Remote subprocess cancelled before launch");
      }
      let started;
      try {
        started = await this.rpc(
          "process/start",
          {
            processId: this.processId,
            argv,
            cwd: fileUrlOf(this.spec.cwd),
            env: {},
            tty: false,
            pipeStdin,
            arg0: null,
            envPolicy: buildEnvPolicy(this.spec.env),
          },
          {
            mutating: true,
            onDispatch: () => {
              this.dispatchedStart = true;
            },
          },
        );
      } catch (error) {
        await this.cleanupStagedStdin();
        throw mapSpawnError(this.spec.argv[0], error);
      }
      if (started?.processId !== this.processId) {
        throw new SubprocessError(
          "Target process identity changed",
          "SUBPROCESS_RUNNER_IPC_FAILED",
        );
      }
      this.started = true;
      releaseStart();
      if (this.terminated || this.spec.signal?.aborted) {
        this.sendTerminate();
      }

      let afterSeq = null;
      let quietReads = 0;
      for (;;) {
        let result;
        if (quietReads >= QUIET_READS_BEFORE_WAIT && !this.terminated) {
          await this.waitForNotification(QUIET_NOTIFICATION_WAIT_MS);
          result = await this.rpc("process/read", {
            processId: this.processId,
            afterSeq,
            maxBytes: READ_PAGE_BYTES,
            waitMs: 0,
          });
        } else {
          result = await this.rpc(
            "process/read",
            {
              processId: this.processId,
              afterSeq,
              maxBytes: READ_PAGE_BYTES,
              waitMs: ACTIVE_READ_WAIT_MS,
            },
            { options: this.terminated ? { cleanup: true } : undefined },
          );
        }
        const chunks = Array.isArray(result?.chunks) ? result.chunks : [];
        quietReads = chunks.length > 0 ? 0 : quietReads + 1;
        for (const chunk of chunks) {
          if (afterSeq !== null && chunk.seq <= afterSeq) {
            throw new SubprocessError(
              "Repeated remote process output sequence",
              "SUBPROCESS_RUNNER_IPC_FAILED",
            );
          }
          afterSeq = chunk.seq;
          if (chunk.stream === "stdout" || chunk.stream === "stderr") {
            const backpressure = this.deliverOutput(
              chunk.stream,
              Buffer.from(chunk.chunk, "base64"),
            );
            if (backpressure && !this.terminated) await backpressure;
          }
        }
        if (result?.closed === true) {
          // Drain any trailing output beyond maxBytes before resolving exit facts.
          if (chunks.length > 0) {
            for (;;) {
              const tail = await this.rpc("process/read", {
                processId: this.processId,
                afterSeq,
                maxBytes: READ_PAGE_BYTES,
                waitMs: 0,
              });
              const more = Array.isArray(tail?.chunks) ? tail.chunks : [];
              if (more.length === 0) break;
              for (const chunk of more) {
                if (afterSeq !== null && chunk.seq <= afterSeq) break;
                afterSeq = chunk.seq;
                if (chunk.stream === "stdout" || chunk.stream === "stderr") {
                  this.deliverOutput(chunk.stream, Buffer.from(chunk.chunk, "base64"));
                }
              }
            }
          }
          await this.cleanupStagedStdin();
          const signal = typeof result.signal === "string" ? result.signal : null;
          const exitCode =
            signal !== null ? null : typeof result.exitCode === "number" ? result.exitCode : null;
          return { exitCode, signal };
        }
      }
    } finally {
      releaseStart();
    }
  }

  sendTerminate() {
    if (this.termination !== undefined) return;
    this.termination = this.rpc(
      "process/terminate",
      { processId: this.processId },
      { mutating: true },
    ).catch(() => {});
  }

  terminate() {
    if (this.quiescent || this.terminated) return;
    this.terminated = true;
    this.wakeNotification?.();
    this.wakeBackpressure?.();
    if (this.started || this.dispatchedStart) {
      this.sendTerminate();
    }
  }

  async waitForExit(signal) {
    if (this.confirmedClosed) return true;
    if (signal?.aborted) return false;
    const settle = this.done.then(
      () => true,
      (error) => {
        if (this.confirmedClosed) return true;
        throw error;
      },
    );
    if (!signal) return await settle;
    return await new Promise((resolve, reject) => {
      const onAbort = () => resolve(false);
      signal.addEventListener("abort", onAbort, { once: true });
      settle.then(
        (value) => {
          signal.removeEventListener("abort", onAbort);
          resolve(value);
        },
        (error) => {
          signal.removeEventListener("abort", onAbort);
          reject(error);
        },
      );
    });
  }
}

/**
 * Remote `SubprocessRuntime` backed by Matrix `Connection` (`provider.execution-jsonrpc.v1`).
 */
export class RemoteSubprocessRuntime extends SubprocessRuntime {
  static inject = ["cowboyExecution"];

  live = new Set();
  disposed = false;
  teardownPromise = undefined;

  constructor(ctx) {
    super(ctx);
    this.execution = ctx.cowboyExecution;
    const teardown = () => {
      this.teardownPromise ??= (async () => {
        this.disposed = true;
        const handles = [...this.live];
        for (const handle of handles) handle.terminate();
        const bound = AbortSignal.timeout(TEARDOWN_WAIT_MS);
        await Promise.allSettled(handles.map((handle) => handle.waitForExit(bound)));
      })();
      return this.teardownPromise;
    };
    this.execution.onBeforeClose?.(teardown);
    ctx.effect(() => teardown, "cowboy remote subprocess teardown");
  }

  async resolveExecutable(command, env, signal) {
    if (signal?.aborted) throw signal.reason ?? new Error("resolveExecutable aborted");
    if (typeof command !== "string" || command.length === 0 || command.includes("\0")) {
      throw new SubprocessExecutableNotFoundError(`invalid executable ${JSON.stringify(command)}`);
    }
    if (!posix.isAbsolute(command) && command.includes("/")) {
      throw new SubprocessError(
        `relative executable path with separator is not allowed: ${JSON.stringify(command)}`,
        "SUBPROCESS_INVALID_ARGV",
      );
    }
    if (isBundledRipgrepPath(command)) {
      return await this.resolveExecutable("rg", env, signal);
    }
    const shell = this.execution.connection.info?.shell?.path ?? "/bin/sh";
    const handle = this.spawn({
      argv: [shell, "-c", 'command -v -- "$1"', shell, command],
      cwd: this.execution.workspaceCwd,
      stdio: {
        stdin: "ignore",
        stdout: { maxBytes: 4096 },
        stderr: { maxBytes: 4096 },
      },
      graceMs: 3000,
      signal,
      env,
    });
    const outcome = await handle.done;
    const resolved = handle.collected.stdout?.readFrom(0).text.trim() ?? "";
    if (outcome.exitCode !== 0 || !posix.isAbsolute(resolved)) {
      throw new SubprocessExecutableNotFoundError(
        `executable not found on remote target: ${JSON.stringify(command)}`,
      );
    }
    return resolved;
  }

  async terminalEnvironment(signal) {
    if (signal?.aborted) throw signal.reason ?? new Error("terminalEnvironment aborted");
    const defaultShell = this.execution.connection.info?.shell?.path;
    return {
      platform: "posix",
      ...(typeof defaultShell === "string" && defaultShell.length > 0 ? { defaultShell } : {}),
    };
  }

  spawn(spec) {
    if (this.disposed) {
      throw new SubprocessError(
        "remote subprocess provider is disposed",
        "SUBPROCESS_SPAWN_FAILED",
      );
    }
    if (spec.signal?.aborted) {
      throw spec.signal.reason ?? new SubprocessError("spawn aborted", "SUBPROCESS_SPAWN_FAILED");
    }
    validateSpec(spec);
    const handle = new RemoteSubprocessHandle(this.execution, spec, () => {
      this.live.delete(handle);
    });
    this.live.add(handle);
    return handle;
  }

  spawnTerminal() {
    return Promise.reject(
      new SubprocessError(
        "Interactive PTY terminals are not supported in remote execution mode",
        "SUBPROCESS_PTY_UNAVAILABLE",
      ),
    );
  }
}
