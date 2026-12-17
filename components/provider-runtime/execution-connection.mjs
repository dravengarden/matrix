import { randomUUID } from "node:crypto";
import { isAbsolute } from "node:path";
import { fileURLToPath } from "node:url";
import WebSocket from "ws";

// One authenticated connection per native process. New calls can reconnect to
// the same executor session. A lost reply is never resubmitted here.
/** Requests still sent while a connection drains (`idle`). */
const DRAIN_REQUESTS = new Set([
  "cowboy/uncertainEffect",
  "cowboy/drained",
  "cowboy/extensionCallAck",
]);
/** Dedicated correlated-ack lane (MAX_ACK = 8) independent of control (4) and forwarded (16). */
const ACK_REQUESTS = new Set(["cowboy/extensionCallAck"]);
/** Cleanup requests get one reserved slot above the 15 ordinary slots (R14-M4). */
const CLEANUP_REQUESTS = new Set(["process/terminate"]);

/**
 * The target project's environment. `activation` is a script that only a
 * command the agent asked for may source; `limited` means the keeper can say
 * whether the kernel killed part of a command for lack of memory.
 */
function projectEnvironment(value) {
  if (value?.schema !== 1) return null;
  const { activation, resources } = value;
  return {
    ...(typeof activation === "string" && isAbsolute(activation) && !activation.includes("\0")
      ? { activation }
      : {}),
    limited: resources?.enforced === true,
  };
}

export class Connection {
  pending = new Map();
  // Requests given up by their own `timeoutMs`: the executor may still
  // answer, and that late reply is consumed instead of failing the socket.
  abandoned = new Map();
  // Every request id this socket gave up on, so a reply arriving after its
  // slot was released is still recognized (bounded; cleared per socket).
  retired = new Set();
  closed = true;
  stopped = false;
  connecting = null;
  // Executor notifications (process output and ends), for readers that wait
  // on them instead of polling.
  listeners = new Set();

  static async open(descriptor, { clientName = "cowboy-claude", requestTimeoutMs = 185000 } = {}) {
    const connection = new Connection();
    connection.descriptor = structuredClone(descriptor);
    connection.clientName = clientName;
    connection.requestTimeoutMs = requestTimeoutMs;
    await connection.ensureConnected();
    return connection;
  }

  assertAgentCli(command) {
    if (this.managed || !this.agentCli || this.agentCli.command !== command) {
      throw new Error("MCP CLI differs from the admitted execution CLI");
    }
    return command;
  }

  async ensureConnected() {
    if (this.stopped) throw new Error("Execution unavailable; no replay");
    if (this.connecting) return await this.connecting;
    if (!this.closed) return;
    this.connecting = this.connect().finally(() => (this.connecting = null));
    await this.connecting;
  }

  async connect() {
    const connection = this;
    const descriptor = this.descriptor;
    const socket = new WebSocket(executionUrl(descriptor.endpoint), {
      headers: { Authorization: `Bearer ${descriptor.bearer_token}` },
      maxPayload: 14 * 1024 * 1024,
      handshakeTimeout: 10000,
      followRedirects: false,
    });
    this.socket = socket;
    this.closed = false;
    socket.on("message", (bytes) => {
      if (connection.socket !== socket || connection.closed) return;
      try {
        const frame = JSON.parse(bytes.toString());
        if (frame.id === undefined) {
          if (typeof frame.method === "string") {
            for (const listener of connection.listeners) listener(frame);
          }
          return;
        }
        const call = connection.pending.get(frame.id);
        if (!call && connection.retired.has(frame.id)) {
          clearTimeout(connection.abandoned.get(frame.id)?.timer);
          connection.abandoned.delete(frame.id);
          connection.retired.delete(frame.id);
          return;
        }
        if (!call) throw new Error("Unexpected execution reply");
        connection.pending.delete(frame.id);
        clearTimeout(call.timer);
        // Extract top-level `cowboyAck` ONLY (never inside `frame.result` or `frame.error`).
        const cowboyAck =
          frame.cowboyAck &&
          typeof frame.cowboyAck === "object" &&
          typeof frame.cowboyAck.callId === "string" &&
          frame.cowboyAck.callId.length > 0
            ? { callId: frame.cowboyAck.callId }
            : null;
        if (frame.error) {
          const error = new Error("Target operation failed");
          error.remote = frame.error;
          if (cowboyAck) error.cowboyAck = cowboyAck;
          call.reject(error);
        } else if (call.withMeta) {
          call.resolve({ result: frame.result, cowboyAck });
        } else {
          call.resolve(frame.result);
        }
      } catch {
        connection.close();
      }
    });
    const disconnected = () => {
      if (connection.socket === socket) connection.disconnect();
    };
    socket.on("close", disconnected);
    socket.on("error", disconnected);
    try {
      await new Promise((resolve, reject) => {
        socket.once("open", resolve);
        socket.once("error", () => reject(new Error("Execution connection refused")));
        socket.once("close", () => reject(new Error("Execution connection closed")));
      });
      const initialized = await connection.request("initialize", {
        clientName: connection.clientName,
        ...(connection.sessionId ? { resumeSessionId: connection.sessionId } : {}),
      });
      const info = initialized.environmentInfo;
      if (
        info?.executorVersion !== "0.159.3" ||
        info.platformOs !== "linux" ||
        fileURLToPath(info.cwd) !== descriptor.binding.workspace.cwd ||
        !isAbsolute(info.shell?.path ?? "") ||
        typeof initialized.sessionId !== "string" ||
        !initialized.sessionId ||
        (connection.sessionId && connection.sessionId !== initialized.sessionId)
      ) {
        connection.close();
        throw new Error("Execution environment differs from binding");
      }
      connection.socket.send(JSON.stringify({ method: "initialized", params: {} }));
      // A managed target announces the constraint its keeper enforces. It
      // is fixed for the environment's lifetime, across reconnects.
      const managed = initialized.cowboyManaged ?? null;
      if (
        connection.managed !== undefined &&
        JSON.stringify(connection.managed) !== JSON.stringify(managed)
      ) {
        connection.close();
        throw new Error("Execution environment differs from binding");
      }
      const agentCli = executionAgentCli(initialized.cowboyAgentCli);
      if (
        connection.agentCli !== undefined &&
        JSON.stringify(connection.agentCli) !== JSON.stringify(agentCli)
      ) {
        connection.close();
        throw new Error("Execution CLI identity changed");
      }
      connection.agentCli = agentCli;
      connection.projectEnvironment = projectEnvironment(initialized.matrixEnvironment);
      connection.isolated = initialized.matrixIsolation?.isolated === true;
      connection.managed = managed;
      connection.info = info;
      connection.sessionId = initialized.sessionId;
      for (const listener of connection.listeners) {
        listener({ method: "connected" });
      }
    } catch (error) {
      connection.disconnect();
      // A caller awaiting ensureConnected() has not dispatched its request yet;
      // classify a dropped reconnect initialize reply as pre-dispatch unavailable.
      if (/result unknown/.test(error?.message ?? "")) {
        throw new Error("Execution unavailable; reconnect initialization failed before dispatch");
      }
      throw error;
    }
  }

  async call(method, params, options) {
    await this.ensureConnected();
    return await this.request(method, params, options);
  }

  /** Like `call`, but returns `{ result, cowboyAck }` exposing top-level frame ack metadata. */
  async callWithMeta(method, params, options = {}) {
    await this.ensureConnected();
    return await this.request(method, params, { ...options, withMeta: true });
  }

  /**
   * One request. Without `timeoutMs` a request unanswered within the
   * connection's `requestTimeoutMs` ends the connection (its outcome is
   * unknown). An optional read may pass a shorter `timeoutMs`: only that
   * request is rejected then, and its late reply is ignored. Use it only for
   * reads whose outcome does not matter.
   */
  request(method, params, { timeoutMs, beforeSend, cleanup = false, withMeta = false } = {}) {
    // While draining only reports of unknown outcomes, correlated user-MCP
    // call acks, and the drain's own acknowledgement are sent.
    const draining = this.draining && !DRAIN_REQUESTS.has(method);
    if (this.closed || this.stopped || draining) {
      return Promise.reject(new Error("Execution unavailable; no replay"));
    }
    const kind = ACK_REQUESTS.has(method)
      ? "ack"
      : DRAIN_REQUESTS.has(method)
        ? "control"
        : cleanup === true && method === "process/read"
          ? "confirm_read"
          : CLEANUP_REQUESTS.has(method)
            ? "stop"
            : "ordinary";
    let ordinaryCount = 0;
    let stopCount = 0;
    let confirmReadCount = 0;
    let controlCount = 0;
    let ackCount = 0;
    for (const entry of this.pending.values()) {
      if (entry.kind === "ack") ackCount += 1;
      else if (entry.kind === "control") controlCount += 1;
      else if (entry.kind === "stop") stopCount += 1;
      else if (entry.kind === "confirm_read") confirmReadCount += 1;
      else ordinaryCount += 1;
    }
    for (const entry of this.abandoned.values()) {
      if (entry.kind === "ack") ackCount += 1;
      else if (entry.kind === "control") controlCount += 1;
      else if (entry.kind === "stop") stopCount += 1;
      else if (entry.kind === "confirm_read") confirmReadCount += 1;
      else ordinaryCount += 1;
    }
    if (kind === "ack") {
      if (ackCount >= 8) {
        return Promise.reject(new Error("Too many execution requests"));
      }
    } else if (kind === "control") {
      if (controlCount >= 4) {
        return Promise.reject(new Error("Too many execution requests"));
      }
    } else {
      const forwardedTotal = ordinaryCount + stopCount + confirmReadCount;
      const reserve =
        (kind !== "stop" && stopCount === 0 ? 1 : 0) +
        (kind !== "confirm_read" && confirmReadCount === 0 ? 1 : 0);
      if (forwardedTotal + reserve >= 16) {
        return Promise.reject(new Error("Too many execution requests"));
      }
    }
    // R3-H3: Run synchronous pre-send authorization guard AFTER ensureConnected()
    // and capacity checks, immediately BEFORE pending registration or socket.send().
    if (typeof beforeSend === "function") {
      try {
        beforeSend();
      } catch (error) {
        return Promise.reject(error);
      }
    }
    return new Promise((resolve, reject) => {
      const id = randomUUID();
      const local =
        Number.isInteger(timeoutMs) && timeoutMs > 0 && timeoutMs < this.requestTimeoutMs;
      const timer = local
        ? setTimeout(() => {
            if (!this.pending.delete(id)) return;
            // Ack timeouts release the ack slot immediately because the worker
            // fails closed via its own 15 s timer; keeping the id in `retired`
            // silently absorbs any late ack reply without failing the socket.
            if (kind !== "ack") {
              const release = setTimeout(
                () => this.abandoned.delete(id),
                this.requestTimeoutMs - timeoutMs,
              );
              release.unref?.();
              this.abandoned.set(id, { timer: release, kind });
            }
            if (this.retired.size >= 4096) this.retired.delete(this.retired.values().next().value);
            this.retired.add(id);
            reject(new Error("Target request timed out"));
          }, timeoutMs)
        : setTimeout(() => this.disconnect(), this.requestTimeoutMs);
      this.pending.set(id, { resolve, reject, timer, kind, withMeta });
      try {
        this.socket.send(JSON.stringify({ id, method, params }));
      } catch {
        this.disconnect();
      }
    });
  }

  /**
   * Wait until no request awaits its reply, at most `ms`; `false` when the
   * bound ended the wait. Requests given up locally (`abandoned`) do not
   * count: nobody reads their reply.
   */
  async idle(ms) {
    // From now on nothing new is sent: only replies already owed drain.
    this.draining = true;
    const deadline = Date.now() + ms;
    // Quiet twice in a row: a reply that just arrived may still make its
    // caller report an unknown outcome, which is waited for too.
    for (let quiet = 0; quiet < 2; ) {
      if (this.closed) return false;
      if (Date.now() >= deadline) return false;
      quiet = this.pending.size === 0 ? quiet + 1 : 0;
      await new Promise((done) => setTimeout(done, 20));
    }
    return true;
  }

  /**
   * After `idle`: tell the worker every reply was read, the only proof it
   * accepts before it stops the unit (design L1c). Best effort: without it
   * the worker records its drained replies as possibly unread.
   */
  async drained(ms) {
    try {
      await this.request("cowboy/drained", {}, { timeoutMs: ms });
      return true;
    } catch {
      return false;
    }
  }

  close() {
    this.stopped = true;
    this.disconnect();
  }

  disconnect() {
    if (this.closed) return;
    this.closed = true;
    for (const { reject, timer } of this.pending.values()) {
      clearTimeout(timer);
      reject(new Error("Execution unavailable or result unknown; no local fallback and no replay"));
    }
    this.pending.clear();
    for (const entry of this.abandoned.values()) clearTimeout(entry.timer);
    this.abandoned.clear();
    this.retired.clear();
    for (const listener of this.listeners) listener({ method: "closed" });
    this.socket?.terminate();
  }
}

// An account-sandboxed unit reaches its worker's endpoint only through the
// Unix socket the daemon bound into it (`unix:/run/cowboy-exec.sock`); every
// other descriptor names a loopback `ws://` endpoint, used unchanged.
export function executionUrl(endpoint) {
  if (typeof endpoint !== "string") throw new Error("Invalid execution endpoint");
  if (!endpoint.startsWith("unix:")) return endpoint;
  const path = endpoint.slice("unix:".length);
  if (!isAbsolute(path) || path.includes(":") || path.includes("\0") || path.length > 107) {
    throw new Error("Invalid execution endpoint");
  }
  return `ws+unix:${path}:/`;
}

/** Build the WebSocket URL for the separate `/diagnostics` channel (R4). */
export function executionDiagnosticsUrl(endpoint, routePath = "/diagnostics") {
  if (typeof endpoint !== "string" || typeof routePath !== "string" || !routePath.startsWith("/")) {
    throw new Error("Invalid execution diagnostics endpoint");
  }
  if (!endpoint.startsWith("unix:")) {
    const parsed = new URL(endpoint);
    parsed.pathname = routePath;
    parsed.search = "";
    parsed.hash = "";
    return parsed.href;
  }
  const path = endpoint.slice("unix:".length);
  if (!isAbsolute(path) || path.includes(":") || path.includes("\0") || path.length > 107) {
    throw new Error("Invalid execution diagnostics endpoint");
  }
  return `ws+unix:${path}:${routePath}`;
}

// Normalize before comparing reconnects; JSON property order is not identity.
function executionAgentCli(value) {
  if (value == null) return null;
  if (
    typeof value !== "object" ||
    Array.isArray(value) ||
    Object.keys(value).length !== 3 ||
    typeof value.command !== "string" ||
    value.command.length > 4096 ||
    !/^\/nix\/store\/[^/:\0]+\/bin\/cowboy$/.test(value.command) ||
    value.command.split("/").some((part) => part === "." || part === "..") ||
    typeof value.sha256 !== "string" ||
    !/^[a-f0-9]{64}$/.test(value.sha256) ||
    typeof value.version !== "string" ||
    !value.version ||
    value.version.length > 64 ||
    value.version.includes("\0")
  ) {
    throw new Error("Invalid execution CLI identity");
  }
  return { command: value.command, sha256: value.sha256, version: value.version };
}
